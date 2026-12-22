import { afterEach, beforeEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Sidebar } from '@/features/sidebar/sidebar'
import { api } from '@/lib/backend'
import type {
  Conversation,
  MessagePage,
  ProjectSummary,
} from '@/lib/contract'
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

function makeProject(id: string, name: string): ProjectSummary {
  return {
    project: {
      id,
      name,
      description: '',
      icon: 'folder',
      archived: false,
      currentInstructionRevisionId: null,
      currentInstructionRevision: null,
      styleOverride: null,
      createdAt: 1,
      updatedAt: 1,
    },
    conversationCount: 0,
    artifactCount: 0,
    assetCount: 0,
  }
}

const spies: Array<{ mockRestore: () => void }> = []

beforeEach(() => {
  __setStoreApiForTest(null)
  const s = getState()
  s.conversations = []
  s.activeId = null
  s.conversationsLoaded = false
  s.loadError = null
  s.settingsOpen = false
  s.inflight = {}
  s.messages = {}
  s.projects = []
})

afterEach(() => {
  while (spies.length > 0) spies.pop()?.mockRestore()
})

function stubHydration() {
  spies.push(
    spyOn(api, 'messageListPage').mockResolvedValue({
      messages: [],
      hasOlder: false,
      hasNewer: false,
      oldestCursor: null,
      newestCursor: null,
    } satisfies MessagePage),
  )
  spies.push(spyOn(api, 'memoryProposalList').mockResolvedValue([]))
  spies.push(spyOn(api, 'taskProgressList').mockResolvedValue([]))
}

describe('Sidebar', () => {
  it('renders navigation, settings toggle, new conversation fallback and collapsed layout', async () => {
    const user = userEvent.setup()
    stubHydration()
    const createSpy = spyOn(api, 'conversationCreate').mockResolvedValue(
      makeConversation({ id: 'new-c', title: '新会话' }),
    )
    spies.push(createSpy)
    const onChangeView = mock((_v: string) => {})
    const onNewConversation = mock(() => {})
    const { rerender } = render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="search"
        onChangeView={onChangeView}
        onNewConversation={onNewConversation}
      />,
    )
    expect(screen.getByRole('navigation', { name: '工作区导航' })).toBeTruthy()
    for (const label of ['搜索', '作品库', '项目', '已归档']) {
      expect(screen.getByRole('button', { name: label })).toBeTruthy()
    }
    // Selected nav item toggles back to chat; unselected switches to that view.
    await user.click(screen.getByRole('button', { name: '搜索' }))
    expect(onChangeView).toHaveBeenLastCalledWith('chat')
    await user.click(screen.getByRole('button', { name: '作品库' }))
    expect(onChangeView).toHaveBeenLastCalledWith('library')
    await user.click(screen.getByRole('button', { name: '项目' }))
    expect(onChangeView).toHaveBeenLastCalledWith('projects')
    await user.click(screen.getByRole('button', { name: '已归档' }))
    expect(onChangeView).toHaveBeenLastCalledWith('archived')

    await user.click(screen.getByRole('button', { name: '新建会话' }))
    expect(onNewConversation).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('button', { name: '设置' }))
    expect(getState().settingsOpen).toBe(true)
    expect(screen.getByRole('button', { name: '设置' }).getAttribute('aria-expanded')).toBe('true')

    // Collapsed: labels and shortcut hints hidden.
    rerender(
      <Sidebar
        collapsed
        onToggleCollapse={() => {}}
        activeView="projects"
        onChangeView={onChangeView}
        onNewConversation={onNewConversation}
      />,
    )
    expect(screen.getByRole('navigation', { name: '工作区导航' }).textContent).toBe('')
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    expect(onNewConversation).toHaveBeenCalledTimes(2)
    rerender(
      <Sidebar
        collapsed
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={onChangeView}
      />,
    )
    // No onNewConversation prop -> fallback calls onChangeView('chat') and newConversation().
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => createSpy.mock.calls.length === 1)
    expect(onChangeView).toHaveBeenLastCalledWith('chat')
  })

  it('shows loaded-empty and loadError states only when expanded', () => {
    getState().conversationsLoaded = true
    const { rerender } = render(
      <Sidebar collapsed={false} onToggleCollapse={() => {}} />,
    )
    expect(screen.getByText('暂无会话')).toBeTruthy()
    getState().loadError = { kind: 'invalid', message: '加载失败' }
    rerender(<Sidebar collapsed onToggleCollapse={() => {}} />)
    expect(screen.queryByText('暂无会话')).toBeNull()
    expect(screen.queryByText('加载失败')).toBeNull()
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} />)
    expect(screen.getByRole('alert').textContent).toBe('加载失败')
  })

  it('groups conversations by time, renders streaming/hints, selects and renames rows', async () => {
    const user = userEvent.setup()
    stubHydration()
    const now = Date.now()
    const c1 = makeConversation({
      id: 'c1',
      title: '今天的会话',
      projectId: 'p1',
      systemPromptMode: 'append',
      systemPromptOverride: '自定义',
      updatedAt: now - 1000,
    })
    const c2 = makeConversation({
      id: 'c2',
      title: '流式会话',
      updatedAt: now - 2000,
    })
    const c3 = makeConversation({
      id: 'c3',
      title: '本周会话',
      updatedAt: now - 2 * 86_400_000,
      systemPromptMode: 'replace',
    })
    const c4 = makeConversation({
      id: 'c4',
      title: '更早会话',
      updatedAt: now - 30 * 86_400_000,
    })
    const archived = makeConversation({
      id: 'c5',
      title: '归档会话',
      archived: true,
      updatedAt: now,
    })
    const renameSpy = spyOn(api, 'conversationRename').mockImplementation(async (id, title) => ({
      ...(id === 'c1' ? c1 : c2),
      title,
    }))
    spies.push(renameSpy)
    Object.assign(getState(), {
      conversations: [c1, c2, c3, c4, archived],
      activeId: 'c2',
      inflight: {
        mid: {
          conversationId: 'c2',
          requestId: 'r1',
          cancelRequested: false,
          startedAt: now,
          firstTokenAt: null,
          estimatedTokens: 1,
          liveTps: null,
        },
      },
      projects: [makeProject('p1', '研发')],
    })
    const onChangeView = mock((_v: string) => {})
    const { rerender } = render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={onChangeView}
        projects={[makeProject('p1', '研发')]}
      />,
    )
    expect(screen.getByText('今天')).toBeTruthy()
    expect(screen.getByText('过去 7 天')).toBeTruthy()
    expect(screen.getByText('更早')).toBeTruthy()
    expect(screen.queryByText('归档会话')).toBeNull()
    const c1Button = screen.getByText('今天的会话').closest('button')!
    expect(c1Button.getAttribute('title')).toContain('项目：研发 · 已设置会话指令')
    expect(c1Button.getAttribute('aria-current')).toBeNull()
    const c2Button = screen.getByText('流式会话').closest('button')!
    expect(c2Button.getAttribute('aria-current')).toBe('page')
    expect(screen.getByLabelText('生成中')).toBeTruthy()

    // Select a row: switches to chat and updates store activeId.
    await user.click(c1Button)
    expect(onChangeView).toHaveBeenCalledWith('chat')
    await waitUntil(() => getState().activeId === 'c1')

    // Double click enters rename; Enter commits trimmed title.
    await user.dblClick(screen.getByText('今天的会话').closest('button')!)
    const input = await screen.findByRole('textbox', { name: '会话名称' })
    await user.clear(input)
    await user.type(input, '  新名字  ')
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitUntil(() => renameSpy.mock.calls.length === 1)
    expect(renameSpy).toHaveBeenCalledWith('c1', '新名字')
    await waitUntil(() => screen.queryByRole('textbox', { name: '会话名称' }) === null)

    // Escape cancels rename without API call.
    await user.dblClick(screen.getByText('本周会话').closest('button')!)
    const input2 = await screen.findByRole('textbox', { name: '会话名称' })
    fireEvent.keyDown(input2, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('textbox', { name: '会话名称' }) === null)
    expect(renameSpy).toHaveBeenCalledTimes(1)

    // Blur commits non-empty changed title; unchanged/empty titles are ignored.
    await user.dblClick(screen.getByText('本周会话').closest('button')!)
    const input3 = await screen.findByRole('textbox', { name: '会话名称' })
    fireEvent.change(input3, { target: { value: '   ' } })
    fireEvent.blur(input3)
    expect(renameSpy).toHaveBeenCalledTimes(1)
    await user.dblClick(screen.getByText('更早会话').closest('button')!)
    const input4 = await screen.findByRole('textbox', { name: '会话名称' })
    fireEvent.change(input4, { target: { value: '模糊提交' } })
    fireEvent.blur(input4)
    await waitUntil(() => renameSpy.mock.calls.length === 2)
    expect(renameSpy).toHaveBeenLastCalledWith('c4', '模糊提交')

    // Collapsed rows render icon only and selection works.
    rerender(
      <Sidebar
        collapsed
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={onChangeView}
        projects={[makeProject('p1', '研发')]}
      />,
    )
    expect(screen.queryByLabelText('更多操作')).toBeNull()
    const collapsedRow = document.querySelector('li[data-conversation-id="c2"] button')!
    await user.click(collapsedRow)
    expect(onChangeView).toHaveBeenCalledWith('chat')
  })

  it('scrolls active conversation into view via sequence triggers', async () => {
    const now = Date.now()
    const c1 = makeConversation({ id: 'c1', title: '一', updatedAt: now })
    const c2 = makeConversation({ id: 'c2', title: '二', updatedAt: now - 1000 })
    Object.assign(getState(), {
      conversations: [c1, c2],
      conversationsLoaded: true,
      activeId: 'c2',
    })
    const scrollSpy = spyOn(HTMLElement.prototype, 'scrollIntoView')
    spies.push(scrollSpy)
    const { rerender } = render(
      <Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={0} />,
    )
    const nav = screen.getByRole('navigation', { name: '会话列表' })
    nav.scrollTop = 50
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={1} />)
    await waitUntil(() => scrollSpy.mock.calls.length === 1)
    expect(scrollSpy).toHaveBeenCalledWith({ block: 'nearest' })
    // Duplicate sequence does not retrigger.
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={1} />)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(scrollSpy).toHaveBeenCalledTimes(1)

    // Active row is first -> scrolls list to top.
    getState().activeId = 'c1'
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={2} />)
    await waitUntil(() => nav.scrollTop === 0)

    // No active / unknown active waits without error.
    Object.assign(getState(), { activeId: null })
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={3} />)
    getState().activeId = 'missing'
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={4} />)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(scrollSpy).toHaveBeenCalledTimes(1)
  })

  it('action menu closes on Escape/outside and invokes rename/archive/delete', async () => {
    const user = userEvent.setup()
    stubHydration()
    const c1 = makeConversation({ id: 'c1', title: '会话一', updatedAt: 5000 })
    const c2 = makeConversation({
      id: 'c2',
      title: '流式会话',
      updatedAt: 4000,
    })
    const archiveSpy = spyOn(api, 'conversationSetArchived').mockImplementation(async (id, archived) => {
      const target = id === 'c1' ? c1 : c2
      return { ...target, archived, archivedAt: archived ? 9999 : null }
    })
    const deleteSpy = spyOn(api, 'conversationDelete').mockResolvedValue(undefined)
    spies.push(archiveSpy, deleteSpy)
    Object.assign(getState(), {
      conversations: [c1, c2],
      activeId: null,
      conversationsLoaded: true,
      inflight: {
        mid: {
          conversationId: 'c2',
          requestId: null,
          cancelRequested: false,
          startedAt: 1,
          firstTokenAt: null,
          estimatedTokens: 0,
          liveTps: null,
        },
      },
    })
    render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        onMoveConversationToProject={async () => {}}
      />,
    )
    const openMenu = async (title: string) => {
      await user.click(screen.getByRole('button', { name: `更多操作「${title}」` }))
      return screen.findByRole('menu', { name: `「${title}」更多操作` })
    }
    let menu = await openMenu('会话一')
    expect(within(menu).getByRole('menuitem', { name: '会话指令' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: /移入项目/ })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '重命名' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '归档' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '删除' })).toBeTruthy()
    // Pointer down inside keeps it open, outside closes it.
    fireEvent.pointerDown(menu)
    expect(screen.getByRole('menu', { name: '「会话一」更多操作' })).toBeTruthy()
    fireEvent.pointerDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '「会话一」更多操作' }) === null)

    menu = await openMenu('会话一')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '「会话一」更多操作' }) === null)

    // Rename opens inline input.
    menu = await openMenu('会话一')
    await user.click(within(menu).getByRole('menuitem', { name: '重命名' }))
    expect(await screen.findByRole('textbox', { name: '会话名称' })).toBeTruthy()
    fireEvent.keyDown(screen.getByRole('textbox', { name: '会话名称' }), { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('textbox', { name: '会话名称' }) === null)

    // Streaming conversation has archive disabled with explanation.
    menu = await openMenu('流式会话')
    const disabledArchive = within(menu).getByRole('menuitem', { name: '归档' })
    expect(disabledArchive.hasAttribute('disabled')).toBe(true)
    expect(disabledArchive.getAttribute('title')).toBe('正在生成回复，请先停止后再归档')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '「流式会话」更多操作' }) === null)

    // Archive c1 removes it from the active list.
    menu = await openMenu('会话一')
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => archiveSpy.mock.calls.length === 1)
    expect(archiveSpy).toHaveBeenCalledWith('c1', true)
    await waitUntil(() => screen.queryByText('会话一') === null)

    // Delete flow with confirm dialog, cancel then confirm.
    menu = await openMenu('流式会话')
    await user.click(within(menu).getByRole('menuitem', { name: '删除' }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除会话？' })
    expect(dialog.textContent).toContain('「流式会话」及其全部消息将被永久删除，无法恢复。')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(deleteSpy).not.toHaveBeenCalled()

    menu = await openMenu('流式会话')
    await user.click(within(menu).getByRole('menuitem', { name: '删除' }))
    dialog = await screen.findByRole('alertdialog', { name: '删除会话？' })
    await user.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitUntil(() => deleteSpy.mock.calls.length === 1)
    expect(deleteSpy).toHaveBeenCalledWith('c2')
    await waitUntil(() => screen.queryByText('流式会话') === null)
  })

  it('hides the move-to-project option when callback is absent', async () => {
    const user = userEvent.setup()
    getState().conversations = [makeConversation({ id: 'c1', title: '会话一' })]
    getState().conversationsLoaded = true
    render(<Sidebar collapsed={false} onToggleCollapse={() => {}} activeView="chat" />)
    await user.click(screen.getByRole('button', { name: '更多操作「会话一」' }))
    const menu = await screen.findByRole('menu', { name: '「会话一」更多操作' })
    expect(within(menu).queryByRole('menuitem', { name: /移入项目/ })).toBeNull()
  })

  it('session instruction dialog supports modes, dirty discard, save and Escape guards', async () => {
    const user = userEvent.setup()
    stubHydration()
    const c1 = makeConversation({
      id: 'c1',
      title: '会话一',
      systemPromptMode: 'append',
      systemPromptOverride: '原指令',
      updatedAt: 5000,
    })
    const c2 = makeConversation({ id: 'c2', title: '会话二', updatedAt: 4000 })
    const configureSpy = spyOn(api, 'conversationConfigure').mockImplementation(
      async (id, mode, override) => ({
        ...(id === 'c1' ? c1 : c2),
        systemPromptMode: mode,
        systemPromptOverride: override,
      }),
    )
    spies.push(configureSpy)
    Object.assign(getState(), {
      conversations: [c1, c2],
      conversationsLoaded: true,
    })
    render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
      />,
    )
    const openInstructions = async (title: string) => {
      await user.click(screen.getByRole('button', { name: `更多操作「${title}」` }))
      const menu = await screen.findByRole('menu', { name: `「${title}」更多操作` })
      await user.click(within(menu).getByRole('menuitem', { name: '会话指令' }))
      return screen.findByRole('dialog', { name: '会话指令' })
    }
    let dialog = await openInstructions('会话一')
    expect(within(dialog).getByText('会话一')).toBeTruthy()
    let modeCombo = within(dialog).getByRole('combobox')
    expect(modeCombo.textContent).toContain('补充到默认指令之后')
    let textarea = within(dialog).getByLabelText('本会话补充指令') as HTMLTextAreaElement
    expect(textarea.value).toBe('原指令')

    // Change mode to replace -> label changes and text persists.
    await user.click(modeCombo)
    let listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('自定义指令'))
    textarea = within(dialog).getByLabelText('本会话指令') as HTMLTextAreaElement
    await user.clear(textarea)
    await user.type(textarea, '替换文本')

    // Dirty cancel opens discard confirmation; keep editing stays; confirm closes.
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    let confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(screen.getByRole('dialog', { name: '会话指令' })).toBeTruthy()
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '放弃并关闭' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    // Save deferred pending state, and save responds with replace mode text.
    let resolveConfigure: ((value: Conversation) => void) | undefined
    configureSpy.mockImplementationOnce(
      () =>
        new Promise<Conversation>((resolve) => {
          resolveConfigure = resolve
        }),
    )
    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('自定义指令'))
    textarea = within(dialog).getByLabelText('本会话指令') as HTMLTextAreaElement
    fireEvent.change(textarea, { target: { value: '保存文本' } })
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    expect(within(dialog).getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    expect(configureSpy).toHaveBeenCalledWith('c1', 'replace', '保存文本')
    await act(async () => {
      resolveConfigure?.({ ...c1, systemPromptMode: 'replace', systemPromptOverride: '保存文本' })
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    // Empty mode sends empty string, escaping quotes/closing after save.
    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('不使用指令'))
    expect(within(dialog).queryByRole('textbox')).toBeNull()
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => configureSpy.mock.calls.length === 2)
    expect(configureSpy).toHaveBeenLastCalledWith('c1', 'empty', '')
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    // Inherit mode sends null; changed mode makes dialog dirty and Escape asks before discarding.
    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('listbox') === null)
    expect(screen.getByRole('dialog', { name: '会话指令' })).toBeTruthy()
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('跟随默认设置'))
    // Clean after switching to inherit? original was empty, so dirty -> Escape opens confirm.
    fireEvent.keyDown(window, { key: 'Escape' })
    confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => configureSpy.mock.calls.length === 3)
    expect(configureSpy).toHaveBeenLastCalledWith('c1', 'inherit', null)
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    // Failed save returns null and keeps dialog open, saving resets.
    configureSpy.mockRejectedValueOnce(new Error('保存失败'))
    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('不使用指令'))
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => configureSpy.mock.calls.length === 4)
    await waitUntil(() => within(dialog).getByRole('button', { name: '保存' }).hasAttribute('disabled') === false)
    expect(screen.getByRole('dialog', { name: '会话指令' })).toBeTruthy()
    // Escape with clean state after saving? dialog is still dirty; confirm then close.
    fireEvent.keyDown(window, { key: 'Escape' })
    confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '放弃并关闭' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    // Open a different conversation resets dialog mode to inherit and closes immediately on Escape.
    dialog = await openInstructions('会话二')
    expect(within(dialog).getByRole('combobox').textContent).toContain('跟随默认设置')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)
  })

  it('move-to-project dialog selects projects and handles submit, cancel and Escape', async () => {
    const user = userEvent.setup()
    stubHydration()
    const c1 = makeConversation({ id: 'c1', title: '会话一', updatedAt: 5000 })
    Object.assign(getState(), {
      conversations: [c1],
      conversationsLoaded: true,
    })
    let resolveMove: (() => void) | undefined
    const onMove = mock(
      (_cid: string, _pid: string | null) =>
        new Promise<void>((resolve) => {
          resolveMove = resolve
        }),
    )
    render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        projects={[
          makeProject('p1', '研发'),
          {
            ...makeProject('p2', '归档项目'),
            project: { ...makeProject('p2', '归档项目').project, archived: true },
          },
        ]}
        onMoveConversationToProject={onMove}
      />,
    )
    const openMove = async () => {
      await user.click(screen.getByRole('button', { name: '更多操作「会话一」' }))
      const menu = await screen.findByRole('menu', { name: '「会话一」更多操作' })
      await user.click(within(menu).getByRole('menuitem', { name: /移入项目/ }))
      return screen.findByRole('dialog', { name: '移入项目' })
    }
    let dialog = await openMove()
    expect(within(dialog).getByRole('combobox').textContent).toContain('不归属项目')
    await user.click(within(dialog).getByRole('combobox'))
    let listbox = await screen.findByRole('listbox')
    expect(within(listbox).getByText('已归档')).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('listbox') === null)
    expect(screen.getByRole('dialog', { name: '移入项目' })).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)

    dialog = await openMove()
    await user.click(within(dialog).getByRole('combobox'))
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('研发'))
    await user.click(within(dialog).getByRole('button', { name: '确定' }))
    expect(onMove).toHaveBeenCalledWith('c1', 'p1')
    expect(within(dialog).getByText('保存中…').hasAttribute('disabled')).toBe(true)
    await act(async () => {
      resolveMove?.()
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)

    dialog = await openMove()
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)

    resolveMove = undefined
    dialog = await openMove()
    await user.click(within(dialog).getByRole('button', { name: '确定' }))
    expect(onMove).toHaveBeenLastCalledWith('c1', null)
    await act(async () => {
      resolveMove?.()
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)
  })
})
