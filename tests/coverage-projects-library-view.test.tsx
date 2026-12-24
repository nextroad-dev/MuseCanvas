import { afterEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { useState } from 'react'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { LibraryView, normalizeCustomTypeKey } from '@/features/library/library-view'
import { ProjectsView } from '@/features/projects/projects-view'
import type { ProjectClient } from '@/features/projects/project-client'
import type { LibraryClient } from '@/features/library/library-client'
import { DEFAULT_STYLE_CONFIG, type StyleConfig } from '@/features/settings/style-editor'
import type {
  ArtifactCopyResult,
  AssetRecord,
  Conversation,
  CustomArtifactTypeDefinition,
  CustomStylePack,
  LibraryArtifactItem,
  LibraryListQuery,
  LibraryListResult,
  LocalSearchCapability,
  LocalSearchQuery,
  LocalSearchRebuildResult,
  LocalSearchResult,
  Project,
  ProjectAssetBinding,
  ProjectDetail,
  ProjectInstructionRevision,
  ProjectSummary,
  StyleProfile,
} from '@/lib/contract'
import { api } from '@/lib/backend'
import { createConversation, getState } from '@/state/store'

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

function makeLibraryItem(overrides: Partial<LibraryArtifactItem> = {}): LibraryArtifactItem {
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

function makeLibraryClient(overrides: Partial<LibraryClient> = {}): LibraryClient {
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

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    id: 'p1',
    name: '研发项目',
    description: '项目简介',
    icon: 'folder',
    archived: false,
    currentInstructionRevisionId: null,
    currentInstructionRevision: null,
    styleOverride: null,
    createdAt: 1000,
    updatedAt: 2000,
    ...overrides,
  }
}

function makeRevision(overrides: Partial<ProjectInstructionRevision> = {}): ProjectInstructionRevision {
  return {
    id: 'rev1',
    projectId: 'p1',
    revision: 1,
    content: '指令内容',
    createdAt: 1_700_000_000_000,
    ...overrides,
  }
}

function makeArtifactItem(overrides: Partial<LibraryArtifactItem> = {}): LibraryArtifactItem {
  return {
    artifactId: 'art1',
    conversationId: 'c1',
    conversationTitle: '会话一',
    projectId: 'p1',
    projectName: '研发项目',
    type: 'chart',
    title: '销售图表',
    currentVersionId: 'v1',
    versionCount: 2,
    updatedAt: 1_700_000_000_000,
    copiedFromArtifactId: null,
    copiedFromVersionId: null,
    ...overrides,
  }
}

function makeAsset(overrides: Partial<AssetRecord> = {}): AssetRecord {
  return {
    id: 'a1',
    sha256: 'abc',
    originalName: 'notes.txt',
    kind: 'text',
    mime: 'text/plain',
    sizeBytes: 5,
    parseStatus: 'parsed',
    parseError: null,
    meta: null,
    refCount: 1,
    confirmed: true,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeBinding(overrides: Partial<ProjectAssetBinding> = {}): ProjectAssetBinding {
  return {
    projectId: 'p1',
    asset: makeAsset(),
    displayName: '资料一',
    selectedSlice: null,
    selectedForContext: false,
    addedAt: 1,
    ...overrides,
  }
}

function makeSummary(project: Project, extra: Partial<ProjectSummary> = {}): ProjectSummary {
  return { project, conversationCount: 0, artifactCount: 0, assetCount: 0, ...extra }
}

function makeDetail(project: Project, overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    project,
    currentInstructions: null,
    instructionHistory: [],
    conversations: [],
    artifacts: [],
    assets: [],
    ...overrides,
  }
}

interface FakeBackend {
  client: ProjectClient
  libraryClient: LibraryClient
  projects: Map<string, Project>
  details: Map<string, ProjectDetail>
  calls: Array<{ name: string; args: unknown[] }>
}

function createFakeBackend(initialProjects: Project[], initialDetails: ProjectDetail[] = []): FakeBackend {
  const projects = new Map(initialProjects.map((p) => [p.id, p]))
  const details = new Map<string, ProjectDetail>()
  for (const p of initialProjects) {
    const existing = initialDetails.find((d) => d.project.id === p.id)
    details.set(p.id, existing ? { ...existing, project: p } : makeDetail(p))
  }
  for (const d of initialDetails) {
    if (!projects.has(d.project.id)) {
      projects.set(d.project.id, d.project)
      details.set(d.project.id, d)
    }
  }
  const calls: Array<{ name: string; args: unknown[] }> = []
  const record = (name: string, args: unknown[]) => {
    calls.push({ name, args })
  }
  const findSummary = (id: string): ProjectSummary => {
    const p = projects.get(id)
    if (!p) throw new Error('项目不存在')
    const d = details.get(id)
    return {
      project: p,
      conversationCount: d?.conversations.length ?? 0,
      artifactCount: d?.artifacts.length ?? 0,
      assetCount: d?.assets.length ?? 0,
    }
  }
  const updateProject = (id: string, patch: Partial<Project>): Project => {
    const current = projects.get(id)
    if (!current) throw new Error('项目不存在')
    const next = { ...current, ...patch, updatedAt: current.updatedAt + 1 }
    projects.set(id, next)
    const detail = details.get(id)
    if (detail) detail.project = next
    return next
  }
  const client: ProjectClient = {
    list: async (includeArchived = false) => {
      record('list', [includeArchived])
      return [...projects.values()]
        .filter((p) => includeArchived || !p.archived)
        .map((p) => findSummary(p.id))
    },
    get: async (projectId) => {
      record('get', [projectId])
      const detail = details.get(projectId)
      if (!detail) throw new Error('项目不存在')
      return detail
    },
    create: async (name, description = null, initialInstructions = null, icon = null) => {
      record('create', [name, description, initialInstructions, icon])
      const now = 5000
      const created = makeProject({
        id: `new-${projects.size + 1}`,
        name,
        description: description ?? '',
        icon: icon?.trim() || 'folder',
        createdAt: now,
        updatedAt: now,
      })
      let revision: ProjectInstructionRevision | null = null
      if (initialInstructions && initialInstructions.trim()) {
        revision = makeRevision({
          id: 'rev-new',
          projectId: created.id,
          revision: 1,
          content: initialInstructions,
          createdAt: now,
        })
        created.currentInstructionRevisionId = revision.id
        created.currentInstructionRevision = 1
      }
      projects.set(created.id, created)
      details.set(
        created.id,
        makeDetail(created, {
          currentInstructions: revision,
          instructionHistory: revision ? [revision] : [],
        }),
      )
      return created
    },
    updateIcon: async (projectId, icon) => {
      record('updateIcon', [projectId, icon])
      return updateProject(projectId, { icon })
    },
    rename: async (projectId, name) => {
      record('rename', [projectId, name])
      return updateProject(projectId, { name })
    },
    updateDescription: async (projectId, description) => {
      record('updateDescription', [projectId, description])
      return updateProject(projectId, { description })
    },
    setArchived: async (projectId, archived) => {
      record('setArchived', [projectId, archived])
      return updateProject(projectId, { archived })
    },
    updateStyleOverride: async (projectId, styleOverride) => {
      record('updateStyleOverride', [projectId, styleOverride])
      return updateProject(projectId, { styleOverride })
    },
    deleteImpact: async (projectId) => {
      record('deleteImpact', [projectId])
      const p = projects.get(projectId)
      if (!p) throw new Error('项目不存在')
      const d = details.get(projectId)
      return {
        projectId,
        name: p.name,
        conversationCount: d?.conversations.length ?? 0,
        artifactCount: d?.artifacts.length ?? 0,
        assetCount: d?.assets.length ?? 0,
      }
    },
    remove: async (projectId) => {
      record('remove', [projectId])
      const p = projects.get(projectId)
      if (!p) throw new Error('项目不存在')
      const d = details.get(projectId)
      const count = d?.conversations.length ?? 0
      projects.delete(projectId)
      details.delete(projectId)
      return { deletedProjectId: projectId, unassignedConversations: count }
    },
    updateInstructions: async (projectId, content) => {
      record('updateInstructions', [projectId, content])
      const detail = details.get(projectId)
      if (!detail) throw new Error('项目不存在')
      const prev = detail.instructionHistory[0]
      const revision = makeRevision({
        id: `rev-${(prev?.revision ?? 0) + 1}`,
        projectId,
        revision: (prev?.revision ?? 0) + 1,
        content,
        createdAt: 9_000_000,
      })
      detail.instructionHistory = [revision, ...detail.instructionHistory]
      detail.currentInstructions = revision
      detail.project = updateProject(projectId, {
        currentInstructionRevisionId: revision.id,
        currentInstructionRevision: revision.revision,
      })
      return revision
    },
    listInstructionRevisions: async (projectId) => {
      record('listInstructionRevisions', [projectId])
      return details.get(projectId)?.instructionHistory ?? []
    },
    moveConversation: async (conversationId, projectId) => {
      record('moveConversation', [conversationId, projectId])
      for (const d of details.values()) {
        const idx = d.conversations.findIndex((c) => c.id === conversationId)
        if (idx >= 0) {
          const [conv] = d.conversations.splice(idx, 1)
          const moved = { ...conv!, projectId }
          if (projectId) {
            const target = details.get(projectId)
            if (target) target.conversations = [...target.conversations, moved]
          }
          return moved
        }
      }
      return makeConversation({ id: conversationId, projectId })
    },
    listAssets: async (projectId) => {
      record('listAssets', [projectId])
      return details.get(projectId)?.assets ?? []
    },
    attachAsset: async (projectId, assetId, displayName = null, selectedSlice = null, selectedForContext = false) => {
      record('attachAsset', [projectId, assetId, displayName, selectedSlice, selectedForContext])
      const detail = details.get(projectId)
      if (!detail) throw new Error('项目不存在')
      const asset = makeAsset({ id: assetId, originalName: displayName ?? assetId })
      const binding = makeBinding({
        projectId,
        asset,
        displayName: displayName ?? assetId,
        selectedSlice,
        selectedForContext,
      })
      detail.assets = [...detail.assets, binding]
      return binding
    },
    detachAsset: async (projectId, assetId) => {
      record('detachAsset', [projectId, assetId])
      const detail = details.get(projectId)
      if (!detail) return 0
      const before = detail.assets.length
      detail.assets = detail.assets.filter((b) => b.asset.id !== assetId)
      return before - detail.assets.length
    },
    setAssetSelected: async (projectId, assetId, selectedForContext, selectedSlice = null) => {
      record('setAssetSelected', [projectId, assetId, selectedForContext, selectedSlice])
      const detail = details.get(projectId)
      const binding = detail?.assets.find((b) => b.asset.id === assetId)
      if (!detail || !binding) throw new Error('资料不存在')
      const next = { ...binding, selectedForContext, selectedSlice }
      detail.assets = detail.assets.map((b) => (b.asset.id === assetId ? next : b))
      return next
    },
  }
  const libraryClient: LibraryClient = {
    searchCapability: async () => ({ mode: 'likeFallback', fts5Available: false, trigramAvailable: false, note: '' }),
    search: async () => ({ mode: 'likeFallback', hits: [], totalApprox: 0, hasMore: false, durationMs: 0, cancelled: false }),
    searchCancel: async () => true,
    searchRebuild: async () => ({ indexedMessages: 0, indexedArtifacts: 0, durationMs: 0, mode: 'likeFallback' }),
    listArtifacts: async () => ({ items: [], total: 0, hasMore: false }),
    copyArtifact: async (artifactId, versionId, targetConversationId) => {
      record('copyArtifact', [artifactId, versionId, targetConversationId])
      const conversation = makeConversation({ id: targetConversationId })
      return {
        artifact: {
          id: 'copied-art',
          conversationId: conversation.id,
          type: 'chart',
          title: '副本作品',
          versionId: 'vc',
          versionNumber: 1,
          parentVersionId: null,
          source: 'assistant',
          messageId: null,
          language: null,
          content: 'x',
          sha256: 'h',
          changeSummary: null,
          revertedFromVersionId: null,
          createdAt: 1,
        },
        copiedFromArtifactId: artifactId,
        copiedFromVersionId: versionId,
        copiedFromConversationId: 'c1',
      }
    },
  }
  return { client, libraryClient, projects, details, calls }
}

function ControlledProjects({
  initialProjectId = null,
  ...props
}: Omit<Parameters<typeof ProjectsView>[0], 'selectedProjectId' | 'onSelectProject'> & {
  initialProjectId?: string | null
}) {
  const [selected, setSelected] = useState<string | null>(initialProjectId)
  return (
    <ProjectsView
      {...props}
      selectedProjectId={selected}
      onSelectProject={(id) => setSelected(id)}
    />
  )
}

function makeDeferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

const spies: Array<{ mockRestore: () => void }> = []
const ORIGINAL_STYLE_PACKS = getState().stylePacks
const ORIGINAL_STYLE_PROFILE = getState().preferences.styleProfile
const ORIGINAL_CONVERSATIONS = getState().conversations

function stubApi(name: keyof typeof api, impl: (...args: any[]) => any) {
  const spy = spyOn(api, name)
  ;(spy as any).mockImplementation(impl)
  spies.push(spy)
  return spy as any
}

afterEach(() => {
  while (spies.length > 0) spies.pop()?.mockRestore()
  getState().stylePacks = ORIGINAL_STYLE_PACKS
  getState().preferences = { ...getState().preferences, styleProfile: ORIGINAL_STYLE_PROFILE }
  getState().conversations = ORIGINAL_CONVERSATIONS
  try {
    localStorage.clear()
    sessionStorage.clear()
  } catch {
    // Storage can be unavailable in exotic environments.
  }
})

describe('LibraryView · full coverage behavior', () => {
  it('normalizes custom type keys', () => {
    expect(normalizeCustomTypeKey('  Story_Card  ')).toBe('story_card')
    expect(normalizeCustomTypeKey('\tA B\n')).toBe('a b')
  })

  it('loads, opens, copies, paginates and refreshes artifacts', async () => {
    const user = userEvent.setup()
    const conversations = [makeConversation(), makeConversation({ id: 'c2', title: '会话二' })]
    const firstDeferred = makeDeferred<LibraryListResult>()
    const items = [
      makeLibraryItem(),
      makeLibraryItem({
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
    let listCalls = 0
    const listArtifacts = mock(async (query: LibraryListQuery): Promise<LibraryListResult> => {
      listCalls += 1
      if (listCalls === 1) return firstDeferred.promise
      if (query.offset === 0) return { items, total: 2, hasMore: true }
      return {
        items: [makeLibraryItem({ artifactId: 'a3', title: '更多作品', type: 'chart' })],
        total: 3,
        hasMore: false,
      }
    })
    const copyArtifact = mock(async (): Promise<ArtifactCopyResult> => makeCopyResult())
    const client = makeLibraryClient({ listArtifacts, copyArtifact })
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
      firstDeferred.resolve({ items, total: 2, hasMore: true })
    })
    await waitUntil(() => screen.queryByText('报告') !== null)
    expect(listArtifacts.mock.calls[0]?.[0]).toMatchObject({
      scope: 'all',
      projectId: null,
      conversationId: null,
      artifactType: null,
      fromMs: null,
      toMs: null,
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

    // Copy from the second item into the other conversation.
    const copyButtons = screen.getAllByRole('button', { name: /复制到会话/ })
    await user.click(copyButtons[1]!)
    const dialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    expect(within(dialog).getByText('来源：独立会话 / 会话二')).toBeTruthy()
    await user.click(within(dialog).getByRole('combobox'))
    const listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('会话一'))
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => copyArtifact.mock.calls.length === 1)
    await waitUntil(() => screen.queryByText('已复制「报告副本」') !== null)
    expect(copyArtifact).toHaveBeenCalledWith('a2', 'v2', 'c1')
    expect(onArtifactCopied).toHaveBeenCalledWith('c1', 'copied-1')
    expect(screen.queryByRole('dialog')).toBeNull()
    await waitUntil(() => listArtifacts.mock.calls.length >= 2)

    // Copy failure is surfaced inside the dialog and can be cancelled.
    copyArtifact.mockRejectedValueOnce(new Error('复制坏了'))
    const refreshedCopyButtons = screen.getAllByRole('button', { name: /复制到会话/ })
    await user.click(refreshedCopyButtons[0]!)
    const failedDialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    await user.click(within(failedDialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => within(failedDialog).queryByText('复制坏了') !== null)
    await user.click(within(failedDialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog') === null)

    // Pagination append flow with loading state.
    const appendDeferred = makeDeferred<LibraryListResult>()
    listArtifacts.mockImplementationOnce((query: LibraryListQuery) => {
      expect(query.offset).toBe(2)
      return appendDeferred.promise
    })
    await user.click(screen.getByRole('button', { name: '加载更多' }))
    expect(screen.getByRole('button', { name: '加载中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      appendDeferred.resolve({
        items: [makeLibraryItem({ artifactId: 'a3', title: '更多作品', type: 'chart' })],
        total: 3,
        hasMore: false,
      })
    })
    await waitUntil(() => screen.queryByText('更多作品') !== null)
    expect(listArtifacts.mock.calls.at(-1)?.[0].offset).toBe(2)
    expect(screen.queryByRole('button', { name: '加载更多' })).toBeNull()
    expect(screen.getByText('报告')).toBeTruthy()
    expect(screen.getByText('页面')).toBeTruthy()

    // Refresh resets to offset 0.
    const beforeRefresh = listArtifacts.mock.calls.length
    await user.click(screen.getByRole('button', { name: /刷新/ }))
    await waitUntil(() => listArtifacts.mock.calls.length > beforeRefresh)
    expect(listArtifacts.mock.calls.at(-1)?.[0]).toMatchObject({ offset: 0 })
  })

  it('handles filters, scope guards, errors and select changes', async () => {
    const user = userEvent.setup()
    let listArtifacts = mock(async (_q: LibraryListQuery): Promise<LibraryListResult> => ({
      items: [],
      total: 0,
      hasMore: false,
    }))
    const client = makeLibraryClient({ listArtifacts })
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
    expect(screen.queryByText('没有符合条件的作品')).toBeTruthy()

    listArtifacts.mockRejectedValueOnce(new Error('boom'))
    await user.click(screen.getByRole('radio', { name: '全部' }))
    await waitUntil(() => screen.queryByText('boom') !== null)

    listArtifacts.mockRejectedValueOnce('raw-failure')
    fireEvent.change(screen.getByRole('searchbox', { name: '筛选作品' }), {
      target: { value: '报告' },
    })
    await waitUntil(() => screen.queryByText('加载作品库失败。') !== null)
    expect(listArtifacts.mock.calls.at(-1)?.[0].query).toBe('报告')
    await user.click(screen.getByRole('button', { name: '清空筛选词' }))
    await waitUntil(() => screen.queryByRole('button', { name: '清空筛选词' }) === null)
    expect(listArtifacts.mock.calls.at(-1)?.[0].query).toBeNull()

    await user.click(screen.getByRole('combobox', { name: '作品类型' }))
    const typeList = await screen.findByRole('listbox', { name: '作品类型' })
    await user.click(within(typeList).getByRole('option', { name: '图表' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].artifactType === 'chart')

    const before = Date.now()
    await user.click(screen.getByRole('combobox', { name: '更新时间' }))
    const timeList = await screen.findByRole('listbox', { name: '更新时间' })
    await user.click(within(timeList).getByRole('option', { name: '最近 7 天' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].fromMs != null)
    const captured = listArtifacts.mock.calls.at(-1)?.[0]
    expect(captured?.artifactType).toBe('chart')
    expect(captured?.fromMs).toBeLessThanOrEqual(before - 7 * 86_400_000 + 1000)
    expect(captured?.fromMs).toBeGreaterThanOrEqual(before - 7 * 86_400_000 - 1000)

    // Changing scope with ids provided sends projectId / conversationId.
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

    // Remaining time presets trigger fresh loads.
    for (const label of ['最近 24 小时', '最近 30 天', '最近 90 天', '全部时间']) {
      await user.click(screen.getByRole('combobox', { name: '更新时间' }))
      const list = await screen.findByRole('listbox', { name: '更新时间' })
      await user.click(within(list).getByRole('option', { name: label }))
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 5))
      })
    }
    // Type filter back to all and a loading-with-items state on filters.
    await user.click(screen.getByRole('combobox', { name: '作品类型' }))
    const typeList2 = await screen.findByRole('listbox', { name: '作品类型' })
    await user.click(within(typeList2).getByRole('option', { name: '全部类型' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].artifactType === null)
  })

  it('handles templates and custom artifact type registration/unregistration', async () => {
    const user = userEvent.setup()
    stubApi('templateList', async () => [])
    const listSpy = stubApi('customArtifactTypeList', async () => [])
    const registerSpy = stubApi('customArtifactTypeRegister', async (def: CustomArtifactTypeDefinition) => ({
      ...def,
      typeKey: `  ${def.typeKey}  `,
      schemaVersion: 2,
      active: true,
    }))
    const unregisterSpy = stubApi('customArtifactTypeUnregister', async () => true)
    const client = makeLibraryClient()

    render(
      <LibraryView
        conversations={[]}
        activeConversationId={null}
        activeProjectId={null}
        client={client}
        onOpenArtifact={() => {}}
      />,
    )
    await waitUntil(() => screen.queryByText('暂无作品') !== null)

    // Templates section.
    await user.click(screen.getByRole('radio', { name: '本地模板' }))
    await waitUntil(() => screen.queryByText('新建模板') !== null)
    expect(screen.getByRole('heading', { name: '本地模板' })).toBeTruthy()

    // Custom types section loads list (first empty).
    await user.click(screen.getByRole('radio', { name: '自定义类型' }))
    await waitUntil(() => screen.queryByText('暂无已注册的自定义作品类型。') !== null)
    expect(listSpy).toHaveBeenCalled()

    // Blank key does nothing.
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    expect(registerSpy).not.toHaveBeenCalled()

    // Register normalized key with custom layout and trimmed fields.
    const keyInput = screen.getByPlaceholderText('输入声明式类型键，例如 storyboard_card')
    fireEvent.change(keyInput, { target: { value: '  Story_Card  ' } })
    fireEvent.change(screen.getByRole('combobox', { name: '自定义类型声明式布局' }), {
      target: { value: 'grid' },
    })
    fireEvent.change(screen.getByRole('textbox', { name: '自定义类型声明式字段' }), {
      target: { value: ' title, , summary ' },
    })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(() => screen.queryByText('已注册声明式自定义作品类型「story_card」') !== null)
    expect(registerSpy).toHaveBeenCalledWith({
      typeKey: 'story_card',
      schemaVersion: 1,
      renderer: { layout: 'grid', fields: ['title', 'summary'] },
      exportModes: ['raw'],
      active: true,
    })
    expect(screen.getByText('custom:story_card (v2) · 已启用')).toBeTruthy()

    // Registering the same key replaces the previous entry rather than duplicating it.
    fireEvent.change(keyInput, { target: { value: 'story_card' } })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(() => registerSpy.mock.calls.length === 2)
    await waitUntil(() => screen.getAllByText('custom:story_card (v2) · 已启用').length === 1)
    // Add a second type so unregister's map exercises both branches.
    fireEvent.change(keyInput, { target: { value: 'other_card' } })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(() => screen.queryByText('custom:other_card (v2) · 已启用') !== null)

    // Registration error branches (Error and non-Error).
    registerSpy.mockRejectedValueOnce(new Error('注册失败'))
    fireEvent.change(keyInput, { target: { value: 'bad_one' } })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(() => screen.queryByText('注册失败') !== null)
    registerSpy.mockRejectedValueOnce('raw-register')
    fireEvent.change(keyInput, { target: { value: 'bad_two' } })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(() => screen.queryByText('注册自定义类型失败') !== null)

    // Unregister deactivates the definition and hides only its button.
    await user.click(screen.getAllByRole('button', { name: '卸载类型' })[0]!)
    await waitUntil(() => screen.queryByText('custom:story_card (v2) · 已卸载（原数据只读保留）') !== null)
    expect(unregisterSpy).toHaveBeenCalledWith('story_card')
    expect(screen.getAllByRole('button', { name: '卸载类型' })).toHaveLength(1)
    expect(screen.getByText('custom:other_card (v2) · 已启用')).toBeTruthy()

    // List load failure is swallowed by the catch handler.
    listSpy.mockRejectedValueOnce(new Error('list failed'))
    await user.click(screen.getByRole('radio', { name: '作品' }))
    await waitUntil(() => screen.queryByText('暂无作品') !== null)
    await user.click(screen.getByRole('radio', { name: '自定义类型' }))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(listSpy.mock.calls.length).toBeGreaterThanOrEqual(2)

    // Return to artifacts to verify that branch of the section conditional.
    await user.click(screen.getByRole('radio', { name: '作品' }))
    await waitUntil(() => screen.queryByText('暂无作品') !== null)
  })
})

describe('ProjectsView · list, forms and card flows', () => {
  it('loads empty list, creates projects with templates/validation/errors and closes dialogs', async () => {
    const user = userEvent.setup()
    const fake = createFakeBackend([], [])
    let resolveList: ((value: ProjectSummary[]) => void) | undefined
    fake.client.list = () => new Promise<ProjectSummary[]>((resolve) => { resolveList = resolve })
    const onOpenConversation = mock(() => {})
    const onProjectsChanged = mock(() => {})
    render(
      <ControlledProjects
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={onOpenConversation}
        onOpenArtifact={() => {}}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    expect(screen.getByText('正在加载…')).toBeTruthy()
    await act(async () => {
      resolveList?.([])
    })
    await waitUntil(() => screen.queryByText('暂无项目') !== null)
    expect(screen.getByText('创建项目，将相关的会话、上下文与作品集中管理')).toBeTruthy()
    fake.client.list = async (includeArchived = false) =>
      [...fake.projects.values()]
        .filter((p) => includeArchived || !p.archived)
        .map((p) => {
          const d = fake.details.get(p.id)
          return makeSummary(p, {
            conversationCount: d?.conversations.length ?? 0,
            artifactCount: d?.artifacts.length ?? 0,
            assetCount: d?.assets.length ?? 0,
          })
        })

    // Header create dialog: Escape closes.
    await user.click(screen.getByRole('button', { name: /新建项目/ }))
    let dialog = await screen.findByRole('dialog', { name: '新建项目' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '新建项目' }) === null)

    // Empty-state create button and template/icon/validation flows.
    await user.click(screen.getByRole('button', { name: /新建第一个项目/ }))
    dialog = await screen.findByRole('dialog', { name: '新建项目' })
    await user.click(within(dialog).getByRole('button', { name: /内容写作/ }))
    expect((within(dialog).getByLabelText('项目名称') as HTMLInputElement).value).toBe('内容写作')
    expect((within(dialog).getByLabelText('简介（可选）') as HTMLInputElement).value).not.toBe('')
    expect((within(dialog).getByLabelText('项目指令（可选）') as HTMLTextAreaElement).value).not.toBe('')
    await user.click(within(dialog).getByRole('button', { name: /空白项目/ }))
    expect((within(dialog).getByLabelText('项目名称') as HTMLInputElement).value).toBe('')

    await user.click(within(dialog).getByRole('button', { name: '创建项目' }))
    await waitUntil(() => within(dialog).queryByText('项目名称不能为空') !== null)

    fireEvent.change(within(dialog).getByLabelText('项目名称'), { target: { value: '  新项目  ' } })
    fireEvent.change(within(dialog).getByLabelText('简介（可选）'), { target: { value: '说明' } })
    fireEvent.change(within(dialog).getByLabelText('项目指令（可选）'), { target: { value: '指令' } })
    await user.click(within(dialog).getByRole('radio', { name: '开发' }))
    expect(within(dialog).getByRole('radio', { name: '开发' }).getAttribute('aria-checked')).toBe('true')

    fake.client.create = mock(async () => {
      throw new Error('创建失败')
    })
    await user.click(within(dialog).getByRole('button', { name: '创建项目' }))
    await waitUntil(() => within(dialog).queryByText('创建失败') !== null)
    fake.client.create = mock(async () => {
      throw 'raw-create'
    })
    await user.click(within(dialog).getByRole('button', { name: '创建项目' }))
    await waitUntil(() => within(dialog).queryByText('操作失败') !== null)

    // Pending creation, then success.
    const createDeferred = makeDeferred<Project>()
    fake.client.create = mock(() => createDeferred.promise)
    await user.click(within(dialog).getByRole('button', { name: '创建项目' }))
    expect(within(dialog).getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    expect(fake.client.create).toHaveBeenCalledWith('新项目', '说明', '指令', 'code')
    const createdProject = makeProject({ id: 'new-1', name: '新项目', icon: 'code', description: '说明' })
    fake.projects.set('new-1', createdProject)
    fake.details.set('new-1', makeDetail(createdProject))
    await act(async () => {
      createDeferred.resolve(createdProject)
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '新建项目' }) === null)
    await waitUntil(() => screen.queryByText('已创建项目「新项目」') !== null)
    expect(screen.getByRole('heading', { name: '新项目' })).toBeTruthy()
    expect(onProjectsChanged).toHaveBeenCalled()

    // Back to list and cancel button closes another create dialog.
    await user.click(screen.getByRole('button', { name: '返回项目列表' }))
    await waitUntil(() => screen.queryByRole('button', { name: /新建项目/ }) !== null)
    await user.click(screen.getByRole('button', { name: /新建项目/ }))
    dialog = await screen.findByRole('dialog', { name: '新建项目' })
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '新建项目' }) === null)
  })

  it('lists duplicate/archived projects, edits, archives and deletes with error branches', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({ id: 'p1', name: '研发', description: '研发描述', icon: 'code' })
    const p2 = makeProject({ id: 'p2', name: '设计', description: '', icon: 'palette', updatedAt: 2500 })
    const p3 = makeProject({ id: 'p3', name: '研发', icon: 'flask' })
    const p4 = makeProject({ id: 'p4', name: '旧项目', archived: true })
    const fake = createFakeBackend([p1, p2, p3, p4], [
      makeDetail(p1, { conversations: [makeConversation()], artifacts: [makeArtifactItem()], assets: [makeBinding()] }),
      makeDetail(p2),
      makeDetail(p3),
      makeDetail(p4),
    ])
    const onProjectsChanged = mock(() => {})
    render(
      <ControlledProjects
        allConversations={[makeConversation()]}
        activeConversationId="c1"
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryAllByText('研发').length === 2)
    expect(screen.getByText('研发描述')).toBeTruthy()
    const shortId = p1.id.replace(/-/g, '').slice(-6)
    expect(screen.getAllByText(`#${shortId}`).length).toBeGreaterThanOrEqual(1)
    expect(screen.queryByText('旧项目')).toBeNull()
    expect(screen.getByText('1 个会话 · 1 件作品')).toBeTruthy()

    // Toggle include archived.
    await user.click(screen.getByRole('switch'))
    await waitUntil(() => screen.queryByText('旧项目') !== null)
    expect(fake.calls.some((c) => c.name === 'list' && c.args[0] === true)).toBe(true)
    expect(screen.getAllByText('已归档').length).toBeGreaterThanOrEqual(1)
    await user.click(screen.getByRole('switch'))
    await waitUntil(() => screen.queryByText('旧项目') === null)

    // Card menu toggling, outside click and Escape.
    const cardMenuButton = screen.getAllByRole('button', { name: '项目「研发」操作' })[0]!
    await user.click(cardMenuButton)
    let menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    expect(within(menu).getByRole('menuitem', { name: '重命名' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '归档' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '删除项目' })).toBeTruthy()
    await user.click(cardMenuButton)
    await waitUntil(() => screen.queryByRole('menu', { name: '项目「研发」操作' }) === null)
    await user.click(cardMenuButton)
    await screen.findByRole('menu', { name: '项目「研发」操作' })
    fireEvent.pointerDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '项目「研发」操作' }) === null)
    await user.click(cardMenuButton)
    await screen.findByRole('menu', { name: '项目「研发」操作' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '项目「研发」操作' }) === null)

    // Rename only.
    await user.click(cardMenuButton)
    menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '重命名' }))
    let dialog = await screen.findByRole('dialog', { name: '编辑项目' })
    expect((within(dialog).getByLabelText('项目名称') as HTMLInputElement).value).toBe('研发')
    expect((within(dialog).getByLabelText('简介（可选）') as HTMLInputElement).value).toBe('研发描述')
    fireEvent.change(within(dialog).getByLabelText('项目名称'), { target: { value: '研发改名' } })
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => fake.calls.some((c) => c.name === 'rename'))
    expect(fake.calls.find((c) => c.name === 'rename')?.args).toEqual(['p1', '研发改名'])
    expect(fake.calls.some((c) => c.name === 'updateDescription')).toBe(false)
    expect(fake.calls.some((c) => c.name === 'updateIcon')).toBe(false)
    await waitUntil(() => screen.queryByRole('dialog', { name: '编辑项目' }) === null)
    await waitUntil(() => screen.queryByText('已更新项目「研发改名」信息。') !== null)

    // Edit rename with description and icon.
    await user.click(screen.getByRole('button', { name: '项目「研发改名」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「研发改名」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '重命名' }))
    dialog = await screen.findByRole('dialog', { name: '编辑项目' })
    fireEvent.change(within(dialog).getByLabelText('项目名称'), { target: { value: '研发再改' } })
    fireEvent.change(within(dialog).getByLabelText('简介（可选）'), { target: { value: '新描述' } })
    await user.click(within(dialog).getByRole('radio', { name: '研究' }))
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => fake.calls.some((c) => c.name === 'updateIcon'))
    expect(fake.calls.find((c) => c.name === 'updateDescription')?.args).toEqual(['p1', '新描述'])
    expect(fake.calls.find((c) => c.name === 'updateIcon')?.args).toEqual(['p1', 'flask'])
    await waitUntil(() => screen.queryByRole('dialog', { name: '编辑项目' }) === null)

    // Archive error branches and success.
    const originalArchive = fake.client.setArchived
    fake.client.setArchived = mock(async () => {
      throw new Error('归档失败')
    })
    await user.click(screen.getByRole('button', { name: '项目「研发再改」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「研发再改」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('归档失败') !== null)
    fake.client.setArchived = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByRole('button', { name: '项目「研发再改」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「研发再改」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('更新归档状态失败。') !== null)
    fake.client.setArchived = originalArchive
    await user.click(screen.getByRole('button', { name: '项目「研发再改」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「研发再改」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('项目已归档，仍可随时查看与恢复。') !== null)
    await waitUntil(() => screen.queryByText('研发再改') === null)

    // Unarchive archived card.
    await user.click(screen.getByRole('switch'))
    await waitUntil(() => screen.queryByText('旧项目') !== null)
    await user.click(screen.getByRole('button', { name: '项目「旧项目」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「旧项目」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '取消归档' }))
    await waitUntil(() => screen.queryByText('项目已取消归档。') !== null)

    // Delete errors (impact/remove, Error/non-Error) and cancel/success.
    const originalImpact = fake.client.deleteImpact
    fake.client.deleteImpact = mock(async () => {
      throw new Error('影响失败')
    })
    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    await waitUntil(() => screen.queryByText('影响失败') !== null)
    fake.client.deleteImpact = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    await waitUntil(() => screen.queryByText('无法读取删除影响。') !== null)
    fake.client.deleteImpact = originalImpact

    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    let confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    expect(confirm.textContent).toContain('「设计」包含 0 个会话、0 件作品和 0 条资料绑定。')
    await user.click(within(confirm).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    const originalRemove = fake.client.remove
    fake.client.remove = mock(async () => {
      throw new Error('移除失败')
    })
    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移除项目' }))
    await waitUntil(() => screen.queryByText('移除失败') !== null)
    fake.client.remove = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移除项目' }))
    await waitUntil(() => screen.queryByText('移除项目失败。') !== null)
    fake.client.remove = originalRemove
    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移除项目' }))
    await waitUntil(() => screen.queryByText(/已移除项目，0 个会话已转为独立会话/) !== null)
    expect(onProjectsChanged).toHaveBeenCalled()
  })

  it('handles list loading/error states for both Error and non-Error rejections', async () => {
    const fake = createFakeBackend([makeProject()], [makeDetail(makeProject())])
    fake.client.list = mock(async () => {
      throw new Error('列表失败')
    })
    const { rerender } = render(
      <ProjectsView
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByText('列表失败') !== null)
    fake.client.list = mock(async () => {
      throw 'raw-list-error'
    })
    rerender(
      <ProjectsView
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        key="err2"
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByText('加载项目列表失败。') !== null)
  })

  it('shows detail loading/failure states and retries back to list', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({ id: 'p1', name: '研发项目' })
    const fake = createFakeBackend([p1], [makeDetail(p1)])
    const pendingGet = makeDeferred<ProjectDetail>()
    fake.client.get = mock(() => pendingGet.promise)
    render(
      <ControlledProjects
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await user.click(await screen.findByText('研发项目'))
    await waitUntil(() => screen.queryByRole('button', { name: '返回项目列表' }) !== null)
    expect(screen.getByText('正在加载…')).toBeTruthy()
    await act(async () => {
      pendingGet.reject(new Error('详情失败'))
    })
    await waitUntil(() => screen.queryByText('详情失败') !== null)
    expect(screen.getByText('未能加载该项目')).toBeTruthy()
    await user.click(screen.getAllByRole('button', { name: '返回项目列表' })[0]!)
    await waitUntil(() => screen.queryByText('研发项目') !== null)

    fake.client.get = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByText('研发项目'))
    await waitUntil(() => screen.queryByText('加载项目详情失败。') !== null)
    await user.click(screen.getAllByRole('button', { name: '返回项目列表' })[0]!)
    await waitUntil(() => screen.queryByText('研发项目') !== null)

    fake.client.get = async (id) => {
      const d = fake.details.get(id)
      if (!d) throw new Error('项目不存在')
      return d
    }
    await user.click(screen.getByText('研发项目'))
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)
    expect(screen.getByText('本项目暂无会话。')).toBeTruthy()
    await user.click(screen.getByRole('tab', { name: '作品' }))
    await waitUntil(() => screen.queryByText('暂无作品') !== null)
  })

  it('supports uncontrolled selection and stale style results after leaving detail', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({ id: 'p1', name: '项目一' })
    const p2 = makeProject({ id: 'p2', name: '项目二' })
    const fake = createFakeBackend([p1, p2], [makeDetail(p1), makeDetail(p2)])
    const pending = makeDeferred<Project>()
    const originalUpdateStyle = fake.client.updateStyleOverride
    const calls: unknown[][] = []
    fake.client.updateStyleOverride = mock((projectId, override) => {
      calls.push([projectId, override])
      return pending.promise
    })
    render(
      <ProjectsView
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(
      () => screen.queryByText('项目一') !== null && screen.queryByText('项目二') !== null,
    )
    await user.click(screen.getByText('项目一').closest('button')!)
    await waitUntil(() => screen.queryByRole('heading', { name: '项目一' }) !== null)
    await user.click(screen.getByRole('tab', { name: '指令与风格' }))
    await user.click(screen.getByRole('combobox', { name: '项目风格' }))
    const list = await screen.findByRole('listbox')
    await user.click(within(list).getByText('项目自定义'))
    expect(calls.length).toBe(1)
    await user.click(screen.getByRole('button', { name: '返回项目列表' }))
    await waitUntil(() => screen.queryByText('项目二') !== null)
    await act(async () => {
      pending.resolve({
        ...p1,
        styleOverride: { mode: 'custom', config: DEFAULT_STYLE_CONFIG },
      })
    })
    expect(screen.getByText('项目一')).toBeTruthy()
    expect(fake.calls.some((c) => c.name === 'get' && c.args[0] === 'p1')).toBe(true)
    fake.client.updateStyleOverride = originalUpdateStyle
  })

  it('handles detail conversations, create/move flows, detail menu, archive/delete', async () => {
    const user = userEvent.setup()
    const conv1 = makeConversation({ id: 'c1', title: '会话一', projectId: 'p1' })
    const conv2 = makeConversation({ id: 'c2', title: '会话二', projectId: 'p1', archived: true })
    const convOut = makeConversation({ id: 'c3', title: '外部会话', projectId: 'p2' })
    const convInd = makeConversation({ id: 'c4', title: '独立会话', projectId: null })
    const p1 = makeProject({ id: 'p1', name: '研发项目', description: '项目简介' })
    const fake = createFakeBackend([p1], [
      makeDetail(p1, {
        conversations: [conv1, conv2],
        artifacts: [makeArtifactItem()],
        assets: [makeBinding()],
      }),
    ])
    const onOpenConversation = mock((_id: string) => {})
    const onProjectsChanged = mock(() => {})
    let createImpl = async (): Promise<Conversation | undefined> =>
      makeConversation({ id: 'new-conv', title: '新会话', projectId: 'p1' })
    const createSpy = stubApi('conversationCreate', (...args: unknown[]) => createImpl(...(args as [])))
    const { rerender } = render(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[conv1, conv2, convOut, convInd]}
        activeConversationId="c1"
        onOpenConversation={onOpenConversation}
        onOpenArtifact={() => {}}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)
    expect(screen.getByText('项目简介')).toBeTruthy()
    expect(screen.getByRole('tab', { name: '会话' }).getAttribute('aria-selected')).toBe('true')

    // Create conversation pending state and success.
    const createDeferred = makeDeferred<Conversation>()
    createImpl = () => createDeferred.promise
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    expect(screen.getByRole('button', { name: '创建中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      createDeferred.resolve(makeConversation({ id: 'new-conv', title: '新会话', projectId: 'p1' }))
    })
    await waitUntil(() => onOpenConversation.mock.calls.some((c) => c[0] === 'new-conv'))
    expect(onProjectsChanged).toHaveBeenCalled()
    expect(createSpy).toHaveBeenCalledWith('新会话', 'p1')
    await waitUntil(() => screen.queryByRole('button', { name: '新建会话' }) !== null)

    // Store-level create failure returns null -> explicit error.
    createImpl = async () => {
      throw new Error('底层创建失败')
    }
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => screen.queryByText('新建会话失败。') !== null)
    expect(screen.getByRole('button', { name: '新建会话' }).hasAttribute('disabled')).toBe(false)

    // refresh failure (Error) inside handleCreateConversation catch.
    createImpl = async () => makeConversation({ id: 'new-conv-2', title: '新会话2', projectId: 'p1' })
    onProjectsChanged.mockImplementationOnce(() => {
      throw new Error('刷新失败')
    })
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => screen.queryByText('刷新失败') !== null)

    // non-Error failure inside handleCreateConversation catch (onOpenConversation throws).
    createImpl = async () => makeConversation({ id: 'new-conv-3', title: '新会话3', projectId: 'p1' })
    onOpenConversation.mockImplementationOnce(() => {
      throw 'raw-open'
    })
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => screen.queryByText('新建会话失败。') !== null)
    await waitUntil(() => screen.queryByRole('button', { name: '新建会话' }) !== null)

    // Conversations tab rows/open actions and archived badge.
    await user.click(screen.getByText('会话一').closest('button')!)
    expect(onOpenConversation).toHaveBeenCalledWith('c1')
    const conv2Row = screen.getByText('会话二').closest('li')!
    expect(within(conv2Row).getByText('已归档')).toBeTruthy()
    await user.click(within(conv2Row).getByRole('button', { name: /打开/ }))
    expect(onOpenConversation).toHaveBeenCalledWith('c2')

    // Move another conversation into project.
    const moveCombo = screen.getByRole('combobox', { name: '选择要移入的会话' })
    await user.click(moveCombo)
    const moveList = await screen.findByRole('listbox')
    expect(within(moveList).getByText('将从原项目迁移')).toBeTruthy()
    expect(within(moveList).getAllByText('独立会话').length).toBeGreaterThan(0)
    await user.click(within(moveList).getByText('外部会话'))
    await user.click(screen.getByRole('button', { name: '移入项目' }))
    await waitUntil(() => fake.calls.some((c) => c.name === 'moveConversation' && c.args[0] === 'c3'))
    expect(fake.calls.find((c) => c.name === 'moveConversation')?.args).toEqual(['c3', 'p1'])
    await waitUntil(() => screen.queryByText('已移入本项目。') !== null)

    // Move conversation errors Error and non-Error, then move out success.
    const originalMove = fake.client.moveConversation
    fake.client.moveConversation = mock(async () => {
      throw new Error('移动失败')
    })
    await user.click(moveCombo)
    let list = await screen.findByRole('listbox')
    await user.click(within(list).getByRole('option', { name: /独立会话/ }))
    await user.click(screen.getByRole('button', { name: '移入项目' }))
    await waitUntil(() => screen.queryByText('移动失败') !== null)
    fake.client.moveConversation = mock(async () => {
      throw 'bad'
    })
    await user.click(moveCombo)
    list = await screen.findByRole('listbox')
    await user.click(within(list).getByRole('option', { name: /独立会话/ }))
    await user.click(screen.getByRole('button', { name: '移入项目' }))
    await waitUntil(() => screen.queryByText('移动会话失败。') !== null)
    fake.client.moveConversation = originalMove

    const row1 = screen.getByText('会话一').closest('li')!
    await user.click(within(row1).getByRole('button', { name: '移出为独立' }))
    await waitUntil(() => screen.queryByText('已移出为独立会话。') !== null)
    await waitUntil(() => screen.queryByText('会话一') === null)

    // Empty available conversations disables move controls.
    rerender(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[conv1, conv2]}
        activeConversationId="c1"
        onOpenConversation={onOpenConversation}
        onOpenArtifact={() => {}}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(
      () =>
        screen
          .queryByRole('combobox', { name: '选择要移入的会话' })
          ?.textContent?.includes('没有其他可移入的会话') ?? false,
    )
    expect(screen.getByRole('combobox', { name: '选择要移入的会话' }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: '移入项目' }).hasAttribute('disabled')).toBe(true)

    // Detail menu outside/Escape, rename dialog, archive errors and success.
    const openDetailMenu = async () => {
      await user.click(screen.getByRole('button', { name: '项目操作' }))
      return screen.findByRole('menu', { name: '项目操作' })
    }
    let menu = await openDetailMenu()
    fireEvent.pointerDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '项目操作' }) === null)
    menu = await openDetailMenu()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '项目操作' }) === null)
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '重命名' }))
    const editDialog = await screen.findByRole('dialog', { name: '编辑项目' })
    await user.click(within(editDialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '编辑项目' }) === null)

    const originalArchived = fake.client.setArchived
    fake.client.setArchived = mock(async () => {
      throw new Error('归档失败')
    })
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('归档失败') !== null)
    fake.client.setArchived = mock(async () => {
      throw 'bad'
    })
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('更新归档状态失败。') !== null)
    fake.client.setArchived = originalArchived
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('项目已归档，仍可随时查看与恢复。') !== null)
    await waitUntil(() => fake.calls.some((c) => c.name === 'setArchived' && c.args[1] === true))
    await waitUntil(() => screen.queryAllByText('已归档').length >= 1)

    // Delete project: cancel, impact error, remove errors and success (while selected).
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    let confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    expect(confirm.textContent).toContain('「研发项目」包含')
    expect(confirm.textContent).toContain('移除项目仅解除归属')
    await user.click(within(confirm).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    const originalImpact = fake.client.deleteImpact
    fake.client.deleteImpact = mock(async () => {
      throw new Error('影响失败')
    })
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    await waitUntil(() => screen.queryByText('影响失败') !== null)
    fake.client.deleteImpact = originalImpact

    const originalRemove = fake.client.remove
    fake.client.remove = mock(async () => {
      throw new Error('移除失败')
    })
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移除项目' }))
    await waitUntil(() => screen.queryByText('移除失败') !== null)
    fake.client.remove = mock(async () => {
      throw 'bad'
    })
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移除项目' }))
    await waitUntil(() => screen.queryByText('移除项目失败。') !== null)
    fake.client.remove = originalRemove
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移除项目' }))
    await waitUntil(() => screen.queryByText(/已移除项目，\d+ 个会话已转为独立会话/) !== null)
    await waitUntil(() => screen.queryByText('暂无项目') !== null)
  })

  it('handles artifacts copy, asset toggles/detach/import and errors', async () => {
    const user = userEvent.setup()
    const conv1 = makeConversation({ id: 'c1', title: '会话一', projectId: 'p1' })
    const conv2 = makeConversation({ id: 'c2', title: '会话二', projectId: null })
    const p1 = makeProject({ id: 'p1', name: '研发项目' })
    const art1 = makeArtifactItem({ artifactId: 'art1', title: '销售图表', currentVersionId: 'v1' })
    const binding1 = makeBinding({
      projectId: 'p1',
      asset: makeAsset({ id: 'a1', originalName: 'notes.txt' }),
      displayName: '资料一',
    })
    const binding2 = makeBinding({
      projectId: 'p1',
      asset: makeAsset({
        id: 'a2',
        originalName: 'pending.pdf',
        kind: 'pdf',
        parseStatus: 'pending',
        confirmed: false,
        sizeBytes: 2048,
      }),
      displayName: '待确认资料',
    })
    const fake = createFakeBackend([p1], [
      makeDetail(p1, {
        conversations: [conv1],
        artifacts: [art1],
        assets: [binding1, binding2],
      }),
    ])
    const onOpenArtifact = mock((_c: string, _a: string, _v: string | null) => {})
    render(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[conv1, conv2]}
        activeConversationId="c1"
        onOpenConversation={() => {}}
        onOpenArtifact={onOpenArtifact}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)

    // Artifacts tab open/copy success/failure.
    await user.click(screen.getByRole('tab', { name: '作品' }))
    await waitUntil(() => screen.queryByText('销售图表') !== null)
    expect(screen.getByText('图表')).toBeTruthy()
    expect(screen.getByText('会话一')).toBeTruthy()
    await user.click(screen.getByText('销售图表').closest('button')!)
    expect(onOpenArtifact).toHaveBeenCalledWith('c1', 'art1', 'v1')
    const artRow = screen.getByText('销售图表').closest('li')!
    await user.click(within(artRow).getByRole('button', { name: /打开/ }))
    expect(onOpenArtifact).toHaveBeenCalledTimes(2)

    await user.click(within(artRow).getByRole('button', { name: /复制/ }))
    let dialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => screen.queryByText('已复制「副本作品」') !== null)
    expect(fake.calls.some((c) => c.name === 'copyArtifact')).toBe(true)
    expect(screen.queryByRole('dialog', { name: '复制作品到会话' })).toBeNull()

    const originalCopy = fake.libraryClient.copyArtifact
    fake.libraryClient.copyArtifact = mock(async () => {
      throw new Error('复制失败')
    })
    await user.click(within(artRow).getByRole('button', { name: /复制/ }))
    dialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => within(dialog).queryByText('复制失败') !== null)
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '复制作品到会话' }) === null)
    fake.libraryClient.copyArtifact = originalCopy

    // Assets tab display and context toggle errors/success.
    await user.click(screen.getByRole('tab', { name: '资料' }))
    await waitUntil(() => screen.queryByText('资料一') !== null)
    expect(screen.getByText('待确认资料')).toBeTruthy()
    expect(screen.getByText('待确认')).toBeTruthy()
    expect(screen.getByText('解析中')).toBeTruthy()
    const disabledSwitch = document.getElementById('mc-proj-asset-a2') as HTMLButtonElement
    expect(disabledSwitch.disabled).toBe(true)

    const originalSetSelected = fake.client.setAssetSelected
    fake.client.setAssetSelected = mock(async () => {
      throw new Error('切换失败')
    })
    await user.click(document.getElementById('mc-proj-asset-a1')!)
    await waitUntil(() => screen.queryByText('切换失败') !== null)
    fake.client.setAssetSelected = mock(async () => {
      throw 'bad'
    })
    await user.click(document.getElementById('mc-proj-asset-a1')!)
    await waitUntil(() => screen.queryByText('更新资料设置失败。') !== null)
    fake.client.setAssetSelected = originalSetSelected
    await user.click(document.getElementById('mc-proj-asset-a1')!)
    await waitUntil(() => screen.queryByText('已开启用于对话') !== null)
    await waitUntil(() => document.getElementById('mc-proj-asset-a1')?.getAttribute('aria-checked') === 'true')
    await user.click(document.getElementById('mc-proj-asset-a1')!)
    await waitUntil(() => screen.queryByText('已关闭用于对话') !== null)

    // Detach errors, cancel and success.
    const originalDetach = fake.client.detachAsset
    fake.client.detachAsset = mock(async () => {
      throw new Error('移出失败')
    })
    await user.click(screen.getByRole('button', { name: '移出项目 资料一' }))
    let confirm = await screen.findByRole('alertdialog', { name: '移出项目资料？' })
    expect(confirm.textContent).toContain('仅解除「资料一」与当前项目的绑定')
    await user.click(within(confirm).getByRole('button', { name: '确认移出' }))
    await waitUntil(() => screen.queryByText('移出失败') !== null)
    fake.client.detachAsset = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByRole('button', { name: '移出项目 资料一' }))
    confirm = await screen.findByRole('alertdialog', { name: '移出项目资料？' })
    await user.click(within(confirm).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getByRole('button', { name: '移出项目 资料一' }))
    confirm = await screen.findByRole('alertdialog', { name: '移出项目资料？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移出' }))
    await waitUntil(() => screen.queryByText('移出资料失败。') !== null)
    fake.client.detachAsset = originalDetach
    await user.click(screen.getByRole('button', { name: '移出项目 资料一' }))
    confirm = await screen.findByRole('alertdialog', { name: '移出项目资料？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移出' }))
    await waitUntil(() => screen.queryByText('已从项目移除「资料一」') !== null)
    await waitUntil(() => screen.queryByText('资料一') === null)

    // Import validation and all result branches.
    const input = document.querySelector('input[type="file"]') as HTMLInputElement
    const setFiles = (files: File[] | null) => {
      Object.defineProperty(input, 'files', { value: files, configurable: true })
      fireEvent.change(input)
    }
    await user.click(screen.getByRole('button', { name: /添加资料/ }))
    setFiles(null)
    setFiles([])
    setFiles(Array.from({ length: 11 }, (_, i) => new File(['x'], `f${i}.txt`, { type: 'text/plain' })))
    await waitUntil(() => screen.queryByText(/单次最多添加 10 个附件/) !== null)
    setFiles([new File(['x'], 'macro.docm')])
    await waitUntil(() => screen.queryByText(/不支持含宏或脚本的文件/) !== null)

    const importDeferred = makeDeferred<Awaited<ReturnType<typeof api.attachmentImportBytes>>>()
    const importSpy = stubApi('attachmentImportBytes', () => importDeferred.promise)
    const originalAttach = fake.client.attachAsset
    const attachCalls: unknown[][] = []
    fake.client.attachAsset = mock(async (...args: unknown[]) => {
      attachCalls.push(args)
      if (attachCalls.length === 2) throw new Error('bind failed')
      return binding1
    }) as typeof fake.client.attachAsset
    setFiles([
      new File(['hello'], 'one.txt', { type: 'text/plain' }),
      new File(['world'], 'two.txt', { type: 'text/plain' }),
    ])
    expect(screen.getByRole('button', { name: '导入中…' }).hasAttribute('disabled')).toBe(true)
    await waitUntil(() => importSpy.mock.calls.length === 1)
    const [encodedItems, jobId] = importSpy.mock.calls[0]!
    expect(jobId).toBeNull()
    expect(encodedItems.map((i: { originalName: string }) => i.originalName)).toEqual(['one.txt', 'two.txt'])
    expect(encodedItems[0]?.confirmed).toBe(true)
    expect(encodedItems[0]?.base64Data).toBe('aGVsbG8=')
    await act(async () => {
      importDeferred.resolve({
        assets: [
          makeAsset({ id: 'new-a', originalName: 'one.txt' }),
          makeAsset({ id: 'new-b', originalName: 'two.txt' }),
        ],
        rejected: [{ name: 'bad.exe', reason: '不支持的文件格式（.exe）' }],
      })
    })
    await waitUntil(() => screen.queryByText('已添加 1 个资料。') !== null)
    expect(attachCalls).toHaveLength(2)
    expect(attachCalls[0]?.[2]).toBeNull()
    expect(attachCalls[0]?.[3]).toBeNull()
    expect(attachCalls[0]?.[4]).toBe(false)

    // Bind failure only, boundCount 0 -> no success note added.
    let bindOnlyAttempts = 0
    fake.client.attachAsset = mock(async () => {
      bindOnlyAttempts += 1
      throw new Error('bind only failed')
    }) as typeof fake.client.attachAsset
    importSpy.mockResolvedValueOnce({
      assets: [makeAsset({ id: 'only-a', originalName: 'only.txt' })],
      rejected: [],
    })
    setFiles([new File(['only'], 'only.txt', { type: 'text/plain' })])
    await waitUntil(() => bindOnlyAttempts === 1)
    await waitUntil(() => screen.queryByRole('button', { name: '添加资料' }) !== null)

    // Clean import (no rejected/no bind failures).
    fake.client.attachAsset = originalAttach
    importSpy.mockResolvedValueOnce({
      assets: [makeAsset({ id: 'clean-a', originalName: 'clean.txt' })],
      rejected: [],
    })
    setFiles([new File(['clean'], 'clean.txt', { type: 'text/plain' })])
    await waitUntil(() => fake.calls.some((c) => c.name === 'attachAsset' && c.args[1] === 'clean-a'))
    await waitUntil(() => screen.queryByText('已添加 1 个资料。') !== null)

    // Import error branches.
    importSpy.mockRejectedValueOnce(new Error('导入失败'))
    setFiles([new File(['hello'], 'three.txt', { type: 'text/plain' })])
    await waitUntil(() => screen.queryByText('导入失败') !== null)
    importSpy.mockRejectedValueOnce('raw')
    setFiles([new File(['hello'], 'four.txt', { type: 'text/plain' })])
    await waitUntil(() => screen.queryByText('添加资料失败。') !== null)
  })

  it('handles instructions, style overrides, debounce timers, history and errors', async () => {
    const user = userEvent.setup()
    const pack1: CustomStylePack = {
      id: 'pack1',
      name: '团队风格',
      description: '团队描述',
      config: { ...DEFAULT_STYLE_CONFIG, languageStyle: 'direct', extraNote: '补充' },
      createdAt: 1,
      updatedAt: 1,
    }
    const pack2: CustomStylePack = {
      id: 'pack2',
      name: '纯标签包',
      description: '   ',
      config: { ...DEFAULT_STYLE_CONFIG, directConclusion: true },
      createdAt: 1,
      updatedAt: 1,
    }
    const pack3: CustomStylePack = {
      id: 'pack3',
      name: '空白描述包',
      description: '',
      config: { ...DEFAULT_STYLE_CONFIG },
      createdAt: 1,
      updatedAt: 1,
    }
    getState().stylePacks = [pack1, pack2, pack3]
    const profile: StyleProfile = { activePackId: null, config: DEFAULT_STYLE_CONFIG }
    getState().preferences = { ...getState().preferences, styleProfile: profile }

    const rev1 = makeRevision({ id: 'rev1', content: '原项目指令', revision: 1 })
    const rev2 = makeRevision({ id: 'rev2', content: '', revision: 2 })
    const rev0 = makeRevision({ id: 'rev0', content: '旧指令', revision: 3 })
    const p1 = makeProject({
      id: 'p1',
      name: '研发项目',
      currentInstructionRevisionId: 'rev1',
      currentInstructionRevision: 1,
      styleOverride: { mode: 'custom', config: { ...DEFAULT_STYLE_CONFIG, extraNote: '原注' } },
    })
    const p2 = makeProject({ id: 'p2', name: '其他项目' })
    const fake = createFakeBackend([p1, p2], [
      makeDetail(p1, {
        currentInstructions: rev1,
        instructionHistory: [rev1, rev2, rev0],
      }),
      makeDetail(p2),
    ])
    const onProjectsChanged = mock(() => {})
    const originalUpdateStyle = fake.client.updateStyleOverride
    const { unmount } = render(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)
    await user.click(screen.getByRole('tab', { name: '指令与风格' }))
    await waitUntil(() => screen.queryByRole('combobox', { name: '项目风格' }) !== null)
    expect(screen.getByRole('combobox', { name: '项目风格' }).textContent).toContain('项目自定义')
    let noteArea = (await screen.findByLabelText(/补充风格说明/)) as HTMLTextAreaElement
    expect(noteArea.value).toBe('原注')

    // History toggle.
    const historyButton = screen.getByRole('button', { name: '历史记录' })
    expect(historyButton.getAttribute('aria-expanded')).toBe('false')
    await user.click(historyButton)
    await waitUntil(() => screen.queryByText('（空指令）') !== null)
    expect(screen.getByText('旧指令')).toBeTruthy()
    expect(screen.getByText('当前')).toBeTruthy()
    expect(historyButton.getAttribute('aria-expanded')).toBe('true')
    await user.click(historyButton)
    await waitUntil(() => screen.queryByText('（空指令）') === null)

    // Open style select; verify groups and custom pack description fallbacks.
    const openStyleList = async () => {
      await user.click(screen.getByRole('combobox', { name: '项目风格' }))
      return screen.findByRole('listbox')
    }
    let styleList = await openStyleList()
    expect(within(styleList).getByText('继承全局')).toBeTruthy()
    expect(within(styleList).getByText('项目自定义')).toBeTruthy()
    expect(within(styleList).getByText('团队风格')).toBeTruthy()
    expect(within(styleList).getByText('团队描述')).toBeTruthy()
    expect(within(styleList).getByText('纯标签包')).toBeTruthy()
    expect(within(styleList).getByText('结论先行')).toBeTruthy()
    expect(within(styleList).getByText('空白描述包')).toBeTruthy()
    expect(within(styleList).getByText('自定义风格包')).toBeTruthy()
    await user.click(within(styleList).getByText('团队风格'))
    await waitUntil(() => screen.queryByText('已更新项目风格') !== null)
    let overrideCall = fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)!
    expect(overrideCall.args[1]).toEqual({
      mode: 'pack',
      packId: 'custom:pack1',
      snapshot: pack1.config,
    })
    expect(screen.getByText('补充说明：补充')).toBeTruthy()

    // Pack -> custom via button.
    await user.click(screen.getByRole('button', { name: '改为自定义微调' }))
    await waitUntil(() => screen.queryByText('已切换为项目自定义风格') !== null)
    overrideCall = fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)!
    expect(overrideCall.args[1]).toEqual({ mode: 'custom', config: pack1.config })
    noteArea = screen.getByLabelText(/补充风格说明/) as HTMLTextAreaElement
    expect(noteArea.value).toBe('补充')

    // Deferred style update shows disabled controls.
    const styleDeferred = makeDeferred<Project>()
    fake.client.updateStyleOverride = mock(() => styleDeferred.promise)
    await user.click(screen.getByRole('switch', { name: '结论先行' }))
    expect(screen.getByRole('combobox', { name: '项目风格' }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: '恢复继承全局' }).hasAttribute('disabled')).toBe(true)
    const expectedConfig: StyleConfig = { ...pack1.config, directConclusion: true }
    const curProject = fake.projects.get('p1')!
    await act(async () => {
      styleDeferred.resolve({
        ...curProject,
        styleOverride: { mode: 'custom', config: expectedConfig },
      })
    })
    await waitUntil(() => !screen.getByRole('combobox', { name: '项目风格' }).hasAttribute('disabled'))
    fake.client.updateStyleOverride = originalUpdateStyle

    // Debounced extraNote persistence; consecutive edits reset the pending timer.
    const beforeNoteCalls = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    fireEvent.change(screen.getByLabelText(/补充风格说明/), { target: { value: '新补充' } })
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').length).toBe(beforeNoteCalls)
    fireEvent.change(screen.getByLabelText(/补充风格说明/), { target: { value: '再补充' } })
    await waitUntil(
      () => fake.calls.filter((c) => c.name === 'updateStyleOverride').length > beforeNoteCalls,
    )
    const noteOverride = fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)!.args[1] as {
      mode: string
      config: StyleConfig
    }
    expect(noteOverride.mode).toBe('custom')
    expect(noteOverride.config.extraNote).toBe('再补充')

    // Pending style timer cleared when switching style to inherit.
    const pendingBeforeInherit = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    fireEvent.change(screen.getByLabelText(/补充风格说明/), { target: { value: '待取消' } })
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('继承全局'))
    await waitUntil(() => screen.queryByText('已恢复继承全局风格') !== null)
    const callsAfterInherit = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    expect(callsAfterInherit).toBeGreaterThan(pendingBeforeInherit)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 400))
    })
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').length).toBe(callsAfterInherit)

    // Switch custom -> pack3 empty summary -> inherit dropdown; then custom + restore button.
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('空白描述包'))
    await waitUntil(() => screen.queryByText('默认平衡') !== null)
    expect(screen.queryByText(/补充说明/)).toBeNull()
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('继承全局'))
    await waitUntil(() => fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)?.args[1] === null)
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('项目自定义'))
    await waitUntil(() => screen.queryByRole('button', { name: '恢复继承全局' }) !== null)
    await user.click(screen.getByRole('button', { name: '恢复继承全局' }))
    await waitUntil(() => screen.queryByLabelText(/补充风格说明/) === null)

    // Save instructions pending + success + history update.
    const originalUpdateInstructions = fake.client.updateInstructions
    const instructionsDeferred = makeDeferred<ProjectInstructionRevision>()
    fake.client.updateInstructions = mock(() => instructionsDeferred.promise)
    const instructionsArea = screen.getByLabelText('项目指令') as HTMLTextAreaElement
    expect(instructionsArea.value).toBe('原项目指令')
    fireEvent.change(instructionsArea, { target: { value: '新项目指令' } })
    await user.click(screen.getByRole('button', { name: '保存' }))
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    const newRevision = makeRevision({ id: 'rev-new', content: '新项目指令', revision: 4 })
    const detail = fake.details.get('p1')!
    const projectNow = fake.projects.get('p1')!
    const updatedProject = {
      ...projectNow,
      currentInstructionRevisionId: 'rev-new',
      currentInstructionRevision: 4,
    }
    fake.projects.set('p1', updatedProject)
    detail.currentInstructions = newRevision
    detail.instructionHistory = [newRevision, ...detail.instructionHistory]
    detail.project = updatedProject
    await act(async () => {
      instructionsDeferred.resolve(newRevision)
    })
    await waitUntil(() => screen.queryByText('已保存') !== null)
    await waitUntil(() => (screen.getByLabelText('项目指令') as HTMLTextAreaElement).value === '新项目指令')
    await user.click(screen.getByRole('button', { name: '历史记录' }))
    await waitUntil(() => screen.getAllByText('新项目指令').length >= 2)
    expect(screen.getAllByText('当前').length).toBe(1)
    await user.click(screen.getByRole('button', { name: '历史记录' }))

    // Instruction save errors.
    fake.client.updateInstructions = mock(async () => {
      throw new Error('指令失败')
    })
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByText('指令失败') !== null)
    fake.client.updateInstructions = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByText('保存项目指令失败。') !== null)
    fake.client.updateInstructions = originalUpdateInstructions

    // Style persist errors Error and non-Error.
    fake.client.updateStyleOverride = mock(async () => {
      throw new Error('风格失败')
    })
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('高效搭档'))
    await waitUntil(() => screen.queryByText('风格失败') !== null)
    fake.client.updateStyleOverride = mock(async () => {
      throw 'bad'
    })
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('深度顾问'))
    await waitUntil(() => screen.queryByText('更新项目风格失败。') !== null)
    fake.client.updateStyleOverride = originalUpdateStyle

    // Pending debounce cleared when leaving detail to list.
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('项目自定义'))
    await waitUntil(() => screen.queryByRole('button', { name: '恢复继承全局' }) !== null)
    noteArea = (await screen.findByLabelText(/补充风格说明/)) as HTMLTextAreaElement
    fireEvent.change(noteArea, { target: { value: '离开前改动' } })
    const callsBeforeBack = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    await user.click(screen.getByRole('button', { name: '返回项目列表' }))
    await waitUntil(() => screen.queryByText('其他项目') !== null)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 400))
    })
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').length).toBe(callsBeforeBack)

    // Pending debounce cleared on unmount (effect cleanup).
    await user.click(screen.getByText('研发项目'))
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)
    await user.click(screen.getByRole('tab', { name: '指令与风格' }))
    noteArea = (await screen.findByLabelText(/补充风格说明/)) as HTMLTextAreaElement
    fireEvent.change(noteArea, { target: { value: '卸载前改动' } })
    const callsBeforeUnmount = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    unmount()
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 400))
    })
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').length).toBe(callsBeforeUnmount)
  })
})

describe('ProjectsView · board, brand, workflow, impact and transfer tabs', () => {
  it('exercises board send, impact analysis, brand/workflow/transfer panels and empty impact state', async () => {
    const user = userEvent.setup()
    const conv1 = makeConversation({ id: 'c1', title: '会话一', projectId: 'p1' })
    const p1 = makeProject({ id: 'p1', name: '研发项目' })
    const art1 = makeArtifactItem({ artifactId: 'art1', title: '版本图', currentVersionId: 'v2', versionCount: 2 })
    const art2 = makeArtifactItem({ artifactId: 'art2', title: '单版本图', currentVersionId: 'sv1', versionCount: 1 })
    const fake = createFakeBackend([p1], [
      makeDetail(p1, { conversations: [conv1], artifacts: [art1, art2] }),
    ])
    const onOpenConversation = mock(() => {})

    stubApi('projectBoardGet', async (projectId: string) => ({
      projectId,
      nodes: [],
      edges: [],
      transform: { x: 0, y: 0, scale: 1 },
    }))
    const boardSave = stubApi('projectBoardSave', async (board: any) => board)
    const boardPreview = stubApi('projectBoardBuildAiPreview', async (projectId: string, selection: string[]) => ({
      projectId,
      selection,
      previewItems: [{ id: 'note-1', kind: 'note', label: '便签 1', x: 0, y: 0, width: 164, height: 88 }],
      consentRequired: true,
    }))
    let createdConversation: Conversation | undefined = makeConversation({
      id: 'board-conv',
      title: '画布框选交 AI (1 项)',
      projectId: 'p1',
    })
    const conversationCreate = stubApi('conversationCreate', async () => createdConversation)
    stubApi('projectList', async () => [])

    const brandGet = stubApi('projectBrandGet', async (projectId: string) => ({
      projectId,
      palette: { primary: '#112233' },
      fontRefs: [],
      assetIds: [],
      updatedAt: 1,
    }))
    stubApi('projectBrandSave', async (projectId: string, palette: Record<string, unknown>, fontRefs: string[], assetIds: string[]) => ({
      projectId,
      palette,
      fontRefs,
      assetIds,
      updatedAt: 2,
    }))
    stubApi('projectBrandPreviewDiff', async (projectId: string) => ({
      projectId,
      changes: ['主色调整'],
      fontFallbacks: [],
    }))
    stubApi('libraryListArtifacts', async () => ({ items: [], total: 0, hasMore: false }))
    stubApi('projectListAssets', async () => [])
    stubApi('workflowList', async () => [])
    stubApi('workflowSaveFromSession', async () => ({ id: 'wf1', projectId: 'p1', name: 'wf', steps: [], params: [], createdAt: 1, updatedAt: 1 }))
    stubApi('workflowRunStart', async () => ({ runId: 'r1', workflowId: 'wf1', status: 'ok', completedStepIds: [], outputs: {} }))
    stubApi('workflowRunResume', async () => ({ runId: 'r1', workflowId: 'wf1', status: 'ok', completedStepIds: [], outputs: {} }))
    const historyDeferred = makeDeferred<Array<{ id: string; versionNumber: number }>>()
    let historyCall = 0
    const historySpy = stubApi('artifactHistory', async (artifactId: string) => {
      historyCall += 1
      if (historyCall === 1) return historyDeferred.promise
      if (artifactId === 'art2') return [{ id: 'sv1', versionNumber: 1 }]
      return [
        { id: 'v1', versionNumber: 1 },
        { id: 'v2', versionNumber: 2 },
      ]
    })
    const impactSpy = stubApi('artifactDependencyImpact', async (_artifactId: string, fromVersion: string, toVersion: string) => ({
      fromVersion,
      toVersion,
      affectedIds: ['down1', 'down2'],
      cycleDetected: false,
    }))
    stubApi('artifactDependencyLink', async () => true)
    stubApi('artifactDependencyUpdateSelected', async () => ({
      updatedIds: [],
      staleIds: [],
      preservedOldPointers: [],
    }))
    const transferExport = stubApi('projectTransferExport', async () => ({
      schemaVersion: 1,
      projectId: 'p1',
      projectName: '研发项目',
      checksums: {},
      counts: {},
      excludedCategories: [],
    }))
    stubApi('projectTransferInspect', async () => ({
      schemaVersion: 1,
      projectId: 'p1',
      projectName: '研发项目',
      checksums: {},
      counts: {},
      excludedCategories: [],
    }))
    stubApi('projectTransferImport', async () => ({
      manifest: {
        schemaVersion: 1,
        projectId: 'p1',
        projectName: '研发项目',
        checksums: {},
        counts: {},
        excludedCategories: [],
      },
      idMap: {},
      importedProjectId: 'p-new',
      remappedForCollision: false,
    }))

    const { unmount: unmountMain } = render(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[conv1]}
        activeConversationId="c1"
        onOpenConversation={onOpenConversation}
        onOpenArtifact={() => {}}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)

    // Board tab: add note, select, preview and send to AI.
    await user.click(screen.getByRole('tab', { name: '自由画布' }))
    await waitUntil(() => screen.queryByText(/项目自由画布 · 0 节点/) !== null)
    await user.click(screen.getByRole('button', { name: /添加便签/ }))
    await waitUntil(() => boardSave.mock.calls.length === 1)
    await waitUntil(() => screen.queryByRole('button', { name: /便签 1/ }) !== null)
    await user.click(screen.getByRole('button', { name: /便签 1/ }))
    await user.click(screen.getByRole('button', { name: /预览所选 \(1\) 交 AI/ }))
    await waitUntil(() => boardPreview.mock.calls.length === 1)
    const sendButton = await screen.findByRole('button', { name: '授权发送' })

    // Success path.
    await user.click(sendButton)
    await waitUntil(() => screen.queryByText(/已将获准框选的 1 项画布元素写入项目会话/) !== null)
    expect(conversationCreate).toHaveBeenCalledWith('画布框选交 AI (1 项)', 'p1')
    expect(onOpenConversation).toHaveBeenCalledWith('board-conv')

    // Null result path (store-level failure).
    const rejectCreate = stubApi('conversationCreate', async () => {
      throw new Error('board create failed')
    })
    await user.click(screen.getByRole('button', { name: '授权发送' }))
    await waitUntil(() => screen.queryByText('交 AI 创建会话失败') !== null)
    rejectCreate.mockRestore()
    spies.pop()

    // Exception path inside handleSendSelection catch.
    createdConversation = undefined
    const restoreCreate = stubApi('conversationCreate', async () => undefined as unknown as Conversation)
    await user.click(screen.getByRole('button', { name: '授权发送' }))
    await waitUntil(() => screen.queryByText(/undefined|id|Cannot read/i) !== null)
    restoreCreate.mockRestore()
    spies.pop()

    // Impact tab: initial deferred load, selection analysis and errors.
    await user.click(screen.getByRole('tab', { name: '依赖影响' }))
    await waitUntil(() => screen.queryAllByText('加载版本中…').length > 0)
    expect((screen.getByRole('button', { name: '分析依赖影响' }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      historyDeferred.resolve([
        { id: 'v1', versionNumber: 1 },
        { id: 'v2', versionNumber: 2 },
      ])
    })
    await waitUntil(() => screen.queryByRole('combobox', { name: '选择起始版本' })?.hasAttribute('disabled') === false)
    expect(screen.getByRole('combobox', { name: '选择起始版本' })).toBeTruthy()
    const fromSelect = screen.getByRole('combobox', { name: '选择起始版本' }) as HTMLSelectElement
    const toSelect = screen.getByRole('combobox', { name: '选择目标版本' }) as HTMLSelectElement
    expect(fromSelect.value).toBe('v1')
    expect(toSelect.value).toBe('v2')

    // Empty artifact selection triggers loadImpactVersions empty branch.
    const artifactSelect = screen.getByRole('combobox', { name: '选择要分析依赖影响的作品' }) as HTMLSelectElement
    fireEvent.change(artifactSelect, { target: { value: '' } })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    await waitUntil(() => !fromSelect.disabled)

    // Single-version artifact shows hint; disabled analyze click cannot proceed.
    await waitUntil(() => historySpy.mock.calls.length >= 2)
    fireEvent.change(screen.getByRole('combobox', { name: '选择要分析依赖影响的作品' }), {
      target: { value: 'art2' },
    })
    await waitUntil(() => screen.queryByText(/仅有一个版本/) !== null)
    expect(historySpy.mock.calls.some((c) => c[0] === 'art2')).toBe(true)
    expect((screen.getByRole('button', { name: '分析依赖影响' }) as HTMLButtonElement).disabled).toBe(true)

    // Switch back to two-version artifact, change version selects, and analyze.
    fireEvent.change(screen.getByRole('combobox', { name: '选择要分析依赖影响的作品' }), {
      target: { value: 'art1' },
    })
    await waitUntil(() => !(screen.getByRole('combobox', { name: '选择起始版本' }) as HTMLSelectElement).disabled)
    const beforeAnalyzeHistoryCalls = historySpy.mock.calls.length
    expect(beforeAnalyzeHistoryCalls).toBeGreaterThanOrEqual(4)
    fireEvent.change(screen.getByRole('combobox', { name: '选择目标版本' }), { target: { value: 'v2' } })
    fireEvent.change(screen.getByRole('combobox', { name: '选择起始版本' }), { target: { value: 'v1' } })
    await waitUntil(() => !(screen.getByRole('button', { name: '分析依赖影响' }) as HTMLButtonElement).disabled)
    await user.click(screen.getByRole('button', { name: '分析依赖影响' }))
    await waitUntil(() => screen.queryByText(/上游版本 v1 → v2 · 影响 2 项/) !== null)
    expect(impactSpy).toHaveBeenCalledWith('art1', 'v1', 'v2')

    // Impact error Error and non-Error.
    impactSpy.mockRejectedValueOnce(new Error('分析失败'))
    await user.click(screen.getByRole('button', { name: '分析依赖影响' }))
    await waitUntil(() => screen.queryByText('分析失败') !== null)
    impactSpy.mockRejectedValueOnce('raw-impact')
    await user.click(screen.getByRole('button', { name: '分析依赖影响' }))
    await waitUntil(() => screen.queryByText('分析依赖影响失败') !== null)

    // History error Error/non-Error when switching artifact.
    historySpy.mockRejectedValueOnce(new Error('历史失败'))
    fireEvent.change(screen.getByRole('combobox', { name: '选择要分析依赖影响的作品' }), {
      target: { value: 'art2' },
    })
    await waitUntil(() => screen.queryByText('历史失败') !== null)
    historySpy.mockRejectedValueOnce('raw-history')
    fireEvent.change(screen.getByRole('combobox', { name: '选择要分析依赖影响的作品' }), {
      target: { value: 'art1' },
    })
    await waitUntil(() => screen.queryByText('加载作品版本历史失败') !== null)

    // Brand tab render.
    await user.click(screen.getByRole('tab', { name: '品牌规范' }))
    await waitUntil(() => screen.queryByText('品牌规范 · 研发项目') !== null)
    expect(brandGet).toHaveBeenCalledWith('p1')

    // Workflow tab render.
    await user.click(screen.getByRole('tab', { name: '流程' }))
    await waitUntil(() => screen.queryByText(/可重复创作流程/) !== null)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })

    // Transfer tab render and export interaction.
    await user.click(screen.getByRole('tab', { name: '迁移导出' }))
    await waitUntil(() => screen.queryByText(/项目完整迁移/) !== null)
    fireEvent.change(screen.getByPlaceholderText(/导出迁移包路径/), { target: { value: '/tmp/out.zip' } })
    await user.click(screen.getByRole('button', { name: /导出项目包/ }))
    await waitUntil(() => transferExport.mock.calls.length === 1)

    // Empty artifacts project: impact empty option/hint and preview fallback.
    unmountMain()
    const pEmpty = makeProject({ id: 'pE', name: '空作品项目' })
    const fakeEmpty = createFakeBackend([pEmpty], [makeDetail(pEmpty)])
    const { unmount } = render(
      <ControlledProjects
        initialProjectId="pE"
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        client={fakeEmpty.client}
        libraryClient={fakeEmpty.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '空作品项目' }) !== null)
    await user.click(screen.getByRole('tab', { name: '依赖影响' }))
    await waitUntil(() => screen.queryByText('当前项目暂无作品') !== null)
    expect(screen.getByText(/选择作品与真实版本范围后点击/)).toBeTruthy()
    unmount()
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  })
})
