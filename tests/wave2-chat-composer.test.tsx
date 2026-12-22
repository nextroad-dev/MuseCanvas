import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import {
  Composer,
  ManualSearchPopover,
  ThinkingBlock,
  type ComposerProps,
} from '@/features/chat/chat-pane'
import type { StagedAttachment } from '@/features/attachments'
import { closeSettings, getState } from '@/state/store'
import type {
  AttachedSearchSource,
  SearchProviderInfo,
  WebSearchResult,
} from '@/lib/contract'

const originalMatchMedia = window.matchMedia
const originalRaf = globalThis.requestAnimationFrame
const originalCancelRaf = globalThis.cancelAnimationFrame
const originalResizeObserver = globalThis.ResizeObserver

type InvokeHandler = (args: Record<string, unknown>) => unknown
const calls: Array<{ cmd: string; args: Record<string, unknown> }> = []
let handlers: Record<string, InvokeHandler> = {}

beforeEach(() => {
  handlers = {}
  calls.length = 0
  const w = window as unknown as { __TAURI_INTERNALS__?: unknown }
  w.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
      calls.push({ cmd, args })
      const handler = handlers[cmd]
      if (!handler) throw { kind: 'internal', message: `unhandled ${cmd}` }
      return handler(args)
    },
    transformCallback: () => 1,
    unregisterCallback: () => {},
  }
})

afterEach(() => {
  cleanup()
  const w = window as unknown as { __TAURI_INTERNALS__?: unknown }
  delete w.__TAURI_INTERNALS__
  window.matchMedia = originalMatchMedia
  globalThis.requestAnimationFrame = originalRaf
  globalThis.cancelAnimationFrame = originalCancelRaf
  globalThis.ResizeObserver = originalResizeObserver
  closeSettings()
})

function provider(overrides: Partial<SearchProviderInfo> = {}): SearchProviderInfo {
  return {
    id: 'p1',
    kind: 'exa',
    name: 'Exa',
    revision: 2,
    hasKey: true,
    isDefault: true,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function source(id: string, url: string, title: string): AttachedSearchSource {
  return {
    id,
    title,
    url,
    snippet: `snippet ${id}`,
    publishedAt: null,
    retrievedAt: 1,
    providerId: 'p1',
    providerName: 'Exa',
    query: 'q',
  }
}

function makeStaged(overrides: Partial<StagedAttachment> = {}): StagedAttachment {
  return {
    localId: 'local-1',
    asset: {
      id: 'asset-1',
      sha256: 'a'.repeat(64),
      originalName: 'file.pdf',
      kind: 'pdf',
      mime: 'application/pdf',
      sizeBytes: 2048,
      parseStatus: 'parsed',
      parseError: null,
      meta: null,
      refCount: 1,
      confirmed: true,
      createdAt: 1,
      updatedAt: 1,
    },
    fileName: 'file.pdf',
    sizeBytes: 2048,
    kindHint: 'pdf',
    status: 'ready',
    error: null,
    preview: null,
    warnings: [],
    selectedSlice: { pageStart: 1, pageEnd: 2 },
    selectedForSend: true,
    ...overrides,
  }
}

describe('ManualSearchPopover', () => {
  function baseProps(overrides: Partial<Parameters<typeof ManualSearchPopover>[0]> = {}) {
    return {
      streaming: false,
      searchMode: 'manual' as const,
      providers: [provider()],
      defaultProviderId: 'p1',
      tempProviderId: null,
      attachedSources: [],
      onChangeTempProvider: mock((_: string | null) => {}),
      onAttachSources: mock((_: AttachedSearchSource[]) => {}),
      onClose: mock(() => {}),
      ...overrides,
    }
  }

  it('renders off, unconfigured, missing provider and missing key states with settings links', async () => {
    const user = userEvent.setup()
    const props = baseProps({ searchMode: 'off' })
    const { unmount } = render(<ManualSearchPopover {...props} />)
    expect(screen.getByText('联网检索当前已关闭。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '前往设置' }))
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('tools:web-search')
    await user.click(screen.getByRole('button', { name: '收起手动检索' }))
    expect(props.onClose).toHaveBeenCalled()
    unmount()

    const emptyProviderProps = baseProps({ providers: [] })
    const emptyView = render(<ManualSearchPopover {...emptyProviderProps} />)
    expect(screen.getByText('尚未添加或选择默认搜索服务商。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '添加服务' }))
    expect(getState().settingsTarget).toBe('tools:web-search')
    emptyView.unmount()

    const noDefault = render(<ManualSearchPopover {...baseProps({ defaultProviderId: null })} />)
    expect(screen.getByText('尚未添加或选择默认搜索服务商。')).toBeTruthy()
    noDefault.unmount()

    const missingKeyProps = baseProps({ providers: [provider({ hasKey: false, name: 'Brave' })] })
    const missingKey = render(<ManualSearchPopover {...missingKeyProps} />)
    expect(screen.getByText('「Brave」缺少 API Key。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '配置密钥' }))
    expect(getState().settingsTarget).toBe('tools:web-search')
    missingKey.unmount()
  })

  it('searches, displays results/errors, toggles attachment checkboxes and switches providers', async () => {
    const user = userEvent.setup()
    const providers = [
      provider({ id: 'p1', name: 'Exa', revision: 2 }),
      provider({ id: 'p2', name: 'Tavily', kind: 'tavily', hasKey: true, isDefault: false }),
      provider({ id: 'p3', name: 'Brave', kind: 'brave', hasKey: false, isDefault: false }),
    ]
    const onChangeTempProvider = mock((_: string | null) => {})
    const onAttachSources = mock((_: AttachedSearchSource[]) => {})
    const attached = [source('S1', 'https://example.com/1', 'One')]
    let resolveSearch: ((value: WebSearchResult) => void) | null = null
    handlers.web_search_execute = () => new Promise<WebSearchResult>((resolve) => (resolveSearch = resolve))
    const props = baseProps({
      providers,
      attachedSources: attached,
      onChangeTempProvider,
      onAttachSources,
    })
    render(<ManualSearchPopover {...props} />)
    // Provider select labels include default/key markers.
    const providerSelect = screen.getByRole('combobox', { name: '选择本次搜索服务' })
    expect(providerSelect.textContent).toContain('Exa（默认）')
    await user.click(providerSelect)
    expect(screen.getByRole('option', { name: 'Exa（默认）' })).toBeTruthy()
    expect(screen.getByRole('option', { name: 'Brave（缺少密钥）' })).toBeTruthy()
    await user.click(screen.getByRole('option', { name: 'Tavily' }))
    expect(onChangeTempProvider).toHaveBeenCalledWith('p2')
    await user.click(providerSelect)
    await user.click(screen.getByRole('option', { name: 'Exa（默认）' }))
    expect(onChangeTempProvider).toHaveBeenLastCalledWith(null)

    const input = screen.getByLabelText('联网检索关键词') as HTMLInputElement
    expect(input.placeholder).toBe('输入要发送给 Exa 的关键词…')
    const submit = screen.getByRole('button', { name: '检索' }) as HTMLButtonElement
    expect(submit.disabled).toBe(true)
    fireEvent.change(input, { target: { value: '   ' } })
    expect(submit.disabled).toBe(true)
    fireEvent.submit(input.closest('form')!)
    expect(calls.filter((c) => c.cmd === 'web_search_execute')).toHaveLength(0)

    fireEvent.change(input, { target: { value: '  hello  ' } })
    expect(submit.disabled).toBe(false)
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(calls.some((c) => c.cmd === 'web_search_execute')).toBe(true))
    const callArgs = calls.find((c) => c.cmd === 'web_search_execute')!.args
    expect(callArgs).toMatchObject({ providerId: 'p1', expectedRevision: 2, query: 'hello', maxResults: 5 })
    expect(screen.getByRole('button', { name: '检索中…' })).toBeTruthy()

    await act(async () => {
      resolveSearch?.({
        provider: 'exa',
        providerName: 'Exa',
        searchDepth: 'basic',
        retrievedAt: 1,
        query: null,
        unsupportedFilters: ['language'],
        sources: [
          {
            id: 's1',
            title: 'Result One',
            url: 'https://example.com/1',
            snippet: 'Snippet one',
            publishedAt: null,
            retrievedAt: 1,
            domain: 'example.com',
            supportsFacts: true,
          },
          {
            id: 's2',
            title: 'Result Two',
            url: 'https://example.com/2',
            snippet: 'Snippet two',
            publishedAt: null,
            retrievedAt: 1,
            domain: 'example.com',
            supportsFacts: false,
          },
        ],
      })
    })
    await waitFor(() => expect(screen.getByText(/来自 Exa 的 2 条摘要/)).toBeTruthy())
    expect(screen.getByText(/未支持的过滤项：language/)).toBeTruthy()
    expect(screen.getByText('仅含搜索摘要，未读取网页全文。')).toBeTruthy()

    const checkboxes = screen.getAllByRole('checkbox')
    expect((checkboxes[0] as HTMLInputElement).checked).toBe(true)
    expect((checkboxes[1] as HTMLInputElement).checked).toBe(false)
    fireEvent.click(checkboxes[1]!)
    expect(onAttachSources).toHaveBeenCalledTimes(1)
    expect(onAttachSources.mock.calls[0]?.[0]).toHaveLength(2)
    expect(onAttachSources.mock.calls[0]?.[0]?.[1]).toMatchObject({
      id: 'S2',
      title: 'Result Two',
      url: 'https://example.com/2',
      providerId: 'p1',
      providerName: 'Exa',
      query: 'hello',
    })
    fireEvent.click(checkboxes[0]!)
    expect(onAttachSources).toHaveBeenCalledTimes(2)
    expect(onAttachSources.mock.calls[1]?.[0]).toEqual([])

    // Empty result list.
    handlers.web_search_execute = () => ({
      provider: 'fallback-provider',
      providerName: null,
      searchDepth: 'basic',
      retrievedAt: 1,
      sources: [],
    })
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(screen.getByText('未找到可附加的来源。')).toBeTruthy())

    // Missing providerName falls back to provider protocol string.
    handlers.web_search_execute = () => ({
      provider: 'fallback-provider',
      providerName: null,
      searchDepth: 'basic',
      retrievedAt: 1,
      sources: [
        {
          id: 's9',
          title: 'Fallback result',
          url: 'https://fallback.example/1',
          snippet: 'fallback snippet',
          publishedAt: null,
          retrievedAt: 1,
          domain: 'fallback.example',
          supportsFacts: true,
        },
      ],
    })
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(screen.getByText(/来自 fallback-provider 的 1 条摘要/)).toBeTruthy())

    // Error path, cleared by switching provider.
    handlers.web_search_execute = () => Promise.reject({ kind: 'provider', message: 'provider down' })
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('检索失败：provider down'))
    await user.click(screen.getByRole('combobox', { name: '选择本次搜索服务' }))
    await user.click(screen.getByRole('option', { name: 'Tavily' }))
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull())

    // Streaming disables input and prevents searching.
    cleanup()
    const streaming = render(<ManualSearchPopover {...baseProps({ streaming: true, providers })} />)
    const streamingInput = streaming.getByLabelText('联网检索关键词') as HTMLInputElement
    expect(streamingInput.disabled).toBe(true)
    fireEvent.change(streamingInput, { target: { value: 'blocked' } })
    fireEvent.submit(streamingInput.closest('form')!)
    expect(calls.filter((c) => c.cmd === 'web_search_execute')).toHaveLength(4)
  })
})

describe('Composer', () => {
  function baseProps(overrides: Partial<ComposerProps> = {}): ComposerProps {
    return {
      draft: 'Hello',
      onDraftChange: mock((_: string) => {}),
      disabled: false,
      streaming: false,
      sending: false,
      attachedSources: [],
      onRemoveSource: mock((_: string) => {}),
      pendingTarget: null,
      onRemovePendingTarget: mock(() => {}),
      stagedAssets: [],
      onPreviewStagedAsset: mock((_: string) => {}),
      onToggleStagedAssetSend: mock((_: string, __: boolean) => {}),
      onCancelStagedAsset: mock((_: string) => {}),
      onRemoveStagedAsset: mock((_: string) => {}),
      tempSearchProvider: null,
      onResetTempSearchProvider: mock(() => {}),
      onSend: mock(() => {}),
      onStop: mock(() => {}),
      tpsMetric: null,
      picker: <span data-testid="picker">picker-content</span>,
      focusKey: 'k1',
      ...overrides,
    }
  }

  it('handles typing, Enter/submit guards, send/stop, tps metrics and focus', async () => {
    const user = userEvent.setup()
    const onSend = mock(() => {})
    const onStop = mock(() => {})
    const onDraftChange = mock((_: string) => {})
    const props = baseProps({ onSend, onStop, onDraftChange, focusKey: 'k1' })
    const { rerender, container } = render(<Composer {...props} />)
    const textarea = screen.getByRole('textbox', { name: '消息输入框' }) as HTMLTextAreaElement
    expect(textarea.value).toBe('Hello')
    expect(document.activeElement).toBe(textarea)
    expect(screen.getByTestId('picker')).toBeTruthy()
    fireEvent.change(textarea, { target: { value: 'Changed' } })
    expect(onDraftChange).toHaveBeenCalledWith('Changed')

    fireEvent.keyDown(textarea, { key: 'Enter', shiftKey: true })
    expect(onSend).not.toHaveBeenCalled()
    fireEvent.keyDown(textarea, { key: 'Enter' })
    expect(onSend).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: '发送' }))
    expect(onSend).toHaveBeenCalledTimes(2)
    fireEvent.submit(textarea.closest('form')!)
    expect(onSend).toHaveBeenCalledTimes(3)

    // Focus shifts when focusKey changes.
    textarea.blur()
    rerender(<Composer {...props} focusKey="k2" />)
    expect(document.activeElement).toBe(textarea)

    // Empty draft disables send and guards keydown/form submission.
    rerender(<Composer {...props} draft="" focusKey="k2" />)
    const disabledSend = screen.getByRole('button', { name: '发送' }) as HTMLButtonElement
    expect(disabledSend.disabled).toBe(true)
    fireEvent.keyDown(textarea, { key: 'Enter' })
    fireEvent.submit(textarea.closest('form')!)
    expect(onSend).toHaveBeenCalledTimes(3)

    // Disabled model state updates placeholder and blocks send.
    rerender(<Composer {...props} draft="Hello" disabled />)
    expect(screen.getByRole('textbox', { name: '消息输入框' }).getAttribute('placeholder')).toBe('发送前请选择模型')

    // Sending disables send without showing stop.
    rerender(<Composer {...props} sending />)
    expect(container.querySelector('[data-streaming="true"]')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '停止生成' })).toBeNull()
    expect((screen.getByRole('button', { name: '发送' }) as HTMLButtonElement).disabled).toBe(true)

    // Streaming shows stop button, tps indicator and sr-only status.
    rerender(
      <Composer
        {...props}
        draft="Hello"
        streaming
        tpsMetric={{ value: 12.34, estimated: true }}
      />,
    )
    expect(screen.getByText('正在生成回复')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '停止生成' }))
    expect(onStop).toHaveBeenCalledTimes(1)
    const tps = screen.getByLabelText('当前生成速率 ~12.3 tok/s')
    expect(tps.getAttribute('title')).toBe('当前流式生成速率（估算）')
    expect(tps.textContent).toContain('~12.3')
    expect(tps.textContent).toContain('tok/s')
    expect(tps.textContent).toContain('t/s')

    rerender(<Composer {...props} draft="Hello" streaming tpsMetric={{ value: 7, estimated: false }} />)
    const exactTps = screen.getByLabelText('当前生成速率 7.0 tok/s')
    expect(exactTps.getAttribute('title')).toBe('实时生成速率')
    expect(exactTps.textContent).not.toContain('~')

    // Streaming without tps metric hides indicator.
    cleanup()
    const noTps = render(<Composer {...props} draft="Hello" streaming tpsMetric={null} />)
    expect(noTps.queryByLabelText(/当前生成速率/)).toBeNull()
    noTps.unmount()
  })

  it('renders pending target, temp provider, attached sources and staged assets', async () => {
    const user = userEvent.setup()
    const onRemovePendingTarget = mock(() => {})
    const onResetTempSearchProvider = mock(() => {})
    const onRemoveSource = mock((_: string) => {})
    const onPreviewStagedAsset = mock((_: string) => {})
    const onToggleStagedAssetSend = mock((_: string, __: boolean) => {})
    const onCancelStagedAsset = mock((_: string) => {})
    const onRemoveStagedAsset = mock((_: string) => {})
    const attached = [
      source('S1', 'https://example.com/1', 'First'),
      source('S2', 'https://example.com/2', 'Second'),
    ]
    const staged = [
      makeStaged({ localId: 'a1', fileName: 'file.pdf', kindHint: 'pdf', status: 'ready' }),
      makeStaged({
        localId: 'a2',
        fileName: 'parse.csv',
        kindHint: 'csv',
        status: 'parsing',
        selectedSlice: null,
        selectedForSend: false,
      }),
    ]
    const props = baseProps({
      pendingTarget: {
        conversationId: 'conv-1',
        artifactId: 'art-1',
        versionId: 'v1',
        artifactTitle: '报告',
        artifactType: 'markdown',
        target: { kind: 'selection', startLine: 1, endLine: 2 },
        originalHash: 'h',
        originalFragment: 'frag',
      } as never,
      tempSearchProvider: provider({ id: 'p9', name: 'Tavily', kind: 'tavily' }),
      attachedSources: attached,
      stagedAssets: staged,
      onRemovePendingTarget,
      onResetTempSearchProvider,
      onRemoveSource,
      onPreviewStagedAsset,
      onToggleStagedAssetSend,
      onCancelStagedAsset,
      onRemoveStagedAsset,
    })
    const { rerender } = render(<Composer {...props} />)
    expect(screen.getByText('修改目标：报告')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '移除修改目标' }))
    expect(onRemovePendingTarget).toHaveBeenCalled()
    expect(screen.getByText(/本次：Tavily/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '恢复默认搜索服务' }))
    expect(onResetTempSearchProvider).toHaveBeenCalled()

    expect(screen.getByText('[S1] First')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '[S1] First' }))
    expect(screen.getByText('https://example.com/1')).toBeTruthy()
    expect(screen.getByText('snippet S1')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '[S1] First' }))
    await user.click(screen.getByRole('button', { name: '移除来源 Second' }))
    expect(onRemoveSource).toHaveBeenCalledWith('S2')

    // Remove the expanded source so the disclosure body handles the missing item.
    await user.click(screen.getByRole('button', { name: '[S1] First' }))
    rerender(<Composer {...props} attachedSources={[attached[1]!]} />)
    expect(screen.getByText('[S2] Second')).toBeTruthy()

    // Staged attachments strip callbacks.
    expect(screen.getByText('file.pdf')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '预览 file.pdf（PDF 文档）' }))
    expect(onPreviewStagedAsset).toHaveBeenCalledWith('a1')
    const stripSend = screen
      .getAllByRole('button', { name: '发送' })
      .find((button) => button.textContent?.trim() === '发送')!
    await user.click(stripSend)
    expect(onToggleStagedAssetSend).toHaveBeenCalledWith('a1', false)
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancelStagedAsset).toHaveBeenCalledWith('a2')
    await user.click(screen.getByRole('button', { name: '移除 file.pdf' }))
    expect(onRemoveStagedAsset).toHaveBeenCalledWith('a1')
  })
})

describe('ThinkingBlock scroll behavior', () => {
  let roCallbacks: ResizeObserverCallback[] = []
  let roDisconnectCount = 0
  let rafMap = new Map<number, FrameRequestCallback>()
  let rafSeq = 0
  const cancelledFrames: number[] = []

  class FakeResizeObserver {
    private cb: ResizeObserverCallback
    constructor(cb: ResizeObserverCallback) {
      this.cb = cb
      roCallbacks.push(cb)
    }
    observe() {}
    unobserve() {}
    disconnect() {
      roDisconnectCount += 1
    }
  }

  function mockReducedMotion(matches: boolean) {
    window.matchMedia = ((query: string) =>
      ({
        matches,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList) as typeof window.matchMedia
  }

  function setupScrollDom() {
    let rafCallbacks = new Map<number, FrameRequestCallback>()
    rafSeq = 0
    cancelledFrames.length = 0
    rafCallbacks.clear()
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafSeq += 1
      rafCallbacks.set(rafSeq, cb)
      return rafSeq
    }) as typeof requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      cancelledFrames.push(id)
      rafCallbacks.delete(id)
    }) as typeof cancelAnimationFrame
    rafMap = rafCallbacks
    roCallbacks = []
    roDisconnectCount = 0
    globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver
    window.matchMedia = ((query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList) as typeof window.matchMedia
  }

  function installMetrics(
    el: HTMLElement,
    initial: { clientHeight: number; scrollHeight: number; scrollTop: number; quantized?: boolean },
  ) {
    let clientHeight = initial.clientHeight
    let scrollHeight = initial.scrollHeight
    let scrollTop = initial.scrollTop
    let ignoreIncrease = false
    const setScrollTop = (value: number) => {
      if (initial.quantized) {
        if (value > scrollTop) ignoreIncrease = true
        else ignoreIncrease = false
        // Quantized scrollTop simulation: large forward writes are dropped once.
        if (value > scrollTop && ignoreIncrease) {
          scrollTop = Math.floor(scrollTop)
          ignoreIncrease = false
          return
        }
      }
      scrollTop = value
    }
    Object.defineProperty(el, 'clientHeight', {
      get: () => clientHeight,
      configurable: true,
    })
    Object.defineProperty(el, 'scrollHeight', {
      get: () => scrollHeight,
      configurable: true,
    })
    Object.defineProperty(el, 'scrollTop', {
      get: () => scrollTop,
      set: setScrollTop,
      configurable: true,
    })
    return {
      setClientHeight(v: number) {
        clientHeight = v
      },
      setScrollHeight(v: number) {
        scrollHeight = v
      },
      setScrollTop(v: number) {
        scrollTop = v
      },
      getScrollTop() {
        return scrollTop
      },
    }
  }

  function runFrame(timestamp: number) {
    const entries = [...rafMap.entries()]
    expect(entries.length).toBeGreaterThan(0)
    const [id, cb] = entries[0]!
    rafMap.delete(id)
    act(() => {
      cb(timestamp)
    })
  }

  it('opens, pins, auto-scrolls, reacts to resize and scroll/wheel events, and cleans up', async () => {
    const user = userEvent.setup()
    setupScrollDom()
    const { container, rerender, unmount } = render(
      <ThinkingBlock reasoning="hello world" isThinking={false} mode="concise" intensity={2} />,
    )
    const toggleButton = () => container.querySelector('button') as HTMLButtonElement
    expect(toggleButton().getAttribute('aria-expanded')).toBe('false')
    // Open while layout metrics are still zero -> hidden path.
    await user.click(toggleButton())
    expect(toggleButton().getAttribute('aria-expanded')).toBe('true')
    expect(container.querySelector('.overflow-y-auto')).toBeTruthy()
    const scrollEl = container.querySelector('.overflow-y-auto') as HTMLElement
    const metrics = installMetrics(scrollEl, { clientHeight: 100, scrollHeight: 400, scrollTop: 0 })

    // Rerender as thinking -> arm auto scroll.
    rerender(<ThinkingBlock reasoning="hello world" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)

    // Second rerender while frame pending returns early (no extra frame).
    rerender(<ThinkingBlock reasoning="hello worlds" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)

    // Run animated frames until reaching the bottom.
    runFrame(1000)
    expect(metrics.getScrollTop()).toBeGreaterThan(0)
    let guard = 0
    while (rafMap.size > 0 && guard < 20) {
      runFrame(1016 + guard)
      guard += 1
    }
    expect(rafMap.size).toBe(0)
    expect(metrics.getScrollTop()).toBe(300)

    // Scroll handler: upward scroll detaches, downward near bottom re-attaches and re-arms.
    metrics.setScrollTop(100)
    act(() => {
      fireEvent.scroll(scrollEl)
    })
    // Re-attach by scrolling into the bottom threshold.
    metrics.setScrollTop(295)
    act(() => {
      fireEvent.scroll(scrollEl)
    })
    expect(rafMap.size).toBe(1)
    // Cancel animation through upward wheel and re-arm through downward wheel.
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: -10 })
    })
    expect(rafMap.size).toBe(0)
    metrics.setScrollTop(290)
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: 10 })
    })
    expect(rafMap.size).toBe(1)
    // Wheel with zero delta does nothing.
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: 0 })
    })
    expect(rafMap.size).toBe(1)

    // ResizeObserver: first callback recovers from hidden state and pins to bottom.
    expect(roCallbacks.length).toBeGreaterThan(0)
    const ro = roCallbacks[roCallbacks.length - 1]!
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(0)
    expect(metrics.getScrollTop()).toBe(300)

    // Second visible resize with thinking + stick re-arms smooth scroll animation.
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)

    // Hidden resize cancels animation and marks hidden; restore pins to bottom.
    metrics.setClientHeight(0)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(0)
    metrics.setClientHeight(100)
    metrics.setScrollTop(0)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(metrics.getScrollTop()).toBe(300)

    // Detach via wheel, hide and restore -> clamps previous scrollTop rather than pinning.
    metrics.setScrollTop(120)
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: -5 })
    })
    metrics.setClientHeight(0)
    act(() => {
      ro([] as never, {} as never)
    })
    metrics.setClientHeight(100)
    metrics.setScrollHeight(200)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(metrics.getScrollTop()).toBe(100)

    // Scroll handler early return with zero height.
    metrics.setClientHeight(0)
    act(() => {
      fireEvent.scroll(scrollEl)
      fireEvent.wheel(scrollEl, { deltaY: 5 })
    })
    metrics.setClientHeight(100)

    // Closing panel clears state via layout effect; ResizeObserver disconnects.
    await userClick(toggleButton())
    expect(roDisconnectCount).toBeGreaterThan(0)

    // Reopen while not thinking with visible metrics -> layout effect justOpened true branch.
    await userClick(toggleButton())
    rerender(<ThinkingBlock reasoning="hello worlds" isThinking={false} mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(0)
    expect(metrics.getScrollTop()).toBeGreaterThanOrEqual(0)
    unmount()
  })

  it('handles reduced motion, aborting aborted frames, stuck quantization and hidden-node callbacks', async () => {
    setupScrollDom()
    // Reduced motion arm pins immediately.
    mockReducedMotion(true)
    const reduced = render(
      <ThinkingBlock reasoning="reduced motion thinking" isThinking mode="concise" intensity={2} />,
    )
    const reducedScroll = reduced.container.querySelector('.overflow-y-auto') as HTMLElement
    installMetrics(reducedScroll, { clientHeight: 100, scrollHeight: 500, scrollTop: 0 })
    reduced.rerender(
      <ThinkingBlock reasoning="reduced motion thinking" isThinking={false} mode="concise" intensity={2} />,
    )
    reduced.rerender(
      <ThinkingBlock reasoning="reduced motion thinking" isThinking mode="concise" intensity={2} />,
    )
    expect(reducedScroll.scrollTop).toBe(400)
    reduced.unmount()

    // Back to normal motion.
    mockReducedMotion(false)
    const view = render(
      <ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />,
    )
    const el = view.container.querySelector('.overflow-y-auto') as HTMLElement
    const metrics = installMetrics(el, { clientHeight: 100, scrollHeight: 400, scrollTop: 50 })
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking={false} mode="concise" intensity={2} />)
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    act(() => {
      fireEvent.scroll(el)
    })
    // Last scrollTop recorded as 50; move up and run frame -> abort path.
    metrics.setScrollTop(0)
    expect(rafMap.size).toBe(1)
    runFrame(2000)
    expect(rafMap.size).toBe(0)

    // Already at goal path via wheel reattach near bottom.
    metrics.setScrollTop(300)
    act(() => {
      fireEvent.wheel(el, { deltaY: 10 })
    })
    expect(rafMap.size).toBe(1)
    runFrame(2016)
    expect(rafMap.size).toBe(0)

    // Hidden node in rAF callback path.
    act(() => {
      fireEvent.wheel(el, { deltaY: -10 })
    })
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking={false} mode="concise" intensity={2} />)
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    metrics.setScrollTop(10)
    metrics.setClientHeight(0)
    runFrame(2032)
    expect(rafMap.size).toBe(0)
    metrics.setClientHeight(100)

    // Closed panel node callback: queue frame then close and execute stale callback.
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking={false} mode="concise" intensity={2} />)
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    const stale = [...rafMap.entries()][0]!
    rafMap.delete(stale[0])
    await userClick(view.container.querySelector('button') as HTMLButtonElement)
    act(() => {
      stale[1](2050)
    })
    expect(rafMap.size).toBe(0)
    view.unmount()

    // Stuck quantization path on a fresh open panel.
    const stuck = render(
      <ThinkingBlock reasoning="quantized" isThinking mode="concise" intensity={2} />,
    )
    const stuckEl = stuck.container.querySelector('.overflow-y-auto') as HTMLElement
    installMetrics(stuckEl, { clientHeight: 100, scrollHeight: 400, scrollTop: 0, quantized: true })
    stuck.rerender(<ThinkingBlock reasoning="quantized" isThinking={false} mode="concise" intensity={2} />)
    stuck.rerender(<ThinkingBlock reasoning="quantized" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    runFrame(3000)
    expect(rafMap.size).toBe(0)
    stuck.unmount()
  })
})

async function userClick(el: HTMLButtonElement) {
  await act(async () => {
    fireEvent.click(el)
  })
}
