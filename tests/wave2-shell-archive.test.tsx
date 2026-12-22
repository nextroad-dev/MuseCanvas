import { describe, expect, it, mock } from 'bun:test'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import type { Conversation, ProjectSummary } from '@/lib/contract'
import { ArchivedView } from '@/features/archive/archived-view'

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

function makeProjectSummary(id: string, name: string): ProjectSummary {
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

describe('ArchivedView', () => {
  it('renders empty state with no search input', () => {
    render(
      <ArchivedView
        conversations={[makeConversation({ archived: false })]}
        projects={[]}
        onOpenConversation={() => {}}
        onUnarchive={async () => {}}
        onDelete={async () => {}}
      />,
    )
    expect(screen.getByRole('heading', { name: '已归档' })).toBeTruthy()
    expect(screen.getByText('暂无已归档会话')).toBeTruthy()
    expect(screen.getByText(/在左侧会话菜单中选择「归档」/)).toBeTruthy()
    expect(screen.queryByRole('searchbox')).toBeNull()
  })

  it('sorts archived conversations, filters by title/project and opens a conversation', async () => {
    const user = userEvent.setup()
    const onOpenConversation = mock((_id: string) => {})
    const conversations = [
      makeConversation({ id: 'active', title: '活跃会话' }),
      makeConversation({
        id: 'a',
        title: 'Design Review',
        archived: true,
        projectId: 'p1',
        archivedAt: 3000,
        updatedAt: 1000,
      }),
      makeConversation({
        id: 'b',
        title: '项目讨论',
        archived: true,
        projectId: 'p1',
        archivedAt: null,
        updatedAt: 4000,
      }),
      makeConversation({
        id: 'c',
        title: '旧会话',
        archived: true,
        projectId: 'missing',
        archivedAt: 5000,
        updatedAt: 2000,
      }),
    ]
    const projects = [makeProjectSummary('p1', '研发')]
    render(
      <ArchivedView
        conversations={conversations}
        projects={projects}
        onOpenConversation={onOpenConversation}
        onUnarchive={async () => {}}
        onDelete={async () => {}}
      />,
    )

    const items = screen.getAllByRole('listitem')
    expect(items.length).toBe(3)
    expect(items[0]!.textContent).toContain('旧会话')
    expect(items[1]!.textContent).toContain('项目讨论')
    expect(items[2]!.textContent).toContain('Design Review')
    expect(screen.getByText('3')).toBeTruthy()
    expect(items[1]!.textContent).toContain('研发')
    expect(items[1]!.textContent).toContain('归档于 ')
    expect(items[0]!.textContent).not.toContain('研发')

    await user.click(screen.getByText('Design Review').closest('button')!)
    expect(onOpenConversation).toHaveBeenCalledWith('a')

    const search = screen.getByRole('searchbox', { name: '筛选已归档会话' })
    fireEvent.change(search, { target: { value: '  研发  ' } })
    await waitUntil(() => screen.getAllByRole('listitem').length === 2)
    expect(screen.getByText('Design Review')).toBeTruthy()
    expect(screen.getByText('项目讨论')).toBeTruthy()
    expect(screen.queryByText('旧会话')).toBeNull()

    fireEvent.change(search, { target: { value: 'DESIGN' } })
    await waitUntil(() => screen.getAllByRole('listitem').length === 1)
    expect(screen.getByText('Design Review')).toBeTruthy()

    fireEvent.change(search, { target: { value: '不存在' } })
    await waitUntil(() => screen.queryByText('没有匹配的已归档会话') !== null)
    expect(screen.getByText(/尝试换个关键词/)).toBeTruthy()
    expect(screen.queryByRole('listitem')).toBeNull()

    await user.click(screen.getByRole('button', { name: '清空筛选' }))
    await waitUntil(() => screen.getAllByRole('listitem').length === 3)
    expect(screen.getByText('旧会话')).toBeTruthy()
    expect((screen.getByRole('searchbox', { name: '筛选已归档会话' }) as HTMLInputElement).value).toBe('')
  })

  it('unarchives with busy guard and status note', async () => {
    const user = userEvent.setup()
    const pending: Array<() => void> = []
    const onUnarchive = mock(
      (_id: string) =>
        new Promise<void>((resolve) => {
          pending.push(resolve)
        }),
    )
    const conversations = [
      makeConversation({ id: 'a', title: '会话A', archived: true, archivedAt: 3000 }),
      makeConversation({ id: 'b', title: '会话B', archived: true, archivedAt: 2000 }),
    ]
    render(
      <ArchivedView
        conversations={conversations}
        projects={[]}
        onOpenConversation={() => {}}
        onUnarchive={onUnarchive}
        onDelete={async () => {}}
      />,
    )
    const unarchiveButtons = screen.getAllByRole('button', { name: '取消归档' })
    await user.click(unarchiveButtons[0]!)
    expect(onUnarchive).toHaveBeenCalledWith('a')
    expect(unarchiveButtons[0]!.hasAttribute('disabled')).toBe(true)
    // Second row's click is guarded while another row is busy.
    expect(unarchiveButtons[1]!.hasAttribute('disabled')).toBe(false)
    await user.click(unarchiveButtons[1]!)
    expect(onUnarchive).toHaveBeenCalledTimes(1)
    await act(async () => {
      pending[0]!()
    })
    await waitUntil(() => screen.queryByText('已取消归档「会话A」') !== null)
    expect(unarchiveButtons[0]!.hasAttribute('disabled')).toBe(false)
    await user.click(unarchiveButtons[1]!)
    expect(onUnarchive).toHaveBeenLastCalledWith('b')
    await act(async () => {
      pending[1]!()
    })
    await waitUntil(() => screen.queryByText('已取消归档「会话B」') !== null)
  })

  it('confirms deletion with busy state', async () => {
    const user = userEvent.setup()
    let resolveDelete: (() => void) | undefined
    const onDelete = mock(
      (_id: string) =>
        new Promise<void>((resolve) => {
          resolveDelete = resolve
        }),
    )
    render(
      <ArchivedView
        conversations={[
          makeConversation({ id: 'a', title: '待删除', archived: true, archivedAt: 3000 }),
        ]}
        projects={[]}
        onOpenConversation={() => {}}
        onUnarchive={async () => {}}
        onDelete={onDelete}
      />,
    )
    const deleteButton = screen.getByRole('button', { name: '删除已归档会话「待删除」' })
    await user.click(deleteButton)
    let dialog = await screen.findByRole('alertdialog', { name: '删除已归档会话？' })
    expect(dialog.textContent).toContain('「待删除」及其全部消息与作品将被永久删除，无法恢复。')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(onDelete).not.toHaveBeenCalled()

    await user.click(deleteButton)
    dialog = await screen.findByRole('alertdialog', { name: '删除已归档会话？' })
    await user.click(within(dialog).getByRole('button', { name: '删除' }))
    expect(onDelete).toHaveBeenCalledWith('a')
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(deleteButton.hasAttribute('disabled')).toBe(true)
    await act(async () => {
      resolveDelete?.()
    })
    await waitUntil(() => !deleteButton.hasAttribute('disabled'))
  })
})
