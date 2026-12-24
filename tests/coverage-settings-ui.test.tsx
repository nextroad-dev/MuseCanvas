import { afterEach, beforeEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { createRef } from 'react'
import { ResizeHandle } from '@/components/ui/resize-handle'
import { NavItem } from '@/components/ui/nav-item'
import {
  OverlayPortalProvider,
  prefersReducedMotion,
  useOverlayContainer,
  useOverlayExit,
} from '@/components/ui/overlay-portal'
import { ThemeToggle } from '@/components/ui/theme-toggle'
import { BrandMark, Titlebar, WindowCaptionControls } from '@/components/layout/titlebar'
import { PrivacySettings } from '@/features/settings/privacy'
import { TaskRoutingPanel } from '@/features/settings/routing'
import { CrossDeviceSyncPanel } from '@/features/settings/sync'
import { StorageSettingsPanel } from '@/features/settings/storage'
import { AppearanceSettings } from '@/features/settings/appearance-settings'
import { SettingsModal } from '@/features/settings/settings-modal'
import { api } from '@/lib/backend'
import { createMockApi } from '@/lib/mock-api'
import {
  __resetAppearanceForTest,
  __setAppearanceApiForTest,
  getAppearance,
} from '@/lib/appearance'
import { getState, openSettings, closeSettings, clearSettingsTarget } from '@/state/store'
import * as store from '@/state/store'

const restoreFns: Array<() => void> = []
const activeSpies = new Map<string, any>()

function spyApi(method: string, impl: (...args: any[]) => any) {
  let s = activeSpies.get(method)
  if (!s) {
    s = spyOn(api as any, method)
    activeSpies.set(method, s)
    restoreFns.push(() => {
      activeSpies.delete(method)
      s.mockRestore()
    })
  }
  return s.mockImplementation(impl)
}

function spyWindow(method: string, impl: (...args: any[]) => any) {
  let s = activeSpies.get(`window:${method}`)
  if (!s) {
    s = spyOn(window as any, method)
    activeSpies.set(`window:${method}`, s)
    restoreFns.push(() => {
      activeSpies.delete(`window:${method}`)
      s.mockRestore()
    })
  }
  return s.mockImplementation(impl)
}

async function waitUntil(check: () => boolean, timeout = 4000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 8))
    })
  }
  throw new Error('Timed out waiting for condition')
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function resetStore() {
  const s = getState()
  s.settingsOpen = false
  s.settingsTarget = null
  s.activeId = null
  s.conversations = []
  s.providers = []
  s.models = {}
  s.searchProviders = []
  s.fetchOverview = null
  s.availableTools = []
  s.strictOffline = false
  s.preferencesLoaded = false
  s.providersLoaded = false
  s.capabilitiesRevision = 0
  s.projects = []
  s.stylePacks = []
  delete (window as any).__TAURI_INTERNALS__
}

beforeEach(() => {
  resetStore()
  __setAppearanceApiForTest({ settingsGet: async () => null, settingsSet: async () => {} })
  __resetAppearanceForTest()
})

afterEach(() => {
  while (restoreFns.length) restoreFns.pop()!()
  cleanup()
  closeSettings()
  clearSettingsTarget()
  __setAppearanceApiForTest(null)
  __resetAppearanceForTest()
  ;(window as any).__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' } },
    invoke: async () => null,
    transformCallback: () => 0,
    unregisterCallback: () => {},
  }
  ;(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} }
})

// ---------------------------------------------------------------------------
// ResizeHandle
// ---------------------------------------------------------------------------
describe('ResizeHandle', () => {
  it('supports pointer drag, capture release, guard branches and dragging callbacks', () => {
    const container = document.createElement('div')
    document.body.appendChild(container)
    container.getBoundingClientRect = () =>
      ({ left: 100, top: 0, right: 600, bottom: 400, width: 500, height: 400, x: 100, y: 0, toJSON() {} }) as DOMRect
    const containerRef = createRef<HTMLElement>() as React.RefObject<HTMLElement | null>
    ;(containerRef as { current: HTMLElement | null }).current = container
    const onResize = mock(() => {})
    const onDraggingChange = mock(() => {})

    const view = render(
      <ResizeHandle
        onResize={onResize}
        containerRef={containerRef}
        onDraggingChange={onDraggingChange}
        valueNow={40}
        className="custom-handle"
      />,
    )
    const handle = screen.getByRole('separator')
    expect(handle.getAttribute('aria-valuenow')).toBe('40')
    expect(handle.className).toContain('custom-handle')
    handle.getBoundingClientRect = () =>
      ({ left: 300, top: 0, right: 308, bottom: 400, width: 8, height: 400, x: 300, y: 0, toJSON() {} }) as DOMRect

    let captured = false
    const setCapture = mock(() => {})
    const releaseCapture = mock(() => {})
    ;(handle as any).setPointerCapture = setCapture
    ;(handle as any).releasePointerCapture = releaseCapture
    ;(handle as any).hasPointerCapture = () => captured

    // Move/up without drag are ignored.
    fireEvent.pointerMove(handle, { clientX: 380, pointerId: 1 })
    fireEvent.pointerUp(handle, { pointerId: 1 })
    expect(onResize).not.toHaveBeenCalled()
    expect(onDraggingChange).not.toHaveBeenCalled()

    fireEvent.pointerDown(handle, { clientX: 320, pointerId: 1 })
    expect(setCapture).toHaveBeenCalledWith(1)
    expect(handle.getAttribute('data-dragging')).toBe('true')
    expect(onDraggingChange).toHaveBeenLastCalledWith(true)

    fireEvent.pointerMove(handle, { clientX: 400, pointerId: 1 })
    expect(onResize).toHaveBeenLastCalledWith(280, 500)

    // Missing container ignores pointer move.
    ;(containerRef as { current: HTMLElement | null }).current = null
    onResize.mockClear()
    fireEvent.pointerMove(handle, { clientX: 450, pointerId: 1 })
    expect(onResize).not.toHaveBeenCalled()
    ;(containerRef as { current: HTMLElement | null }).current = container

    captured = true
    fireEvent.pointerUp(handle, { pointerId: 1 })
    expect(onDraggingChange).toHaveBeenLastCalledWith(false)
    expect(releaseCapture).toHaveBeenCalledWith(1)
    expect(handle.getAttribute('data-dragging')).toBeNull()

    // Without pointer capture, release is skipped; pointercancel stops dragging too.
    captured = false
    fireEvent.pointerDown(handle, { clientX: 310, pointerId: 2 })
    releaseCapture.mockClear()
    fireEvent.pointerCancel(handle, { pointerId: 2 })
    expect(releaseCapture).not.toHaveBeenCalled()
    expect(handle.getAttribute('data-dragging')).toBeNull()
    view.unmount()
    container.remove()
  })

  it('handles keyboard resize arrows, shift step, home/end and guard branches', () => {
    const container = document.createElement('div')
    document.body.appendChild(container)
    container.getBoundingClientRect = () =>
      ({ left: 100, top: 0, right: 600, bottom: 400, width: 500, height: 400, x: 100, y: 0, toJSON() {} }) as DOMRect
    const containerRef = createRef<HTMLElement>() as React.RefObject<HTMLElement | null>
    ;(containerRef as { current: HTMLElement | null }).current = container
    const onResize = mock(() => {})

    const view = render(<ResizeHandle onResize={onResize} containerRef={containerRef} />)
    const handle = screen.getByRole('separator')
    handle.getBoundingClientRect = () =>
      ({ left: 300, top: 0, right: 308, bottom: 400, width: 8, height: 400, x: 300, y: 0, toJSON() {} }) as DOMRect

    fireEvent.keyDown(handle, { key: 'ArrowLeft' })
    expect(onResize).toHaveBeenLastCalledWith(176, 500)
    fireEvent.keyDown(handle, { key: 'ArrowLeft', shiftKey: true })
    expect(onResize).toHaveBeenLastCalledWith(136, 500)
    fireEvent.keyDown(handle, { key: 'ArrowRight' })
    expect(onResize).toHaveBeenLastCalledWith(224, 500)
    fireEvent.keyDown(handle, { key: 'ArrowRight', shiftKey: true })
    expect(onResize).toHaveBeenLastCalledWith(264, 500)
    fireEvent.keyDown(handle, { key: 'Home' })
    expect(onResize).toHaveBeenLastCalledWith(0, 500)
    fireEvent.keyDown(handle, { key: 'End' })
    expect(onResize).toHaveBeenLastCalledWith(500, 500)
    const calls = onResize.mock.calls.length
    fireEvent.keyDown(handle, { key: 'Enter' })
    expect(onResize).toHaveBeenCalledTimes(calls)

    // zero-width guard
    container.getBoundingClientRect = () =>
      ({ left: 100, top: 0, right: 100, bottom: 400, width: 0, height: 400, x: 100, y: 0, toJSON() {} }) as DOMRect
    fireEvent.keyDown(handle, { key: 'ArrowLeft' })
    expect(onResize).toHaveBeenCalledTimes(calls)

    // null container guard
    ;(containerRef as { current: HTMLElement | null }).current = null
    fireEvent.keyDown(handle, { key: 'ArrowLeft' })
    expect(onResize).toHaveBeenCalledTimes(calls)
    view.unmount()
    container.remove()
  })
})

// ---------------------------------------------------------------------------
// NavItem
// ---------------------------------------------------------------------------
describe('NavItem', () => {
  it('renders button variant with labels, description, trailing, selected and disabled', async () => {
    const user = userEvent.setup()
    const onClick = mock(() => {})
    const onDoubleClick = mock(() => {})
    const view = render(
      <NavItem
        label="会话一"
        icon={<span data-testid="icon">I</span>}
        description="副标题"
        trailing={<span>3</span>}
        selected
        title="提示"
        disabled
        className="nav-extra"
        onClick={onClick}
        onDoubleClick={onDoubleClick}
      />,
    )
    const btn = screen.getByRole('button', { name: /会话一/ })
    expect(btn.getAttribute('aria-current')).toBe('page')
    expect(btn.getAttribute('title')).toBe('提示')
    expect(btn.hasAttribute('disabled')).toBe(true)
    expect(btn.className).toContain('nav-extra')
    expect(screen.getByTestId('icon')).toBeTruthy()
    expect(screen.getByText('副标题')).toBeTruthy()
    expect(screen.getByText('3')).toBeTruthy()

    view.rerender(
      <NavItem label="条目" size="md" ariaCurrent="true" onClick={onClick} onDoubleClick={onDoubleClick} />,
    )
    const btn2 = screen.getByRole('button', { name: '条目' })
    expect(btn2.getAttribute('aria-current')).toBe('true')
    await user.click(btn2)
    await user.dblClick(btn2)
    expect(onClick).toHaveBeenCalledTimes(3)
    expect(onDoubleClick).toHaveBeenCalledTimes(1)
  })

  it('renders action wrapper variant and respects ariaCurrent default', async () => {
    const user = userEvent.setup()
    const onClick = mock(() => {})
    const onDoubleClick = mock(() => {})
    render(
      <NavItem
        label="项目"
        description="项目说明"
        icon={<span data-testid="icon2">I</span>}
        trailing={<span data-testid="trail">T</span>}
        actions={<button type="button">删除</button>}
        selected
        disabled
        className="row-extra"
        onClick={onClick}
        onDoubleClick={onDoubleClick}
      />,
    )
    const row = screen.getByRole('button', { name: /项目/ })
    expect(row.getAttribute('aria-current')).toBe('page')
    expect(row.parentElement?.className).toContain('is-disabled')
    expect(screen.getByTestId('trail')).toBeTruthy()
    expect(screen.getByRole('button', { name: '删除' })).toBeTruthy()
    expect(row.hasAttribute('disabled')).toBe(true)
    await user.dblClick(row)
    expect(onClick).not.toHaveBeenCalled()
  })
})

// ---------------------------------------------------------------------------
// OverlayPortal
// ---------------------------------------------------------------------------
describe('OverlayPortal and exit state', () => {
  it('provides scoped portal container and falls back to document.body', () => {
    const scoped = document.createElement('div')
    document.body.appendChild(scoped)
    function Probe() {
      const el = useOverlayContainer()
      return <div data-testid="target">{el === scoped ? 'scoped' : el === document.body ? 'body' : 'other'}</div>
    }
    const view = render(
      <OverlayPortalProvider container={scoped}>
        <Probe />
      </OverlayPortalProvider>,
    )
    expect(screen.getByTestId('target').textContent).toBe('scoped')
    view.rerender(
      <OverlayPortalProvider container={null}>
        <Probe />
      </OverlayPortalProvider>,
    )
    expect(screen.getByTestId('target').textContent).toBe('body')

    scoped.remove()
  })

  it('prefersReducedMotion handles missing matchMedia and match result', () => {
    const desc = Object.getOwnPropertyDescriptor(globalThis, 'window')
    Object.defineProperty(globalThis, 'window', { value: undefined, configurable: true, writable: true })
    try {
      expect(prefersReducedMotion()).toBe(false)
    } finally {
      if (desc) Object.defineProperty(globalThis, 'window', desc)
    }
    const original = window.matchMedia
    try {
      ;(window as any).matchMedia = undefined
      expect(prefersReducedMotion()).toBe(false)
      ;(window as any).matchMedia = (query: string) =>
        ({ matches: query.includes('reduce'), media: query, onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent() { return false } }) as MediaQueryList
      expect(prefersReducedMotion()).toBe(true)
    } finally {
      ;(window as any).matchMedia = original
    }
  })

  it('handles exit timer, reopen cancellation, reduced motion, zero duration and unmount cleanup', async () => {
    function ExitProbe({ open, exitDurationMs }: { open: boolean; exitDurationMs: number }) {
      const { mounted, closing } = useOverlayExit(open, exitDurationMs)
      return (
        <div data-testid="exit" data-mounted={mounted ? '1' : '0'} data-closing={closing ? '1' : '0'}>
          {mounted ? '可见' : '隐藏'}
        </div>
      )
    }
    const view = render(<ExitProbe open exitDurationMs={30} />)
    expect(screen.getByTestId('exit').getAttribute('data-mounted')).toBe('1')

    // close -> closing true, then unmounts after timer
    view.rerender(<ExitProbe open={false} exitDurationMs={30} />)
    expect(screen.getByTestId('exit').getAttribute('data-closing')).toBe('1')
    await waitUntil(() => screen.getByTestId('exit').getAttribute('data-mounted') === '0')
    expect(screen.getByTestId('exit').getAttribute('data-closing')).toBe('0')

    // reopen before exit completes cancels timer
    view.rerender(<ExitProbe open exitDurationMs={40} />)
    view.rerender(<ExitProbe open={false} exitDurationMs={40} />)
    expect(screen.getByTestId('exit').getAttribute('data-closing')).toBe('1')
    view.rerender(<ExitProbe open exitDurationMs={40} />)
    expect(screen.getByTestId('exit').getAttribute('data-closing')).toBe('0')
    await act(async () => { await new Promise((r) => setTimeout(r, 70)) })
    expect(screen.getByTestId('exit').getAttribute('data-mounted')).toBe('1')

    // unmount while exit timer pending cleans timeout
    view.rerender(<ExitProbe open={false} exitDurationMs={60} />)
    expect(screen.getByTestId('exit').getAttribute('data-closing')).toBe('1')
    view.unmount()
    await act(async () => { await new Promise((r) => setTimeout(r, 80)) })

    // exitDurationMs <= 0 unmounts immediately
    view.unmount()
    const immediate = render(<ExitProbe open exitDurationMs={0} />)
    immediate.rerender(<ExitProbe open={false} exitDurationMs={0} />)
    expect(screen.getByTestId('exit').getAttribute('data-mounted')).toBe('0')
    expect(screen.getByTestId('exit').getAttribute('data-closing')).toBe('0')

    // reduced motion unmounts immediately with no closing state
    immediate.unmount()
    const mmSpy = spyWindow('matchMedia', () => ({ matches: true, addEventListener() {}, removeEventListener() {} }))
    const reduced = render(<ExitProbe open exitDurationMs={100} />)
    reduced.rerender(<ExitProbe open={false} exitDurationMs={100} />)
    expect(screen.getByTestId('exit').getAttribute('data-mounted')).toBe('0')
    expect(screen.getByTestId('exit').getAttribute('data-closing')).toBe('0')
    reduced.unmount()
    mmSpy.mockRestore()
    restoreFns.pop()
    activeSpies.delete('window:matchMedia')
  })
})

// ---------------------------------------------------------------------------
// ThemeToggle
// ---------------------------------------------------------------------------
describe('ThemeToggle', () => {
  it('toggles dark/light via appearance and reflects effective theme', async () => {
    const user = userEvent.setup()
    const settingsSet = mock(async () => {})
    __setAppearanceApiForTest({ settingsGet: async () => null, settingsSet })
    __resetAppearanceForTest()
    const view = render(<ThemeToggle className="theme-extra" />)
    const btn = screen.getByRole('button', { name: '切换到深色模式' })
    expect(btn.getAttribute('aria-pressed')).toBe('false')
    expect(btn.className).toContain('theme-extra')
    await user.click(btn)
    await waitUntil(() => screen.getByRole('button', { name: '切换到浅色模式' }))
    expect(getAppearance().theme).toBe('dark')
    expect(screen.getByRole('button', { name: '切换到浅色模式' }).getAttribute('aria-pressed')).toBe('true')
    await waitUntil(() => settingsSet.mock.calls.length > 0)
    await user.click(screen.getByRole('button', { name: '切换到浅色模式' }))
    await waitUntil(() => getAppearance().theme === 'light')
    expect(screen.getByRole('button', { name: '切换到深色模式' })).toBeTruthy()
    view.unmount()
  })
})

// ---------------------------------------------------------------------------
// Titlebar and WindowCaptionControls
// ---------------------------------------------------------------------------
function installTauriFake(options: {
  maximized?: () => boolean
  listenPromise?: () => Promise<number>
  resizePromise?: () => Promise<number>
} = {}) {
  const calls: Array<{ cmd: string; args: Record<string, unknown> | undefined }> = []
  const callbacks = new Map<number, (payload: unknown) => void>()
  let callbackId = 0
  const internals = {
    metadata: { currentWindow: { label: 'main' } },
    invoke: mock(async (cmd: string, args?: Record<string, unknown>) => {
      calls.push({ cmd, args })
      if (cmd === 'plugin:window|is_maximized') {
        return options.maximized ? options.maximized() : false
      }
      if (cmd === 'plugin:event|listen') {
        if (options.listenPromise) return options.listenPromise()
        return 42
      }
      if (cmd === 'plugin:window|on_resized' || cmd === 'plugin:window|onResized') {
        if (options.resizePromise) return options.resizePromise()
        return 77
      }
      return null
    }),
    transformCallback: mock((cb: (payload: unknown) => void) => {
      const id = ++callbackId
      callbacks.set(id, cb)
      return id
    }),
    unregisterCallback: mock((id: number) => {
      callbacks.delete(id)
    }),
  }
  ;(window as any).__TAURI_INTERNALS__ = internals
  ;(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} }
  return { calls, callbacks, internals }
}

function makeTitlebarConversation(overrides: Record<string, unknown> = {}) {
  return {
    id: 'c1',
    title: '会话一',
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: null,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 2000,
    ...overrides,
  }
}

describe('Titlebar', () => {
  let smartSettingsSpy: ReturnType<typeof spyApi>
  let memoryChangesSpy: ReturnType<typeof spyApi>

  beforeEach(() => {
    installTauriFake()
    smartSettingsSpy = spyApi('smartSettings', async () => ({ enabled: true, privateSessions: [] }))
    memoryChangesSpy = spyApi('memoryChanges', async () => [])
  })

  it('renders brand, badges, streaming status, collapse and privacy hidden indicator', async () => {
    const user = userEvent.setup()
    getState().activeId = 'c1'
    smartSettingsSpy.mockImplementation(async () => ({ enabled: true, privateSessions: ['c1'] }))
    const onToggleCollapse = mock(() => {})
    const view = render(
      <Titlebar
        collapsed={false}
        onToggleCollapse={onToggleCollapse}
        title="会话标题"
        showConversationMenu
        conversationArchived
        detachedMode
        focusMode
        backgroundStreamingCount={2}
      />,
    )
    expect(document.querySelector('img[src="/favicon.png"]')).toBeTruthy()
    expect(screen.getByText('MuseCanvas')).toBeTruthy()
    expect(screen.getByText('已归档')).toBeTruthy()
    expect(screen.getByText('独立窗口')).toBeTruthy()
    expect(screen.getByText('专注模式')).toBeTruthy()
    await waitUntil(() => screen.queryByLabelText('无痕会话') !== null)
    expect(screen.getByText('后台生成中 (2)')).toBeTruthy()
    // showConversationMenu but no onOpenWorkspace => trigger absent
    expect(screen.queryByRole('button', { name: '会话菜单' })).toBeNull()
    await user.click(screen.getByRole('button', { name: '折叠边栏' }))
    expect(onToggleCollapse).toHaveBeenCalledTimes(1)

    view.rerender(
      <Titlebar
        collapsed
        onToggleCollapse={onToggleCollapse}
        title=""
        backgroundStreamingCount={1}
      />,
    )
    expect(screen.getByRole('button', { name: '展开边栏' })).toBeTruthy()
    expect(screen.queryByText('已归档')).toBeNull()
    expect(screen.getByText('后台生成中')).toBeTruthy()
    expect(screen.queryByText('后台生成中 (1)')).toBeNull()

    view.rerender(
      <Titlebar collapsed={false} onToggleCollapse={onToggleCollapse} title="标题" backgroundStreamingCount={0} />,
    )
    expect(screen.queryByRole('status')).toBeNull()
    const brand = render(<BrandMark className="brand-extra" />)
    expect(brand.container.querySelector('img')?.className).toContain('brand-extra')
    brand.unmount()
    view.unmount()
  })

  it('opens menu, toggles privacy success/failure, invokes menu actions and closes on outside/Escape', async () => {
    const user = userEvent.setup()
    getState().activeId = 'c1'
    let privateSessions: string[] = []
    smartSettingsSpy.mockImplementation(async (_session: string | null, value: boolean | null) => {
      if (value === true) privateSessions = ['c1']
      if (value === false) privateSessions = []
      return { enabled: true, privateSessions }
    })
    const onOpenWorkspace = mock(() => {})
    const onToggleFocus = mock(() => {})
    const onDetachConversation = mock(() => {})
    const onToggleArchive = mock(() => {})
    const view = render(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="会话标题"
        showConversationMenu
        artifactCount={3}
        panelOpen={false}
        hasUnreadArtifactUpdate
        onOpenWorkspace={onOpenWorkspace}
        onToggleFocus={onToggleFocus}
        onDetachConversation={onDetachConversation}
        onToggleArchive={onToggleArchive}
        conversationArchived={false}
        conversationStreaming={false}
      />,
    )
    expect(screen.getByLabelText('作品有新更新')).toBeTruthy()
    const trigger = screen.getByRole('button', { name: '会话菜单' })
    await user.click(trigger)
    const menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => screen.queryByLabelText('无痕会话') !== null)
    expect(smartSettingsSpy).toHaveBeenCalledWith('c1', true)
    // toggle off again
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => screen.queryByLabelText('无痕会话') === null)

    // privacy error path
    smartSettingsSpy.mockRejectedValueOnce(new Error('save failed'))
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByText('无痕设置未能保存，请重试')).toBeTruthy()

    // inside mousedown keeps menu open
    fireEvent.mouseDown(menu)
    expect(screen.getByRole('menu', { name: '会话菜单' })).toBeTruthy()

    await user.click(screen.getByRole('menuitem', { name: /进入专注模式/ }))
    expect(onToggleFocus).toHaveBeenCalledTimes(1)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)

    await user.click(trigger)
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitem', { name: '独立窗口打开' }))
    expect(onDetachConversation).toHaveBeenCalledTimes(1)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)

    await user.click(trigger)
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitem', { name: '归档会话' }))
    expect(onToggleArchive).toHaveBeenCalledTimes(1)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)

    await user.click(trigger)
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitem', { name: /作品\s*3/ }))
    expect(onOpenWorkspace).toHaveBeenCalledTimes(1)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)

    // outside mousedown closes
    await user.click(trigger)
    await screen.findByRole('menu', { name: '会话菜单' })
    fireEvent.mouseDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)

    // Escape closes and returns focus to trigger
    await user.click(trigger)
    await screen.findByRole('menu', { name: '会话菜单' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)
    expect(document.activeElement).toBe(trigger)

    // detached mode shows summon main / exit focus / unarchive; panelOpen hides unread dot
    view.rerender(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="会话标题"
        showConversationMenu
        artifactCount={0}
        panelOpen
        hasUnreadArtifactUpdate
        onOpenWorkspace={onOpenWorkspace}
        focusMode
        onToggleFocus={onToggleFocus}
        detachedMode
        onDetachConversation={onDetachConversation}
        onSummonMain={mock(() => {})}
        onToggleArchive={onToggleArchive}
        conversationArchived
        conversationStreaming
      />,
    )
    expect(screen.queryByLabelText('作品有新更新')).toBeNull()
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    expect(screen.queryByRole('menuitem', { name: '独立窗口打开' })).toBeNull()
    expect(screen.queryByText('0')).toBeNull()
    const summon = screen.getByRole('menuitem', { name: '回到主窗口' })
    await user.click(summon)
    expect(screen.queryByRole('menu', { name: '会话菜单' })).toBeNull()
    view.unmount()
  })

  it('handles privacy toggle without an active session (create success and failure)', async () => {
    const user = userEvent.setup()
    getState().activeId = null
    const createSpy = spyApi('conversationCreate', async () => makeTitlebarConversation({ id: 'new-conv' }))
    smartSettingsSpy.mockImplementation(async (target: string | null, value: boolean | null) => ({
      enabled: true,
      privateSessions: target === 'new-conv' && value ? ['new-conv'] : [],
    }))
    const view = render(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="t"
        showConversationMenu
        onOpenWorkspace={() => {}}
      />,
    )
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => smartSettingsSpy.mock.calls.some((c) => c[0] === 'new-conv' && c[1] === true))
    expect(createSpy).toHaveBeenCalledTimes(1)
    view.unmount()

    // createConversation fails -> error alert
    cleanup()
    getState().activeId = null
    createSpy.mockRejectedValue(new Error('nope'))
    render(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="t"
        showConversationMenu
        onOpenWorkspace={() => {}}
      />,
    )
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => screen.queryByText('无痕设置未能保存，请重试') !== null)
  })

  it('renders disabled archive while streaming and supports keyboard focus/styles', async () => {
    const user = userEvent.setup()
    const onToggleArchive = mock(() => {})
    getState().activeId = 'c1'
    const view = render(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="t"
        showConversationMenu
        onOpenWorkspace={() => {}}
        conversationArchived={false}
        conversationStreaming
        onToggleArchive={onToggleArchive}
      />,
    )
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    const item = screen.getByRole('menuitem', { name: '归档会话' })
    expect(item.hasAttribute('disabled')).toBe(true)
    expect(item.getAttribute('title')).toBe('正在生成回复，请先停止后再归档')
    await user.click(item)
    expect(onToggleArchive).not.toHaveBeenCalled()
    view.unmount()
  })
})

describe('WindowCaptionControls', () => {
  it('renders nothing outside Tauri', () => {
    delete (window as any).__TAURI_INTERNALS__
    const { container, unmount } = render(<WindowCaptionControls className="caps" />)
    expect(container.innerHTML).toBe('')
    unmount()
  })

  it('controls minimize/maximize/close and reacts to maximize state changes', async () => {
    const user = userEvent.setup()
    let maximized = false
    const fake = installTauriFake({ maximized: () => maximized })
    const view = render(<WindowCaptionControls className="caps" />)
    await waitUntil(() => screen.queryByRole('button', { name: '最小化' }) !== null)
    expect(screen.getByRole('button', { name: '最小化' }).closest('div')?.className).toContain('caps')
    await user.click(screen.getByRole('button', { name: '最小化' }))
    await user.click(screen.getByRole('button', { name: '最大化' }))
    await user.click(screen.getByRole('button', { name: '关闭窗口' }))
    expect(fake.calls.some((c) => c.cmd === 'plugin:window|minimize')).toBe(true)
    expect(fake.calls.some((c) => c.cmd === 'plugin:window|toggle_maximize')).toBe(true)
    expect(fake.calls.some((c) => c.cmd === 'plugin:window|close')).toBe(true)

    // find resize callback registered through plugin:window|listen or transformCallback
    const resizeCb = Array.from(fake.callbacks.values())[0]
    expect(resizeCb).toBeDefined()
    const isMaxCalls = () => fake.calls.filter((c) => c.cmd === 'plugin:window|is_maximized').length
    const before = isMaxCalls()
    await act(async () => {
      resizeCb!({ event: 'tauri://resize', id: 1, payload: {} })
      resizeCb!({ event: 'tauri://resize', id: 1, payload: {} })
      await new Promise((r) => setTimeout(r, 30))
    })
    await waitUntil(() => isMaxCalls() > before)
    expect(isMaxCalls()).toBe(before + 1)

    maximized = true
    await act(async () => {
      resizeCb!({ event: 'tauri://resize', id: 1, payload: {} })
      await new Promise((r) => setTimeout(r, 30))
    })
    await waitUntil(() => screen.queryByRole('button', { name: '还原窗口' }) !== null)
    expect(screen.getByRole('button', { name: '还原窗口' }).getAttribute('title')).toBe('还原窗口')
    view.unmount()
  })

  it('cleans up pending resize frame and handles late listen resolution after unmount', async () => {
    const fake = installTauriFake()
    const view = render(<WindowCaptionControls />)
    await waitUntil(() => fake.calls.some((c) => c.cmd === 'plugin:window|is_maximized'))
    const resizeCb = Array.from(fake.callbacks.values())[0]
    act(() => {
      resizeCb!({ event: 'tauri://resize', id: 42, payload: {} })
    })
    view.unmount()
    await act(async () => { await new Promise((r) => setTimeout(r, 30)) })
    expect(fake.calls.filter((c) => c.cmd === 'plugin:window|is_maximized').length).toBe(1)

    // unmount while onResized promise pending: resolved unlisten callback invoked immediately
    cleanup()
    delete (window as any).__TAURI_INTERNALS__
    let resolveListen: ((id: number) => void) | undefined
    const pending = installTauriFake({
      listenPromise: () => new Promise<number>((resolve) => { resolveListen = resolve }),
    })
    const second = render(<WindowCaptionControls />)
    await waitUntil(() => pending.calls.some((c) => c.cmd === 'plugin:event|listen'))
    second.unmount()
    await act(async () => {
      resolveListen?.(99)
      await new Promise((r) => setTimeout(r, 10))
    })
    await waitUntil(() => pending.calls.some((c) => c.cmd === 'plugin:event|unlisten'))
  })
})

// ---------------------------------------------------------------------------
// PrivacySettings
// ---------------------------------------------------------------------------
const PRIVACY_AUDIT_ENTRIES = [
  { id: 'a1', timestamp: 1700000000000, destination: 'api.openai.com', category: 'model', bytes: 512, outcome: 'allowed' },
  { id: 'a2', timestamp: 1700000001000, destination: 'search.example', category: 'search', bytes: 2048, outcome: 'blocked_offline' },
  { id: 'a3', timestamp: 1700000002000, destination: 'fetch.example', category: 'unknown-cat', bytes: 3 * 1024 * 1024, outcome: 'unknown-outcome' },
  { id: 'a4', timestamp: 1700000003000, destination: 'sync.example', category: 'sync', bytes: 1024 * 1024, outcome: 'error' },
]

const OFFLINE_PREFS = {
  globalInstructions: '',
  contextBudgetTokens: null,
  defaultModelId: null,
  manualModelId: null,
  strictOffline: true,
  toolsEnabled: true,
  allowedTools: [],
  artifactEnabled: true,
  artifactPartialMigrationNotice: false,
  webSearchEnabled: true,
  webSearchMode: 'model',
  defaultSearchProviderId: null,
  reasoningSummaryMode: 'concise',
  styleProfile: { activePackId: null, config: { languageStyle: 'default', workStyle: 'default', responseLength: 'default', replyLanguage: 'auto', directConclusion: false, proactiveCritique: false, emojiPolicy: 'default', extraNote: '' } },
}

describe('PrivacySettings', () => {
  it('loads audit, formats bytes/labels/timestamps, refreshes and toggles strict offline', async () => {
    const user = userEvent.setup()
    const listSpy = spyApi('outboundAuditList', async () => structuredClone(PRIVACY_AUDIT_ENTRIES))
    spyApi('strictOfflineSet', async (offline: boolean) => ({ ...OFFLINE_PREFS, strictOffline: offline }))

    const view = render(<PrivacySettings />)
    await waitUntil(() => screen.queryByText('api.openai.com') !== null)
    expect(screen.getByText('512 B')).toBeTruthy()
    expect(screen.getByText('2.0 KB')).toBeTruthy()
    expect(screen.getByText('3.00 MB')).toBeTruthy()
    expect(screen.getByText('1.00 MB')).toBeTruthy()
    expect(screen.getByText('模型调用')).toBeTruthy()
    expect(screen.getByText('unknown-cat')).toBeTruthy()
    expect(screen.getByText('已允许')).toBeTruthy()
    expect(screen.getByText('unknown-outcome')).toBeTruthy()
    expect(screen.getByText('请求失败')).toBeTruthy()
    expect(screen.getByText('当前允许按用户授权发起外部请求。已发送的数据无法由本机撤回。')).toBeTruthy()

    // refresh triggers another load; while pending the button is disabled
    const pending = deferred<typeof PRIVACY_AUDIT_ENTRIES>()
    listSpy.mockImplementation(() => pending.promise as any)
    const refreshBtn = screen.getByRole('button', { name: '刷新' })
    await user.click(refreshBtn)
    expect((refreshBtn as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      pending.resolve(structuredClone(PRIVACY_AUDIT_ENTRIES))
      await pending.promise
    })
    await waitUntil(() => !(screen.getByRole('button', { name: '刷新' }) as HTMLButtonElement).disabled)

    listSpy.mockImplementation(async () => [])
    const offlineSwitch = screen.getByRole('switch', { name: '严格离线模式' })
    await user.click(offlineSwitch)
    await waitUntil(() => screen.queryByText(/当前处于严格离线状态/) !== null)
    expect(getState().strictOffline).toBe(true)
    expect(listSpy.mock.calls.at(-1)?.[0]).toBe(200)
    view.unmount()
  })

  it('shows loading/error fallback states and formatTime catch path', async () => {
    const user = userEvent.setup()
    const pending = deferred<any[]>()
    const listSpy = spyApi('outboundAuditList', () => pending.promise)
    const dateSpy = spyOn(Date.prototype, 'toLocaleString').mockImplementation(() => {
      throw new Error('format failed')
    })
    restoreFns.push(() => dateSpy.mockRestore())

    const view = render(<PrivacySettings />)
    expect(screen.getByText('正在读取本机外发记录…')).toBeTruthy()
    await act(async () => {
      pending.resolve([{ id: 'x', timestamp: 12345, destination: 'host', category: 'fetch', bytes: 10, outcome: 'cancelled' }])
      await pending.promise
    })
    await waitUntil(() => screen.queryByText('host') !== null)
    expect(screen.getByText('12345')).toBeTruthy()
    expect(screen.getByText('网页抓取')).toBeTruthy()
    expect(screen.getByText('已取消')).toBeTruthy()
    view.unmount()

    // Error instance failure
    cleanup()
    listSpy.mockRejectedValueOnce(new Error('audit failed'))
    const view2 = render(<PrivacySettings />)
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByText('audit failed')).toBeTruthy()
    // No entries and not loading after failure
    expect(screen.getByText('暂无外发记录')).toBeTruthy()
    view2.unmount()

    // Non-Error failure falls back to generic message
    cleanup()
    listSpy.mockRejectedValueOnce('plain failure')
    const view3 = render(<PrivacySettings />)
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByText('无法加载外发记录')).toBeTruthy()
    view3.unmount()

    // non-Error clear failure fallback message
    cleanup()
    listSpy.mockResolvedValue(structuredClone(PRIVACY_AUDIT_ENTRIES))
    spyApi('outboundAuditClear', async () => {
      throw 'boom'
    })
    render(<PrivacySettings />)
    await waitUntil(() => screen.queryByText('api.openai.com') !== null)
    await user.click(screen.getByRole('button', { name: /清除记录/ }))
    const dialog = await screen.findByRole('alertdialog', { name: '清除本机外发记录？' })
    await user.click(within(dialog).getByRole('button', { name: '确认清除' }))
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByText('清除外发记录失败')).toBeTruthy()
  })

  it('supports clear confirmation cancel/success and error instance path, and disabled clear when empty', async () => {
    const user = userEvent.setup()
    let entries = structuredClone(PRIVACY_AUDIT_ENTRIES)
    spyApi('outboundAuditList', async () => structuredClone(entries))
    const clearSpy = spyApi('outboundAuditClear', async () => {
      entries = []
      return 4
    })
    const view = render(<PrivacySettings />)
    await waitUntil(() => screen.queryByText('api.openai.com') !== null)
    const clearBtn = screen.getByRole('button', { name: /清除记录/ })
    expect((clearBtn as HTMLButtonElement).disabled).toBe(false)

    await user.click(clearBtn)
    const dialog = await screen.findByRole('alertdialog', { name: '清除本机外发记录？' })
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(clearSpy).not.toHaveBeenCalled()
    expect(screen.getByText('api.openai.com')).toBeTruthy()

    await user.click(clearBtn)
    const dialog2 = await screen.findByRole('alertdialog', { name: '清除本机外发记录？' })
    await user.click(within(dialog2).getByRole('button', { name: '确认清除' }))
    await waitUntil(() => screen.queryByText('api.openai.com') === null)
    expect(clearSpy).toHaveBeenCalledTimes(1)
    expect(screen.getByText('暂无外发记录')).toBeTruthy()
    expect((screen.getByRole('button', { name: /清除记录/ }) as HTMLButtonElement).disabled).toBe(true)
    view.unmount()

    // Error instance clear failure
    cleanup()
    entries = structuredClone(PRIVACY_AUDIT_ENTRIES)
    spyApi('outboundAuditClear', async () => {
      throw new Error('clear failed')
    })
    const view2 = render(<PrivacySettings />)
    await waitUntil(() => screen.queryByText('api.openai.com') !== null)
    await user.click(screen.getByRole('button', { name: /清除记录/ }))
    const dialog3 = await screen.findByRole('alertdialog', { name: '清除本机外发记录？' })
    await user.click(within(dialog3).getByRole('button', { name: '确认清除' }))
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByText('clear failed')).toBeTruthy()
    view2.unmount()
  })
})

// ---------------------------------------------------------------------------
// TaskRoutingPanel
// ---------------------------------------------------------------------------
const ROUTING_MODELS = [
  { id: 'm1', providerId: 'p1', remoteId: 'a', name: '模型一' },
  { id: 'm2', providerId: 'p1', remoteId: 'b', name: '模型二' },
]

describe('TaskRoutingPanel', () => {
  it('hydrates persisted rules, edits fields, toggle fallbacks, saves with busy state', async () => {
    const user = userEvent.setup()
    spyApi('routingRulesGet', async () => [
      { taskKind: 'writing', primaryId: 'm1', allowedFallbacks: ['m2'], consent: true },
      { taskKind: 'custom-kind', primaryId: null, allowedFallbacks: [], consent: false },
    ])
    const saveDeferred = deferred<any[]>()
    const saveSpy = spyApi('routingRulesSave', () => saveDeferred.promise)
    const view = render(<TaskRoutingPanel models={ROUTING_MODELS as any} />)
    await waitUntil(() => screen.queryByLabelText('写作与编辑主模型') !== null)
    expect(screen.getByText('custom-kind')).toBeTruthy()

    // primary select update: choose value and reset to empty
    const primarySelect = screen.getByLabelText('写作与编辑主模型') as HTMLSelectElement
    fireEvent.change(primarySelect, { target: { value: 'm2' } })
    expect(primarySelect.value).toBe('m2')
    fireEvent.change(primarySelect, { target: { value: '' } })
    expect(primarySelect.value).toBe('')

    // consent checkbox
    const consent = screen.getAllByLabelText('授权限流切换备用')[0] as HTMLInputElement
    expect(consent.checked).toBe(true)
    fireEvent.click(consent)
    expect(consent.checked).toBe(false)

    // allowed fallback checkbox for a non-primary model; toggling adds and removes (and dedupes)
    const fallbackCheckbox = screen.getAllByLabelText('模型二')[0] as HTMLInputElement
    expect(fallbackCheckbox.checked).toBe(true)
    fireEvent.click(fallbackCheckbox)
    expect(fallbackCheckbox.checked).toBe(false)
    fireEvent.click(fallbackCheckbox)
    expect(fallbackCheckbox.checked).toBe(true)

    // saving state
    const saveBtn = screen.getByRole('button', { name: /保存规则/ })
    await user.click(saveBtn)
    expect((saveBtn as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByText('保存中…')).toBeTruthy()
    expect(saveSpy).toHaveBeenCalledTimes(1)
    const savedRules = saveSpy.mock.calls[0]![0]
    expect(savedRules).toHaveLength(2)
    await act(async () => {
      saveDeferred.resolve(savedRules)
      await saveDeferred.promise
    })
    await waitUntil(() => screen.queryByText(/已保存任务路由与备用授权规则/) !== null)
    expect((screen.getByRole('button', { name: /保存规则/ }) as HTMLButtonElement).disabled).toBe(false)
    view.unmount()
  })

  it('builds default task kinds when no persisted rules and hides fallback list without models', async () => {
    spyApi('routingRulesGet', async () => [])
    const view = render(<TaskRoutingPanel models={[]} />)
    await waitUntil(() => screen.queryByLabelText('写作与编辑主模型') !== null)
    expect(screen.getByLabelText('代码与页面主模型')).toBeTruthy()
    expect(screen.getByLabelText('分析与研究主模型')).toBeTruthy()
    expect(screen.queryByText('已授权备用列表：')).toBeNull()
    view.unmount()
  })

  it('reports fallback test outcomes for switched/chosen, id fallback, not-switched, Error and non-Error', async () => {
    const user = userEvent.setup()
    spyApi('routingRulesGet', async () => [
      { taskKind: 'writing', primaryId: null, allowedFallbacks: [], consent: true },
    ])
    const resolveSpy = spyApi('routingResolveFallback', async () => ({
      switched: true,
      selectedModelId: 'm1',
      reason: '',
      requiresReauth: false,
    }))
    const view = render(<TaskRoutingPanel models={ROUTING_MODELS as any} />)
    await waitUntil(() => screen.queryByLabelText('写作与编辑主模型') !== null)
    const testBtn = screen.getByRole('button', { name: '验证回退' })

    await user.click(testBtn)
    await waitUntil(() => screen.queryByText(/限流时将切换至已授权备用模型：模型一/) !== null)
    expect(resolveSpy).toHaveBeenCalledWith('writing', 'rateLimit', ['m1', 'm2'])

    resolveSpy.mockImplementation(async () => ({
      switched: true,
      selectedModelId: 'unknown-id',
      reason: '',
      requiresReauth: false,
    }))
    await user.click(testBtn)
    await waitUntil(() => screen.queryByText(/unknown-id/) !== null)

    resolveSpy.mockImplementation(async () => ({
      switched: false,
      selectedModelId: null,
      reason: 'no consent',
      requiresReauth: false,
    }))
    await user.click(testBtn)
    await waitUntil(() => screen.queryByText(/回退结果：no consent/) !== null)

    resolveSpy.mockRejectedValueOnce(new Error('resolve failed'))
    await user.click(testBtn)
    await waitUntil(() => screen.queryByText('resolve failed') !== null)

    resolveSpy.mockRejectedValueOnce('bad resolve')
    await user.click(testBtn)
    await waitUntil(() => screen.queryByText('回退检查失败') !== null)
    view.unmount()
  })
})

// ---------------------------------------------------------------------------
// StorageSettingsPanel
// ---------------------------------------------------------------------------
describe('StorageSettingsPanel', () => {
  it('loads usage, scans/commits cleanup, updates retention and applies policy', async () => {
    const user = userEvent.setup()
    let blobs = [
      { hash: 'h1', refCount: 2, bytes: 1024, projectIds: ['p1'] },
      { hash: 'h2', refCount: 0, bytes: 1024, projectIds: [] },
    ]
    spyApi('storageUsageReport', async () => structuredClone(blobs))
    spyApi('storageCleanupPreview', async () => ({
      previewId: 'preview-1',
      reclaimableBytes: 2048,
      quarantinedHashes: ['h2'],
      committed: false,
    }))
    spyApi('storageCleanupCommit', async (previewId: string) => {
      blobs = [{ hash: 'h1', refCount: 2, bytes: 1024, projectIds: ['p1'] }]
      return { previewId, reclaimableBytes: 2048, quarantinedHashes: ['h2'], committed: true }
    })
    const retentionSpy = spyApi('backupRetentionApply', async () => [])

    const view = render(<StorageSettingsPanel />)
    await waitUntil(() => screen.queryByText(/共 2 个去重对象/) !== null)
    expect(screen.getByText(/实际占用 2\.0 KiB/)).toBeTruthy()

    await user.click(screen.getByRole('button', { name: /扫描可清理空间/ }))
    await waitUntil(() => screen.queryByText(/预览 preview-1/) !== null)
    expect(screen.getByText(/可回收 2048 B（1 个零引用对象）/)).toBeTruthy()
    expect(screen.queryByText(/已提交清理/)).toBeNull()
    const commitBtn = screen.getByRole('button', { name: /确认释放/ })
    await user.click(commitBtn)
    await waitUntil(() => screen.queryByText(/已提交清理/) !== null)
    expect(screen.queryByRole('button', { name: /确认释放/ })).toBeNull()
    await waitUntil(() => screen.queryByText(/共 1 个去重对象/) !== null)
    expect(screen.getByText(/实际占用 1\.0 KiB/)).toBeTruthy()

    const retentionInput = screen.getByRole('spinbutton') as HTMLInputElement
    expect(retentionInput.value).toBe('5')
    fireEvent.change(retentionInput, { target: { value: '0' } })
    expect(retentionInput.value).toBe('1')
    fireEvent.change(retentionInput, { target: { value: '' } })
    expect(retentionInput.value).toBe('1')
    fireEvent.change(retentionInput, { target: { value: '12' } })
    expect(retentionInput.value).toBe('12')
    await user.click(screen.getByRole('button', { name: '应用保留策略' }))
    await waitUntil(() => retentionSpy.mock.calls.length === 1)
    expect(retentionSpy).toHaveBeenCalledWith({ retention: 12, keepLatest: true })
    view.unmount()
  })

  it('shows already committed preview without commit button', async () => {
    const user = userEvent.setup()
    spyApi('storageUsageReport', async () => [])
    spyApi('storageCleanupPreview', async () => ({
      previewId: 'preview-2',
      reclaimableBytes: 0,
      quarantinedHashes: [],
      committed: true,
    }))
    render(<StorageSettingsPanel />)
    await waitUntil(() => screen.queryByText(/共 0 个去重对象/) !== null)
    await user.click(screen.getByRole('button', { name: /扫描可清理空间/ }))
    await waitUntil(() => screen.queryByText(/预览 preview-2/) !== null)
    expect(screen.getByText(/已提交清理/)).toBeTruthy()
    expect(screen.queryByRole('button', { name: /确认释放/ })).toBeNull()
  })
})

// ---------------------------------------------------------------------------
// AppearanceSettings
// ---------------------------------------------------------------------------
describe('AppearanceSettings', () => {
  const DEFAULT_SHORTCUT = { enabled: false, chord: 'Ctrl+Alt+M', registered: false, lastError: null }

  async function chooseOption(user: ReturnType<typeof userEvent.setup>, label: string, option: string) {
    await user.click(screen.getByRole('combobox', { name: label }))
    const list = await screen.findByRole('listbox', { name: label })
    await user.click(within(list).getByRole('option', { name: option }))
    await waitUntil(() => screen.queryByRole('listbox', { name: label }) === null)
  }

  it('updates every appearance preference and resets defaults', async () => {
    const user = userEvent.setup()
    const settingsSet = mock(async () => {})
    __setAppearanceApiForTest({ settingsGet: async () => null, settingsSet })
    spyApi('windowGlobalShortcutGet', async () => structuredClone(DEFAULT_SHORTCUT))

    const view = render(<AppearanceSettings />)
    await waitUntil(() => screen.queryByRole('region', { name: '界面偏好' }) !== null)
    const resetBtn = screen.getByRole('button', { name: /恢复默认/ }) as HTMLButtonElement
    expect(resetBtn.disabled).toBe(true)

    await user.click(screen.getByRole('radio', { name: /深色/ }))
    await waitUntil(() => getAppearance().theme === 'dark')

    await chooseOption(user, '色彩预设', '柔暖羊皮')
    await waitUntil(() => getAppearance().palette === 'warm')

    await chooseOption(user, '界面字号', '紧凑 14px')
    await waitUntil(() => getAppearance().fontScale === 'compact')

    await chooseOption(user, '中文阅读字体', '衬线混排')
    await waitUntil(() => getAppearance().fontFamily === 'cjk-serif')

    await chooseOption(user, '界面密度', '宽松')
    await waitUntil(() => getAppearance().density === 'relaxed')

    await chooseOption(user, '圆角风格', '柔和')
    await waitUntil(() => getAppearance().radius === 'soft')

    await chooseOption(user, '阅读宽度', '铺满')
    await waitUntil(() => getAppearance().readingWidth === 'full')

    expect(resetBtn.disabled).toBe(false)
    await user.click(resetBtn)
    await waitUntil(() => getAppearance().theme === 'system')
    expect(getAppearance().palette).toBe('paper')
    expect(getAppearance().fontScale).toBe('default')
    expect(getAppearance().fontFamily).toBe('sans')
    expect(getAppearance().density).toBe('default')
    expect(getAppearance().radius).toBe('default')
    expect(getAppearance().readingWidth).toBe('default')
    await waitUntil(() => settingsSet.mock.calls.length > 0)
    expect((screen.getByRole('button', { name: /恢复默认/ }) as HTMLButtonElement).disabled).toBe(true)
    view.unmount()
  })

  it('applies global shortcut on toggle/apply and shows success notices', async () => {
    const user = userEvent.setup()
    let config = { enabled: true, chord: 'Ctrl+Alt+K', registered: true, lastError: null as string | null }
    const getSpy = spyApi('windowGlobalShortcutGet', async () => structuredClone(config))
    const setSpy = spyApi('windowGlobalShortcutSet', async (enabled: boolean, chord: string) => {
      config = { enabled, chord, registered: enabled, lastError: null }
      return structuredClone(config)
    })
    const view = render(<AppearanceSettings />)
    await waitUntil(() => getSpy.mock.calls.length === 1)
    await waitUntil(() => (screen.getByLabelText('全局唤起组合键') as HTMLInputElement).value === 'Ctrl+Alt+K')

    const checkbox = screen.getByLabelText('启用系统级快捷唤起') as HTMLInputElement
    expect(checkbox.checked).toBe(true)
    expect(screen.getByText('已注册')).toBeTruthy()

    const chordInput = screen.getByLabelText('全局唤起组合键') as HTMLInputElement
    fireEvent.change(chordInput, { target: { value: 'Ctrl+Shift+K' } })
    expect(chordInput.value).toBe('Ctrl+Shift+K')
    await user.click(screen.getByRole('button', { name: '应用' }))
    await waitUntil(() => screen.queryByText('已注册系统全局唤起快捷键 Ctrl+Shift+K') !== null)
    expect(setSpy).toHaveBeenLastCalledWith(true, 'Ctrl+Shift+K')

    await user.click(checkbox)
    await waitUntil(() => screen.queryByText('已停用并注销系统全局唤起快捷键') !== null)
    expect(setSpy).toHaveBeenLastCalledWith(false, 'Ctrl+Shift+K')
    expect(screen.getByText('未启用')).toBeTruthy()
    view.unmount()
  })

  it('handles shortcut load failures, apply error variants and busy state', async () => {
    const user = userEvent.setup()
    spyApi('windowGlobalShortcutGet', async () => {
      throw new Error('get failed')
    })
    const pending = deferred<typeof DEFAULT_SHORTCUT>()
    const setSpy = spyApi('windowGlobalShortcutSet', () => pending.promise)
    const view = render(<AppearanceSettings />)
    await waitUntil(() => screen.queryByText('未启用') !== null)
    const checkbox = screen.getByLabelText('启用系统级快捷唤起') as HTMLInputElement
    await user.click(checkbox)
    expect(checkbox.disabled).toBe(true)
    expect((screen.getByRole('button', { name: '应用' }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      pending.reject(Object.assign(new Error('bad chord'), { message: '组合键冲突' }))
      await pending.promise.catch(() => {})
    })
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByText('组合键冲突')).toBeTruthy()

    // non-object rejection uses fallback message
    setSpy.mockRejectedValueOnce('nope')
    await user.click(screen.getByRole('button', { name: '应用' }))
    await waitUntil(() => screen.queryByText('全局快捷键设置失败') !== null)
    expect((checkbox as HTMLInputElement).disabled).toBe(false)
    view.unmount()

    // initial lastError rendered as alert and suppresses notice
    cleanup()
    spyApi('windowGlobalShortcutGet', async () => ({
      enabled: false,
      chord: 'Ctrl+Alt+M',
      registered: false,
      lastError: '注册失败原因',
    }))
    const view2 = render(<AppearanceSettings />)
    await waitUntil(() => screen.queryByText('注册失败原因') !== null)
    expect(screen.getByRole('alert').textContent).toContain('注册失败原因')
    view2.unmount()
  })

  it('summons main window and reclaims bounds with success and swallowed failures', async () => {
    const user = userEvent.setup()
    spyApi('windowGlobalShortcutGet', async () => structuredClone(DEFAULT_SHORTCUT))
    const summonSpy = spyApi('windowSummonMain', async () => ({}))
    const reclaimSpy = spyApi('windowReclaimBounds', async () => ({}))
    const view = render(<AppearanceSettings />)
    await waitUntil(() => screen.queryByRole('button', { name: '唤起主窗口' }) !== null)
    await user.click(screen.getByRole('button', { name: '唤起主窗口' }))
    await waitUntil(() => screen.queryByText('已唤起并聚焦主窗口') !== null)
    expect(summonSpy).toHaveBeenCalledTimes(1)

    const expectedBounds = {
      x: Math.round(window.screenX || 0),
      y: Math.round(window.screenY || 0),
      width: Math.round(window.outerWidth || 1280),
      height: Math.round(window.outerHeight || 820),
    }
    await user.click(screen.getByRole('button', { name: '找回窗口位置' }))
    await waitUntil(() => screen.queryByText('已校验并找回窗口可见边界') !== null)
    expect(reclaimSpy).toHaveBeenCalledWith('main', expectedBounds)

    summonSpy.mockRejectedValueOnce(new Error('summon failed'))
    reclaimSpy.mockRejectedValueOnce(new Error('reclaim failed'))
    await user.click(screen.getByRole('button', { name: '唤起主窗口' }))
    await user.click(screen.getByRole('button', { name: '找回窗口位置' }))
    await act(async () => { await new Promise((r) => setTimeout(r, 20)) })
    view.unmount()
  })
})

// ---------------------------------------------------------------------------
// CrossDeviceSyncPanel
// ---------------------------------------------------------------------------
function makeProjectSummary(id: string, name: string) {
  return {
    project: { id, name, description: '', color: '#000', createdAt: 0, updatedAt: 0, archived: false },
    conversationCount: 0,
    artifactCount: 0,
    assetCount: 0,
  }
}

function emptySyncConfig(overrides: Record<string, unknown> = {}) {
  return {
    enabled: false,
    endpoint: null,
    projectIds: [],
    pairedDeviceId: null,
    projectScopes: [],
    ...overrides,
  }
}

describe('CrossDeviceSyncPanel', () => {
  it('hydrates persisted scopes/versions, loads project details, edits inputs and toggles checkboxes', async () => {
    const user = userEvent.setup()
    const cfg = emptySyncConfig({
      enabled: true,
      endpoint: 'https://sync.example',
      pairedDeviceId: 'dev-1',
      projectIds: ['p1', 'p2', 'p3'],
      projectScopes: [
        { projectId: 'p1', selectedVersionIds: ['v1'], includeAssets: true, includeBoard: false },
        { projectId: 'p3', selectedVersionIds: ['v3'], includeAssets: false, includeBoard: true },
        { projectId: 'p4', selectedVersionIds: ['v4'], includeAssets: false, includeBoard: false },
      ],
    })
    spyApi('syncConfigGet', async () => structuredClone(cfg))
    spyApi('projectList', async () => [makeProjectSummary('p1', '项目一'), makeProjectSummary('p2', '项目二')])
    spyApi('projectGet', async (id: string) => {
      if (id === 'p1') {
        return {
          project: makeProjectSummary('p1', '项目一').project,
          currentInstructions: null,
          instructionHistory: [],
          conversations: [],
          artifacts: [{ artifactId: 'a1', title: '作品A' }],
          assets: [],
        }
      }
      if (id === 'p2') {
        return {
          project: makeProjectSummary('p2', '项目二').project,
          currentInstructions: null,
          instructionHistory: [],
          conversations: [],
          artifacts: [],
          assets: [],
        }
      }
      throw new Error('detail failed')
    })
    spyApi('artifactHistory', async () => [{ id: 'v1', versionNumber: 1 }] as any)

    const view = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => (screen.getByPlaceholderText('已配对设备标识') as HTMLInputElement).value === 'dev-1')
    expect((screen.getByPlaceholderText(/自定义 HTTPS 同步端点/) as HTMLInputElement).value).toBe('https://sync.example')
    expect(screen.getByText(/已选 3 个/)).toBeTruthy()
    expect(screen.getByRole('button', { name: /停用并撤销令牌/ })).toBeTruthy()
    expect(screen.getByText('更新同步配置')).toBeTruthy()

    // p1 expanded shows version checkbox selected and assets/board states
    await waitUntil(() => screen.queryByLabelText('作品A v1') !== null)
    expect((screen.getByLabelText('作品A v1') as HTMLInputElement).checked).toBe(true)
    expect((screen.getAllByLabelText('同步项目依赖资源（排除私有品牌资源）')[0] as HTMLInputElement).checked).toBe(true)
    expect((screen.getAllByLabelText('同步项目画布')[0] as HTMLInputElement).checked).toBe(false)
    // p2 shows empty versions message
    expect(screen.getByText(/该项目暂无可同步的作品版本/)).toBeTruthy()
    // p3 detail failed -> alert
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByText('detail failed')).toBeTruthy()

    fireEvent.change(screen.getByPlaceholderText(/自定义 HTTPS 同步端点/), { target: { value: 'https://new.example' } })
    fireEvent.change(screen.getByPlaceholderText('已配对设备标识'), { target: { value: 'dev-2' } })
    fireEvent.change(screen.getByPlaceholderText(/配对密钥/), { target: { value: 'secret-key-123' } })
    expect((screen.getByPlaceholderText('已配对设备标识') as HTMLInputElement).value).toBe('dev-2')

    // toggle p1 asset off then on to exercise both branches
    fireEvent.click(screen.getAllByLabelText('同步项目依赖资源（排除私有品牌资源）')[0]!)
    expect((screen.getAllByLabelText('同步项目依赖资源（排除私有品牌资源）')[0] as HTMLInputElement).checked).toBe(false)
    fireEvent.click(screen.getAllByLabelText('同步项目依赖资源（排除私有品牌资源）')[0]!)
    fireEvent.click(screen.getAllByLabelText('同步项目画布')[0]!)
    expect((screen.getAllByLabelText('同步项目画布')[0] as HTMLInputElement).checked).toBe(true)

    // toggle version off then on
    fireEvent.click(screen.getByLabelText('作品A v1'))
    expect((screen.getByLabelText('作品A v1') as HTMLInputElement).checked).toBe(false)
    fireEvent.click(screen.getByLabelText('作品A v1'))

    // uncheck p2: clears deleteProjectId if equal and removes previews
    const p2Checkbox = screen.getByLabelText('项目二') as HTMLInputElement
    expect(p2Checkbox.checked).toBe(true)
    fireEvent.click(p2Checkbox)
    expect(screen.getByText(/已选 2 个/)).toBeTruthy()
    // recheck p2 invokes load again
    fireEvent.click(p2Checkbox)
    expect(screen.getByText(/已选 3 个/)).toBeTruthy()
    view.unmount()
  })

  it('previews scopes with all display variants and handles error variants', async () => {
    const user = userEvent.setup()
    const cfg = emptySyncConfig({
      projectIds: ['p1', 'p3'],
      projectScopes: [
        { projectId: 'p1', selectedVersionIds: ['v1'], includeAssets: true, includeBoard: true },
        { projectId: 'p3', selectedVersionIds: ['v3'], includeAssets: false, includeBoard: false },
      ],
    })
    spyApi('syncConfigGet', async () => structuredClone(cfg))
    spyApi('projectList', async () => [makeProjectSummary('p1', '项目一')])
    spyApi('projectGet', async (id: string) => ({
      project: makeProjectSummary(id, id).project,
      currentInstructions: null,
      instructionHistory: [],
      conversations: [],
      artifacts: [],
      assets: [],
    }))
    const previewSpy = spyApi('syncPreviewScope', async (projectId: string) => {
      if (projectId === 'p1') {
        return {
          projectId,
          includedVersions: ['v1'],
          includedAssets: ['a1'],
          includedBoard: true,
          excludedCategories: ['chat', 'memory'],
          missingDependencies: ['dep1', 'dep2'],
        }
      }
      return {
        projectId,
        includedVersions: [],
        includedAssets: [],
        includedBoard: false,
        excludedCategories: [],
        missingDependencies: [],
      }
    })

    const view = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => screen.queryByText(/已选 2 个/) !== null)
    await user.click(screen.getByRole('button', { name: '预览同步清单' }))
    await waitUntil(() => screen.queryByText(/缺少依赖：dep1, dep2/) !== null)
    expect(previewSpy).toHaveBeenCalledWith('p1', ['v1'], true, true)
    expect(previewSpy).toHaveBeenCalledWith('p3', ['v3'], false, false)
    expect(screen.getByText(/作品版本 1 个/)).toBeTruthy()
    expect(screen.getByText(/排除敏感类别：chat、memory/)).toBeTruthy()
    expect(screen.getByText(/画布含/)).toBeTruthy()
    expect(screen.getByText(/排除敏感类别：默认全排除/)).toBeTruthy()
    expect(screen.getByText(/画布不含/)).toBeTruthy()

    previewSpy.mockRejectedValueOnce(new Error('preview failed'))
    await user.click(screen.getByRole('button', { name: '预览同步清单' }))
    await waitUntil(() => screen.queryByText('preview failed') !== null)

    previewSpy.mockRejectedValueOnce('bad preview')
    await user.click(screen.getByRole('button', { name: '预览同步清单' }))
    await waitUntil(() => screen.queryByText('预览同步范围失败') !== null)

    // unchecking the last project removes its preview entries
    fireEvent.click(screen.getByLabelText('项目一'))
    await waitUntil(() => screen.queryByText(/缺少依赖：dep1, dep2/) === null)
    expect(screen.getAllByText(/已选 1 个/).length).toBeGreaterThan(0)
    view.unmount()
  })

  it('validates and enables sync, runs once, revokes, and handles run/revoke/enable errors', async () => {
    const user = userEvent.setup()
    const p1 = makeProjectSummary('p1', '项目一')
    const p2 = makeProjectSummary('p2', '项目二')
    let config: any = emptySyncConfig()
    spyApi('syncConfigGet', async () => structuredClone(config))
    spyApi('projectList', async () => [p1, p2])
    const detailDeferred = deferred<any>()
    let firstDetail = true
    spyApi('projectGet', async (id: string) => {
      if (id === 'p1' && firstDetail) {
        firstDetail = false
        return detailDeferred.promise
      }
      return {
        project: makeProjectSummary(id, id).project,
        currentInstructions: null,
        instructionHistory: [],
        conversations: [],
        artifacts: id === 'p1' ? [{ artifactId: 'a1', title: '作品A' }] : [],
        assets: [],
      }
    })
    spyApi('artifactHistory', async () => [{ id: 'v1', versionNumber: 1 }] as any)
    const enableSpy = spyApi('syncEnable', async (
      endpoint: string,
      projectIds: string[],
      deviceId: string,
      selectedVersionIds: string[] | null,
      _assets: boolean,
      _board: boolean,
      pairingSecret: string | null,
      projectScopes: any[],
    ) => {
      config = emptySyncConfig({
        enabled: true,
        endpoint,
        projectIds,
        pairedDeviceId: deviceId,
        projectScopes,
      })
      return structuredClone(config)
    })

    const view = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => screen.queryByText('项目一') !== null)
    expect((screen.getByRole('button', { name: '预览同步清单' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '启用加密同步' }) as HTMLButtonElement).disabled).toBe(true)

    // Check p1 -> loading state until deferred resolves
    fireEvent.click(screen.getByLabelText('项目一'))
    expect(screen.getByText('正在加载项目作品版本…')).toBeTruthy()
    await act(async () => {
      detailDeferred.resolve({
        project: p1.project,
        currentInstructions: null,
        instructionHistory: [],
        conversations: [],
        artifacts: [{ artifactId: 'a1', title: '作品A' }],
        assets: [],
      })
      await detailDeferred.promise
    })
    await waitUntil(() => screen.queryByLabelText('作品A v1') !== null)

    // no selection yet -> enable error
    await user.click(screen.getByRole('button', { name: '启用加密同步' }))
    await waitUntil(() => screen.queryByText(/请逐项目勾选至少一个要同步的作品版本/) !== null)

    fireEvent.click(screen.getByLabelText('作品A v1'))
    fireEvent.click(screen.getByLabelText('同步项目画布'))
    fireEvent.click(screen.getByLabelText('项目二'))
    await waitUntil(() => screen.queryByText(/已选 2 个/) !== null)
    fireEvent.change(screen.getByPlaceholderText(/自定义 HTTPS 同步端点/), { target: { value: 'https://sync.example' } })
    fireEvent.change(screen.getByPlaceholderText('已配对设备标识'), { target: { value: 'dev-9' } })
    fireEvent.change(screen.getByPlaceholderText(/配对密钥/), { target: { value: '  secret123456  ' } })

    await user.click(screen.getByRole('button', { name: '启用加密同步' }))
    await waitUntil(() => screen.queryByRole('button', { name: '立即同步一次' }) !== null)
    expect(enableSpy).toHaveBeenCalledWith(
      'https://sync.example',
      ['p1', 'p2'],
      'dev-9',
      ['v1'],
      false,
      false,
      'secret123456',
      [
        { projectId: 'p1', selectedVersionIds: ['v1'], includeAssets: false, includeBoard: true },
        { projectId: 'p2', selectedVersionIds: [], includeAssets: false, includeBoard: false },
      ],
    )
    await waitUntil(() => (screen.getByPlaceholderText(/配对密钥/) as HTMLInputElement).value === '')

    // run once pausedOffline true and false
    const runSpy = spyApi('syncRunOnce', async () => ({
      cursor: 'c1',
      tombstones: [],
      conflicts: [],
      pausedOffline: true,
      syncedObjects: 0,
    }))
    await user.click(screen.getByRole('button', { name: '立即同步一次' }))
    await waitUntil(() => screen.queryByText(/严格离线模式已开启：同步已自动暂停/) !== null)
    runSpy.mockImplementationOnce(async () => ({
      cursor: 'c2',
      tombstones: [],
      conflicts: [{ objectId: 'o1', localVersion: 'l', remoteVersion: 'r', keptBoth: true }],
      pausedOffline: false,
      syncedObjects: 3,
    }))
    await user.click(screen.getByRole('button', { name: '立即同步一次' }))
    await waitUntil(() => screen.queryByText(/同步游标：c2 · 冲突保留双版：1 · 已同步对象：3/) !== null)
    runSpy.mockRejectedValueOnce(new Error('run failed'))
    await user.click(screen.getByRole('button', { name: '立即同步一次' }))
    await waitUntil(() => screen.queryByText('run failed') !== null)
    runSpy.mockRejectedValueOnce('bad run')
    await user.click(screen.getByRole('button', { name: '立即同步一次' }))
    await waitUntil(() => screen.queryByText('同步执行失败') !== null)

    // revoke success
    const revokeSpy = spyApi('syncDisableAndRevoke', async () => {
      config = emptySyncConfig()
      return structuredClone(config)
    })
    await user.click(screen.getByRole('button', { name: /停用并撤销令牌/ }))
    await waitUntil(() => screen.queryByRole('button', { name: '启用加密同步' }) !== null)
    expect(screen.queryByRole('button', { name: '立即同步一次' })).toBeNull()
    await waitUntil(() => screen.queryByText(/同步游标/) === null)

    // revoke error variants via fresh enabled render
    view.unmount()
    cleanup()
    config = emptySyncConfig({
      enabled: true,
      projectIds: ['p1'],
      projectScopes: [{ projectId: 'p1', selectedVersionIds: ['v1'], includeAssets: false, includeBoard: false }],
    })
    revokeSpy.mockRejectedValueOnce(new Error('revoke failed'))
    const view2 = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => screen.queryByRole('button', { name: /停用并撤销令牌/ }) !== null)
    await user.click(screen.getByRole('button', { name: /停用并撤销令牌/ }))
    await waitUntil(() => screen.queryByText('revoke failed') !== null)
    revokeSpy.mockRejectedValueOnce('bad revoke')
    await user.click(screen.getByRole('button', { name: /停用并撤销令牌/ }))
    await waitUntil(() => screen.queryByText('停用并撤销同步失败') !== null)

    // enable errors (with selection via scope)
    enableSpy.mockRejectedValueOnce(new Error('enable failed'))
    await user.click(screen.getByRole('button', { name: '更新同步配置' }))
    await waitUntil(() => screen.queryByText('enable failed') !== null)
    enableSpy.mockRejectedValueOnce('bad enable')
    await user.click(screen.getByRole('button', { name: '更新同步配置' }))
    await waitUntil(() => screen.queryByText('启用同步失败') !== null)
    view2.unmount()
  })

  it('confirms remote delete success/unconfirmed/error and validates deletion target', async () => {
    const user = userEvent.setup()
    const cfg = emptySyncConfig({
      enabled: true,
      projectIds: ['p1', 'p2'],
      projectScopes: [
        { projectId: 'p1', selectedVersionIds: ['v1'], includeAssets: false, includeBoard: false },
        { projectId: 'p2', selectedVersionIds: ['v2'], includeAssets: false, includeBoard: false },
      ],
    })
    spyApi('syncConfigGet', async () => structuredClone(cfg))
    spyApi('projectList', async () => [makeProjectSummary('p1', '项目一'), makeProjectSummary('p2', '项目二')])
    spyApi('projectGet', async (id: string) => ({
      project: makeProjectSummary(id, id).project,
      currentInstructions: null,
      instructionHistory: [],
      conversations: [],
      artifacts: [],
      assets: [],
    }))
    const deleteSpy = spyApi('syncConfirmRemoteDelete', async (_projectId: string, objectId: string) => ({
      remoteConfirmed: true,
      receiptId: 'receipt-1',
      objectId,
    }))

    const view = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => screen.queryByText(/已选 2 个/) !== null)
    const objectInput = screen.getByPlaceholderText('远端对象 ID') as HTMLInputElement
    const deleteBtn = screen.getByRole('button', { name: '确认远端删除' })

    // empty object id returns early
    await user.click(deleteBtn)
    expect(deleteSpy).not.toHaveBeenCalled()

    const projectSelect = screen.getByLabelText('远端删除所属项目') as HTMLSelectElement
    fireEvent.change(projectSelect, { target: { value: 'p2' } })
    expect(projectSelect.value).toBe('p2')
    fireEvent.change(objectInput, { target: { value: ' obj-1 ' } })
    await user.click(deleteBtn)
    await waitUntil(() => screen.queryByText(/远端对象 obj-1 已由服务端删除确认 \(receipt-1\)/) !== null)
    expect(deleteSpy).toHaveBeenLastCalledWith('p2', 'obj-1', true)

    // unconfirmed result
    deleteSpy.mockResolvedValueOnce({ remoteConfirmed: false, receiptId: null, objectId: 'obj-1' } as any)
    await user.click(deleteBtn)
    await waitUntil(() => screen.queryByText(/尚未获得服务端删除确认/) !== null)

    deleteSpy.mockRejectedValueOnce(new Error('delete failed'))
    await user.click(deleteBtn)
    await waitUntil(() => screen.queryByText('delete failed') !== null)
    deleteSpy.mockRejectedValueOnce('bad delete')
    await user.click(deleteBtn)
    await waitUntil(() => screen.queryByText('远端删除确认失败') !== null)

    // uncheck both projects then delete with object id -> no target error
    fireEvent.click(screen.getByLabelText('项目一'))
    fireEvent.click(screen.getByLabelText('项目二'))
    await waitUntil(() => screen.queryByText(/已选 0 个/) !== null)
    deleteSpy.mockClear()
    await user.click(deleteBtn)
    await waitUntil(() => screen.queryByText('请先勾选对应同步项目再执行远端删除确认') !== null)
    expect(deleteSpy).not.toHaveBeenCalled()
    view.unmount()
  })

  it('handles config load errors, projectList rejection, unmount cancellation and empty project list', async () => {
    const user = userEvent.setup()
    spyApi('syncConfigGet', async () => {
      throw new Error('config failed')
    })
    spyApi('projectList', async () => {
      throw new Error('projects failed')
    })
    const view = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => screen.queryByText('config failed') !== null)
    expect(screen.getByText(/当前工作区暂无可同步项目/)).toBeTruthy()
    view.unmount()

    cleanup()
    spyApi('syncConfigGet', async () => {
      throw 'bad config'
    })
    const view2 = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => screen.queryByText('加载同步配置失败') !== null)
    view2.unmount()

    // unmount before config resolves and before project detail resolves/rejects
    cleanup()
    const cfgPending = deferred<any>()
    const detailPending = deferred<any>()
    const cfgSpy = spyApi('syncConfigGet', () => cfgPending.promise)
    spyApi('projectList', async () => [makeProjectSummary('p1', '项目一')])
    spyApi('projectGet', () => detailPending.promise)
    const view3 = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => cfgSpy.mock.calls.length >= 3)
    await act(async () => {
      cfgPending.resolve(emptySyncConfig({ projectIds: ['p1'] }))
      await cfgPending.promise
    })
    await act(async () => { await new Promise((r) => setTimeout(r, 10)) })
    view3.unmount()
    await act(async () => {
      detailPending.resolve({
        project: makeProjectSummary('p1', '项目一').project,
        currentInstructions: null,
        instructionHistory: [],
        conversations: [],
        artifacts: [],
        assets: [],
      })
      await detailPending.promise.catch(() => {})
    })

    // unmount while projectGet rejects -> mountedRef false guard
    cleanup()
    const rejectPending = deferred<any>()
    const cfgResolved = emptySyncConfig({ projectIds: ['p1'] })
    spyApi('syncConfigGet', async () => structuredClone(cfgResolved))
    spyApi('projectGet', () => rejectPending.promise)
    const view4 = render(<CrossDeviceSyncPanel />)
    await waitUntil(() => screen.queryByLabelText('项目一') !== null)
    await waitUntil(() => (screen.getByLabelText('项目一') as HTMLInputElement).checked === true)
    view4.unmount()
    await act(async () => {
      rejectPending.reject('late detail error')
      await rejectPending.promise.catch(() => {})
    })

    // unmount before syncConfigGet resolves -> cancelled branch
    cleanup()
    const pending2 = deferred<any>()
    spyApi('syncConfigGet', () => pending2.promise)
    spyApi('projectList', async () => [makeProjectSummary('p1', '项目一')])
    const view5 = render(<CrossDeviceSyncPanel />)
    view5.unmount()
    await act(async () => {
      pending2.resolve(emptySyncConfig())
      await pending2.promise
    })
    // empty state text for project-less config was covered; ensure no stray state issue
    expect(true).toBe(true)
  })
})

// ---------------------------------------------------------------------------
// SettingsModal full route/callback coverage (adapted from behavioral tests)
// ---------------------------------------------------------------------------
describe('SettingsModal coverage', () => {
const restorers: Array<() => void> = []
let settingsBase: any = null
let settingsOverrides: Record<string, (...args: any[]) => any> = {}

function dispatchSettingsApi(key: string, args: unknown[]): unknown {
  const override = settingsOverrides[key]
  if (override) return override(...args)
  return settingsBase[key](...args)
}

function patchApi(overrides: Record<string, (...args: never[]) => unknown>) {
  Object.assign(settingsOverrides, overrides)
  for (const key of Object.keys(overrides)) {
    if (!activeSpies.has(key)) {
      spyApi(key, (...args: unknown[]) => dispatchSettingsApi(key, args))
    }
  }
}

async function waitUntil(check: () => boolean, timeout = 4000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeAppError(kind: AppError['kind'], message: string): AppError {
  return { kind, message }
}

const DEFAULT_CONFIG = {
  languageStyle: 'default' as const,
  workStyle: 'default' as const,
  responseLength: 'default' as const,
  replyLanguage: 'auto' as const,
  directConclusion: false,
  proactiveCritique: false,
  emojiPolicy: 'default' as const,
  extraNote: '',
}

const DEFAULT_PREFS: RuntimePreferences = {
  globalInstructions: '',
  contextBudgetTokens: null,
  defaultModelId: null,
  toolsEnabled: true,
  allowedTools: ['mcp.m1.read'],
  artifactEnabled: true,
  artifactPartialMigrationNotice: false,
  webSearchEnabled: true,
  webSearchMode: 'model',
  defaultSearchProviderId: null,
  reasoningSummaryMode: 'concise',
  styleProfile: { activePackId: null, config: DEFAULT_CONFIG },
}

const EMPTY_OVERVIEW: FetchOverview = {
  config: {
    paidFallbackPolicy: 'askBeforePaid',
    steps: [
      { id: 'local-http', target: { kind: 'localHttp' }, enabled: true },
      { id: 'local-browser', target: { kind: 'localBrowser' }, enabled: true },
    ],
  },
  modelCandidates: [],
  searchCandidates: [],
  fetchProviders: [],
}

function makeProvider(overrides: Partial<Provider> = {}): Provider {
  return {
    id: 'prov-1',
    presetId: 'openai',
    name: 'OpenAI',
    protocol: 'openai-responses',
    baseUrl: 'https://api.openai.com/v1',
    authMode: 'api-key',
    accountMeta: null,
    enabled: true,
    hasKey: true,
    createdAt: 0,
    ...overrides,
  }
}

function makeModel(overrides: Partial<Model> = {}): Model {
  return {
    id: 'model-1',
    providerId: 'prov-1',
    remoteId: 'gpt-4o',
    name: 'GPT-4o',
    ...overrides,
  }
}

function makeSearchProvider(overrides: Partial<SearchProviderInfo> = {}): SearchProviderInfo {
  return {
    id: 'sp1',
    kind: 'exa',
    name: 'Exa',
    revision: 1,
    hasKey: true,
    isDefault: true,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 0,
    updatedAt: 0,
    ...overrides,
  }
}

function makeFetchProvider(overrides: Partial<FetchProviderInfo> = {}): FetchProviderInfo {
  return {
    id: 'fp1',
    kind: 'firecrawl',
    name: 'Firecrawl',
    baseUrl: null,
    accountId: null,
    authOptional: false,
    revision: 1,
    hasKey: true,
    costTier: 'paidApi',
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 0,
    updatedAt: 0,
    ...overrides,
  }
}

function makeMcpServer(overrides: Partial<McpServerInfo> = {}, config: Partial<McpServerInfo['config']> = {}): McpServerInfo {
  return {
    config: {
      id: 'm1',
      name: 'Files',
      transport: 'stdio',
      enabled: true,
      command: 'files-mcp',
      args: [],
      workingDirectory: null,
      environmentVariables: [],
      url: null,
      allowPrivateNetwork: false,
      ...config,
    },
    connected: false,
    protocolVersion: null,
    configuredCredentials: [],
    tools: [],
    statusMessage: null,
    ...overrides,
  }
}

const BACKUP_COUNTS = {
  projects: 1,
  conversations: 2,
  messages: 3,
  artifacts: 4,
  artifactVersions: 0,
  assets: 5,
  researchRuns: 0,
  searchBatches: 0,
  sourceSnapshots: 0,
  searchProviders: 0,
}

function makeManifest(): BackupManifest {
  return {
    formatVersion: 1,
    appVersion: '0.0.2',
    schemaVersion: 5,
    createdAt: 1000,
    includesPrivateHistory: true,
    fileProtectionNote: '',
    excludedCategories: [],
    counts: BACKUP_COUNTS,
    files: [],
  }
}

function makePreview(path: string): BackupPreview {
  return {
    archivePath: path,
    archiveSha256: 'a'.repeat(64),
    manifest: makeManifest(),
    integrityOk: true,
    foreignKeysOk: true,
    migrationsNeeded: false,
    warnings: [],
    reconfigureNotices: [],
  }
}

function makeRestore(path: string): BackupRestoreResult {
  return {
    restoredFromPath: path,
    safetyBackupPath: 'D:\\safety.zip',
    counts: BACKUP_COUNTS,
    schemaVersion: 5,
    reconfigureNotices: [],
    warnings: [],
  }
}

async function resetAll() {
  patchApi({
    smartSettings: async () => ({ enabled: true, privateSessions: [] }),
    mcpServerList: async () => [],
    runtimePreferencesGet: async () => structuredClone(DEFAULT_PREFS),
    runtimePreferencesUpdate: async (patchRaw: unknown) => {
      const patch = patchRaw as Partial<RuntimePreferences> & { clearDefaultSearchProvider?: boolean }
      const prefs = structuredClone(DEFAULT_PREFS)
      if (patch.globalInstructions !== undefined) prefs.globalInstructions = patch.globalInstructions
      if (patch.styleProfile !== undefined) prefs.styleProfile = structuredClone(patch.styleProfile)
      if (patch.allowedTools !== undefined) prefs.allowedTools = [...patch.allowedTools]
      if (patch.webSearchMode !== undefined) prefs.webSearchMode = patch.webSearchMode
      if (patch.defaultSearchProviderId !== undefined) prefs.defaultSearchProviderId = patch.defaultSearchProviderId
      if (patch.clearDefaultSearchProvider) prefs.defaultSearchProviderId = null
      if (patch.reasoningSummaryMode !== undefined) prefs.reasoningSummaryMode = patch.reasoningSummaryMode
      return prefs
    },
    agentToolList: async () => [],
    searchProviderList: async () => [],
    fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW),
    stylePackList: async () => [],
    providerList: async () => [],
    modelList: async () => [],
    projectList: async () => [],
    conversationList: async () => [],
    capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    capabilityCatalogSync: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    settingsGet: async () => null,
    settingsSet: async () => {},
  })
  await Promise.all([
    store.loadRuntimePreferences(),
    store.loadStylePacks(),
    store.refreshSearchProviders(),
    store.refreshFetchOverview(),
    store.loadProviders(),
  ])
  store.closeSettings()
  store.clearSettingsTarget()
}

async function openModal(target?: string) {
  cleanup()
  await act(async () => {
    store.closeSettings()
    store.clearSettingsTarget()
  })
  const view = render(<SettingsModal />)
  await act(async () => {
    store.openSettings(target)
  })
  await waitUntil(() => screen.queryAllByRole('dialog', { name: '设置' }).length === 1)
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 20))
  })
  return view
}

async function closeModalClean() {
  await act(async () => {
    store.closeSettings()
  })
  await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
}

function headingText() {
  return screen.getByRole('heading', { level: 1 }).textContent
}

beforeEach(async () => {
  settingsBase = createMockApi()
  settingsOverrides = {}
  for (const key of Object.keys(settingsBase)) {
    if (!activeSpies.has(key)) {
      spyApi(key, (...args: unknown[]) => dispatchSettingsApi(key, args))
    }
  }
  await resetAll()
})

afterEach(() => {
  for (const restore of restorers.splice(0).reverse()) restore()
  cleanup()
  store.closeSettings()
  store.clearSettingsTarget()
})

describe('SettingsModal shell, loading, close, and layered Escape', () => {
  it('opens with passive loads, refreshes memory on smart-refresh, closes via button/Escape/backdrop, and tolerates load failures', async () => {
    const user = userEvent.setup()
    let smartCalls = 0
    let mcpCalls = 0
    patchApi({
      smartSettings: async () => {
        smartCalls += 1
        return { enabled: smartCalls === 1, privateSessions: [] }
      },
      mcpServerList: async () => {
        mcpCalls += 1
        return [makeMcpServer({}, { id: 'm1', name: 'Files' })]
      },
    })
    await openModal()
    expect(screen.getByRole('navigation', { name: '设置导航' })).toBeTruthy()
    expect(headingText()).toBe('外观与阅读')
    expect(screen.getByRole('region', { name: '界面偏好' })).toBeTruthy()
    expect(smartCalls).toBe(1)
    expect(mcpCalls).toBe(1)
    await act(async () => {
      window.dispatchEvent(new Event('smart-refresh'))
    })
    await waitUntil(() => smartCalls === 2)
    // Visit personalization overview to confirm memory status updated to 已关闭
    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    expect(screen.getByText('已关闭')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '工具与连接' }))
    await waitUntil(() => headingText() === '工具与连接')
    await user.click(screen.getByRole('button', { name: '数据与备份' }))
    await waitUntil(() => headingText() === '数据与备份')
    await user.click(screen.getByRole('button', { name: '外观与阅读' }))
    await waitUntil(() => headingText() === '外观与阅读')
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    expect(store.getState().settingsOpen).toBe(false)

    // Escape on top-level closes; backdrop click closes; failure loads keep modal functional
    patchApi({
      smartSettings: async () => {
        throw new Error('smart failed')
      },
      mcpServerList: async () => {
        throw new Error('mcp failed')
      },
    })
    await openModal()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    await openModal()
    const scrim = document.querySelector('.fixed.inset-0 > [aria-hidden="true"]')
    expect(scrim).toBeTruthy()
    fireEvent.click(scrim!)
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)

    await openModal('tools:mcp')
    expect(screen.getByText('尚未添加 MCP 服务')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
  })

  it('ignores late smartSettings/mcpServerList resolutions after close', async () => {
    const smart = deferred<{ enabled: boolean; privateSessions: string[] }>()
    const mcp = deferred<McpServerInfo[]>()
    patchApi({
      smartSettings: () => smart.promise,
      mcpServerList: () => mcp.promise,
    })
    await openModal()
    await act(async () => {
      store.closeSettings()
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    await act(async () => {
      smart.resolve({ enabled: true, privateSessions: [] })
      mcp.resolve([makeMcpServer()])
      await new Promise((r) => setTimeout(r, 10))
    })
    expect(store.getState().settingsOpen).toBe(false)
  })
})

describe('SettingsModal deep links', () => {
  it('resolves every supported target and renders each route', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI Provider' })
    const searchProvider = makeSearchProvider({ id: 'sp1', name: 'Exa' })
    const fetchProvider = makeFetchProvider({ id: 'fp1', name: 'Firecrawl' })
    const server = makeMcpServer({}, { id: 'm1', name: 'Files' })
    const overview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      fetchProviders: [fetchProvider],
    }
    patchApi({
      providerList: async () => [provider],
      modelList: async () => [makeModel()],
      searchProviderList: async () => [searchProvider],
      fetchOverviewGet: async () => structuredClone(overview),
      mcpServerList: async () => [server],
    })
    await store.loadProviders()
    const targets: Array<[string, string]> = [
      ['appearance', '外观与阅读'],
      ['memory', '长期记忆'],
      ['personalization:style', '风格偏好'],
      ['personalization', '个性化'],
      ['models:add', '添加模型'],
      ['models', '模型'],
      ['tools', '工具与连接'],
      ['tools:artifacts', '工具与连接'],
      ['backup', '数据与备份'],
      ['tools:providers', '提供商配置'],
      ['tools:web-search', '联网检索'],
      ['tools:web-fetch', '网页抓取'],
      ['tools:mcp', 'MCP 服务'],
      ['models:provider:p1', 'OpenAI Provider'],
      ['models:provider:', '模型厂商'],
      ['unknown-target', '外观与阅读'],
    ]
    const view = render(<SettingsModal />)
    for (const [target, expected] of targets) {
      await act(async () => {
        store.openSettings(target)
      })
      await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) !== null)
      await waitUntil(() => headingText() === expected)
      expect(store.getState().settingsTarget).toBeNull()
      await act(async () => {
        store.closeSettings()
      })
      await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    }

    // Verify key pages actually mounted
    await act(async () => {
      store.openSettings('personalization:style')
    })
    await waitUntil(() => headingText() === '风格偏好')
    expect(screen.getByText('内置预设')).toBeTruthy()
    await closeModalClean()

    await act(async () => {
      store.openSettings('tools:web-search')
    })
    await waitUntil(() => headingText() === '联网检索')
    expect(screen.getByText('检索模式')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    await waitUntil(() => headingText() === '提供商配置')
    await closeModalClean()
    view.unmount()
  })

  it('falls back to list routes when referenced entities disappear', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI' })
    const searchProvider = makeSearchProvider({ id: 'sp1', name: 'Exa' })
    const fetchProvider = makeFetchProvider({ id: 'fp1', name: 'Firecrawl' })
    const overview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      fetchProviders: [fetchProvider],
    }
    patchApi({
      providerList: async () => [],
      modelList: async () => [],
      searchProviderList: async () => [searchProvider],
      fetchOverviewGet: async () => structuredClone(overview),
      stylePackList: async () => [],
      agentToolList: async () => [],
      mcpServerList: async () => [],
      capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    })
    await store.loadProviders()
    await openModal('models:provider:missing')
    expect(headingText()).toBe('模型厂商')
    expect(screen.getByText('尚未添加模型厂商')).toBeTruthy()

    // Navigate to search detail then remove provider externally -> fallback to providers
    await closeModalClean()
    patchApi({
      providerList: async () => [provider],
      modelList: async () => [],
      searchProviderList: async () => [searchProvider],
      fetchOverviewGet: async () => structuredClone(overview),
      mcpServerList: async () => [],
    })
    await store.loadProviders()
    await openModal('tools:providers')
    expect(headingText()).toBe('提供商配置')
    await waitUntil(() => screen.getAllByRole('button', { name: /Exa/ }).length > 0)
    await user.click(screen.getAllByRole('button', { name: /Exa/ })[0]!)
    await waitUntil(() => headingText() === 'Exa')
    patchApi({ searchProviderList: async () => [] })
    await act(async () => {
      await store.refreshSearchProviders()
    })
    await waitUntil(() => headingText() === '提供商配置')

    // Fetch detail fallback when fetch overview loses the provider
    patchApi({ fetchOverviewGet: async () => structuredClone(overview) })
    await act(async () => {
      await store.refreshFetchOverview()
    })
    await waitUntil(() => screen.getAllByRole('button', { name: /Firecrawl/ }).length > 0)
    await user.click(screen.getAllByRole('button', { name: /Firecrawl/ })[0]!)
    await waitUntil(() => headingText() === 'Firecrawl')
    patchApi({ fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW) })
    await act(async () => {
      store.setFetchOverview(structuredClone(EMPTY_OVERVIEW))
    })
    await waitUntil(() => headingText() === '提供商配置')

    // Re-add provider then remove store providers while on detail -> fallback providers
    patchApi({
      providerList: async () => [provider],
      modelList: async () => [makeModel()],
      searchProviderList: async () => [],
    })
    await store.loadProviders()
    await closeModalClean()
    await openModal('models:provider:p1')
    await waitUntil(() => headingText() === 'OpenAI')
    await act(async () => {
      await store.loadProviders()
      patchApi({ providerList: async () => [] })
      await store.loadProviders()
    })
    await waitUntil(() => headingText() === '模型厂商')
  })
})

describe('SettingsModal dirty leave, focus, and keyboard behavior', () => {
  it('guards navigation/back/close while dirty and applies confirm actions for route/back/close', async () => {
    const user = userEvent.setup()
    const view = await openModal('personalization')
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    const textarea = screen.getByLabelText('自定义指令') as HTMLTextAreaElement
    await user.type(textarea, '未保存')

    // Route guard cancel
    await user.click(screen.getByRole('button', { name: '模型' }))
    let dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(headingText()).toBe('自定义指令')
    expect(textarea.value).toContain('未保存')

    // Back guard cancel
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // Close guard cancel
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // Escape while dirty triggers back guard; second Escape ignored while pendingLeave exists
    fireEvent.keyDown(window, { key: 'Escape' })
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    fireEvent.keyDown(window, { key: 'Escape' })
    // ConfirmDialog itself handles Escape by cancelling; verify back dialog close then reopen
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(headingText()).toBe('自定义指令')

    // Confirm back action
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '放弃并离开' }))
    await waitUntil(() => headingText() === '个性化')

    // Confirm route action
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    await user.type(screen.getByLabelText('自定义指令'), 'x')
    await user.click(screen.getByRole('button', { name: '外观与阅读' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '放弃并离开' }))
    await waitUntil(() => headingText() === '外观与阅读')

    // Confirm close action
    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    await user.type(screen.getByLabelText('自定义指令'), 'y')
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '放弃并离开' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    expect(store.getState().settingsOpen).toBe(false)
    view.unmount()
  })

  it('supports initial focus, focus trap, opener restore, and Escape back on non-dirty child routes', async () => {
    const user = userEvent.setup()
    const originalOffsetParent = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetParent')
    Object.defineProperty(HTMLElement.prototype, 'offsetParent', {
      configurable: true,
      get() {
        return this.isConnected ? document.body : null
      },
    })
    restorers.push(() => {
      if (originalOffsetParent) Object.defineProperty(HTMLElement.prototype, 'offsetParent', originalOffsetParent)
      else Reflect.deleteProperty(HTMLElement.prototype, 'offsetParent')
    })

    const opener = document.createElement('button')
    opener.textContent = 'open settings'
    document.body.appendChild(opener)
    opener.focus()
    restorers.push(() => opener.remove())

    await openModal()
    const dialog = screen.getByRole('dialog', { name: '设置' })
    await waitUntil(() => dialog.contains(document.activeElement))
    const focusables = Array.from(
      dialog.querySelectorAll<HTMLElement>(
        'button:not([disabled]), a[href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    )
    const first = focusables[0]!
    const last = focusables[focusables.length - 1]!
    first.focus()
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true })
    expect(document.activeElement === last).toBe(true)
    last.focus()
    fireEvent.keyDown(window, { key: 'Tab' })
    expect(document.activeElement === first).toBe(true)
    // Focus outside dialog should wrap into dialog
    opener.focus()
    fireEvent.keyDown(window, { key: 'Tab' })
    expect(document.activeElement === first).toBe(true)
    opener.focus()
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true })
    expect(document.activeElement === last).toBe(true)

    // Escape on child route navigates back to parent
    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /风格偏好/ }))
    await waitUntil(() => headingText() === '风格偏好')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => headingText() === '个性化')

    // Close via button restores focus to opener
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    expect(document.activeElement === opener).toBe(true)
  })

  it('saves scroll and focus snapshots when drilling into children and restores them on back', async () => {
    const user = userEvent.setup()
    await openModal('personalization')
    await waitUntil(() => headingText() === '个性化')
    const scrollEl = document.querySelector('.overflow-x-hidden.overflow-y-auto') as HTMLDivElement
    scrollEl.scrollTop = 140
    const styleRow = document.querySelector<HTMLButtonElement>('[data-focus-key="personalization:style"]')!
    styleRow.focus()
    await user.click(styleRow)
    await waitUntil(() => headingText() === '风格偏好')
    expect(scrollEl.scrollTop).toBe(0)
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')
    await waitUntil(() => scrollEl.scrollTop === 140)
    await waitUntil(() => (document.activeElement as HTMLElement | null)?.dataset.focusKey === 'personalization:style')

    // Deep-linked child back has no snapshot (pending key without snap) and still works
    await closeModalClean()
    await openModal('tools:providers')
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '工具与连接')
  })
})

describe('SettingsModal models, tools, and provider flows', () => {
  it('navigates personalization/models routes and provider creation flows', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'prov-1', name: 'OpenAI' })
    let providers = [provider]
    patchApi({
      providerList: async () => structuredClone(providers),
      modelList: async () => [makeModel()],
      providerSyncStatus: async () => ({
        lastSyncedAt: null,
        lastAttemptAt: null,
        source: 'preset',
        stale: false,
        lastError: null,
      }),
      capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
      providerCreate: async (inputRaw: unknown) => {
        const input = inputRaw as { name: string; protocol: Provider['protocol']; baseUrl: string; presetId?: string | null; authMode?: Provider['authMode'] }
        const created = makeProvider({
          id: `prov-${providers.length + 1}`,
          name: input.name,
          protocol: input.protocol,
          baseUrl: input.baseUrl,
          presetId: input.presetId ?? null,
          authMode: input.authMode ?? 'api-key',
          hasKey: true,
        })
        providers = [...providers, created]
        return created
      },
      providerUpdate: async (id: string, patch: Partial<Provider>) => {
        const found = providers.find((p) => p.id === id)!
        const updated = { ...found, ...patch }
        providers = providers.map((p) => (p.id === id ? updated : p))
        return updated
      },
      providerFetchModels: async () => [],
      providerDelete: async (id: string) => {
        providers = providers.filter((p) => p.id !== id)
      },
      searchProviderList: async () => [makeSearchProvider({ id: 'sp1', name: 'Exa' })],
      fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW),
      mcpServerList: async () => [makeMcpServer({}, { id: 'm1', name: 'Files' })],
    })
    await store.loadProviders()
    const view = await openModal()
    // Same nav item click is a no-op
    await user.click(screen.getByRole('button', { name: '外观与阅读' }))
    expect(headingText()).toBe('外观与阅读')

    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /风格偏好/ }))
    await waitUntil(() => headingText() === '风格偏好')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /长期记忆/ }))
    await waitUntil(() => headingText() === '长期记忆')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')

    // Models overview -> providers -> provider detail -> add model (fromDetail)
    await user.click(screen.getByRole('button', { name: '模型' }))
    await waitUntil(() => headingText() === '模型')
    await user.click(screen.getByRole('button', { name: /模型厂商/ }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /OpenAI/ }))
    await waitUntil(() => headingText() === 'OpenAI')
    await waitUntil(() => screen.queryByRole('button', { name: '添加模型' }) !== null)
    await user.click(screen.getByRole('button', { name: '添加模型' }))
    await waitUntil(() => headingText() === '添加模型')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'OpenAI')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型')

    // Add model from overview (no fromDetail), then back to overview
    await user.click(screen.getByRole('button', { name: /^添加模型/ }))
    await waitUntil(() => headingText() === '添加模型')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型')

    // Providers -> add provider -> save -> provider detail; then codex existing select
    await user.click(screen.getByRole('button', { name: /模型厂商/ }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /添加厂商/ }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /添加厂商/ }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: /DeepSeek/ }))
    await user.type(screen.getByLabelText('API Key'), 'sk-test')
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => headingText() === 'DeepSeek')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await closeModalClean()

    // Add provider with existing codex provider -> selects existing detail
    providers = [
      ...providers,
      makeProvider({
        id: 'codex-1',
        presetId: 'codex',
        name: 'ChatGPT / Codex',
        authMode: 'codex-oauth',
        protocol: 'openai-responses',
        baseUrl: 'https://chatgpt.com/backend-api/codex',
      }),
    ]
    await store.loadProviders()
    await openModal('models:provider:prov-1')
    await waitUntil(() => headingText() === 'OpenAI')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /添加厂商/ }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: /ChatGPT \/ Codex/ }))
    await waitUntil(() => headingText() === 'ChatGPT / Codex')
    await closeModalClean()
    view.unmount()

    // For-model provider creation flow with empty providers
    providers = []
    patchApi({ providerList: async () => [] })
    await store.loadProviders()
    await openModal('models:add')
    expect(headingText()).toBe('添加模型')
    expect(screen.getByText('请先添加模型厂商，再获取或手动添加模型。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '添加模型厂商' }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '添加模型')
    await user.click(screen.getByRole('button', { name: '添加模型厂商' }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: /OpenAI$/ }))
    await user.type(screen.getByLabelText('API Key'), 'sk-new')
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => headingText() === '添加模型')
    expect(screen.getByRole('combobox')).toBeTruthy()
    await closeModalClean()

    // For-model select existing codex provider
    providers = [
      makeProvider({
        id: 'codex-2',
        presetId: 'codex',
        name: 'ChatGPT / Codex',
        authMode: 'codex-oauth',
        protocol: 'openai-responses',
        baseUrl: 'https://chatgpt.com/backend-api/codex',
      }),
    ]
    await act(async () => {
      patchApi({ providerList: async () => [] })
      await store.loadProviders()
    })
    // ensure empty providers initially
    await act(async () => {
      patchApi({ providerList: async () => [] })
      await store.loadProviders()
    })
    await openModal('models:add')
    await user.click(screen.getByRole('button', { name: '添加模型厂商' }))
    await waitUntil(() => headingText() === '添加模型厂商')
    patchApi({ providerList: async () => structuredClone(providers) })
    await act(async () => {
      await store.loadProviders()
    })
    await user.click(screen.getByRole('button', { name: /ChatGPT \/ Codex/ }))
    await waitUntil(() => headingText() === '添加模型')
  })

  it('flows through tools routes, search/fetch detail updates and deletes, and provider-new saves', async () => {
    const user = userEvent.setup()
    let searchProviders = [makeSearchProvider({ id: 'sp1', name: 'Exa', hasKey: true })]
    let fetchProviders = [makeFetchProvider({ id: 'fp1', name: 'Firecrawl', hasKey: true })]
    let fetchOverview: FetchOverview = { ...structuredClone(EMPTY_OVERVIEW), fetchProviders }
    const updateSearchCalls: unknown[] = []
    const updateFetchCalls: unknown[] = []
    const fetchPreview: FetchProviderTestPreview = {
      providerName: 'Firecrawl',
      kind: 'firecrawl',
      costTier: 'paidApi',
      endpoint: 'api.firecrawl.dev',
      testUrl: 'https://example.com',
      potentialCostNote: '',
    }
    let searchRefreshCalls = 0
    let fetchRefreshCalls = 0
    patchApi({
      providerList: async () => [makeProvider()],
      modelList: async () => [],
      searchProviderList: async () => {
        searchRefreshCalls += 1
        return structuredClone(searchProviders)
      },
      fetchOverviewGet: async () => {
        fetchRefreshCalls += 1
        return { ...structuredClone(fetchOverview), fetchProviders: structuredClone(fetchProviders) }
      },
      runtimePreferencesGet: async () => structuredClone(DEFAULT_PREFS),
      runtimePreferencesUpdate: async () => structuredClone(DEFAULT_PREFS),
      agentToolList: async () => [],
      stylePackList: async () => [],
      mcpServerList: async () => [],
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        const created = makeSearchProvider({ id: 'sp-new', kind: input.kind, name: input.name, hasKey: true })
        searchProviders = [...searchProviders, created]
        return created
      },
      searchProviderUpdate: async (input: { id: string; name?: string; setDefault?: boolean }) => {
        updateSearchCalls.push(input)
        const found = searchProviders.find((p) => p.id === input.id)!
        const updated = {
          ...found,
          name: input.name ?? found.name,
          isDefault: input.setDefault ?? found.isDefault,
        }
        searchProviders = searchProviders.map((p) => (p.id === input.id ? updated : p))
        return updated
      },
      searchProviderDelete: async (id: string) => {
        searchProviders = searchProviders.filter((p) => p.id !== id)
      },
      fetchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as FetchProviderCreateInput
        const created = makeFetchProvider({
          id: 'fp-new',
          kind: input.kind,
          name: input.name,
          hasKey: true,
          baseUrl: input.baseUrl ?? null,
          accountId: input.accountId ?? null,
          authOptional: Boolean(input.authOptional),
        })
        fetchProviders = [...fetchProviders, created]
        return created
      },
      fetchProviderUpdate: async (input: { id: string; name?: string }) => {
        updateFetchCalls.push(input)
        const found = fetchProviders.find((f) => f.id === input.id)!
        const updated = { ...found, name: input.name ?? found.name }
        fetchProviders = fetchProviders.map((f) => (f.id === input.id ? updated : f))
        return updated
      },
      fetchProviderTestPreview: async () => fetchPreview,
      fetchProviderTest: async () => ({
        provider: null,
        status: 'ok',
        durationMs: 1,
        message: 'ok',
        title: null,
        excerptChars: 0,
      }),
      fetchProviderDelete: async (id: string) => {
        fetchProviders = fetchProviders.filter((f) => f.id !== id)
      },
      fetchPipelineUpdate: async (input: { paidFallbackPolicy: FetchOverview['config']['paidFallbackPolicy']; steps: FetchOverview['config']['steps'] }) => {
        fetchOverview = { ...fetchOverview, config: { paidFallbackPolicy: input.paidFallbackPolicy, steps: input.steps } }
        return structuredClone(fetchOverview)
      },
    })
    await Promise.all([store.loadProviders(), store.refreshSearchProviders(), store.refreshFetchOverview()])
    const view = await openModal('tools')

    // Tools overview drill buttons
    await user.click(screen.getByRole('button', { name: /联网检索/ }))
    await waitUntil(() => headingText() === '联网检索')
    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '工具与连接')

    await user.click(screen.getByRole('button', { name: /网页抓取/ }))
    await waitUntil(() => headingText() === '网页抓取')
    await waitUntil(() => screen.queryByRole('switch', { name: '启用 本地静态抓取' }) !== null)
    await user.click(screen.getByRole('switch', { name: '启用 本地静态抓取' }))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    await waitUntil(() => headingText() === '提供商配置')

    // Search provider detail update + delete
    await user.click(screen.getAllByRole('button', { name: /Exa/ })[0]!)
    await waitUntil(() => headingText() === 'Exa')
    const nameInput = screen.getByLabelText('名称') as HTMLInputElement
    await user.clear(nameInput)
    await user.type(nameInput, 'Exa Updated')
    await user.click(within(nameInput.closest('section')!).getByRole('button', { name: '保存' }))
    await waitUntil(() => updateSearchCalls.length === 1)
    await waitUntil(() => searchRefreshCalls >= 2 && fetchRefreshCalls >= 2)
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getAllByRole('button', { name: /Exa Updated/ })[0]!)
    await waitUntil(() => headingText() === 'Exa Updated')
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除搜索服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => headingText() === '提供商配置')
    await waitUntil(() => searchRefreshCalls >= 3)

    // Fetch provider detail update + test + delete via modal onDeleted
    await user.click(screen.getAllByRole('button', { name: /Firecrawl/ })[0]!)
    await waitUntil(() => headingText() === 'Firecrawl')
    const fetchNameInput = screen.getByLabelText('名称') as HTMLInputElement
    await user.clear(fetchNameInput)
    await user.type(fetchNameInput, 'Firecrawl Updated')
    await user.click(screen.getByRole('button', { name: '保存更改' }))
    await waitUntil(() => updateFetchCalls.length === 1)
    await waitUntil(() => fetchRefreshCalls >= 3)
    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除检索提供商？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => headingText() === '提供商配置')

    // Provider-new: search provider creation navigates to detail
    await user.click(screen.getByRole('button', { name: /添加提供商/ }))
    await waitUntil(() => headingText() === '添加提供商')
    await user.type(screen.getByLabelText('API Key'), 'exa-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => headingText() === 'Exa')
    await closeModalClean()

    // Provider-new: fetch provider creation navigates to fetch detail
    await openModal('tools:providers')
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getByRole('button', { name: /添加提供商/ }))
    await waitUntil(() => headingText() === '添加提供商')
    await user.click(document.getElementById('tp-kind')!)
    const kindList = await screen.findByRole('listbox')
    await user.click(within(kindList).getByRole('option', { name: /抓取 · Firecrawl/ }))
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)
    await user.type(screen.getByLabelText('API Key'), 'fc-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => headingText() === 'Firecrawl')
    await closeModalClean()
    view.unmount()
  })

  it('flows through MCP routes, config/credentials/tools pages, delete, and centered empty states', async () => {
    const user = userEvent.setup()
    let servers: McpServerInfo[] = []
    let saveCounter = 0
    const serverListCalls: number[] = []
    patchApi({
      mcpServerList: async () => {
        serverListCalls.push(1)
        return structuredClone(servers)
      },
      mcpServerSave: async (inputRaw: unknown) => {
        const input = inputRaw as McpServerInput
        saveCounter += 1
        const id = input.id ?? `m-${saveCounter}`
        const saved = makeMcpServer(
          { connected: false, configuredCredentials: input.environmentVariables, tools: [] },
          { ...input, id },
        )
        servers = servers.some((s) => s.config.id === id)
          ? servers.map((s) => (s.config.id === id ? saved : s))
          : [...servers, saved]
        return saved
      },
      mcpServerConnect: async (id: string) => {
        const found = servers.find((s) => s.config.id === id)!
        const updated = { ...found, connected: true, statusMessage: 'connected' }
        servers = servers.map((s) => (s.config.id === id ? updated : s))
        return updated
      },
      mcpServerDisconnect: async (id: string) => {
        const found = servers.find((s) => s.config.id === id)!
        const updated = { ...found, connected: false, statusMessage: 'disconnected' }
        servers = servers.map((s) => (s.config.id === id ? updated : s))
        return updated
      },
      mcpServerRemove: async (id: string) => {
        servers = servers.filter((s) => s.config.id !== id)
      },
      mcpServerSetCredential: async () => {},
      mcpServerClearCredential: async () => {},
      agentToolList: async () => [],
    })
    const view = await openModal('tools')
    await user.click(screen.getByRole('button', { name: /MCP 服务/ }))
    await waitUntil(() => headingText() === 'MCP 服务')
    expect(screen.getByText('尚未添加 MCP 服务')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /添加服务/ }))
    await waitUntil(() => headingText() === '添加 MCP 服务')
    await user.type(screen.getByLabelText('名称'), 'Files')
    await user.type(screen.getByLabelText('可执行文件路径'), 'files-mcp')
    fireEvent.change(screen.getByLabelText('环境变量名（每行一个）'), { target: { value: 'TOKEN' } })
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => headingText() === 'Files')
    expect(screen.getAllByText('未连接').length).toBeGreaterThan(0)

    // Connect from detail; use it
    await user.click(screen.getByRole('button', { name: '连接' }))
    await waitUntil(() => screen.queryByRole('button', { name: '断开' }) !== null)

    // Config page open, save update existing, back to detail
    await user.click(screen.getByRole('button', { name: /连接配置/ }))
    await waitUntil(() => headingText() === '连接配置')
    await user.clear(screen.getByLabelText('名称'))
    await user.type(screen.getByLabelText('名称'), 'Files Updated')
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => headingText() === 'Files Updated')

    // Credentials page non-empty and save credential; back to detail
    await user.click(screen.getByRole('button', { name: /凭据管理/ }))
    await waitUntil(() => headingText() === '凭据管理')
    const credInput = document.getElementById('mcp-cred-TOKEN') as HTMLInputElement
    fireEvent.change(credInput, { target: { value: 'secret' } })
    await user.click(within(credInput.closest('form')!).getByRole('button', { name: '保存' }))
    await waitUntil(() => serverListCalls.length >= 2)
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'Files Updated')

    // Tools page empty centered (no tools) and back
    await user.click(screen.getByRole('button', { name: /已发现工具/ }))
    await waitUntil(() => headingText() === '已发现工具')
    expect(screen.getByText('尚未连接')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'Files Updated')

    // Delete server from detail -> list empty
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    const dialog = await screen.findByRole('alertdialog', { name: '删除 MCP 服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => headingText() === 'MCP 服务')
    expect(screen.getByText('尚未添加 MCP 服务')).toBeTruthy()
    await closeModalClean()

    // Stdio server with no env: credentials and tools pages show centered empty state
    servers = [makeMcpServer({ connected: true, tools: [] }, { id: 'm-empty', name: 'Empty Server', environmentVariables: [] })]
    await openModal('tools:mcp')
    await waitUntil(() => screen.getAllByRole('button', { name: /Empty Server/ }).length > 0)
    await user.click(screen.getAllByRole('button', { name: /Empty Server/ })[0]!)
    await waitUntil(() => headingText() === 'Empty Server')
    await user.click(screen.getByRole('button', { name: /凭据管理/ }))
    await waitUntil(() => headingText() === '凭据管理')
    expect(screen.getByText(/未声明环境变量/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'Empty Server')
    await user.click(screen.getByRole('button', { name: /已发现工具/ }))
    await waitUntil(() => headingText() === '已发现工具')
    expect(screen.getByText('暂无可用工具')).toBeTruthy()
    await closeModalClean()
    view.unmount()
  })

  it('backup restore refreshes app state including mcp server reload success and failure', async () => {
    const user = userEvent.setup()
    let mcpListFailOnRestore = false
    let mcpCalls = 0
    const restore = makeRestore('D:\\backup.zip')
    patchApi({
      backupPickRestorePath: async () => 'D:\\backup.zip',
      backupInspectArchive: async (path: string) => makePreview(path),
      backupRestoreConfirm: async () => restore,
      mcpServerList: async () => {
        mcpCalls += 1
        if (mcpListFailOnRestore && mcpCalls > 1) throw new Error('mcp restore failed')
        return [makeMcpServer({}, { id: 'm1', name: 'Files' })]
      },
      conversationList: async () => [],
      projectList: async () => [],
    })
    await openModal('backup')
    await waitUntil(() => screen.getByRole('region', { name: '数据与备份' }) !== null)
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await screen.findByRole('button', { name: '恢复备份…' })
    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(dialog).getByRole('button', { name: '确认恢复' }))
    await waitUntil(() => screen.queryByText('备份恢复完成') !== null)
    await waitUntil(() => mcpCalls >= 2)
    expect(store.getState().capabilitiesRevision).toBeGreaterThan(0)

    // failure path for mcp reload inside onRestored
    mcpListFailOnRestore = true
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await screen.findByRole('button', { name: '恢复备份…' })
    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog2 = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(dialog2).getByRole('button', { name: '确认恢复' }))
    await waitUntil(() => mcpCalls >= 3)
    await closeModalClean()
  })
})
  it('navigates to privacy section and falls back to refresh when pipeline update returns no overview', async () => {
    const user = userEvent.setup()
    let fetchCalls = 0
    patchApi({
      fetchOverviewGet: async () => {
        fetchCalls += 1
        return structuredClone(EMPTY_OVERVIEW)
      },
      fetchPipelineUpdate: async () => undefined as unknown as FetchOverview,
      agentToolList: async () => [],
      searchProviderList: async () => [],
      stylePackList: async () => [],
      providerList: async () => [],
      modelList: async () => [],
      projectList: async () => [],
      conversationList: async () => [],
      capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    })
    await openModal()
    await user.click(screen.getByRole('button', { name: '隐私与离线' }))
    await waitUntil(() => headingText() === '隐私与离线')
    expect(screen.getByText('严格离线模式')).toBeTruthy()
    await closeModalClean()

    await openModal('tools:web-fetch')
    await waitUntil(() => headingText() === '网页抓取')
    await waitUntil(() => screen.queryByRole('switch', { name: '启用 本地静态抓取' }) !== null)
    const before = fetchCalls
    await user.click(screen.getByRole('switch', { name: '启用 本地静态抓取' }))
    await waitUntil(() => fetchCalls > before)
  })

  it('triggers memory change callback, tools providers drill, and model providers navigation', async () => {
    const user = userEvent.setup()
    const smartCalls: Array<[unknown, unknown]> = []
    patchApi({
      memoryList: async () => [],
      smartSettings: async (session: unknown, value: unknown) => {
        smartCalls.push([session, value])
        return { enabled: value === undefined ? true : Boolean(value), privateSessions: [] }
      },
    })
    await openModal('memory')
    await waitUntil(() => screen.queryByRole('switch', { name: '开启长期记忆' }) !== null)
    await user.click(screen.getByRole('switch', { name: '开启长期记忆' }))
    await waitUntil(() => smartCalls.some(([session]) => session === null))
    await act(async () => { await new Promise((r) => setTimeout(r, 10)) })
    await closeModalClean()

    await openModal('tools')
    await waitUntil(() => headingText() === '工具与连接')
    await user.click(screen.getByRole('button', { name: /提供商配置/ }))
    await waitUntil(() => headingText() === '提供商配置')
    await closeModalClean()

    patchApi({
      searchProviderList: async () => [makeSearchProvider({ id: 'sp1', name: 'Exa' })],
      fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW),
      agentToolList: async () => [],
    })
    await openModal('tools:providers')
    await waitUntil(() => screen.queryByRole('button', { name: '管理模型厂商' }) !== null)
    await user.click(screen.getByRole('button', { name: '管理模型厂商' }))
    await waitUntil(() => headingText() === '模型厂商')
  })

})
