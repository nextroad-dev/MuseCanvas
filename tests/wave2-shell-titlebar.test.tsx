import { afterEach, beforeEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Titlebar, WindowCaptionControls, BrandMark } from '@/components/layout/titlebar'
import { api } from '@/lib/backend'
import type { Conversation, SmartSettings } from '@/lib/contract'
import { __setStoreApiForTest, getState } from '@/state/store'

async function waitUntil(check: () => boolean, timeout = 6000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
}

function makeConversation(overrides: Partial<Conversation> = {}): Conversation {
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

const spies: Array<{ mockRestore: () => void }> = []
let smartSettingsSpy: ReturnType<typeof spyOn<typeof api, 'smartSettings'>>

function setTauriFake(options: { maximized?: () => boolean; listenPromise?: () => Promise<number> } = {}) {
  const calls: Array<{ cmd: string; args: Record<string, unknown> | undefined }> = []
  const callbacks = new Map<number, (payload: unknown) => void>()
  const unregistered: number[] = []
  let callbackId = 0
  const internals = {
    metadata: { currentWindow: { label: 'main' } },
    invoke: mock(async (cmd: string, args?: Record<string, unknown>) => {
      calls.push({ cmd, args })
      if (cmd === 'plugin:window|is_maximized') return options.maximized ? options.maximized() : false
      if (cmd === 'plugin:event|listen') {
        if (options.listenPromise) return options.listenPromise()
        return 42
      }
      return null
    }),
    transformCallback: mock((cb: (payload: unknown) => void) => {
      const id = ++callbackId
      callbacks.set(id, cb)
      return id
    }),
    unregisterCallback: mock((id: number) => {
      unregistered.push(id)
      callbacks.delete(id)
    }),
  }
  ;(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = internals
  return { calls, callbacks, internals, unregistered }
}

function clearTauriFake() {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
}

// Keep event unregister hook available even after test teardown so late async
// unlisten callbacks do not throw.
;(window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ ??= {
  unregisterListener: () => {},
}

beforeEach(() => {
  __setStoreApiForTest(null)
  clearTauriFake()
  setTauriFake()
  const s = getState()
  s.activeId = null
  s.conversations = []
  s.settingsOpen = false
  smartSettingsSpy = spyOn(api, 'smartSettings').mockResolvedValue({
    enabled: true,
    privateSessions: [],
  } satisfies SmartSettings)
  spies.push(smartSettingsSpy)
  spies.push(spyOn(api, 'memoryChanges').mockResolvedValue([]))
})

afterEach(async () => {
  cleanup()
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0))
  })
  clearTauriFake()
  while (spies.length > 0) spies.pop()?.mockRestore()
})

describe('Titlebar', () => {
  it('renders brand, collapse toggle, title, archived badge and no menu by default', async () => {
    const user = userEvent.setup()
    const onToggleCollapse = mock(() => {})
    const { rerender } = render(
      <Titlebar
        collapsed={false}
        onToggleCollapse={onToggleCollapse}
        title=""
        showConversationMenu
        conversationArchived
      />,
    )
    const mark = document.querySelector('img[src="/favicon.png"]')
    expect(mark).not.toBeNull()
    expect(screen.getByText('MuseCanvas')).toBeTruthy()
    expect(screen.getByRole('button', { name: '折叠边栏' })).toBeTruthy()
    expect(document.querySelector('span[title=""]')).toBeNull()
    expect(screen.getByText('已归档')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '会话菜单' })).toBeNull()
    await user.click(screen.getByRole('button', { name: '折叠边栏' }))
    expect(onToggleCollapse).toHaveBeenCalledTimes(1)

    rerender(
      <Titlebar
        collapsed
        onToggleCollapse={onToggleCollapse}
        title="会话标题"
        backgroundStreamingCount={2}
      />,
    )
    expect(screen.getByRole('button', { name: '展开边栏' })).toBeTruthy()
    expect(screen.getByText('会话标题').getAttribute('title')).toBe('会话标题')
    expect(screen.queryByText('已归档')).toBeNull()
    const status = screen.getByRole('status')
    expect(status.textContent).toContain('后台生成中 (2)')

    rerender(
      <Titlebar collapsed={false} onToggleCollapse={onToggleCollapse} title="会话标题" backgroundStreamingCount={1} />,
    )
    expect(screen.getByRole('status').textContent).toContain('后台生成中')
    expect(screen.getByRole('status').textContent).not.toContain('(')
    rerender(
      <Titlebar collapsed={false} onToggleCollapse={onToggleCollapse} title="会话标题" backgroundStreamingCount={0} />,
    )
    expect(screen.queryByRole('status')).toBeNull()
    // BrandMark renders standalone with custom class.
    const brand = render(<BrandMark className="custom" />)
    expect(brand.container.querySelector('img')?.getAttribute('class')).toContain('custom')
  })

  it('opens conversation menu, toggles privacy, opens workspace and closes via outside/Escape', async () => {
    const user = userEvent.setup()
    getState().activeId = 'c1'
    getState().conversations = [makeConversation()]
    const onOpenWorkspace = mock(() => {})
    const { rerender } = render(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="会话标题"
        showConversationMenu
        artifactCount={3}
        onOpenWorkspace={onOpenWorkspace}
        hasUnreadArtifactUpdate
        panelOpen={false}
      />,
    )
    expect(screen.getByLabelText('作品有新更新')).toBeTruthy()
    rerender(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="会话标题"
        showConversationMenu
        artifactCount={0}
        onOpenWorkspace={onOpenWorkspace}
        hasUnreadArtifactUpdate
        panelOpen
      />,
    )
    expect(screen.queryByLabelText('作品有新更新')).toBeNull()
    const trigger = screen.getByRole('button', { name: '会话菜单' })
    await user.click(trigger)
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    const menu = await screen.findByRole('menu', { name: '会话菜单' })
    const privacyItem = screen.getByRole('menuitemcheckbox')
    expect(privacyItem.getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByText('0')).toBeNull()
    await user.click(screen.getByRole('menuitem', { name: /作品/ }))
    expect(onOpenWorkspace).toHaveBeenCalledTimes(1)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)

    // With artifact count > 0 shows badge.
    rerender(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="会话标题"
        showConversationMenu
        artifactCount={5}
        onOpenWorkspace={onOpenWorkspace}
      />,
    )
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    expect(screen.getByRole('menuitem', { name: /作品\s*5/ })).toBeTruthy()
    // Outside mousedown closes.
    fireEvent.mouseDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)
    // Escape closes and returns focus to trigger.
    const trigger2 = screen.getByRole('button', { name: '会话菜单' })
    await user.click(trigger2)
    await screen.findByRole('menu', { name: '会话菜单' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)
    expect(document.activeElement).toBe(trigger2)

    // Toggle privacy on: smartSettings called with session and true, hidden badge appears.
    let privateSessions: string[] = []
    smartSettingsSpy.mockImplementation(async (session, value) => {
      if (value === true) {
        privateSessions = [...new Set([...(session ? [session] : []), ...privateSessions])]
      }
      return { enabled: true, privateSessions }
    })
    await user.click(trigger2)
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => screen.queryByLabelText('无痕会话') !== null)
    expect(smartSettingsSpy).toHaveBeenCalledWith('c1', true)
    // Toggle failure surfaces error alert.
    await waitFor(() => expect(screen.getByRole('menuitemcheckbox')).toBeTruthy())
    smartSettingsSpy.mockRejectedValueOnce(new Error('fail'))
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => screen.queryByText('无痕设置未能保存，请重试') !== null)
  })

  it('creates a conversation when toggling privacy with no active session and handles failure', async () => {
    const user = userEvent.setup()
    smartSettingsSpy.mockImplementation(async (_session, value) => ({
      enabled: true,
      privateSessions: value ? ['new-conv'] : [],
    }))
    const createSpy = spyOn(api, 'conversationCreate').mockResolvedValue(
      makeConversation({ id: 'new-conv' }),
    )
    spies.push(createSpy)
    getState().activeId = null
    render(
      <Titlebar collapsed={false} onToggleCollapse={() => {}} title="t" showConversationMenu onOpenWorkspace={() => {}} />,
    )
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => smartSettingsSpy.mock.calls.some((c) => c[0] === 'new-conv' && c[1] === true))
    expect(createSpy).toHaveBeenCalledTimes(1)
  })

  it('shows privacy failure when conversation creation fails and no active session', async () => {
    const user = userEvent.setup()
    getState().activeId = null
    const createSpy = spyOn(api, 'conversationCreate').mockRejectedValue(new Error('nope'))
    spies.push(createSpy)
    render(
      <Titlebar collapsed={false} onToggleCollapse={() => {}} title="t" showConversationMenu onOpenWorkspace={() => {}} />,
    )
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(screen.getByRole('menuitemcheckbox'))
    await waitUntil(() => screen.queryByText('无痕设置未能保存，请重试') !== null)
    expect(smartSettingsSpy.mock.calls.every((c) => c[1] === undefined)).toBe(true)
  })

  it('renders archive menu item states and invokes callback', async () => {
    const user = userEvent.setup()
    const onToggleArchive = mock(() => {})
    const { rerender } = render(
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
    const archivedItem = screen.getByRole('menuitem', { name: '归档会话' })
    expect(archivedItem.hasAttribute('disabled')).toBe(true)
    expect(archivedItem.getAttribute('title')).toBe('正在生成回复，请先停止后再归档')
    await user.click(archivedItem)
    expect(onToggleArchive).not.toHaveBeenCalled()

    rerender(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="t"
        showConversationMenu
        onOpenWorkspace={() => {}}
        conversationArchived={false}
        conversationStreaming={false}
        onToggleArchive={onToggleArchive}
      />,
    )
    const archiveReady = await screen.findByRole('menuitem', { name: '归档会话' })
    expect(archiveReady.hasAttribute('disabled')).toBe(false)
    expect(archiveReady.getAttribute('title')).toBe('收纳到已归档视图')
    await user.click(archiveReady)
    expect(onToggleArchive).toHaveBeenCalledTimes(1)
    await waitUntil(() => screen.queryByRole('menu', { name: '会话菜单' }) === null)

    rerender(
      <Titlebar
        collapsed={false}
        onToggleCollapse={() => {}}
        title="t"
        showConversationMenu
        onOpenWorkspace={() => {}}
        conversationArchived
        conversationStreaming
        onToggleArchive={onToggleArchive}
      />,
    )
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    await screen.findByRole('menu', { name: '会话菜单' })
    const unarchiveItem = screen.getByRole('menuitem', { name: '取消归档' })
    expect(unarchiveItem.hasAttribute('disabled')).toBe(false)
    expect(unarchiveItem.getAttribute('title')).toBe('恢复到活跃会话列表')
    await user.click(unarchiveItem)
    expect(onToggleArchive).toHaveBeenCalledTimes(2)
  })
})

describe('WindowCaptionControls', () => {
  it('renders nothing outside Tauri', () => {
    clearTauriFake()
    const { container } = render(<WindowCaptionControls />)
    expect(container.innerHTML).toBe('')
  })

  it('wires minimize, maximize toggle, close and resize synchronization', async () => {
    const user = userEvent.setup()
    let maximized = false
    const fake = setTauriFake({ maximized: () => maximized })
    render(<WindowCaptionControls className="caps" />)
    await waitUntil(() => screen.queryByRole('button', { name: '最小化' }) !== null)
    await waitUntil(() =>
      fake.calls.some((c) => c.cmd === 'plugin:window|is_maximized'),
    )
    const maxButton = screen.getByRole('button', { name: '最大化' })
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '最小化' }))
    expect(fake.calls.some((c) => c.cmd === 'plugin:window|minimize')).toBe(true)
    await user.click(maxButton)
    expect(fake.calls.some((c) => c.cmd === 'plugin:window|toggle_maximize')).toBe(true)
    await user.click(screen.getByRole('button', { name: '关闭窗口' }))
    expect(fake.calls.some((c) => c.cmd === 'plugin:window|close')).toBe(true)

    // Trigger resize listener callback: calling twice within one frame coalesces.
    const resizeEntry = fake.internals.transformCallback.mock.calls.length > 0
      ? fake.callbacks.entries().next().value
      : undefined
    expect(resizeEntry).toBeDefined()
    const [, resizeCb] = resizeEntry!
    const beforeMaxCalls = fake.calls.filter((c) => c.cmd === 'plugin:window|is_maximized').length
    act(() => {
      resizeCb({ event: 'tauri://resize', id: 42, payload: { width: 800, height: 600 } })
      resizeCb({ event: 'tauri://resize', id: 42, payload: { width: 800, height: 600 } })
    })
    await waitUntil(
      () => fake.calls.filter((c) => c.cmd === 'plugin:window|is_maximized').length > beforeMaxCalls,
    )
    const afterFirst = fake.calls.filter((c) => c.cmd === 'plugin:window|is_maximized').length
    expect(afterFirst).toBe(beforeMaxCalls + 1)

    // Resize when still not maximized keeps same state.
    maximized = true
    act(() => {
      resizeCb({ event: 'tauri://resize', id: 42, payload: { width: 900, height: 700 } })
    })
    await waitUntil(() => screen.queryByRole('button', { name: '还原窗口' }) !== null)
    expect(screen.getByRole('button', { name: '还原窗口' }).getAttribute('title')).toBe('还原窗口')
  })

  it('cancels pending resize animation frame and handles unlisten before/after resolve', async () => {
    // Case 1: unmount with pending rAF cancels it and calls unlisten function.
    const fake = setTauriFake()
    const { unmount } = render(<WindowCaptionControls />)
    await waitUntil(() => fake.calls.some((c) => c.cmd === 'plugin:window|is_maximized'))
    const [, resizeCb] = fake.callbacks.entries().next().value!
    // schedule rAF then unmount before it fires
    act(() => {
      resizeCb({ event: 'tauri://resize', id: 42, payload: { width: 1, height: 1 } })
    })
    unmount()
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(fake.calls.filter((c) => c.cmd === 'plugin:window|is_maximized').length).toBe(1)

    // Case 2: unmount before onResized promise resolves -> resolves fn called immediately.
    clearTauriFake()
    let resolveListen: ((id: number) => void) | undefined
    const fake2 = setTauriFake({
      listenPromise: () =>
        new Promise<number>((resolve) => {
          resolveListen = resolve
        }),
    })
    const second = render(<WindowCaptionControls />)
    await waitUntil(() => fake2.calls.some((c) => c.cmd === 'plugin:event|listen'))
    second.unmount()
    await act(async () => {
      resolveListen?.(99)
    })
    await waitUntil(() => fake2.calls.some((c) => c.cmd === 'plugin:event|unlisten'))
  })
})
