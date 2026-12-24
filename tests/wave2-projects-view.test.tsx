import { afterEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { useState } from 'react'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { ProjectsView } from '@/features/projects/projects-view'
import type { ProjectClient } from '@/features/projects/project-client'
import type { LibraryClient } from '@/features/library/library-client'
import { DEFAULT_STYLE_CONFIG, BUILTIN_STYLE_PRESETS, type StyleConfig } from '@/features/settings/style-editor'
import type {
  AssetRecord,
  Conversation,
  CustomStylePack,
  LibraryArtifactItem,
  Project,
  ProjectAssetBinding,
  ProjectDetail,
  ProjectInstructionRevision,
  ProjectSummary,
  StyleProfile,
} from '@/lib/contract'
import { api } from '@/lib/backend'
import { getState } from '@/state/store'

async function waitUntil(check: () => boolean, timeout = 8000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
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
    details.set(
      p.id,
      existing
        ? { ...existing, project: p }
        : makeDetail(p),
    )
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

const spies: Array<{ mockRestore: () => void }> = []
const ORIGINAL_STYLE_PACKS = getState().stylePacks
const ORIGINAL_STYLE_PROFILE = getState().preferences.styleProfile

afterEach(() => {
  while (spies.length > 0) spies.pop()?.mockRestore()
  getState().stylePacks = ORIGINAL_STYLE_PACKS
  getState().preferences = { ...getState().preferences, styleProfile: ORIGINAL_STYLE_PROFILE }
})

describe('ProjectsView · list and form flows', () => {
  it('loads projects, shows duplicate/archived status, toggles archived filter and opens menus/dialogs', async () => {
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
    const onOpenConversation = mock((_id: string) => {})
    const onOpenArtifact = mock((_c: string, _a: string, _v: string | null) => {})
    const onProjectsChanged = mock(() => {})
    render(
      <ControlledProjects
        allConversations={[makeConversation()]}
        activeConversationId="c1"
        onOpenConversation={onOpenConversation}
        onOpenArtifact={onOpenArtifact}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryAllByText('研发').length === 2)
    expect(screen.getByText('研发描述')).toBeTruthy()
    expect(screen.getAllByText('研发').length).toBe(2)
    const shortId = p1.id.replace(/-/g, '').slice(-6)
    expect(screen.getAllByText(`#${shortId}`).length).toBeGreaterThanOrEqual(1)
    expect(screen.queryByText('旧项目')).toBeNull()
    expect(screen.getByText('1 个会话 · 1 件作品')).toBeTruthy()

    // Include archived switch reloads list with archived projects.
    await user.click(screen.getByRole('switch'))
    await waitUntil(() => screen.queryByText('旧项目') !== null)
    expect(fake.calls.some((c) => c.name === 'list' && c.args[0] === true)).toBe(true)
    expect(screen.getAllByText('已归档').length).toBeGreaterThanOrEqual(1)
    await user.click(screen.getByRole('switch'))
    await waitUntil(() => screen.queryByText('旧项目') === null)

    // Card menu: toggle, outside close, Escape close, rename dialog, archive action, delete flows.
    const cardMenuButton = screen.getAllByRole('button', { name: '项目「研发」操作' })[0]!
    await user.click(cardMenuButton)
    let menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    expect(within(menu).getByRole('menuitem', { name: '重命名' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '归档' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '删除项目' })).toBeTruthy()
    // Clicking same trigger toggles closed.
    await user.click(cardMenuButton)
    await waitUntil(() => screen.queryByRole('menu', { name: '项目「研发」操作' }) === null)
    await user.click(cardMenuButton)
    menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    fireEvent.pointerDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '项目「研发」操作' }) === null)
    await user.click(cardMenuButton)
    await screen.findByRole('menu', { name: '项目「研发」操作' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '项目「研发」操作' }) === null)

    await user.click(cardMenuButton)
    menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '重命名' }))
    let dialog = await screen.findByRole('dialog', { name: '编辑项目' })
    expect((within(dialog).getByLabelText('项目名称') as HTMLInputElement).value).toBe('研发')
    expect((within(dialog).getByLabelText('简介（可选）') as HTMLInputElement).value).toBe('研发描述')
    // Only rename (no description/icon change).
    fireEvent.change(within(dialog).getByLabelText('项目名称'), { target: { value: '研发改名' } })
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => fake.calls.some((c) => c.name === 'rename'))
    expect(fake.calls.find((c) => c.name === 'rename')?.args).toEqual(['p1', '研发改名'])
    expect(fake.calls.some((c) => c.name === 'updateDescription')).toBe(false)
    expect(fake.calls.some((c) => c.name === 'updateIcon')).toBe(false)
    await waitUntil(() => screen.queryByRole('dialog', { name: '编辑项目' }) === null)
    await waitUntil(() => screen.queryByText('已更新项目「研发改名」信息。') !== null)

    // Edit dialog all fields changed -> description + icon updates.
    const renamedMenuButton = screen.getByRole('button', { name: '项目「研发改名」操作' })
    await user.click(renamedMenuButton)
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

    // Archive from card menu then unarchive archived project.
    const changedMenuButton = screen.getByRole('button', { name: '项目「研发再改」操作' })
    await user.click(changedMenuButton)
    menu = await screen.findByRole('menu', { name: '项目「研发再改」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('项目已归档，仍可随时查看与恢复。') !== null)
    await waitUntil(() => screen.queryByText('研发再改') === null)
    await user.click(screen.getByRole('switch'))
    await waitUntil(() => screen.queryByText('旧项目') !== null)
    await user.click(screen.getByRole('button', { name: '项目「旧项目」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「旧项目」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '取消归档' }))
    await waitUntil(() => screen.queryByText('项目已取消归档。') !== null)

    // Delete flow: cancel then confirm.
    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    let confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    expect(confirm.textContent).toContain('「设计」包含 0 个会话、0 件作品和 0 条资料绑定。')
    await user.click(within(confirm).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getByRole('button', { name: '项目「设计」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「设计」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    await user.click(within(confirm).getByRole('button', { name: '确认移除项目' }))
    await waitUntil(() => screen.queryByText('已移除项目，0 个会话已转为独立会话，作品与源文件均未删除。') !== null)
    expect(fake.calls.some((c) => c.name === 'remove')).toBe(true)
    expect(onProjectsChanged).toHaveBeenCalled()
  })

  it('handles list loading/error states and error branches for archive/delete', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({ id: 'p1', name: '研发' })
    const fake = createFakeBackend([p1], [makeDetail(p1)])
    let resolveList: ((value: ProjectSummary[]) => void) | undefined
    const originalList = fake.client.list.bind(fake.client)
    fake.client.list = () => new Promise<ProjectSummary[]>((resolve) => { resolveList = resolve })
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
    expect(screen.getByText('正在加载…')).toBeTruthy()
    await act(async () => {
      resolveList?.([])
    })
    await waitUntil(() => screen.queryByText('暂无项目') !== null)
    expect(screen.getByText('创建项目，将相关的会话、上下文与作品集中管理')).toBeTruthy()

    fake.client.list = mock(async () => {
      throw new Error('列表失败')
    })
    rerender(
      <ProjectsView
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        key="err"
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

    // Restore normal list for archive/delete error branches.
    fake.client.list = originalList
    rerender(
      <ProjectsView
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        key="normal"
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByText('研发') !== null)
    fake.client.setArchived = mock(async () => {
      throw new Error('归档失败')
    })
    await user.click(screen.getByRole('button', { name: '项目「研发」操作' }))
    let menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('归档失败') !== null)
    fake.client.setArchived = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByRole('button', { name: '项目「研发」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('更新归档状态失败。') !== null)

    fake.client.deleteImpact = mock(async () => {
      throw new Error('影响失败')
    })
    await user.click(screen.getByRole('button', { name: '项目「研发」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    await waitUntil(() => screen.queryByText('影响失败') !== null)
    fake.client.deleteImpact = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByRole('button', { name: '项目「研发」操作' }))
    menu = await screen.findByRole('menu', { name: '项目「研发」操作' })
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    await waitUntil(() => screen.queryByText('无法读取删除影响。') !== null)
  })

  it('creates a project from the form with templates, icon selection, validation and errors', async () => {
    const user = userEvent.setup()
    const fake = createFakeBackend([], [])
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
    await waitUntil(() => screen.queryByText('暂无项目') !== null)
    await user.click(screen.getByRole('button', { name: /新建第一个项目/ }))
    let dialog = await screen.findByRole('dialog', { name: '新建项目' })
    // Templates populate fields.
    await user.click(within(dialog).getByRole('button', { name: /内容写作/ }))
    expect((within(dialog).getByLabelText('项目名称') as HTMLInputElement).value).toBe('内容写作')
    expect((within(dialog).getByLabelText('简介（可选）') as HTMLInputElement).value).not.toBe('')
    expect((within(dialog).getByLabelText('项目指令（可选）') as HTMLTextAreaElement).value).not.toBe('')
    await user.click(within(dialog).getByRole('button', { name: /空白项目/ }))
    expect((within(dialog).getByLabelText('项目名称') as HTMLInputElement).value).toBe('')

    // Empty name validation.
    await user.click(within(dialog).getByRole('button', { name: '创建项目' }))
    await waitUntil(() => within(dialog).queryByText('项目名称不能为空') !== null)

    // Fill manually and test error handling.
    const nameInput = within(dialog).getByLabelText('项目名称')
    fireEvent.change(nameInput, { target: { value: '  新项目  ' } })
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

    // Confirm creation succeeds.
    let resolveCreate: ((p: Project) => void) | undefined
    const createdProject = makeProject({ id: 'newp', name: '新项目', icon: 'code', description: '说明' })
    fake.client.create = mock(
      () =>
        new Promise<Project>((resolve) => {
          resolveCreate = resolve
        }),
    )
    await user.click(within(dialog).getByRole('button', { name: '创建项目' }))
    expect(within(dialog).getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    expect(fake.client.create).toHaveBeenCalledWith('新项目', '说明', '指令', 'code')
    fake.details.set('newp', makeDetail(createdProject))
    fake.projects.set('newp', createdProject)
    await act(async () => {
      resolveCreate?.(createdProject)
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '新建项目' }) === null)
    await waitUntil(() => screen.queryByText('已创建项目「新项目」') !== null)
    expect(screen.getByRole('heading', { name: '新项目' })).toBeTruthy()

    // Escape and cancel close dialogs; opening edit/cancel resets state too.
    await user.click(screen.getByRole('button', { name: '返回项目列表' }))
    await waitUntil(() => screen.queryByRole('button', { name: /新建项目/ }) !== null)
    await user.click(screen.getByRole('button', { name: /新建项目/ }))
    dialog = await screen.findByRole('dialog', { name: '新建项目' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '新建项目' }) === null)
    await user.click(screen.getByRole('button', { name: /新建项目/ }))
    dialog = await screen.findByRole('dialog', { name: '新建项目' })
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '新建项目' }) === null)
  })
})

function makeDeferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

describe('ProjectsView · detail conversations, menu and errors', () => {
  it('handles detail conversations, move in/out, create conversation, archive/delete and menu errors', async () => {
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
    const onOpenArtifact = mock(() => {})
    const onProjectsChanged = mock(() => {})
    const createDeferred = makeDeferred<Conversation>()
    const createSpy = spyOn(api, 'conversationCreate').mockImplementation(
      () => createDeferred.promise,
    )
    spies.push(createSpy)
    const { rerender } = render(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[conv1, conv2, convOut, convInd]}
        activeConversationId="c1"
        onOpenConversation={onOpenConversation}
        onOpenArtifact={onOpenArtifact}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)
    expect(screen.getByText('项目简介')).toBeTruthy()
    expect(screen.getByRole('tab', { name: '会话' }).getAttribute('aria-selected')).toBe('true')

    // Create conversation pending then errors.
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    expect(screen.getByRole('button', { name: '创建中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      createDeferred.resolve(makeConversation({ id: 'new-conv', title: '新会话', projectId: 'p1' }))
    })
    await waitUntil(() => onOpenConversation.mock.calls.some((c) => c[0] === 'new-conv'))
    expect(onProjectsChanged).toHaveBeenCalled()
    await waitUntil(() => screen.queryByRole('button', { name: '新建会话' }) !== null)
    createSpy.mockRejectedValueOnce(new Error('新建失败'))
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => getState().loadError?.message === '新建失败')
    await waitUntil(() => screen.queryByText('新建会话失败。') !== null)
    createSpy.mockRejectedValueOnce('bad')
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => getState().loadError?.message === 'bad')
    await waitUntil(() => screen.queryByText('新建会话失败。') !== null)

    // Conversations tab rows and open actions.
    await user.click(screen.getByText('会话一').closest('button')!)
    expect(onOpenConversation).toHaveBeenCalledWith('c1')
    const conv2Row = screen.getByText('会话二').closest('li')!
    expect(within(conv2Row).getByText('已归档')).toBeTruthy()
    await user.click(within(conv2Row).getByRole('button', { name: /打开/ }))
    expect(onOpenConversation).toHaveBeenCalledWith('c2')

    // Move another conversation into the project.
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

    // Empty available conversations disables move controls.
    rerender(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[]}
        activeConversationId="c1"
        onOpenConversation={onOpenConversation}
        onOpenArtifact={onOpenArtifact}
        onProjectsChanged={onProjectsChanged}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('combobox', { name: '选择要移入的会话' })?.textContent?.includes('没有其他可移入的会话') ?? false)
    expect(screen.getByRole('combobox', { name: '选择要移入的会话' }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: '移入项目' }).hasAttribute('disabled')).toBe(true)

    // Move out errors and success.
    const originalMove = fake.client.moveConversation
    fake.client.moveConversation = mock(async () => {
      throw new Error('移动失败')
    })
    const row1 = screen.getByText('会话一').closest('li')!
    await user.click(within(row1).getByRole('button', { name: '移出为独立' }))
    await waitUntil(() => screen.queryByText('移动失败') !== null)
    fake.client.moveConversation = mock(async () => {
      throw 'bad'
    })
    await user.click(within(row1).getByRole('button', { name: '移出为独立' }))
    await waitUntil(() => screen.queryByText('移动会话失败。') !== null)
    fake.client.moveConversation = originalMove
    await user.click(within(row1).getByRole('button', { name: '移出为独立' }))
    await waitUntil(() => screen.queryByText('已移出为独立会话。') !== null)
    await waitUntil(() => screen.queryByText('会话一') === null)

    // Detail project menu: rename dialog, archive errors/success.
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

    const originalSetArchived = fake.client.setArchived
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
    fake.client.setArchived = originalSetArchived
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => screen.queryByText('项目已归档，仍可随时查看与恢复。') !== null)
    await waitUntil(() => fake.calls.some((c) => c.name === 'setArchived' && c.args[1] === true))
    await waitUntil(() => screen.queryAllByText('已归档').length >= 1)

    // Delete project: cancel, impact errors, removal errors and success.
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    let confirm = await screen.findByRole('alertdialog', { name: '移除项目？' })
    expect(confirm.textContent).toContain('「研发项目」包含')
    expect(confirm.textContent).toContain('移除项目仅解除归属')
    await user.click(within(confirm).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    const originalDeleteImpact = fake.client.deleteImpact
    fake.client.deleteImpact = mock(async () => {
      throw new Error('影响失败')
    })
    menu = await openDetailMenu()
    await user.click(within(menu).getByRole('menuitem', { name: '删除项目' }))
    await waitUntil(() => screen.queryByText('影响失败') !== null)
    fake.client.deleteImpact = originalDeleteImpact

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
    await waitUntil(() => screen.queryByText(/已移除项目，\d+ 个会话已转为独立会话/ ) !== null)
    await waitUntil(() => screen.queryByText('暂无项目') !== null)
  })

  it('shows detail loading and failure states with retry back to list', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({ id: 'p1', name: '研发项目' })
    const fake = createFakeBackend([p1], [makeDetail(p1)])
    const realGet = fake.client.get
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
    // Reject deferred -> Error branch.
    await act(async () => {
      pendingGet.reject(new Error('详情失败'))
    })
    await waitUntil(() => screen.queryByText('详情失败') !== null)
    expect(screen.getByText('未能加载该项目')).toBeTruthy()
    const backButtons = screen.getAllByRole('button', { name: '返回项目列表' })
    await user.click(backButtons[0]!)
    await waitUntil(() => screen.queryByText('研发项目') !== null)

    // Non-Error rejection fallback.
    fake.client.get = mock(async () => {
      throw 'bad'
    })
    await user.click(screen.getByText('研发项目'))
    await waitUntil(() => screen.queryByText('加载项目详情失败。') !== null)
    await user.click(screen.getAllByRole('button', { name: '返回项目列表' })[0]!)
    await waitUntil(() => screen.queryByText('研发项目') !== null)

    // Success after retry.
    fake.client.get = realGet
    await user.click(screen.getByText('研发项目'))
    await waitUntil(() => screen.queryByRole('heading', { name: '研发项目' }) !== null)
    expect(screen.getByText('本项目暂无会话。')).toBeTruthy()
  })
})

describe('ProjectsView · artifacts and assets flows', () => {
  it('handles artifact open/copy, asset toggles/detach/import and errors', async () => {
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

    // Artifacts tab.
    await user.click(screen.getByRole('tab', { name: '作品' }))
    await waitUntil(() => screen.queryByText('销售图表') !== null)
    expect(screen.getByText('图表')).toBeTruthy()
    expect(screen.getByText('会话一')).toBeTruthy()
    await user.click(screen.getByText('销售图表').closest('button')!)
    expect(onOpenArtifact).toHaveBeenCalledWith('c1', 'art1', 'v1')
    const artRow = screen.getByText('销售图表').closest('li')!
    await user.click(within(artRow).getByRole('button', { name: /打开/ }))
    expect(onOpenArtifact).toHaveBeenCalledTimes(2)

    // Copy artifact success.
    await user.click(within(artRow).getByRole('button', { name: /复制/ }))
    let dialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => screen.queryByText('已复制「副本作品」') !== null)
    expect(fake.calls.some((c) => c.name === 'copyArtifact')).toBe(true)
    expect(screen.queryByRole('dialog', { name: '复制作品到会话' })).toBeNull()

    // Copy artifact failure surfaces inside dialog.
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

    // Assets tab.
    await user.click(screen.getByRole('tab', { name: '资料' }))
    await waitUntil(() => screen.queryByText('资料一') !== null)
    expect(screen.getByText('待确认资料')).toBeTruthy()
    expect(screen.getByText('待确认')).toBeTruthy()
    expect(screen.getByText('解析中')).toBeTruthy()
    const switch2 = document.getElementById('mc-proj-asset-a2') as HTMLButtonElement
    expect(switch2.disabled).toBe(true)

    // Toggle context errors and success.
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

    // Detach errors then success.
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

    // Import asset validation and upload flows.
    const input = document.querySelector('input[type="file"]') as HTMLInputElement
    const setFiles = (files: File[]) => {
      Object.defineProperty(input, 'files', { value: files, configurable: true })
      fireEvent.change(input)
    }
    await user.click(screen.getByRole('button', { name: /添加资料/ }))
    setFiles([])
    setFiles(
      Array.from({ length: 11 }, (_, i) => new File(['x'], `f${i}.txt`, { type: 'text/plain' })),
    )
    await waitUntil(() => screen.queryByText(/单次最多添加 10 个附件/) !== null)
    setFiles([new File(['x'], 'macro.docm')])
    await waitUntil(() => screen.queryByText(/不支持含宏或脚本的文件/) !== null)

    // Successful import with partial rejection/bind failure and pending state.
    const importDeferred = makeDeferred<Awaited<ReturnType<typeof api.attachmentImportBytes>>>()
    const importSpy = spyOn(api, 'attachmentImportBytes').mockImplementation(() => importDeferred.promise)
    spies.push(importSpy)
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
    expect(encodedItems.map((i) => i.originalName)).toEqual(['one.txt', 'two.txt'])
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
    fake.client.attachAsset = originalAttach

    // Import assets with no rejected and no bind failures (empty failure note branch).
    importSpy.mockResolvedValueOnce({
      assets: [makeAsset({ id: 'clean-a', originalName: 'clean.txt' })],
      rejected: [],
    })
    setFiles([new File(['clean'], 'clean.txt', { type: 'text/plain' })])
    await waitUntil(() => fake.calls.some((c) => c.name === 'attachAsset' && c.args[1] === 'clean-a'))
    await waitUntil(() => screen.queryByText('已添加 1 个资料。') !== null)

    // Import error branches (Error + non-Error).
    importSpy.mockRejectedValueOnce(new Error('导入失败'))
    setFiles([new File(['hello'], 'three.txt', { type: 'text/plain' })])
    await waitUntil(() => screen.queryByText('导入失败') !== null)
    importSpy.mockRejectedValueOnce('raw')
    setFiles([new File(['hello'], 'four.txt', { type: 'text/plain' })])
    await waitUntil(() => screen.queryByText('添加资料失败。') !== null)
    // Null FileList branch.
    Object.defineProperty(input, 'files', { value: null, configurable: true })
    fireEvent.change(input)
  })

  it('renders empty artifact/assets/instructions states cleanly', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({ id: 'p1', name: '空项目' })
    const fake = createFakeBackend([p1], [makeDetail(p1)])
    render(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '空项目' }) !== null)
    expect(screen.getByText('本项目暂无会话。')).toBeTruthy()
    await user.click(screen.getByRole('tab', { name: '作品' }))
    await waitUntil(() => screen.queryByText('暂无作品') !== null)
    await user.click(screen.getByRole('tab', { name: '资料' }))
    await waitUntil(() => screen.queryByText('暂无项目资料。') !== null)
    await user.click(screen.getByRole('tab', { name: '指令与风格' }))
    await waitUntil(() => screen.queryByText('项目指令') !== null)
    expect(screen.getByText('项目风格')).toBeTruthy()
    expect((screen.getByLabelText('项目指令') as HTMLTextAreaElement).value).toBe('')
    expect(screen.queryByRole('button', { name: '历史记录' })).toBeNull()
  })
})

describe('ProjectsView · instructions and style override flows', () => {
  it('edits project style packs/custom configs, saves debounced notes, instructions and history, and handles errors', async () => {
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
    expect(screen.getByRole('combobox', { name: '项目风格' }).textContent).toContain('继承全局')

    // History toggle shows revisions with current badge and empty content placeholder.
    const historyButton = screen.getByRole('button', { name: '历史记录' })
    expect(historyButton.getAttribute('aria-expanded')).toBe('false')
    await user.click(historyButton)
    await waitUntil(() => screen.queryByText('（空指令）') !== null)
    expect(screen.getByText('旧指令')).toBeTruthy()
    expect(screen.getByText('当前')).toBeTruthy()
    expect(historyButton.getAttribute('aria-expanded')).toBe('true')
    await user.click(historyButton)
    await waitUntil(() => screen.queryByText('（空指令）') === null)

    // Open style select and verify groups/custom pack fallbacks.
    const openStyleList = async () => {
      await user.click(screen.getByRole('combobox', { name: '项目风格' }))
      return screen.findByRole('listbox')
    }
    let styleList = await openStyleList()
    expect(within(styleList).getByText('继承全局')).toBeTruthy()
    expect(within(styleList).getByText('项目自定义')).toBeTruthy()
    for (const preset of BUILTIN_STYLE_PRESETS) {
      expect(within(styleList).getByText(preset.name)).toBeTruthy()
    }
    expect(within(styleList).getByText('团队风格')).toBeTruthy()
    expect(within(styleList).getByText('团队描述')).toBeTruthy()
    expect(within(styleList).getByText('纯标签包')).toBeTruthy()
    expect(within(styleList).getByText('结论先行')).toBeTruthy()
    expect(within(styleList).getByText('空白描述包')).toBeTruthy()
    expect(within(styleList).getByText('自定义风格包')).toBeTruthy()

    // Select custom pack -> pack summary with tags/extra note.
    await user.click(within(styleList).getByText('团队风格'))
    await waitUntil(() => fake.calls.some((c) => c.name === 'updateStyleOverride'))
    let overrideCall = fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)!
    expect(overrideCall.args[0]).toBe('p1')
    expect(overrideCall.args[1]).toEqual({
      mode: 'pack',
      packId: 'custom:pack1',
      snapshot: pack1.config,
    })
    await waitUntil(() => screen.queryByText('已更新项目风格') !== null)
    expect(screen.getByText('补充说明：补充')).toBeTruthy()

    // Convert pack to custom config.
    await user.click(screen.getByRole('button', { name: '改为自定义微调' }))
    await waitUntil(() => fake.calls.filter((c) => c.name === 'updateStyleOverride').length === 2)
    overrideCall = fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)!
    expect(overrideCall.args[1]).toEqual({ mode: 'custom', config: pack1.config })
    await waitUntil(() => screen.queryByText('已切换为项目自定义风格') !== null)
    const noteArea = screen.getByLabelText(/补充风格说明/) as HTMLTextAreaElement
    expect(noteArea.value).toBe('补充')

    // Deferred custom config toggle shows savingStyle disabled state.
    const originalUpdateStyle = fake.client.updateStyleOverride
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

    // Save instructions with pending state, refresh and history update.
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

    // Select pack with empty tags/description -> summary fallback text.
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('空白描述包'))
    await waitUntil(() => screen.queryByText('已更新项目风格') !== null)
    overrideCall = fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)!
    expect(overrideCall.args[1]).toMatchObject({ mode: 'pack', packId: 'custom:pack3' })
    await waitUntil(() => screen.queryByText('默认平衡') !== null)
    expect(screen.queryByText(/补充说明/)).toBeNull()

    // Restore inherit from pack mode through the dropdown.
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('继承全局'))
    await waitUntil(() => screen.queryByText('已恢复继承全局风格') !== null)
    expect(screen.getByRole('combobox', { name: '项目风格' }).textContent).toContain('继承全局')
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)?.args[1]).toBeNull()
    expect(screen.queryByLabelText(/补充风格说明/)).toBeNull()

    // Switch to project custom from inherit, then use the restore-inherit button.
    styleList = await openStyleList()
    await user.click(within(styleList).getByText('项目自定义'))
    await waitUntil(() => screen.queryByRole('button', { name: '恢复继承全局' }) !== null)
    await waitUntil(() => screen.queryByText('已切换为项目自定义风格') !== null)
    await user.click(screen.getByRole('button', { name: '恢复继承全局' }))
    await waitUntil(() => screen.queryByLabelText(/补充风格说明/) === null)
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').at(-1)?.args[1]).toBeNull()

    // Style persist errors: Error and non-Error fallbacks with builtin presets.
    fake.client.updateStyleOverride = mock(async () => {
      throw new Error('风格失败')
    })
    styleList = await openStyleList()
    await user.click(within(styleList).getByText(BUILTIN_STYLE_PRESETS[1]!.name))
    await waitUntil(() => screen.queryByText('风格失败') !== null)
    fake.client.updateStyleOverride = mock(async () => {
      throw 'bad'
    })
    styleList = await openStyleList()
    await user.click(within(styleList).getByText(BUILTIN_STYLE_PRESETS[2]!.name))
    await waitUntil(() => screen.queryByText('更新项目风格失败。') !== null)
    fake.client.updateStyleOverride = originalUpdateStyle
    unmount()
  })

  it('clears pending style note timer on style switch, leaving detail and unmount', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({
      id: 'p1',
      name: '自定义项目',
      styleOverride: { mode: 'custom', config: { ...DEFAULT_STYLE_CONFIG, extraNote: '原注' } },
    })
    const fake = createFakeBackend([p1], [makeDetail(p1)])
    const { unmount } = render(
      <ControlledProjects
        initialProjectId="p1"
        allConversations={[]}
        activeConversationId={null}
        onOpenConversation={() => {}}
        onOpenArtifact={() => {}}
        client={fake.client}
        libraryClient={fake.libraryClient}
      />,
    )
    await waitUntil(() => screen.queryByRole('heading', { name: '自定义项目' }) !== null)
    await user.click(screen.getByRole('tab', { name: '指令与风格' }))
    let noteArea = (await screen.findByLabelText(/补充风格说明/)) as HTMLTextAreaElement
    expect(noteArea.value).toBe('原注')

    // a) Pending debounce cleared when switching style via select.
    fireEvent.change(noteArea, { target: { value: '改动一' } })
    await user.click(screen.getByRole('combobox', { name: '项目风格' }))
    let list = await screen.findByRole('listbox')
    await user.click(within(list).getByText('继承全局'))
    await waitUntil(() => screen.queryByText('已恢复继承全局风格') !== null)
    const styleCallsAfterInherit = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 420))
    })
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').length).toBe(styleCallsAfterInherit)

    // b) Pending debounce cleared when selected project is cleared.
    await user.click(screen.getByRole('combobox', { name: '项目风格' }))
    list = await screen.findByRole('listbox')
    await user.click(within(list).getByText('项目自定义'))
    await waitUntil(() => screen.queryByRole('button', { name: '恢复继承全局' }) !== null)
    noteArea = (await screen.findByLabelText(/补充风格说明/)) as HTMLTextAreaElement
    fireEvent.change(noteArea, { target: { value: '改动二' } })
    const callsBeforeBack = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    await user.click(screen.getByRole('button', { name: '返回项目列表' }))
    await waitUntil(() => screen.queryByText('自定义项目') !== null)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 420))
    })
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').length).toBe(callsBeforeBack)

    // c) Pending debounce cleared on unmount (effect cleanup branch).
    await user.click(screen.getByText('自定义项目'))
    await waitUntil(() => screen.queryByRole('heading', { name: '自定义项目' }) !== null)
    await user.click(screen.getByRole('tab', { name: '指令与风格' }))
    noteArea = (await screen.findByLabelText(/补充风格说明/)) as HTMLTextAreaElement
    fireEvent.change(noteArea, { target: { value: '改动三' } })
    const callsBeforeUnmount = fake.calls.filter((c) => c.name === 'updateStyleOverride').length
    unmount()
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 420))
    })
    expect(fake.calls.filter((c) => c.name === 'updateStyleOverride').length).toBe(callsBeforeUnmount)
  })

  it('supports uncontrolled selection and updates style map after leaving detail', async () => {
    const user = userEvent.setup()
    const p1 = makeProject({ id: 'p1', name: '项目一' })
    const p2 = makeProject({ id: 'p2', name: '项目二' })
    const fake = createFakeBackend([p1, p2], [makeDetail(p1), makeDetail(p2)])
    const originalUpdateStyle = fake.client.updateStyleOverride
    const pending = makeDeferred<Project>()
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
    await waitUntil(() => screen.queryByText('项目一') !== null && screen.queryByText('项目二') !== null)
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
    expect(fake.calls.some((c) => c.name === 'get' && c.args[0] === 'p1')).toBe(true)
    fake.client.updateStyleOverride = originalUpdateStyle
  })
})
