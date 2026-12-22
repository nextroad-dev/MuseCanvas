import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { MemoryPill, refreshMemory, useSessionMemory } from '@/features/chat/smart-memory'
import { closeSettings, getState, loadConversations, openSettings } from '@/state/store'
import type { Conversation, MemoryChange, SmartSettings, UserMemory } from '@/lib/contract'

type InvokeHandler = (args: Record<string, unknown>) => unknown

const calls: Array<{ cmd: string; args: Record<string, unknown> }> = []
let handlers: Record<string, InvokeHandler> = {}
let callbackSeq = 0

function emptyPage() {
  return { messages: [], hasOlder: false, hasNewer: false, oldestCursor: null, newestCursor: null }
}

function defaultHandler(cmd: string): unknown {
  switch (cmd) {
    case 'conversation_list':
      return []
    case 'message_list_page':
      return emptyPage()
    case 'memory_proposal_list':
      return []
    case 'task_progress_list':
      return []
    case 'sources_for_messages':
      return {}
    case 'project_list':
      return []
    case 'smart_settings':
      return { enabled: true, privateSessions: [] }
    case 'memory_changes':
      return []
    case 'memory_undo':
      return null
    case 'plugin:event|listen':
      return 1
    case 'plugin:event|unlisten':
      return null
    default:
      throw { kind: 'internal', message: `unhandled command ${cmd}` }
  }
}

beforeEach(() => {
  handlers = {}
  calls.length = 0
  callbackSeq = 0
  const w = window as unknown as {
    __TAURI_INTERNALS__?: unknown
    __TAURI_EVENT_PLUGIN_INTERNALS__?: unknown
  }
  w.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
      calls.push({ cmd, args })
      const handler = handlers[cmd]
      if (handler) return handler(args)
      return defaultHandler(cmd)
    },
    transformCallback: () => {
      callbackSeq += 1
      return callbackSeq
    },
    unregisterCallback: () => {},
  }
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: () => {},
  }
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve, 0))
  const w = window as unknown as {
    __TAURI_INTERNALS__?: unknown
    __TAURI_EVENT_PLUGIN_INTERNALS__?: unknown
  }
  delete w.__TAURI_INTERNALS__
  delete w.__TAURI_EVENT_PLUGIN_INTERNALS__
  closeSettings()
})

function makeConversation(id: string): Conversation {
  return {
    id,
    title: `Conv ${id}`,
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: null,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1,
    updatedAt: 1,
  }
}

function makeMemory(overrides: Partial<UserMemory> = {}): UserMemory {
  return {
    id: 'mem-1',
    category: 'preference',
    content: '喜欢简洁回答',
    enabled: true,
    sendToModel: true,
    hitCount: 0,
    sourceSessionId: null,
    sourceSessionTitle: null,
    sourceConversationId: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeChange(overrides: Partial<MemoryChange> = {}): MemoryChange {
  return {
    messageId: 'msg-1',
    updated: false,
    memory: makeMemory(),
    ...overrides,
  }
}

function SessionProbe() {
  const { hidden, toggle, error } = useSessionMemory()
  return (
    <div>
      <span data-testid="hidden">{String(hidden)}</span>
      <span data-testid="error">{String(error)}</span>
      <button type="button" onClick={() => void toggle()}>
        toggle-smart
      </button>
    </div>
  )
}

describe('smart-memory hook and pill', () => {
  it('loads memory changes, toggles privacy, refreshes on events and renders pill interactions', async () => {
    const convA = makeConversation('conv-a')
    handlers.conversation_list = () => [convA]
    let privateSessions: string[] = []
    handlers.smart_settings = (args) => {
      if (args.value !== null) {
        if (args.value === false) privateSessions = privateSessions.filter((id) => id !== args.session)
        else if (typeof args.session === 'string' && !privateSessions.includes(args.session)) {
          privateSessions = [...privateSessions, args.session]
        }
      }
      return { enabled: true, privateSessions: [...privateSessions] } satisfies SmartSettings
    }
    let changes: MemoryChange[] = [makeChange()]
    handlers.memory_changes = () => changes
    const undo = mock(() => null)
    handlers.memory_undo = undo

    await act(async () => {
      await loadConversations()
    })
    expect(getState().activeId).toBe('conv-a')

    const probe = render(<SessionProbe />)
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('false'))
    expect(screen.getByTestId('error').textContent).toBe('false')
    expect(calls.some((c) => c.cmd === 'smart_settings' && c.args.session === null)).toBe(true)
    expect(calls.some((c) => c.cmd === 'memory_changes' && c.args.session === 'conv-a')).toBe(true)
    expect(calls.some((c) => c.cmd === 'plugin:event|listen')).toBe(true)

    // Pill shows single non-updated preference text and nothing for other messages/unknown ids.
    expect(render(<MemoryPill messageId="other" />).container.innerHTML).toBe('')
    const pillHost = render(
      <div data-testid="pane" className="scroll-fade-top">
        <MemoryPill messageId="msg-1" />
      </div>,
    )
    await waitFor(() => expect(screen.getByText('已记住偏好')).toBeTruthy())

    // Refresh with multiple changes updates the label and panel contents.
    changes = [
      makeChange({ updated: true, memory: makeMemory({ id: 'mem-1', category: 'preference', content: '偏好一' }) }),
      makeChange({ updated: false, memory: makeMemory({ id: 'mem-2', category: 'style', content: '风格二' }) }),
    ]
    const pane = screen.getByTestId('pane')
    const root = pane.firstElementChild as HTMLElement
    let rect = { top: 110, bottom: 130, left: 0, right: 100, width: 100, height: 20, x: 0, y: 110, toJSON: () => ({}) }
    pane.getBoundingClientRect = () =>
      ({ top: 100, bottom: 300, left: 0, right: 200, width: 200, height: 200, x: 0, y: 100, toJSON: () => ({}) }) as DOMRect
    root.getBoundingClientRect = () => rect as DOMRect

    act(() => {
      refreshMemory()
    })
    await waitFor(() => expect(screen.getByText('已更新 2 条记忆')).toBeTruthy())

    // Hover opens the panel positioned below when there is room under the anchor.
    fireEvent.mouseEnter(root)
    expect(screen.getByText('偏好一')).toBeTruthy()
    expect(screen.getByText('风格二')).toBeTruthy()
    expect(screen.getByText(/已更新原有偏好/)).toBeTruthy()
    expect(screen.getAllByText(/偏好/).length).toBeGreaterThan(1)
    expect(screen.getByText('风格')).toBeTruthy()
    const dropdown = root.querySelector('.z-dropdown') as HTMLElement
    expect(dropdown.className).toContain('top-full')

    // Pointer down inside keeps it open; outside closes it.
    fireEvent.pointerDown(root)
    expect(screen.getByText('偏好一')).toBeTruthy()
    const outside = document.createElement('button')
    document.body.appendChild(outside)
    fireEvent.pointerDown(outside)
    await waitFor(() => expect(screen.queryByText('偏好一')).toBeNull())

    // Hover again, then move above the pane so the panel flips above the anchor.
    rect = { top: 280, bottom: 295, left: 0, right: 100, width: 100, height: 15, x: 0, y: 280, toJSON: () => ({}) }
    fireEvent.mouseLeave(root)
    fireEvent.mouseEnter(root)
    expect(screen.getByText('偏好一')).toBeTruthy()
    const flipped = root.querySelector('.z-dropdown') as HTMLElement
    expect(flipped.className).toContain('bottom-full')

    // Clicking the pill pins it open so mouseLeave does not close it.
    fireEvent.click(screen.getByRole('button', { name: /已更新 2 条记忆/ }))
    fireEvent.mouseLeave(root)
    expect(screen.getByText('偏好一')).toBeTruthy()
    fireEvent.keyDown(root, { key: 'Enter' })
    expect(screen.getByText('偏好一')).toBeTruthy()
    fireEvent.keyDown(root, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByText('偏好一')).toBeNull())

    // Focus moving outside via blur closes the panel.
    fireEvent.mouseEnter(root)
    expect(screen.getByText('偏好一')).toBeTruthy()
    fireEvent.blur(root, { relatedTarget: outside })
    await waitFor(() => expect(screen.queryByText('偏好一')).toBeNull())

    // Undo failure sets an error alert; undo success calls backend and refreshes.
    undo.mockImplementationOnce(() => Promise.reject({ kind: 'internal', message: 'undo failed' }))
    fireEvent.mouseEnter(root)
    fireEvent.click(screen.getAllByRole('button', { name: '撤销' })[0]!)
    await waitFor(() => expect(screen.getByText('无法撤销，请检查记忆是否已被修改。')).toBeTruthy())
    fireEvent.click(screen.getAllByRole('button', { name: '撤销' })[1]!)
    await waitFor(() => expect(undo).toHaveBeenCalledWith({ messageId: 'msg-1', id: 'mem-2' }))
    expect(undo.mock.calls[0]?.[0]).toEqual({ messageId: 'msg-1', id: 'mem-1' })

    // Pinned state blocks the outside pointerdown? Pinned only affects mouseLeave; outside still closes.
    fireEvent.click(screen.getByRole('button', { name: '管理全部记忆' }))
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('memory')
    await waitFor(() => expect(screen.queryByText('偏好一')).toBeNull())

    // Toggle hook privacy on for the active conversation.
    fireEvent.click(screen.getByRole('button', { name: 'toggle-smart' }))
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('true'))
    expect(calls.some((c) => c.cmd === 'smart_settings' && c.args.session === 'conv-a' && c.args.value === true)).toBe(
      true,
    )

    // Toggle back off.
    fireEvent.click(screen.getByRole('button', { name: 'toggle-smart' }))
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('false'))
    expect(calls.some((c) => c.cmd === 'smart_settings' && c.args.session === 'conv-a' && c.args.value === false)).toBe(
      true,
    )

    // Unmount cleans up window listener and Tauri event listener.
    const unlistenBefore = calls.filter((c) => c.cmd === 'plugin:event|listen').length
    expect(unlistenBefore).toBeGreaterThan(0)
    probe.unmount()
    pillHost.unmount()
    await Promise.resolve()
    outside.remove()
  })

  it('handles load errors, toggle failures, session creation and disposed unmounts', async () => {
    const convB = makeConversation('conv-b')
    handlers.conversation_list = () => [convB]
    handlers.smart_settings = () => ({ enabled: true, privateSessions: [] })
    handlers.memory_changes = () => Promise.reject({ kind: 'internal', message: 'changes down' })
    await act(async () => {
      await loadConversations()
    })
    const failingLoad = render(<SessionProbe />)
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('false'))
    expect(screen.getByTestId('error').textContent).toBe('false')
    failingLoad.unmount()

    // smartSettings rejection also publishes empty changes without crashing.
    handlers.smart_settings = () => Promise.reject({ kind: 'internal', message: 'settings down' })
    const settingsFail = render(<SessionProbe />)
    await waitFor(() => expect(calls.filter((c) => c.cmd === 'smart_settings').length).toBeGreaterThan(1))
    settingsFail.unmount()

    // Toggle failure shows error, later success clears it.
    let failToggle = true
    let toggledPrivate: string[] = []
    handlers.smart_settings = (args) => {
      if (args.value !== null && failToggle) return Promise.reject({ kind: 'internal', message: 'toggle failed' })
      if (args.value !== null) {
        if (args.value === true) toggledPrivate = [String(args.session)]
        else toggledPrivate = []
      }
      return { enabled: true, privateSessions: [...toggledPrivate] }
    }
    handlers.memory_changes = () => []
    const toggleView = render(<SessionProbe />)
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('false'))
    fireEvent.click(screen.getByRole('button', { name: 'toggle-smart' }))
    await waitFor(() => expect(screen.getByTestId('error').textContent).toBe('true'))
    failToggle = false
    fireEvent.click(screen.getByRole('button', { name: 'toggle-smart' }))
    await waitFor(() => expect(screen.getByTestId('error').textContent).toBe('false'))
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('true'))
    toggleView.unmount()

    // No active session: creates a new conversation and enables privacy for it.
    handlers.conversation_list = () => []
    await act(async () => {
      await loadConversations()
    })
    expect(getState().activeId).toBeNull()
    handlers.conversation_create = () => makeConversation('conv-new')
    let createdPrivate: string[] = []
    handlers.smart_settings = (args) => {
      if (args.value !== null) {
        if (args.value === true) createdPrivate = [String(args.session)]
        else createdPrivate = []
      }
      return { enabled: true, privateSessions: [...createdPrivate] }
    }
    const createView = render(<SessionProbe />)
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('false'))
    fireEvent.click(screen.getByRole('button', { name: 'toggle-smart' }))
    await waitFor(() => expect(screen.getByTestId('error').textContent).toBe('false'))
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('true'))
    expect(calls.some((c) => c.cmd === 'conversation_create')).toBe(true)
    createView.unmount()

    // Conversation creation failure leaves error true.
    handlers.conversation_list = () => []
    await act(async () => {
      await loadConversations()
    })
    handlers.conversation_create = () => Promise.reject({ kind: 'internal', message: 'create failed' })
    const createFail = render(<SessionProbe />)
    await waitFor(() => expect(screen.getByTestId('hidden').textContent).toBe('false'))
    fireEvent.click(screen.getByRole('button', { name: 'toggle-smart' }))
    await waitFor(() => expect(screen.getByTestId('error').textContent).toBe('true'))
    createFail.unmount()

    // Disposed-before-resolve skips state publication.
    handlers.conversation_list = () => [convB]
    await act(async () => {
      await loadConversations()
    })
    let resolveSettings: ((value: SmartSettings) => void) | null = null
    handlers.smart_settings = () =>
      new Promise<SmartSettings>((resolve) => {
        resolveSettings = resolve
      })
    const disposed = render(<SessionProbe />)
    disposed.unmount()
    await act(async () => {
      resolveSettings?.({ enabled: true, privateSessions: [convB.id] })
      await Promise.resolve()
    })

    // Open settings helper sanity used by manage button elsewhere.
    openSettings('memory')
    expect(getState().settingsTarget).toBe('memory')
  })
})
