import { describe, expect, it, mock } from 'bun:test'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import type {
  ArtifactCopyResult,
  Conversation,
  LibraryListQuery,
  LibraryListResult,
  LocalSearchCapability,
  LocalSearchHit,
  LocalSearchQuery,
  LocalSearchRebuildResult,
  LocalSearchResult,
} from '@/lib/contract'
import { SearchView } from '@/features/library/search-view'
import type { LibraryClient } from '@/features/library/library-client'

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

function makeHit(overrides: Partial<LocalSearchHit> = {}): LocalSearchHit {
  return {
    docId: 'doc-1',
    entityKind: 'message',
    entityId: 'msg-1',
    conversationId: 'c1',
    conversationTitle: '项目讨论',
    projectId: null,
    projectName: null,
    versionId: null,
    versionNumber: null,
    isCurrentVersion: true,
    artifactType: null,
    title: '项目讨论',
    snippet: '默认内容',
    timestamp: 1_700_000_000_000,
    ...overrides,
  }
}

function makeResult(overrides: Partial<LocalSearchResult> = {}): LocalSearchResult {
  return {
    mode: 'likeFallback',
    hits: [],
    totalApprox: 0,
    hasMore: false,
    durationMs: 1,
    cancelled: false,
    ...overrides,
  }
}

function makeCopyResult(title = '复制后的作品'): ArtifactCopyResult {
  return {
    artifact: {
      id: 'copy-id',
      conversationId: 'c2',
      type: 'markdown',
      title,
      versionId: 'v-copy',
      versionNumber: 1,
      parentVersionId: null,
      source: 'assistant',
      messageId: null,
      language: null,
      content: 'x',
      sha256: 'abc',
      changeSummary: null,
      revertedFromVersionId: null,
      createdAt: 1,
    },
    copiedFromArtifactId: 'art-1',
    copiedFromVersionId: 'v1',
    copiedFromConversationId: 'c1',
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
    search: mock(async (_q: LocalSearchQuery): Promise<LocalSearchResult> => makeResult()),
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
    copyArtifact: mock(async (): Promise<ArtifactCopyResult> => makeCopyResult()),
    ...overrides,
  }
}

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
  reject: (reason?: unknown) => void
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

describe('SearchView', () => {
  it('renders grouped hits, jumps, copies and paginates', async () => {
    const user = userEvent.setup()
    const conversations = [makeConversation({ id: 'c1', title: '项目讨论' }), makeConversation({ id: 'c2', title: '独立讨论' })]
    const first = deferred<LocalSearchResult>()
    const second = deferred<LocalSearchResult>()
    const search = mock((_q: LocalSearchQuery): Promise<LocalSearchResult> => {
      if (search.mock.calls.length === 1) return first.promise
      return second.promise
    })
    const copyArtifact = mock(async (): Promise<ArtifactCopyResult> => makeCopyResult())
    const client = makeClient({ search, copyArtifact })
    const onJumpToMessage = mock((_c: string, _m: string) => {})
    const onJumpToArtifact = mock((_c: string, _a: string, _v: string | null) => {})
    const onArtifactCopied = mock((_c: string, _a: string) => {})
    render(
      <SearchView
        conversations={conversations}
        activeConversationId="c2"
        activeProjectId="p1"
        client={client}
        onJumpToMessage={onJumpToMessage}
        onJumpToArtifact={onJumpToArtifact}
        onArtifactCopied={onArtifactCopied}
      />,
    )

    expect(screen.getByText('正在搜索…')).toBeTruthy()
    expect(search.mock.calls[0]?.[0]).toMatchObject({
      query: '',
      scope: 'all',
      projectId: null,
      conversationId: null,
      entityKind: 'all',
      artifactType: null,
      includeHistoricalVersions: false,
      limit: 25,
      offset: 0,
    })
    expect(search.mock.calls[0]?.[0].searchId).toMatch(/^search-/)

    const hits: LocalSearchHit[] = [
      makeHit({
        docId: 'doc-a1',
        entityKind: 'artifact',
        entityId: 'art-1',
        conversationId: 'c1',
        conversationTitle: '项目讨论',
        projectName: '研发',
        versionId: 'v1',
        versionNumber: 2,
        artifactType: 'composition',
        title: '路线图 设计',
        snippet: '{"title":"路线图设计","subtitle":"概览"}',
      }),
      makeHit({
        docId: 'doc-a2',
        entityKind: 'artifact',
        entityId: 'art-2',
        conversationId: 'c2',
        conversationTitle: '独立讨论',
        projectName: null,
        versionId: null,
        versionNumber: null,
        artifactType: null,
        title: '无类型作品',
        snippet: '',
        timestamp: 1_700_000_100_000,
      }),
      makeHit({
        docId: 'doc-m1',
        entityId: 'msg-1',
        conversationId: 'c1',
        conversationTitle: '项目讨论',
        projectName: '研发',
        snippet: '单条命中消息',
        timestamp: 1_700_000_200_000,
      }),
      makeHit({
        docId: 'doc-m2',
        entityId: 'msg-2',
        conversationId: 'c2',
        conversationTitle: '独立讨论',
        projectName: null,
        snippet: '第一条命中消息',
        timestamp: 1_700_000_300_000,
      }),
      makeHit({
        docId: 'doc-m3',
        entityId: 'msg-3',
        conversationId: 'c2',
        conversationTitle: '独立讨论',
        projectName: null,
        snippet: '',
        timestamp: 1_700_000_400_000,
      }),
      makeHit({
        docId: 'doc-m4',
        entityId: 'msg-4',
        conversationId: 'c3',
        conversationTitle: '空摘要会话',
        projectName: null,
        snippet: '{"id":"01a2932a-7b3c-7000-8000-000000000001"}',
        timestamp: 1_700_000_450_000,
      }),
    ]
    await act(async () => {
      first.resolve(makeResult({ hits, hasMore: true, totalApprox: 6 }))
    })
    await waitUntil(() => screen.queryByText('路线图 设计') !== null)

    expect(screen.getByText('组合页面')).toBeTruthy()
    expect(screen.getByText('作品')).toBeTruthy()
    expect(screen.getByText('路线图设计 · 概览')).toBeTruthy()
    expect(screen.getByText('研发 / 项目讨论 · v2')).toBeTruthy()
    expect(screen.getByText('独立会话 / 独立讨论')).toBeTruthy()
    expect(screen.getByText('单条命中消息')).toBeTruthy()
    expect(screen.getByText('空摘要会话')).toBeTruthy()
    expect(screen.getByText('2 条命中')).toBeTruthy()
    expect(screen.getAllByText('独立会话').length).toBeGreaterThan(0)
    await user.click(screen.getByText('空摘要会话').closest('button')!)
    expect(onJumpToMessage).toHaveBeenLastCalledWith('c3', 'msg-4')

    await user.click(screen.getByText('路线图 设计').closest('button')!)
    expect(onJumpToArtifact).toHaveBeenCalledWith('c1', 'art-1', 'v1')
    await user.click(screen.getByText('无类型作品').closest('button')!)
    expect(onJumpToArtifact).toHaveBeenLastCalledWith('c2', 'art-2', null)
    await user.click(screen.getByText('单条命中消息').closest('button')!)
    expect(onJumpToMessage).toHaveBeenCalledWith('c1', 'msg-1')
    await user.click(screen.getByText('第一条命中消息').closest('button')!)
    expect(onJumpToMessage).toHaveBeenLastCalledWith('c2', 'msg-2')
    await user.click(screen.getByText('查看命中消息').closest('button')!)
    expect(onJumpToMessage).toHaveBeenLastCalledWith('c2', 'msg-3')

    // Copy from an artifact result.
    const copyButtons = screen.getAllByRole('button', { name: /复制/ })
    expect(copyButtons.length).toBe(2)
    await user.click(copyButtons[0]!)
    const dialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => screen.queryByText('已复制「复制后的作品」') !== null)
    expect(copyArtifact).toHaveBeenCalledWith('art-1', 'v1', 'c2')
    expect(onArtifactCopied).toHaveBeenCalledWith('c2', 'copy-id')
    await waitUntil(() => screen.queryByRole('dialog') === null)

    // Load more appends offset hits.
    await user.click(screen.getByRole('button', { name: '加载更多' }))
    expect(screen.getByRole('button', { name: '加载中…' }).hasAttribute('disabled')).toBe(true)
    expect(search.mock.calls[1]?.[0]).toMatchObject({
      query: '',
      offset: 6,
      limit: 25,
    })
    await act(async () => {
      second.resolve(
        makeResult({
          hits: [
            makeHit({
              docId: 'doc-new',
              entityId: 'msg-new',
              conversationId: 'c3',
              conversationTitle: '新会话',
              snippet: '新增命中',
              timestamp: 1_700_000_500_000,
            }),
          ],
          hasMore: false,
          totalApprox: 6,
        }),
      )
    })
    await waitUntil(() => screen.queryByText('新增命中') !== null)
    expect(screen.queryByRole('button', { name: '加载更多' })).toBeNull()
    expect(screen.getByText('路线图 设计')).toBeTruthy()
  })

  it('debounces queries, handles IME composition, clear, Enter and stale/cancelled responses', async () => {
    const user = userEvent.setup()
    const pending: Array<{ query: LocalSearchQuery; d: Deferred<LocalSearchResult> }> = []
    const search = mock((query: LocalSearchQuery): Promise<LocalSearchResult> => {
      const d = deferred<LocalSearchResult>()
      pending.push({ query, d })
      return d.promise
    })
    const client = makeClient({ search })
    const { unmount } = render(
      <SearchView
        conversations={[makeConversation()]}
        activeConversationId="c1"
        activeProjectId="p1"
        client={client}
        onJumpToMessage={() => {}}
        onJumpToArtifact={() => {}}
      />,
    )
    const input = screen.getByRole('searchbox', { name: '搜索会话和作品' })

    expect(pending.length).toBe(1)
    await act(async () => {
      pending[0]!.d.resolve(makeResult())
    })

    // Debounced change: only fires after 200ms.
    fireEvent.change(input, { target: { value: 'abc' } })
    expect(pending.length).toBe(1)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 80))
    })
    // Second change cancels the previous timer.
    fireEvent.change(input, { target: { value: 'abcd' } })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 250))
    })
    expect(pending.length).toBe(2)
    expect(pending[1]!.query.query).toBe('abcd')
    await act(async () => {
      pending[1]!.d.resolve(makeResult())
    })

    // IME composition suppresses intermediate change searches and searches on end.
    fireEvent.compositionStart(input)
    fireEvent.change(input, { target: { value: '拼写中' } })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 240))
    })
    expect(pending.length).toBe(2)
    fireEvent.compositionEnd(input)
    await waitUntil(() => pending.length === 3)
    expect(pending[2]!.query.query).toBe('拼写中')
    await act(async () => {
      pending[2]!.d.resolve(makeResult())
    })

    // Clear button resets query and searches immediately.
    await user.click(screen.getByRole('button', { name: '清空搜索词' }))
    await waitUntil(() => pending.length === 4)
    expect(pending[3]!.query.query).toBe('')
    await act(async () => {
      pending[3]!.d.resolve(makeResult())
    })
    expect(screen.queryByRole('button', { name: '清空搜索词' })).toBeNull()

    // Stale response from an older search is ignored.
    fireEvent.change(input, { target: { value: 'first' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitUntil(() => pending.length === 5)
    const stale = pending[4]!
    fireEvent.change(input, { target: { value: 'second' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitUntil(() => pending.length === 6)
    const current = pending[5]!
    await act(async () => {
      stale.d.resolve(makeResult({ hits: [makeHit({ title: '旧结果', snippet: '旧结果' })] }))
    })
    expect(screen.queryByText('旧结果')).toBeNull()
    await act(async () => {
      current.d.resolve(makeResult({ hits: [makeHit({ title: '最新结果', snippet: '最新结果' })] }))
    })
    await waitUntil(() => screen.queryByText('最新结果') !== null)

    // Stale error from an older search is also ignored.
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitUntil(() => pending.length === 7)
    const staleErr = pending[6]!
    fireEvent.change(input, { target: { value: 'fresh' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitUntil(() => pending.length === 8)
    const fresh = pending[7]!
    await act(async () => {
      staleErr.d.reject(new Error('不应显示'))
    })
    expect(screen.queryByText('不应显示')).toBeNull()
    await act(async () => {
      fresh.d.resolve(
        makeResult({
          hits: [makeHit({ title: 'fresh-title', snippet: 'fresh-snippet', conversationId: 'c1' })],
        }),
      )
    })
    await waitUntil(() => screen.queryByText('-snippet') !== null)
    expect(screen.getAllByText('fresh').some((node) => node.tagName === 'MARK')).toBe(true)

    // Cancelled response is ignored and clears the searching state.
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitUntil(() => pending.length === 9)
    await act(async () => {
      pending[8]!.d.resolve(makeResult({ cancelled: true }))
    })
    await waitUntil(() => screen.queryByRole('button', { name: '加载中…' }) === null)
    expect(screen.getByText('-snippet')).toBeTruthy()

    // Unmount while a debounce timer is pending cleans up the timer.
    fireEvent.change(input, { target: { value: 'unmounted' } })
    unmount()
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 240))
    })
    expect(pending.length).toBe(9)
  })

  it('filters, guards missing scope context, shows errors and rebuilds the index', async () => {
    const user = userEvent.setup()
    const search = mock(async (_q: LocalSearchQuery): Promise<LocalSearchResult> => makeResult())
    const searchRebuild = mock(async (): Promise<LocalSearchRebuildResult> => ({
      indexedMessages: 0,
      indexedArtifacts: 0,
      durationMs: 1,
      mode: 'likeFallback',
    }))
    const client = makeClient({ search, searchRebuild })
    const { rerender } = render(
      <SearchView
        conversations={[]}
        activeConversationId={null}
        activeProjectId={null}
        client={client}
        onJumpToMessage={() => {}}
        onJumpToArtifact={() => {}}
      />,
    )
    await waitUntil(() => screen.queryByText('暂无内容') !== null)

    // Open filter popover and trigger scope guards.
    const filterButton = screen.getByRole('button', { name: /筛选/ })
    await user.click(filterButton)
    expect(screen.getByRole('dialog', { name: '筛选条件' })).toBeTruthy()
    await user.click(within(screen.getByRole('dialog', { name: '筛选条件' })).getByRole('button', { name: '当前项目' }))
    await waitUntil(() => screen.queryByText('当前会话未归属任何项目，请切换至「全部」。') !== null)
    expect(screen.getByText('未找到匹配内容')).toBeTruthy()
    expect(screen.getByRole('button', { name: '范围：当前项目' })).toBeTruthy()

    await user.click(screen.getByRole('button', { name: '清除筛选' }))
    await waitUntil(() => screen.queryByText('暂无内容') !== null)
    expect(search.mock.calls.at(-1)?.[0]).toMatchObject({ scope: 'all' })

    await user.click(filterButton)
    let popover = screen.getByRole('dialog', { name: '筛选条件' })
    await user.click(within(popover).getByRole('button', { name: '当前会话' }))
    await waitUntil(() => screen.queryByText('请先打开一个会话。') !== null)
    expect(screen.getByRole('button', { name: '范围：当前会话' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '范围：当前会话' }))
    await waitUntil(() => search.mock.calls.at(-1)?.[0].scope === 'all')

    // Filter kinds and artifact type toggles.
    await user.click(filterButton)
    popover = screen.getByRole('dialog', { name: '筛选条件' })
    await user.click(within(popover).getByRole('button', { name: '消息' }))
    await waitUntil(() => screen.queryByRole('button', { name: '类型：消息' }) !== null)
    expect(search.mock.calls.at(-1)?.[0]).toMatchObject({ entityKind: 'message', artifactType: null })
    expect(within(popover).queryByRole('button', { name: '组合页面' })).toBeNull()

    await user.click(within(popover).getByRole('button', { name: '作品' }))
    await waitUntil(() => screen.queryByRole('button', { name: '类型：作品' }) !== null)
    expect(search.mock.calls.at(-1)?.[0]).toMatchObject({ entityKind: 'artifact', artifactType: null })
    expect(within(popover).getByRole('button', { name: '组合页面' })).toBeTruthy()
    await user.click(within(popover).getByRole('button', { name: '组合页面' }))
    await waitUntil(() => screen.queryByRole('button', { name: '类型：组合页面' }) !== null)
    expect(search.mock.calls.at(-1)?.[0]).toMatchObject({ entityKind: 'artifact', artifactType: 'composition' })
    await user.click(within(popover).getByRole('button', { name: '组合页面' }))
    await waitUntil(() => screen.queryByRole('button', { name: '类型：作品' }) !== null)
    expect(search.mock.calls.at(-1)?.[0]).toMatchObject({ entityKind: 'artifact', artifactType: null })
    await user.click(within(popover).getAllByRole('button', { name: '全部' })[1]!)
    await waitUntil(() => screen.queryByRole('button', { name: /类型：/ }) === null)
    expect(search.mock.calls.at(-1)?.[0]).toMatchObject({ entityKind: 'all', artifactType: null })

    // Time range, historical switch and chip removals.
    await user.click(within(popover).getByRole('button', { name: '最近 7 天' }))
    await waitUntil(() => screen.queryByRole('button', { name: '时间：最近 7 天' }) !== null)
    expect(search.mock.calls.at(-1)?.[0].fromMs).not.toBeNull()
    await user.click(screen.getByRole('button', { name: '时间：最近 7 天' }))
    await waitUntil(() => screen.queryByRole('button', { name: /时间：/ }) === null)

    await user.click(filterButton)
    popover = screen.getByRole('dialog', { name: '筛选条件' })
    await user.click(within(popover).getByRole('switch'))
    await waitUntil(() => screen.queryByRole('button', { name: '含历史版本' }) !== null)
    expect(search.mock.calls.at(-1)?.[0].includeHistoricalVersions).toBe(true)
    await user.click(screen.getByRole('button', { name: '含历史版本' }))
    await waitUntil(() => screen.queryByRole('button', { name: '含历史版本' }) === null)
    expect(search.mock.calls.at(-1)?.[0].includeHistoricalVersions).toBe(false)

    // Reset button inside popover.
    await user.click(filterButton)
    popover = screen.getByRole('dialog', { name: '筛选条件' })
    await user.click(within(popover).getByRole('button', { name: '最近 30 天' }))
    await waitUntil(() => screen.queryByRole('button', { name: '时间：最近 30 天' }) !== null)
    await user.click(within(popover).getByRole('button', { name: '重置筛选' }))
    await waitUntil(() => screen.queryByRole('button', { name: /时间：/ }) === null)
    expect(search.mock.calls.at(-1)?.[0]).toMatchObject({ scope: 'all', entityKind: 'all', fromMs: null, includeHistoricalVersions: false })

    // Search errors: Error and non-Error fallbacks.
    search.mockRejectedValueOnce(new Error('搜崩了'))
    await user.click(within(popover).getByRole('button', { name: '消息' }))
    await waitUntil(() => screen.queryByText('搜崩了') !== null)
    expect(screen.getByText('未找到匹配内容')).toBeTruthy()
    search.mockRejectedValueOnce('raw')
    await user.click(screen.getByRole('button', { name: '类型：消息' }))
    await waitUntil(() => screen.queryByText('搜索失败，请稍后重试。') !== null)

    // Popover closes via outside pointerdown, Escape, and toggle button.
    fireEvent.pointerDown(document.body)
    await waitUntil(() => screen.queryByRole('dialog', { name: '筛选条件' }) === null)
    await user.click(filterButton)
    expect(screen.getByRole('dialog', { name: '筛选条件' })).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '筛选条件' }) === null)
    await user.click(filterButton)
    await user.click(filterButton)
    await waitUntil(() => screen.queryByRole('dialog', { name: '筛选条件' }) === null)

    // Scope with ids rerender sets projectId/conversationId in queries.
    rerender(
      <SearchView
        conversations={[makeConversation()]}
        activeConversationId="conv-1"
        activeProjectId="proj-1"
        client={client}
        onJumpToMessage={() => {}}
        onJumpToArtifact={() => {}}
      />,
    )
    await user.click(filterButton)
    const popover2 = screen.getByRole('dialog', { name: '筛选条件' })
    await user.click(within(popover2).getByRole('button', { name: '当前项目' }))
    await waitUntil(() => search.mock.calls.at(-1)?.[0].projectId === 'proj-1')
    expect(search.mock.calls.at(-1)?.[0].scope).toBe('project')
    await user.click(within(popover2).getByRole('button', { name: '当前会话' }))
    await waitUntil(() => search.mock.calls.at(-1)?.[0].conversationId === 'conv-1')
    expect(search.mock.calls.at(-1)?.[0].scope).toBe('conversation')

    // More menu: toggle, outside close, Escape close, rebuild success/failure.
    fireEvent.keyDown(window, { key: 'Escape' })
    let moreButton = screen.getByRole('button', { name: '更多操作' })
    await user.click(moreButton)
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) !== null)
    fireEvent.pointerDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) === null)
    moreButton = screen.getByRole('button', { name: '更多操作' })
    await user.click(moreButton)
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) !== null)
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) === null)

    const rebuildDeferred = deferred<LocalSearchRebuildResult>()
    searchRebuild.mockImplementationOnce(() => rebuildDeferred.promise)
    moreButton = screen.getByRole('button', { name: '更多操作' })
    await user.click(moreButton)
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) !== null)
    const callsBeforeRebuild = search.mock.calls.length
    await user.click(screen.getByRole('menuitem', { name: /重建索引/ }))
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) === null)
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    await waitUntil(() => screen.queryByRole('menuitem', { name: '重建中…' }) !== null)
    expect(screen.getByRole('menuitem', { name: '重建中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      rebuildDeferred.resolve({ indexedMessages: 1, indexedArtifacts: 2, durationMs: 3, mode: 'likeFallback' })
    })
    await waitUntil(() => screen.queryByText('已更新索引') !== null)
    expect(search.mock.calls.length).toBeGreaterThan(callsBeforeRebuild)
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) === null)

    searchRebuild.mockRejectedValueOnce(new Error('索引失败'))
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) !== null)
    await user.click(screen.getByRole('menuitem', { name: /重建索引/ }))
    await waitUntil(() => screen.queryByText('索引失败') !== null)

    searchRebuild.mockRejectedValueOnce('raw')
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    await waitUntil(() => screen.queryByRole('menu', { name: '搜索操作' }) !== null)
    await user.click(screen.getByRole('menuitem', { name: /重建索引/ }))
    await waitUntil(() => screen.queryByText('重建索引失败。') !== null)
  })
})
