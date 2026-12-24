import { afterEach, describe, expect, it, mock } from 'bun:test'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import type {
  ArtifactDocument,
  ArtifactSummary,
  ArtifactVersion,
  SourceBindingView,
} from '@/lib/contract'
import { useHtmlPreview, restrictPreviewNetwork } from '@/features/artifact/html-preview'
import { parseSvgDimensions, SvgPreview } from '@/features/artifact/svg-preview'
import { ArtifactRenderer, type ManagedPreviewState } from '@/features/artifact/artifact-renderer'
import {
  CompositionRenderer,
  CodeSnippet,
} from '@/features/artifact/composition-renderer'
import { ComponentChat, ChatScope } from '@/features/artifact/component-chat'
import { DraftPreview } from '@/features/artifact/draft-preview'
import { ChartDataTable, EChartsRenderer } from '@/features/artifact/echarts-renderer'
import type { ChartSpec, CompositionNode, CompositionSpec } from '@/features/artifact/spec'
import { __setStoreApiForTest, getState, loadProviders, selectModel, setStrictOffline } from '@/state/store'

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'html',
    title: '作品',
    versionId: 'v-1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'agent',
    messageId: null,
    language: null,
    content: '<!doctype html><html><body><p>hello</p></body></html>',
    sha256: '',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1000,
    ...overrides,
  }
}

function makeSource(overrides: Partial<SourceBindingView> = {}): SourceBindingView {
  return {
    bindingId: 'b-1',
    localLabel: 'A1',
    labelGroup: 'autoBatch',
    position: 0,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: 's-1',
      kind: 'web',
      title: '来源标题',
      safeUrl: 'https://example.com',
      canonicalUrl: 'https://example.com',
      domain: 'example.com',
      accessedAt: 1,
      snapshotText: 'text',
      contentHash: 'hash',
    },
    ...overrides,
  } as SourceBindingView
}

function makeManaged(overrides: Partial<ManagedPreviewState> = {}): ManagedPreviewState {
  return {
    stage: 'loading',
    phase: 'register',
    statusText: '正在加载',
    errorMessage: null,
    previewSrc: null,
    previewSrcDoc: null,
    canContinueWaiting: false,
    retryDisabled: true,
    currentAttempt: null,
    displayedAttempt: null,
    onContinueWaiting: mock(() => {}),
    onIframeLoad: mock(() => {}),
    onSanitizeError: mock(() => {}),
    ...overrides,
  }
}

function setDesktopFlag(on: boolean) {
  if (on) {
    Object.defineProperty(window, '__TAURI_INTERNALS__', { value: {}, configurable: true, writable: true })
  } else {
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
  }
}

function installTauriInvoke(handler: (cmd: string, args?: Record<string, unknown>) => unknown) {
  Object.defineProperty(window, '__TAURI_INTERNALS__', {
    value: { invoke: handler, transformCallback: () => 0 },
    configurable: true,
    writable: true,
  })
}

function pauseAnimationFrames() {
  const originalGlobal = globalThis.requestAnimationFrame
  const originalWindow = window.requestAnimationFrame
  const queue: FrameRequestCallback[] = []
  const impl = (cb: FrameRequestCallback) => {
    queue.push(cb)
    return queue.length
  }
  globalThis.requestAnimationFrame = impl
  window.requestAnimationFrame = impl
  return {
    flush() {
      const items = queue.splice(0, queue.length)
      for (const cb of items) cb(0)
    },
    restore() {
      globalThis.requestAnimationFrame = originalGlobal
      window.requestAnimationFrame = originalWindow
    },
  }
}

function pauseIframeLoads() {
  const proto = HTMLIFrameElement.prototype
  const original = proto.dispatchEvent
  let blocked = true
  proto.dispatchEvent = function patchedDispatch(this: HTMLIFrameElement, event: Event) {
    if (event.type === 'load' && blocked) return true
    return original.call(this, event)
  }
  return {
    allowLoads() {
      blocked = false
    },
    restore() {
      blocked = false
      proto.dispatchEvent = original
    },
  }
}

function setIframeLoading(enabled: boolean) {
  const holder = globalThis as unknown as {
    happyDOM?: { settings: { enableIframePageLoading?: boolean; disableIframePageLoading?: boolean } }
  }
  if (holder.happyDOM) {
    holder.happyDOM.settings.enableIframePageLoading = enabled
    holder.happyDOM.settings.disableIframePageLoading = false
  }
}

afterEach(() => {
  setDesktopFlag(false)
  setIframeLoading(false)
  localStorage.clear()
})

function HtmlProbe({ html, allowNetwork = false }: { html: string; allowNetwork?: boolean }) {
  const state = useHtmlPreview(html, allowNetwork)
  return (
    <div
      data-testid="html-probe"
      data-src={state.src ?? ''}
      data-srcdoc={state.srcDoc ?? ''}
      data-error={state.error ?? ''}
      data-ready={String(state.ready)}
    >
      {state.ready ? 'ready' : 'loading'}
    </div>
  )
}

describe('html-preview hook (browser and desktop)', () => {
  it('browser mode prepends an offline policy before HTML and updates the protected document', async () => {
    setDesktopFlag(false)
    const { rerender } = render(<HtmlProbe html="<p>one</p>" />)
    const probe = screen.getByTestId('html-probe')
    expect(probe.getAttribute('data-srcdoc')).toBe(restrictPreviewNetwork('<p>one</p>'))
    expect(probe.getAttribute('data-ready')).toBe('true')
    expect(probe.getAttribute('data-src')).toBe('')
    rerender(<HtmlProbe html="<p>two</p>" />)
    await waitFor(() => {
      expect(screen.getByTestId('html-probe').getAttribute('data-srcdoc')).toBe(restrictPreviewNetwork('<p>two</p>'))
    })
  })

  it('static preview removes scripts, meta refresh, event handlers and external resource URLs before parsing', () => {
    const original = '<html><head><meta http-equiv="refresh" content="0;url=https://blocked.invalid/refresh"></head><body onload="location.href=\'https://blocked.invalid/event\'"><p>Readable content</p><script>location.href="https://blocked.invalid/script"</script><img src="https://blocked.invalid/image"><a href="https://blocked.invalid/link">External link</a></body></html>'
    const restricted = restrictPreviewNetwork(original)
    expect(restricted).toContain('Readable content')
    expect(restricted).toContain("script-src 'none'")
    expect(restricted).not.toContain('<script')
    expect(restricted).not.toContain('http-equiv="refresh"')
    expect(restricted).not.toContain('onload=')
    expect(restricted).not.toContain('https://blocked.invalid')
  })

  it('passes explicit network consent to the desktop registry and releases the old registration on revocation', async () => {
    const registrations: Array<{ html: unknown; allowNetwork: unknown }> = []
    const released: string[] = []
    installTauriInvoke(async (cmd, args) => {
      if (cmd === 'artifact_preview_register') {
        registrations.push({ html: args?.html, allowNetwork: args?.allowNetwork })
        return { id: 'registry-' + registrations.length, url: 'about:blank#' + registrations.length }
      }
      if (cmd === 'artifact_preview_release') released.push(String(args?.id))
    })
    const view = render(<HtmlProbe html="<p>network probe</p>" />)
    await waitFor(() => expect(registrations).toHaveLength(1))
    expect(Boolean(registrations[0]?.allowNetwork)).toBe(false)
    view.rerender(<HtmlProbe html="<p>network probe</p>" allowNetwork />)
    await waitFor(() => expect(registrations).toHaveLength(2))
    expect(registrations[1]?.allowNetwork).toBe(true)
    expect(released).toContain('registry-1')
    view.rerender(<HtmlProbe html="<p>network probe</p>" />)
    await waitFor(() => expect(registrations).toHaveLength(3))
    expect(Boolean(registrations[2]?.allowNetwork)).toBe(false)
    expect(released).toContain('registry-2')
    view.unmount()
    await waitFor(() => expect(released).toContain('registry-3'))
  })

  it('desktop mode registers, releases on unmount, and handles success and errors', async () => {
    setDesktopFlag(true)
    let resolveReg!: (value: { id: string; url: string }) => void
    const register = mock(
      () =>
        new Promise<{ id: string; url: string }>((resolve) => {
          resolveReg = resolve
        }),
    )
    const release = mock(async () => {})
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return register()
      if (cmd === 'artifact_preview_release') return release()
    })

    const { unmount } = render(<HtmlProbe html="<p>desk</p>" />)
    expect(screen.getByTestId('html-probe').getAttribute('data-ready')).toBe('false')
    await waitFor(() => expect(register).toHaveBeenCalledTimes(1))
    await act(async () => {
      resolveReg({ id: 'reg-1', url: 'http://preview/reg-1' })
    })
    await waitFor(() => {
      const probe = screen.getByTestId('html-probe')
      expect(probe.getAttribute('data-ready')).toBe('true')
      expect(probe.getAttribute('data-src')).toBe('http://preview/reg-1')
      expect(probe.getAttribute('data-srcdoc')).toBe('')
    })
    unmount()
    expect(release).toHaveBeenCalledTimes(1)
    await act(async () => {
      await Promise.resolve()
    })

    // Error with Error message
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject(new Error('注册失败'))
    })
    const err1 = render(<HtmlProbe html="<p>e</p>" />)
    await waitFor(() => {
      expect(screen.getByTestId('html-probe').getAttribute('data-error')).toBe('注册失败')
    })
    err1.unmount()

    // Error with blank Error message falls back to default text
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject(new Error('   '))
    })
    const err2 = render(<HtmlProbe html="<p>e2</p>" />)
    await waitFor(() => {
      expect(screen.getByTestId('html-probe').getAttribute('data-error')).toBe('HTML 预览不可用。')
    })
    err2.unmount()

    // Error with plain object message
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject({ message: '对象错误' })
    })
    const err3 = render(<HtmlProbe html="<p>e3</p>" />)
    await waitFor(() => {
      expect(screen.getByTestId('html-probe').getAttribute('data-error')).toBe('对象错误')
    })
    err3.unmount()
  })

  it('desktop mode releases stale registration after cancel and swallows release rejection', async () => {
    setDesktopFlag(true)
    let resolveReg!: (value: { id: string; url: string }) => void
    let releaseCalls = 0
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') {
        return new Promise<{ id: string; url: string }>((resolve) => {
          resolveReg = resolve
        })
      }
      if (cmd === 'artifact_preview_release') {
        releaseCalls += 1
        return Promise.reject(new Error('release failed'))
      }
    })
    const view = render(<HtmlProbe html="<p>stale</p>" />)
    await act(async () => {
      await Promise.resolve()
    })
    view.unmount()
    await act(async () => {
      resolveReg({ id: 'late-reg', url: 'http://late' })
      await Promise.resolve()
    })
    expect(releaseCalls).toBe(1)

    // Late rejection after unmount is ignored
    let rejectReg!: (err: unknown) => void
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') {
        return new Promise<{ id: string; url: string }>((_resolve, reject) => {
          rejectReg = reject
        })
      }
    })
    const view2 = render(<HtmlProbe html="<p>late-reject</p>" />)
    await act(async () => {
      await Promise.resolve()
    })
    view2.unmount()
    await act(async () => {
      rejectReg(new Error('late error'))
      await Promise.resolve()
    })
  })

  it('desktop unmount after successful registration ignores release failure', async () => {
    setDesktopFlag(true)
    let releaseCalls = 0
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') {
        return Promise.resolve({ id: 'reg-release-fail', url: 'http://preview/x' })
      }
      if (cmd === 'artifact_preview_release') {
        releaseCalls += 1
        return Promise.reject(new Error('release failed'))
      }
    })
    const view = render(<HtmlProbe html="<p>x</p>" />)
    await waitFor(() => {
      expect(screen.getByTestId('html-probe').getAttribute('data-ready')).toBe('true')
    })
    view.unmount()
    expect(releaseCalls).toBe(1)
    await act(async () => {
      await Promise.resolve()
    })
  })
})

describe('SvgPreview extra branches', () => {
  const validSvg = '<svg width="200" height="100" viewBox="0 0 200 100"><rect width="200" height="100"/></svg>'

  it('parseSvgDimensions handles attribute units, invalid viewBox fallback and empty content', () => {
    expect(parseSvgDimensions('<svg width="320" height="180"></svg>')).toEqual({ width: 320, height: 180 })
    expect(parseSvgDimensions('<svg width="10em" height="20em"></svg>')).toEqual({ width: 640, height: 360 })
    expect(parseSvgDimensions('<svg viewBox="0 0 0 10" width="80" height="40"></svg>')).toEqual({
      width: 80,
      height: 40,
    })
    expect(parseSvgDimensions('<div></div>')).toEqual({ width: 640, height: 360 })
    expect(parseSvgDimensions('<svg width="100px" height="2in"></svg>')).toEqual({ width: 100, height: 192 })
  })

  it('uses ResizeObserver updates, stable rect short-circuit and backdrop/zoom edge states', async () => {
    const user = userEvent.setup()
    const originalRO = globalThis.ResizeObserver
    const originalRect = HTMLElement.prototype.getBoundingClientRect
    let observerCallback: (() => void) | null = null
    let currentWidth = 400
    let currentHeight = 300

    class MockRO {
      constructor(cb: () => void) {
        observerCallback = cb
      }
      observe() {}
      disconnect() {}
      unobserve() {}
    }
    // @ts-expect-error mock ResizeObserver
    globalThis.ResizeObserver = MockRO
    HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect() {
      return {
        width: currentWidth,
        height: currentHeight,
        top: 0,
        left: 0,
        right: currentWidth,
        bottom: currentHeight,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      } as DOMRect
    }
    try {
      const onRetry = mock(() => {})
      const view = render(<SvgPreview title="尺寸" content={validSvg} onRetry={onRetry} compact={false} />)
      const frame = screen.getByTitle('尺寸')
      expect(frame.getAttribute('sandbox')).toBe('')
      await waitFor(() => expect(observerCallback).not.toBeNull())
      // trigger observer with same rect -> stable state branch
      act(() => {
        observerCallback?.()
      })
      currentWidth = 500
      currentHeight = 360
      act(() => {
        observerCallback?.()
      })
      // backdrops
      await user.click(screen.getByRole('button', { name: '透明棋盘格' }))
      await user.click(screen.getByRole('button', { name: '暗色画布' }))
      // zoom controls to bounds
      const zoomOut = screen.getByRole('button', { name: '缩小画布' })
      const zoomIn = screen.getByRole('button', { name: '放大画布' })
      for (let i = 0; i < 8; i += 1) await user.click(zoomOut)
      expect((zoomOut as HTMLButtonElement).disabled).toBe(true)
      await user.click(screen.getByRole('button', { name: '重置为 100%' }))
      for (let i = 0; i < 9; i += 1) await user.click(zoomIn)
      expect((zoomIn as HTMLButtonElement).disabled).toBe(true)
      await user.click(screen.getByRole('button', { name: '适应画布' }))
      view.unmount()
    } finally {
      globalThis.ResizeObserver = originalRO
      HTMLElement.prototype.getBoundingClientRect = originalRect
    }
  })

  it('renders sanitize failure without retry when no callback is given', () => {
    const onSanitizeError = mock((_: string) => {})
    render(<SvgPreview title="坏 SVG" content="not svg" onSanitizeError={onSanitizeError} />)
    expect(screen.getByRole('alert').textContent).toContain('无法预览此 SVG')
    expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    expect(onSanitizeError).toHaveBeenCalledWith('无法预览此 SVG，已切换为源码显示。')
  })

  it('renders missing dimensions without optional action buttons and without ResizeObserver support', () => {
    const originalRO = globalThis.ResizeObserver
    // @ts-expect-error temporarily remove ResizeObserver
    globalThis.ResizeObserver = undefined
    try {
      render(<SvgPreview title="缺尺寸" content="<svg xmlns='http://www.w3.org/2000/svg'></svg>" />)
      const alert = screen.getByRole('alert')
      expect(alert.textContent).toContain('无法确定 SVG 画布尺寸')
      expect(screen.queryByRole('button', { name: /查看源码/ })).toBeNull()
      expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    } finally {
      globalThis.ResizeObserver = originalRO
    }
  })
})

describe('ArtifactRenderer all artifact types, sources and repair', () => {
  it('renders markdown, code and sources footer states', async () => {
    const user = userEvent.setup()
    const onOpenSource = mock((_: string) => {})
    const sources = [
      makeSource(),
      makeSource({ bindingId: 'b-2', localLabel: 'A2', verificationStatus: 'assetMissing' }),
      makeSource({ bindingId: 'b-3', localLabel: 'A3', verificationStatus: 'unverified' }),
    ]
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'markdown', content: '# 标题\n\n正文', title: '文档' })}
        sources={sources}
        onOpenSource={onOpenSource}
      />,
    )
    expect(screen.getByText('标题')).toBeTruthy()
    const footer = screen.getByRole('contentinfo', { name: '作品引用来源' })
    expect(footer.textContent).toContain('（附件缺失）')
    expect(footer.textContent).toContain('（待核实）')
    await user.click(within(footer).getByRole('button', { name: /A1/ }))
    expect(onOpenSource).toHaveBeenCalledWith('A1')

    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'code', content: 'const a = 1\n\nconst b = 2', language: 'ts', title: '脚本' })}
        sources={[]}
      />,
    )
    expect(screen.getAllByText(/const/).length).toBeGreaterThan(0)
    expect(screen.queryByRole('contentinfo')).toBeNull()
  })

  it('invalid chart and composition show fallback and repair callback', async () => {
    const user = userEvent.setup()
    const onSelectTarget = mock(() => {})
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'chart', content: '{"bad":true}' })}
        onSelectTarget={onSelectTarget}
      />,
    )
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toContain('图表配置校验失败')
    await user.click(screen.getByRole('button', { name: /让 AI 修复/ }))
    await waitFor(() => expect(onSelectTarget).toHaveBeenCalledTimes(1))
    const target = onSelectTarget.mock.calls[0][0] as {
      target: { kind: string; previewText: string }
      originalHash: string
      originalFragment: string
    }
    expect(target.target.kind).toBe('wholeDocument')
    expect(target.target.previewText).toContain('校验失败，请修复')
    expect(target.originalFragment).toBe('{"bad":true}')
    expect(target.originalHash).toMatch(/^[0-9a-f]{64}$/)

    view.rerender(<ArtifactRenderer artifact={makeDoc({ type: 'composition', content: '{}' })} />)
    expect(screen.getByRole('alert').textContent).toContain('组合页面配置校验失败')
    expect(screen.queryByRole('button', { name: /让 AI 修复/ })).toBeNull()
  })

  it('valid chart renders lazy EChartsRenderer with Suspense fallback', async () => {
    const chart: ChartSpec = {
      schemaVersion: 1,
      kind: 'line',
      title: '趋势图',
      categories: ['A', 'B'],
      series: [{ name: 'S', values: [1, 2] }],
    }
    render(<ArtifactRenderer artifact={makeDoc({ type: 'chart', content: JSON.stringify(chart) })} />)
    await waitFor(() => expect(screen.getByText('趋势图')).toBeTruthy(), { timeout: 4000 })
    expect(screen.getByRole('img', { name: '趋势图' })).toBeTruthy()
  })

  it('valid composition renders and supplies ChatScope for v2 artifacts', async () => {
    const v1: CompositionSpec = {
      schemaVersion: 1,
      root: {
        id: 'page',
        type: 'Page',
        title: '页面标题',
        children: [{ id: 'h', type: 'Heading', text: '你好' }],
      },
    }
    const view = render(
      <ArtifactRenderer artifact={makeDoc({ type: 'composition', content: JSON.stringify(v1) })} />,
    )
    expect(screen.getByText('页面标题')).toBeTruthy()
    expect(screen.getByText('你好')).toBeTruthy()

    const refId = '0190f0e0-0000-7000-8000-000000000001'
    const v2 = {
      schemaVersion: 2,
      components: {
        [refId]: { name: '助手块', type: 'Chat', props: { title: '组件问答' } },
      },
      layout: { id: 'Page1', type: 'Page', title: 'V2 页面', children: [{ ref: refId }] },
      tray: [],
    }
    view.rerender(
      <ArtifactRenderer
        live
        artifact={makeDoc({ id: 'art-2', type: 'composition', content: JSON.stringify(v2) })}
      />,
    )
    expect(screen.getByText('V2 页面')).toBeTruthy()
    expect(screen.getByText('组件问答')).toBeTruthy()
  })

  it('unmanaged HTML preview runs in allow-scripts sandbox, handles slow/load/continue and error states', async () => {
    const user = userEvent.setup()
    const onRetry = mock(() => {})
    const onViewSource = mock(() => {})
    const onPreviewSettled = mock(() => {})
    const loads = pauseIframeLoads()
    let view: ReturnType<typeof render>
    try {
      view = render(
        <ArtifactRenderer
          artifact={makeDoc({ type: 'html', title: '网页' })}
          slowThresholdMs={5}
          onRetryPreview={onRetry}
          onViewSource={onViewSource}
          onPreviewSettled={onPreviewSettled}
        />,
      )
      const frame = screen.getByTitle('网页') as HTMLIFrameElement
      expect(frame.getAttribute('sandbox')).toBe('allow-scripts')
      expect(frame.referrerPolicy).toBe('no-referrer')
      expect(frame.getAttribute('srcdoc')).toContain('hello')
      expect(screen.getByText('正在加载')).toBeTruthy()
      await waitFor(() => expect(screen.getByText('仍在等待')).toBeTruthy())
      await user.click(screen.getByRole('button', { name: /重新预览/ }))
      await user.click(screen.getByRole('button', { name: /查看源码/ }))
      expect(onRetry).toHaveBeenCalledTimes(1)
      expect(onViewSource).toHaveBeenCalledTimes(1)
      await user.click(screen.getByRole('button', { name: /继续等待/ }))
      expect(screen.queryByText('仍在等待')).toBeNull()
      loads.allowLoads()
      act(() => {
        fireEvent.load(frame)
      })
      await waitFor(() => expect(onPreviewSettled).toHaveBeenCalledTimes(1))
      expect(screen.queryByText('正在加载')).toBeNull()
    } finally {
      loads.restore()
      view?.unmount()
    }

    setDesktopFlag(true)
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject(new Error('协议失败'))
    })
    const failed = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '坏网页' })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
        onPreviewSettled={onPreviewSettled}
      />,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('HTML 预览不可用：协议失败'))
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    await user.click(screen.getByRole('button', { name: /查看源码/ }))
    expect(onRetry).toHaveBeenCalledTimes(2)
    expect(onViewSource).toHaveBeenCalledTimes(2)
    failed.unmount()

    // error without optional callbacks
    const failed2 = render(<ArtifactRenderer artifact={makeDoc({ type: 'html' })} />, {})
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('HTML 预览不可用'))
    expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    expect(screen.queryByRole('button', { name: /查看源码/ })).toBeNull()
    failed2.unmount()
  })

  for (const managed of [false, true]) {
    it((managed ? 'managed' : 'standalone') + ' HTML requires consent, replaces frames on revocation, and cannot regain consent after offline mode', async () => {
      const document = makeDoc({ title: '联网权限测试', content: '<html><body><img src="https://blocked.invalid/image.png"><script>fetch("https://blocked.invalid/probe")</script></body></html>' })
      const identity = { conversationId: document.conversationId, artifactId: document.id, versionId: document.versionId, attempt: 1 }
      const preview = managed ? makeManaged({ stage: 'ready', phase: 'content', previewSrcDoc: document.content, displayedContent: document.content, displayedAttempt: identity }) : undefined
      const preferences = getState().preferences
      __setStoreApiForTest({ strictOfflineSet: async (offline) => ({ ...preferences, strictOffline: offline }) })
      const view = render(<ArtifactRenderer artifact={document} managedPreview={preview} />)
      try {
        const original = await screen.findByTitle(document.title) as HTMLIFrameElement
        expect(original.getAttribute('sandbox')).toBe('allow-scripts')
        expect(original.getAttribute('srcdoc')).toContain("connect-src 'none'")
        expect(original.getAttribute('srcdoc')?.indexOf('Content-Security-Policy')).toBeLessThan(original.getAttribute('srcdoc')?.indexOf('<img') ?? 0)
        fireEvent.click(screen.getByRole('button', { name: '允许此预览联网' }))
        const online = await screen.findByTitle(document.title) as HTMLIFrameElement
        expect(online).not.toBe(original)
        expect(original.isConnected).toBe(false)
        expect(online.getAttribute('srcdoc')).not.toContain("connect-src 'none'")
        expect(screen.getByRole('button', { name: '撤回联网授权' })).toBeTruthy()
        fireEvent.click(screen.getByRole('button', { name: '撤回联网授权' }))
        const revoked = await screen.findByTitle(document.title) as HTMLIFrameElement
        expect(online.isConnected).toBe(false)
        expect(revoked.getAttribute('srcdoc')).toContain("connect-src 'none'")
        fireEvent.click(screen.getByRole('button', { name: '允许此预览联网' }))
        const active = await screen.findByTitle(document.title) as HTMLIFrameElement
        fireEvent.load(active)
        let acknowledge!: (preferences: typeof preferences) => void
        __setStoreApiForTest({ strictOfflineSet: () => new Promise((resolve) => { acknowledge = resolve }) })
        let offline!: ReturnType<typeof setStrictOffline>
        act(() => { offline = setStrictOffline(true) })
        expect(active.isConnected).toBe(false)
        expect(screen.queryByTitle(document.title)).toBeNull()
        expect((screen.getByRole('button', { name: '允许此预览联网' }) as HTMLButtonElement).disabled).toBe(true)
        await act(async () => { acknowledge({ ...preferences, strictOffline: true }); await offline })
        __setStoreApiForTest({ strictOfflineSet: async (value) => ({ ...preferences, strictOffline: value }) })
        await act(async () => { await setStrictOffline(false) })
        const resumed = await screen.findByTitle(document.title) as HTMLIFrameElement
        expect(resumed).not.toBe(active)
        expect(resumed.getAttribute('srcdoc')).toContain("connect-src 'none'")
        expect(screen.queryByRole('button', { name: '撤回联网授权' })).toBeNull()
      } finally {
        view.unmount()
        Object.assign(getState(), { strictOffline: false, webappPreviewOfflineBlocked: false })
        __setStoreApiForTest(null)
      }
    })
  }

  it('managed HTML preview reflects stage, phase, error, src/srcDoc and iframe load identity', async () => {
    const user = userEvent.setup()
    const onContinueWaiting = mock(() => {})
    const onIframeLoad = mock(() => {})
    const onRetry = mock(() => {})
    const onViewSource = mock(() => {})
    const identity = { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'v-1', attempt: 3 }
    const managed = makeManaged({
      phase: 'register',
      stage: 'loading',
      retryDisabled: false,
      onContinueWaiting,
      onIframeLoad,
    })
    setIframeLoading(true)
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={managed}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.getByText('正在加载')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    expect(onRetry).toHaveBeenCalledTimes(1)

    // slow state
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'slow',
          retryDisabled: true,
          onContinueWaiting,
          onIframeLoad,
        })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.getByText('仍在等待')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /继续等待/ }))
    expect(onContinueWaiting).toHaveBeenCalledTimes(1)

    // content with previewSrc and identity
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'content',
          stage: 'ready',
          previewSrc: 'about:blank',
          displayedAttempt: identity,
          onIframeLoad,
        })}
      />,
    )
    expect(screen.queryByText('正在加载')).toBeNull()
    const frame = screen.getByTitle('托管网页') as HTMLIFrameElement
    expect(frame.getAttribute('sandbox')).toBe('allow-scripts')
    expect(frame.getAttribute('src')).toBe('about:blank')
    expect(frame.getAttribute('srcdoc')).toBeNull()
    fireEvent.load(frame)
    expect(onIframeLoad).toHaveBeenCalledWith(identity)

    // content with srcDoc only and no identity -> load no call
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'list',
          stage: 'ready',
          previewSrcDoc: '<p>srcDoc</p>',
          displayedAttempt: null,
          onIframeLoad,
        })}
      />,
    )
    const frame2 = screen.getByTitle('托管网页') as HTMLIFrameElement
    expect(frame2.getAttribute('src')).toBeNull()
    expect(frame2.getAttribute('srcdoc')).toBe(restrictPreviewNetwork('<p>srcDoc</p>'))
    fireEvent.load(frame2)
    expect(onIframeLoad).toHaveBeenCalledTimes(1)

    // content with no src/content -> busy placeholder
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({ phase: 'content', stage: 'ready' })}
      />,
    )
    expect(view.container.querySelector('[aria-busy="true"]')).not.toBeNull()

    // error phase
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'error',
          errorMessage: '注册炸了',
        })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('HTML 预览不可用：注册炸了')
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    await user.click(screen.getByRole('button', { name: /查看源码/ }))
    expect(screen.queryByText('正在加载')).toBeNull()

    // error without handlers and no retryDisabled false
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'render',
          stage: 'error',
          errorMessage: '无按钮',
          retryDisabled: true,
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('无按钮')
    expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    expect(screen.queryByRole('button', { name: /查看源码/ })).toBeNull()

    // content phase error hidden
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'content',
          stage: 'error',
          errorMessage: '错误',
          previewSrc: 'about:blank',
        })}
      />,
    )
    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.getByTitle('托管网页').getAttribute('src')).toBe('about:blank')

    // loading with retryDisabled true hides retry but still allows view source
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({ phase: 'iframe', stage: 'loading', retryDisabled: true })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    expect(screen.queryByRole('button', { name: /查看源码/ })).toBeNull()
  })

  it('SVG artifact unmanaged and managed preview statuses, retries and sanitize errors', async () => {
    const user = userEvent.setup()
    const svg = '<svg width="200" height="100" viewBox="0 0 200 100"><rect width="200" height="100"/></svg>'
    const onRetry = mock(() => {})
    const onViewSource = mock(() => {})
    const onPreviewSettled = mock(() => {})
    const loads = pauseIframeLoads()
    let view: ReturnType<typeof render>
    try {
      view = render(
        <ArtifactRenderer
          artifact={makeDoc({ type: 'svg', title: '矢量', content: svg })}
          slowThresholdMs={5}
          onRetryPreview={onRetry}
          onViewSource={onViewSource}
          onPreviewSettled={onPreviewSettled}
        />,
      )
      expect(screen.getByText('正在加载')).toBeTruthy()
      await waitFor(() => expect(screen.getByText('仍在等待')).toBeTruthy())
      await user.click(screen.getByRole('button', { name: /继续等待/ }))
      expect(screen.queryByText('仍在等待')).toBeNull()
      loads.allowLoads()
      act(() => {
        fireEvent.load(screen.getByTitle('矢量'))
      })
      await waitFor(() => expect(onPreviewSettled).toHaveBeenCalledTimes(1))
      expect(screen.queryByText('正在加载')).toBeNull()
    } finally {
      loads.restore()
      view?.unmount()
    }

    // sanitize failure settles + hides status banner
    const failed = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '坏矢量', content: 'not svg' })}
        onRetryPreview={onRetry}
        onPreviewSettled={onPreviewSettled}
      />,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('无法预览此 SVG'))
    expect(onPreviewSettled).toHaveBeenCalledTimes(2)
    failed.unmount()

    // no status when neither retry nor source callback provided
    const plain = render(
      <ArtifactRenderer artifact={makeDoc({ type: 'svg', title: '无回调', content: svg })} />,
    )
    expect(screen.queryByText('正在加载')).toBeNull()
    expect(screen.queryByRole('status')).toBeNull()
    plain.unmount()

    // managed SVG states
    const onContinueWaiting = mock(() => {})
    const onIframeLoad = mock(() => {})
    const onSanitizeError = mock(() => {})
    const identity = { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'v-1', attempt: 5 }
    const managed = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '托管矢量', content: svg })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'slow',
          retryDisabled: true,
          displayedAttempt: identity,
          onContinueWaiting,
          onIframeLoad,
          onSanitizeError,
        })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.getByText('仍在等待')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /继续等待/ }))
    expect(onContinueWaiting).toHaveBeenCalledTimes(1)
    fireEvent.load(screen.getByTitle('托管矢量'))
    expect(onIframeLoad).toHaveBeenCalledWith(identity)

    // loading retryDisabled false shows retry immediately
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '托管矢量', content: svg })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'loading',
          retryDisabled: false,
          displayedAttempt: null,
          onIframeLoad,
          onSanitizeError,
        })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.getByText('正在加载')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    const callsBefore = onIframeLoad.mock.calls.length
    fireEvent.load(screen.getByTitle('托管矢量'))
    expect(onIframeLoad).toHaveBeenCalledTimes(callsBefore)

    // content phase hides status
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '托管矢量', content: svg })}
        managedPreview={makeManaged({
          phase: 'content',
          stage: 'loading',
          onSanitizeError,
        })}
      />,
    )
    expect(screen.queryByText('正在加载')).toBeNull()

    // managed sanitize error callback when phase not sanitize
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '坏托管', content: 'not svg' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'loading',
          onSanitizeError,
        })}
      />,
    )
    await waitFor(() => expect(onSanitizeError).toHaveBeenCalledTimes(1))
    expect(onSanitizeError.mock.calls[0][0]).toContain('无法预览此 SVG')

    // phase sanitize suppresses duplicate callback
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '坏托管2', content: 'not svg 2' })}
        managedPreview={makeManaged({
          phase: 'sanitize',
          stage: 'error',
          onSanitizeError,
        })}
      />,
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
    expect(onSanitizeError).toHaveBeenCalledTimes(1)
    managed.unmount()
  })
})
