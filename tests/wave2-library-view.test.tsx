import { describe, expect, it, mock } from 'bun:test'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import type {
  ArtifactCopyResult,
  Conversation,
  LibraryArtifactItem,
  LibraryListQuery,
  LibraryListResult,
  LocalSearchCapability,
  LocalSearchQuery,
  LocalSearchRebuildResult,
  LocalSearchResult,
} from '@/lib/contract'
import { LibraryView } from '@/features/library/library-view'
import type { LibraryClient } from '@/features/library/library-client'
import { CopyArtifactDialog, type CopyArtifactTarget } from '@/features/library/copy-artifact-dialog'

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

function makeItem(overrides: Partial<LibraryArtifactItem> = {}): LibraryArtifactItem {
  return {
    artifactId: 'a1',
    conversationId: 'c1',
    conversationTitle: '会话一',
    projectId: 'p1',
    projectName: '项目一',
    type: 'markdown',
    title: '报告',
    currentVersionId: 'v1',
    versionCount: 1,
    updatedAt: 1_700_000_000_000,
    copiedFromArtifactId: null,
    copiedFromVersionId: null,
    ...overrides,
  }
}

function makeClient(overrides: Partial<LibraryClient> = {}): LibraryClient {
  return {
    searchCapability: mock(async (): Promise<LocalSearchCapability> => ({
      mode: 'likeFallback',
      fts5Available: false,
      trigramAvailable: false,
      note: '',
    })),
    search: mock(async (_q: LocalSearchQuery): Promise<LocalSearchResult> => ({
      mode: 'likeFallback',
      hits: [],
      totalApprox: 0,
      hasMore: false,
      durationMs: 0,
      cancelled: false,
    })),
    searchCancel: mock(async () => true),
    searchRebuild: mock(async (): Promise<LocalSearchRebuildResult> => ({
      indexedMessages: 0,
      indexedArtifacts: 0,
      durationMs: 0,
      mode: 'likeFallback',
    })),
    listArtifacts: mock(async (_q: LibraryListQuery): Promise<LibraryListResult> => ({
      items: [],
      total: 0,
      hasMore: false,
    })),
    copyArtifact: mock(async (): Promise<ArtifactCopyResult> => {
      throw new Error('not configured')
    }),
    ...overrides,
  }
}

function makeCopyResult(title = '报告副本'): ArtifactCopyResult {
  return {
    artifact: {
      id: 'copied-1',
      conversationId: 'c2',
      type: 'markdown',
      title,
      versionId: 'v-copy',
      versionNumber: 1,
      parentVersionId: null,
      source: 'assistant',
      messageId: null,
      language: null,
      content: 'hello',
      sha256: 'x',
      changeSummary: null,
      revertedFromVersionId: null,
      createdAt: 1,
    },
    copiedFromArtifactId: 'a1',
    copiedFromVersionId: 'v1',
    copiedFromConversationId: 'c1',
  }
}

function makeTarget(overrides: Partial<CopyArtifactTarget> = {}): CopyArtifactTarget {
  return {
    artifactId: 'a1',
    versionId: 'v1',
    versionNumber: 2,
    title: '报告',
    sourceConversationId: 'c1',
    sourceConversationTitle: '会话一',
    sourceProjectName: '项目一',
    ...overrides,
  }
}

describe('LibraryView', () => {
  it('loads items, opens artifacts, paginates, refreshes and copies', async () => {
    const user = userEvent.setup()
    const conversations = [makeConversation(), makeConversation({ id: 'c2', title: '会话二' })]
    let resolveFirst: ((value: LibraryListResult) => void) | undefined
    const firstResult = new Promise<LibraryListResult>((resolve) => {
      resolveFirst = resolve
    })
    const items = [
      makeItem(),
      makeItem({
        artifactId: 'a2',
        projectId: null,
        projectName: null,
        conversationId: 'c2',
        conversationTitle: '会话二',
        type: 'html',
        title: '页面',
        currentVersionId: 'v2',
      }),
    ]
    const listArtifacts = mock(async (query: LibraryListQuery): Promise<LibraryListResult> => {
      if (query.offset === 0 && listArtifacts.mock.calls.length === 1) return firstResult
      if (query.offset === 0) return { items, total: 2, hasMore: true }
      return {
        items: [makeItem({ artifactId: 'a3', title: '更多作品', type: 'chart' })],
        total: 3,
        hasMore: false,
      }
    })
    const copyArtifact = mock(async (): Promise<ArtifactCopyResult> => makeCopyResult())
    const client = makeClient({ listArtifacts, copyArtifact })
    const onOpenArtifact = mock((_c: string, _a: string, _v: string | null) => {})
    const onArtifactCopied = mock((_c: string, _a: string) => {})
    render(
      <LibraryView
        conversations={conversations}
        activeConversationId="c1"
        activeProjectId="p1"
        client={client}
        onOpenArtifact={onOpenArtifact}
        onArtifactCopied={onArtifactCopied}
      />,
    )

    expect(screen.getByText('作品库')).toBeTruthy()
    expect(screen.getByText('正在加载…')).toBeTruthy()
    expect((screen.getByRole('button', { name: /刷新/ }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      resolveFirst?.({ items, total: 2, hasMore: true })
    })
    await waitUntil(() => screen.queryByText('报告') !== null)
    expect(listArtifacts.mock.calls[0]?.[0]).toMatchObject({
      scope: 'all',
      artifactType: null,
      query: null,
      limit: 40,
      offset: 0,
    })
    expect(screen.getByText('项目一 / 会话一')).toBeTruthy()
    expect(screen.getByText('独立会话 / 会话二')).toBeTruthy()
    expect(screen.getByText('Markdown')).toBeTruthy()
    expect(screen.getByText('HTML')).toBeTruthy()

    await user.click(screen.getByText('报告').closest('button')!)
    expect(onOpenArtifact).toHaveBeenCalledWith('c1', 'a1', 'v1')

    // Open copy dialog from the second item and choose a different target conversation.
    const copyButtons = screen.getAllByRole('button', { name: /复制到会话/ })
    await user.click(copyButtons[1]!)
    const dialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    expect(within(dialog).getByText('来源：独立会话 / 会话二')).toBeTruthy()
    const select = within(dialog).getByRole('combobox')
    await user.click(select)
    const listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('会话一'))
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => copyArtifact.mock.calls.length === 1)
    await waitUntil(() => screen.queryByText('已复制「报告副本」') !== null)
    expect(copyArtifact).toHaveBeenCalledWith('a2', 'v2', 'c1')
    expect(onArtifactCopied).toHaveBeenCalledWith('c1', 'copied-1')
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(listArtifacts.mock.calls.length).toBeGreaterThanOrEqual(2)

    // Pagination append flow.
    await user.click(screen.getByRole('button', { name: '加载更多' }))
    await waitUntil(() => screen.queryByText('更多作品') !== null)
    const lastQuery = listArtifacts.mock.calls.at(-1)?.[0]
    expect(lastQuery?.offset).toBe(2)
    expect(screen.queryByRole('button', { name: '加载更多' })).toBeNull()
    expect(screen.getByText('报告')).toBeTruthy()
    expect(screen.getByText('页面')).toBeTruthy()

    // Refresh button.
    const callsBeforeRefresh = listArtifacts.mock.calls.length
    await user.click(screen.getByRole('button', { name: /刷新/ }))
    await waitUntil(() => listArtifacts.mock.calls.length > callsBeforeRefresh)
    expect(listArtifacts.mock.calls.at(-1)?.[0]).toMatchObject({ offset: 0 })
  })

  it('handles filters, scope guards, query text, type and time selects', async () => {
    const user = userEvent.setup()
    const listArtifacts = mock(async (_q: LibraryListQuery): Promise<LibraryListResult> => ({
      items: [],
      total: 0,
      hasMore: false,
    }))
    const client = makeClient({ listArtifacts })
    const onOpenArtifact = mock(() => {})
    const { rerender } = render(
      <LibraryView
        conversations={[]}
        activeConversationId={null}
        activeProjectId={null}
        client={client}
        onOpenArtifact={onOpenArtifact}
      />,
    )
    await waitUntil(() => screen.queryByText('暂无作品') !== null)
    expect(listArtifacts).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('radio', { name: '当前项目' }))
    await waitUntil(() => screen.queryByText('当前会话未归属任何项目，请切换至「全部」。') !== null)
    expect(screen.getByText('没有符合条件的作品')).toBeTruthy()
    expect(listArtifacts).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('radio', { name: '当前会话' }))
    await waitUntil(() => screen.queryByText('请先打开一个会话。') !== null)

    listArtifacts.mockRejectedValueOnce(new Error('boom'))
    await user.click(screen.getByRole('radio', { name: '全部' }))
    await waitUntil(() => screen.queryByText('boom') !== null)

    listArtifacts.mockRejectedValueOnce('raw-failure')
    fireEvent.change(screen.getByRole('searchbox', { name: '筛选作品' }), {
      target: { value: '报告' },
    })
    await waitUntil(() => screen.queryByText('加载作品库失败。') !== null)
    expect(listArtifacts.mock.calls.at(-1)?.[0].query).toBe('报告')
    const clearButton = screen.getByRole('button', { name: '清空筛选词' })
    await user.click(clearButton)
    await waitUntil(() => screen.queryByRole('button', { name: '清空筛选词' }) === null)
    expect(listArtifacts.mock.calls.at(-1)?.[0].query).toBeNull()

    // Type select.
    await user.click(screen.getByRole('combobox', { name: '作品类型' }))
    const typeList = await screen.findByRole('listbox', { name: '作品类型' })
    await user.click(within(typeList).getByRole('option', { name: '图表' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].artifactType === 'chart')

    // Time select.
    const before = Date.now()
    await user.click(screen.getByRole('combobox', { name: '更新时间' }))
    const timeList = await screen.findByRole('listbox', { name: '更新时间' })
    await user.click(within(timeList).getByRole('option', { name: '最近 7 天' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].fromMs != null)
    const captured = listArtifacts.mock.calls.at(-1)?.[0]
    expect(captured?.artifactType).toBe('chart')
    expect(captured?.fromMs).toBeLessThanOrEqual(before - 7 * 86_400_000 + 1000)
    expect(captured?.fromMs).toBeGreaterThanOrEqual(before - 7 * 86_400_000 - 1000)

    // Scope project/conversation with ids supplied.
    rerender(
      <LibraryView
        conversations={[]}
        activeConversationId="conv-9"
        activeProjectId="proj-9"
        client={client}
        onOpenArtifact={onOpenArtifact}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '当前项目' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].projectId === 'proj-9')
    await user.click(screen.getByRole('radio', { name: '当前会话' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].conversationId === 'conv-9')
  })
})

describe('CopyArtifactDialog', () => {
  it('submits with the default target, handles pending state and success', async () => {
    const user = userEvent.setup()
    const conversations = [
      makeConversation({ id: 'c1', title: '会话一' }),
      makeConversation({ id: 'c2', title: '会话二' }),
    ]
    let resolveConfirm: (() => void) | undefined
    const onConfirm = mock(
      () =>
        new Promise<void>((resolve) => {
          resolveConfirm = resolve
        }),
    )
    const onCancel = mock(() => {})
    render(
      <CopyArtifactDialog
        target={makeTarget()}
        conversations={conversations}
        defaultTargetConversationId="c2"
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )
    const dialog = screen.getByRole('dialog', { name: '复制作品到会话' })
    expect(within(dialog).getByText('来源：项目一 / 会话一')).toBeTruthy()
    expect(within(dialog).getByRole('combobox').textContent).toContain('会话二')
    expect(within(dialog).getByRole('combobox').hasAttribute('disabled')).toBe(false)

    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    expect(onConfirm).toHaveBeenCalledWith('a1', 'v1', 'c2')
    expect(within(dialog).getByRole('button', { name: '复制中…' }).hasAttribute('disabled')).toBe(true)
    expect(within(dialog).getByRole('combobox').hasAttribute('disabled')).toBe(true)
    await act(async () => {
      resolveConfirm?.()
    })
    await waitUntil(() => onCancel.mock.calls.length === 1)
  })

  it('falls back to another conversation, shows errors and recovers on retry', async () => {
    const user = userEvent.setup()
    const conversations = [
      makeConversation({ id: 'c1', title: '会话一' }),
      makeConversation({ id: 'c2', title: '会话二' }),
    ]
    const onConfirm = mock(async () => {
      throw new Error('复制出错了')
    })
    const onCancel = mock(() => {})
    const { rerender } = render(
      <CopyArtifactDialog
        target={makeTarget()}
        conversations={conversations}
        defaultTargetConversationId="missing"
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )
    const dialog = screen.getByRole('dialog', { name: '复制作品到会话' })
    expect(within(dialog).getByRole('combobox').textContent).toContain('会话二')
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => within(dialog).queryByText('复制出错了') !== null)
    expect(within(dialog).getByRole('button', { name: '复制' }).hasAttribute('disabled')).toBe(false)

    onConfirm.mockRejectedValueOnce('non-error')
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => within(dialog).queryByText('复制失败，请稍后重试。') !== null)

    // Only the source conversation exists: falls back to it.
    rerender(
      <CopyArtifactDialog
        target={makeTarget()}
        conversations={[conversations[0]!]}
        defaultTargetConversationId={null}
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )
    expect(screen.getByRole('combobox').textContent).toContain('会话一')

    // Esc closes when no select listbox is open, ignored while listbox is open.
    onCancel.mockClear()
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onCancel).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('combobox'))
    await screen.findByRole('listbox')
    onCancel.mockClear()
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onCancel).toHaveBeenCalledTimes(0)
    await waitUntil(() => screen.queryByRole('listbox') === null)
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancel).toHaveBeenCalledTimes(1)
  })

  it('disables submit when there are no conversations and keeps last target on close', async () => {
    const user = userEvent.setup()
    const onConfirm = mock(async () => {})
    const onCancel = mock(() => {})
    const { rerender } = render(
      <CopyArtifactDialog
        target={makeTarget()}
        conversations={[]}
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )
    const dialog = screen.getByRole('dialog', { name: '复制作品到会话' })
    const combo = within(dialog).getByRole('combobox')
    expect(combo.textContent).toContain('暂无可用会话')
    expect(combo.hasAttribute('disabled')).toBe(true)
    expect(within(dialog).getByRole('button', { name: '复制' }).hasAttribute('disabled')).toBe(true)
    fireEvent.submit(dialog)
    expect(onConfirm).not.toHaveBeenCalled()

    // Changing target resets the dialog state.
    onConfirm.mockRejectedValueOnce(new Error('err'))
    rerender(
      <CopyArtifactDialog
        target={makeTarget()}
        conversations={[makeConversation({ id: 'c3', title: '会话三' })]}
        defaultTargetConversationId="c3"
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )
    await user.click(screen.getByRole('button', { name: '复制' }))
    await waitUntil(() => screen.queryByText('err') !== null)
    rerender(
      <CopyArtifactDialog
        target={makeTarget({ artifactId: 'a9' })}
        conversations={[makeConversation({ id: 'c3', title: '会话三' })]}
        defaultTargetConversationId="c3"
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )
    await waitUntil(() => screen.queryByText('err') === null)
    rerender(
      <CopyArtifactDialog
        target={null}
        conversations={[makeConversation({ id: 'c3', title: '会话三' })]}
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(screen.queryByRole('dialog')).toBeNull()
  })
})
