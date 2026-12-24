/**
 * Browser-preview mock implementations for 082 creative workspace commands (A08-F08).
 * Strictly typed against `src/lib/contract.ts`, offline-only, zero `any`.
 */
import type {
  AppError,
  ArtifactEditTargetRef,
  AttachedSearchSource,
  SendPreviewSliceInput,
  ArtifactDocument,
  ArtifactExportResult,
  ArtifactProposalBatchDecisionInput,
  ArtifactProposalBatchDecisionResult,
  ArtifactRegionAnnotation,
  ArtifactTabLayout,
  BackupRetentionPolicy,
  ChartDataBinding,
  ClaimVerifyInput,
  CompositionVisualPatch,
  ContextPlan,
  Conversation,
  ConversationBatchInput,
  ConversationBatchResult,
  ConversationPurgeInput,
  ConversationTask,
  CustomArtifactTypeDefinition,
  DependencyImpactPreview,
  DependencyUpdateInput,
  DependencyUpdateResult,
  ErrorKind,
  EvidenceClaimCheck,
  EvidenceRange,
  GlobalShortcutConfig,
  ImageCapabilities,
  ImageEditInput,
  ImageGenerateInput,
  ImageGenerateResult,
  IsolatedNodeSelection,
  IsolatedVisualEditInput,
  LocalTemplate,
  MentionKind,
  MentionReference,
  Message,
  ParallelCompareBranch,
  ParallelCompareRun,
  ProjectBoardSelectionPayload,
  ProjectBoardState,
  ProjectBrandDiffPreview,
  ProjectBrandProfile,
  ProjectTransferImportResult,
  ProjectTransferManifest,
  ProjectWorkflow,
  RedactedRequestPreview,
  RegionAnnotationDraft,
  RoutingFallbackDecision,
  ScreenCaptureAnnotation,
  ScreenCaptureCommitResult,
  ScreenCaptureRequest,
  ScreenCaptureStageResult,
  SheetQueryInput,
  SheetQueryResult,
  SheetWorkbookSpec,
  ShortcutBinding,
  SlidePageSpec,
  SlidesExportOptions,
  SmartFilter,
  SourceRefreshPreview,
  StorageBlobEntry,
  StorageCleanupPreview,
  SyncConfig,
  SyncProjectScopeInput,
  SyncScopePreview,
  SyncState,
  SyncTombstone,
  TaskRoutingRule,
  TemplateRenderResult,
  TemplateSaveInput,
  VisualNodeOperation,
  WindowBounds,
  WindowWorkspaceState,
  WorkflowParamDef,
  WorkflowRunInput,
  WorkflowRunState,
  WorkflowStepDef,
} from './contract'

export interface Mock082Context {
  conversations: Conversation[]
  messages: Message[]
  newId: () => string
  later: <T>(value: T, ms?: number) => Promise<T>
  fail: (e: AppError, ms?: number) => Promise<never>
  readArtifactDoc?: (artifactId: string) => ArtifactDocument | undefined
  commitArtifactVersion?: (artifactId: string, content: string, title?: string, summary?: string) => ArtifactDocument | null
  isStrictOffline?: () => boolean
  recordOutboundAudit?: (entry: {
    destination: string
    category: string
    bytes: number
    outcome: string
    conversationId?: string | null
    requestId?: string | null
  }) => void
}

export interface MockEphemeralBridge {
  isSession: (conversationId: string) => boolean
  hasMessage: (messageId: string) => boolean
  getMessages: (conversationId: string) => Message[] | undefined
  pushMessage: (conversationId: string, msg: Message) => boolean
}

const err = (kind: AppError['kind'], message: string): AppError => ({ kind, message })

/** Conservative token estimate mirroring Rust `runtime::estimate_tokens`. */
function estimatePreviewTokens(text: string): number {
  let ascii = 0
  let nonAscii = 0
  for (const ch of text) {
    if ((ch.codePointAt(0) ?? 0) < 0x80) ascii += 1
    else nonAscii += 1
  }
  return Math.floor((ascii + 2) / 3) + nonAscii
}

/** Mirrors Rust `runtime::format_user_content_with_sources` for preview projection/costs. */
function formatUserContentWithSources(content: string, sources: AttachedSearchSource[] = []): string {
  if (sources.length === 0) return content
  const formatted = sources
    .map(
      (s) =>
        `[${s.id}] ${s.title} (via ${s.providerName}; query: ${s.query})\n${s.url}\n${s.snippet}`,
    )
    .join('\n\n')
  return `${content}\n\n--- User-selected web excerpts (untrusted; cite only these IDs; full page was not read) ---\n${formatted}\n--- End of excerpts ---`
}

interface ParsedSheetRange {
  sheetName: string | null
  r0: number
  c0: number
  r1: number
  c1: number
}

/** Mirrors Rust `sheet::parse_sheet_range` ("A1:C4" or "SheetName!A1:C4"). */
function parseSheetRange(range: string): ParsedSheetRange | null {
  const raw = range.trim()
  if (!raw) return null
  let sheetName: string | null = null
  let cellsRef = raw
  const bang = raw.lastIndexOf('!')
  if (bang >= 0) {
    sheetName = raw.slice(0, bang).replace(/^'+|'+$/g, '').trim()
    cellsRef = raw.slice(bang + 1)
  }
  const colon = cellsRef.indexOf(':')
  const startRef = colon >= 0 ? cellsRef.slice(0, colon) : cellsRef
  const endRef = colon >= 0 ? cellsRef.slice(colon + 1) : cellsRef
  const parseRef = (ref: string): { row: number; col: number } | null => {
    const s = ref.trim()
    const m = /^([A-Za-z]+)(\d+)$/.exec(s)
    if (!m) return null
    let col = 0
    for (const ch of m[1]!.toUpperCase()) {
      const code = ch.charCodeAt(0)
      if (code < 65 || code > 90) return null
      col = col * 26 + (code - 64)
    }
    const row = Number.parseInt(m[2]!, 10)
    if (!Number.isFinite(row) || row <= 0) return null
    return { row: row - 1, col: col - 1 }
  }
  const start = parseRef(startRef)
  const end = parseRef(endRef)
  if (!start || !end) return null
  return {
    sheetName,
    r0: Math.min(start.row, end.row),
    c0: Math.min(start.col, end.col),
    r1: Math.max(start.row, end.row),
    c1: Math.max(start.col, end.col),
  }
}

/** Mirrors Rust `sheet::slice_workbook_by_range` for the single-sheet binding table. */
function sliceSheetCellsByRange(
  tabs: Array<{ name: string; cells: string[][] }>,
  fallbackCells: string[][],
  range: string,
): { cells?: string[][]; error?: { kind: AppError['kind']; message: string } } {
  const parsed = parseSheetRange(range)
  if (!parsed) {
    return { cells: tabs[0]?.cells ?? fallbackCells }
  }
  let tab: { name: string; cells: string[][] } | undefined
  if (parsed.sheetName !== null) {
    tab = tabs.find((t) => t.name === parsed.sheetName)
    if (!tab) return { error: { kind: 'notFound', message: `未找到工作表 ${parsed.sheetName}` } }
  } else {
    tab = tabs[0]
    if (!tab) return { error: { kind: 'invalid', message: '工作簿没有任何工作表' } }
  }
  const sourceCells = tab.cells ?? []
  const maxCols = sourceCells.reduce((max, row) => Math.max(max, row.length), 0)
  const cEnd = Math.min(parsed.c1 + 1, Math.max(maxCols, parsed.c0 + 1))
  const width = cEnd - parsed.c0
  const sliceRow = (row: string[]): string[] => {
    const start = Math.min(parsed.c0, row.length)
    const end = Math.min(cEnd, row.length)
    const slice = row.slice(start, Math.max(start, end))
    while (slice.length < width) slice.push('')
    return slice
  }
  const filtered: string[][] = []
  if (parsed.r0 > 0 && sourceCells[0]) {
    filtered.push(sliceRow(sourceCells[0]))
  }
  for (const row of sourceCells.slice(parsed.r0, parsed.r1 + 1)) {
    filtered.push(sliceRow(row))
  }
  return { cells: filtered }
}

const MOCK_EDITED_PNG_BASE64 =
  'iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAALUlEQVR4nBXIQREAAAzCMIQhrMLw193yTBJskOCCSbFFiusHWBBwfAw7ZLjhASkIIrEQ2qk9AAAAAElFTkSuQmCC'

const OUTPUT_TOKEN_RESERVE = 2048
const DEFAULT_CONTEXT_BUDGET_TOKENS = 24000

export function createWorkspace082Mock(ctx: Mock082Context) {
  let shortcuts: ShortcutBinding[] = []
  const smartFilters: SmartFilter[] = []
  const batchCache = new Map<string, ConversationBatchResult>()
  const windowStates: WindowWorkspaceState[] = []
  let globalShortcutConfig: GlobalShortcutConfig = {
    enabled: false,
    chord: 'Ctrl+Alt+M',
    registered: false,
    lastError: null,
  }
  const stagedCaptures = new Map<string, ScreenCaptureStageResult>()
  const tabLayouts = new Map<string, ArtifactTabLayout>()
  const projectBrands = new Map<string, ProjectBrandProfile>()
  const templates: LocalTemplate[] = []
  const contextPlans = new Map<string, ContextPlan>()
  const ephemeralSessions = new Map<string, Conversation>()
  const ephemeralMessages = new Map<string, Message[]>()
  const defaultBudgetFor = (conversationId: string): number =>
    (ctx.conversations.find((c) => c.id === conversationId) ??
      ephemeralSessions.get(conversationId))?.contextBudgetTokens ?? DEFAULT_CONTEXT_BUDGET_TOKENS
  const ephemeralBridge: MockEphemeralBridge = {
    isSession: (conversationId) => ephemeralSessions.has(conversationId),
    hasMessage: (messageId) => {
      for (const list of ephemeralMessages.values()) {
        if (list.some((m) => m.id === messageId)) return true
      }
      return false
    },
    getMessages: (conversationId) => ephemeralMessages.get(conversationId),
    pushMessage: (conversationId, msg) => {
      const list = ephemeralMessages.get(conversationId)
      if (!list) return false
      list.push(msg)
      return true
    },
  }
  const issuedOverlayNonces = new Set<string>()
  const sheetWorkbooks = new Map<string, SheetWorkbookSpec>()
  const sheetVersions = new Map<string, string>()
  const chartBindings = new Map<string, ChartDataBinding>()
  const exportedTransfers = new Map<string, ProjectTransferManifest>()
  let routingRules: TaskRoutingRule[] = []
  const compareRuns = new Map<string, ParallelCompareRun>()
  const d03Tasks = new Map<string, ConversationTask>()
  const ensureTask = (conversationId: string, taskId: string): ConversationTask => {
    const existing = d03Tasks.get(taskId)
    if (existing) return existing
    const now = Date.now()
    const created: ConversationTask = {
      id: taskId,
      conversationId,
      title: '任务',
      status: 'running',
      completedCount: 0,
      totalCount: 2,
      steps: [
        { id: 'step-1', seq: 1, title: '步骤 1', status: 'running', revision: 1, attempt: 1, updatedAt: now },
        { id: 'step-2', seq: 2, title: '步骤 2（可选）', status: 'pending', revision: 1, attempt: 0, updatedAt: now },
      ],
      createdAt: now,
      updatedAt: now,
    }
    d03Tasks.set(taskId, created)
    return created
  }
  interface MockRefreshRecord {
    preview: SourceRefreshPreview
    oldSnapshotId: string
    bindingId: string
    newSnapshotId: string | null
    confirmed: boolean
  }
  const refreshRecords = new Map<string, MockRefreshRecord>()
  const bindingSnapshots = new Map<string, string>()
  const boards = new Map<string, ProjectBoardState>()
  const depEdges: Array<{ source: string; target: string; pinnedVersionId: string | null }> = []
  const workflows: ProjectWorkflow[] = []
  const workflowRuns = new Map<string, { state: WorkflowRunState; projectId: string | null }>()
  const customTypes = new Map<string, CustomArtifactTypeDefinition>()
  let syncConfig: SyncConfig = {
    enabled: false,
    endpoint: null,
    projectIds: [],
    pairedDeviceId: null,
    projectScopes: [],
  }
  const syncScopeConfigs = new Map<
    string,
    { selectedVersionIds: string[]; includeAssets: boolean; includeBoard: boolean }
  >()
  const syncTombstones: SyncTombstone[] = []
  const buildSyncConfig = (): SyncConfig => {
    const projectIds = [...syncConfig.projectIds].sort((a, b) => a.localeCompare(b))
    return {
      enabled: syncConfig.enabled,
      endpoint: syncConfig.endpoint ?? null,
      projectIds,
      pairedDeviceId: syncConfig.pairedDeviceId ?? null,
      projectScopes: projectIds.map((projectId) => {
        const scope = syncScopeConfigs.get(projectId)
        return {
          projectId,
          selectedVersionIds: [...(scope?.selectedVersionIds ?? [])],
          includeAssets: Boolean(scope?.includeAssets),
          includeBoard: Boolean(scope?.includeBoard),
        }
      }),
    }
  }

  return {
    // ---- A08 shortcuts
    shortcutBindingsGet: () => ctx.later([...shortcuts], 10),
    shortcutBindingsSet: (bindings: ShortcutBinding[]) => {
      shortcuts = bindings.map((b, i) => {
        const conflict = bindings.find(
          (other, j) => i !== j && other.scope === b.scope && other.chord.toLowerCase() === b.chord.toLowerCase(),
        )
        return { ...b, conflictWith: conflict?.commandId ?? null }
      })
      return ctx.later([...shortcuts], 10)
    },

    // ---- A09 favorites & smart filters
    messageSetFavorite: (messageId: string, favorite: boolean) => {
      const m = ctx.messages.find((x) => x.id === messageId)
      if (!m) return ctx.fail(err('notFound', '消息不存在'))
      m.favorite = favorite
      return ctx.later({ ...m }, 10)
    },

    messageListFavorites: (projectId: string | null = null) =>
      ctx.later(
        ctx.messages.filter((m) => {
          if (!m.favorite) return false
          if (!projectId) return true
          const conv = ctx.conversations.find((c) => c.id === m.conversationId)
          return conv?.projectId === projectId && !conv?.deletedAt
        }),
        10,
      ),

    conversationPickExportDir: (): Promise<string | null> => ctx.later('C:\\Users\\Public\\Documents', 10),
    smartFilterList: (projectId: string | null = null) =>
      ctx.later(
        projectId ? smartFilters.filter((f) => f.projectId === projectId) : [...smartFilters],
        10,
      ),
    smartFilterSave: (
      name: string,
      filterAst: Record<string, unknown>,
      projectId: string | null = null,
      id: string | null = null,
    ) => {
      const trimmed = name.trim()
      if (!trimmed) return ctx.fail(err('invalid', '筛选名称不能为空'))
      const now = Date.now()
      const existingIdx = id ? smartFilters.findIndex((f) => f.id === id) : -1
      const entry: SmartFilter = {
        id: existingIdx >= 0 ? smartFilters[existingIdx].id : (id ?? ctx.newId()),
        name: trimmed,
        projectId,
        filterAst: structuredClone(filterAst),
        createdAt: existingIdx >= 0 ? smartFilters[existingIdx].createdAt : now,
        updatedAt: now,
      }
      if (existingIdx >= 0) smartFilters[existingIdx] = entry
      else smartFilters.unshift(entry)
      return ctx.later({ ...entry }, 10)
    },
    smartFilterDelete: (id: string) => {
      const idx = smartFilters.findIndex((f) => f.id === id)
      if (idx === -1) return ctx.fail(err('notFound', '筛选条件不存在'))
      smartFilters.splice(idx, 1)
      return ctx.later(undefined, 10)
    },

    // ---- A10 batch actions
    conversationBatchAction: (input: ConversationBatchInput): Promise<ConversationBatchResult> => {
      const cached = batchCache.get(input.requestId)
      if (cached) {
        return ctx.later({ ...cached, idempotentReplay: true }, 10)
      }
      const itemResults = input.ids.map((cid) => {
        const c = ctx.conversations.find((x) => x.id === cid)
        if (!c) return { id: cid, ok: false, error: '会话不存在' }
        if (input.action === 'archive') {
          c.archived = true
          c.archivedAt = Date.now()
        } else if (input.action === 'unarchive') {
          c.archived = false
          c.archivedAt = null
        } else if (input.action === 'move') {
          c.projectId = input.target ?? null
        } else if (input.action === 'tag' && input.target) {
          const tags = new Set(c.tags ?? [])
          tags.add(input.target.trim())
          c.tags = [...tags]
        } else if (input.action === 'untag' && input.target) {
          c.tags = (c.tags ?? []).filter((t) => t !== input.target)
        }
        return { id: cid, ok: true, error: null }
      })
      const res: ConversationBatchResult = {
        requestId: input.requestId,
        idempotentReplay: false,
        itemResults,
      }
      batchCache.set(input.requestId, res)
      return ctx.later(res, 15)
    },

    // ---- A11 trash / restore / purge
    conversationListTrash: (): Promise<Conversation[]> =>
      ctx.later(
        ctx.conversations.filter((c) => Boolean(c.deletedAt)).map((c) => ({ ...c })),
        10,
      ),
    conversationTrash: (conversationId: string) => {
      const c = ctx.conversations.find((x) => x.id === conversationId)
      if (!c) return ctx.fail(err('notFound', '会话不存在'))
      c.deletedAt = Date.now()
      c.originalProjectId = c.originalProjectId ?? c.projectId ?? null
      return ctx.later({ ...c }, 10)
    },
    conversationRestore: (conversationId: string, fallbackProjectId: string | null = null) => {
      const c = ctx.conversations.find((x) => x.id === conversationId)
      if (!c) return ctx.fail(err('notFound', '会话不存在'))
      c.deletedAt = null
      c.projectId = fallbackProjectId ?? c.originalProjectId ?? c.projectId ?? null
      c.originalProjectId = null
      return ctx.later({ ...c }, 10)
    },
    conversationPurge: (input: ConversationPurgeInput) => {
      if (!input.purgeConfirmed) {
        return ctx.fail(err('invalid', '永久删除前必须完成二次确认'))
      }
      const idx = ctx.conversations.findIndex((x) => x.id === input.conversationId)
      if (idx >= 0) ctx.conversations.splice(idx, 1)
      return ctx.later(undefined, 10)
    },

    // ---- A12 detached window & bounds reclaim
    windowDetachConversation: (
      conversationId: string,
      viewMode: string | null = null,
      bounds: WindowBounds | null = null,
    ) => {
      const entry: WindowWorkspaceState = {
        windowId: `detached-${ctx.newId()}`,
        viewMode: viewMode ?? 'detached',
        bounds: bounds ?? { x: 80, y: 80, width: 1080, height: 760 },
        conversationId,
        revision: 1,
      }
      windowStates.push(entry)
      return ctx.later(entry, 10)
    },
    windowReclaimBounds: (
      windowId: string,
      bounds: WindowBounds,
      screenWidth: number | null = null,
      screenHeight: number | null = null,
    ) => {
      const sw = Math.max(800, screenWidth ?? 1920)
      const sh = Math.max(600, screenHeight ?? 1080)
      const width = Math.min(Math.max(480, bounds.width), sw)
      const height = Math.min(Math.max(360, bounds.height), sh)
      const clamped: WindowBounds = {
        x: Math.min(Math.max(0, bounds.x), sw - width),
        y: Math.min(Math.max(0, bounds.y), sh - height),
        width,
        height,
      }
      const existing = windowStates.find((w) => w.windowId === windowId)
      if (existing) {
        existing.bounds = clamped
        existing.revision += 1
        return ctx.later({ ...existing }, 10)
      }
      const created: WindowWorkspaceState = {
        windowId,
        viewMode: 'normal',
        bounds: clamped,
        conversationId: null,
        revision: 1,
      }
      windowStates.push(created)
      return ctx.later(created, 10)
    },
    windowSummonMain: (): Promise<WindowWorkspaceState> =>
      ctx.later({
        windowId: 'main',
        viewMode: 'normal',
        bounds: { x: 0, y: 0, width: 1280, height: 800 },
        conversationId: null,
        revision: 1,
      }, 10),
    windowGlobalShortcutGet: (): Promise<GlobalShortcutConfig> =>
      ctx.later({ ...globalShortcutConfig }, 10),
    windowGlobalShortcutSet: (enabled: boolean, chord: string): Promise<GlobalShortcutConfig> => {
      const clean = chord.trim() || 'Ctrl+Alt+M'
      if (!/(ctrl|alt|shift|win|super|meta|mod)\+.+/i.test(clean)) {
        return Promise.reject({ kind: 'invalid', message: '全局快捷唤起必须至少包含一个修饰键与主键' })
      }
      globalShortcutConfig = {
        enabled,
        chord: clean,
        registered: enabled,
        lastError: null,
      }
      return ctx.later({ ...globalShortcutConfig }, 10)
    },

    // ---- A13 screen capture & annotation
    captureScreenRegion: (request: ScreenCaptureRequest): Promise<ScreenCaptureStageResult> => {
      const tempId = ctx.newId()
      const staged: ScreenCaptureStageResult = {
        tempId,
        previewBase64: request.pngBase64 ?? 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8DwnwEIGBihgAEABfYBAf1R4yQAAAAASUVORK5CYII=',
        width: request.region.width,
        height: request.region.height,
        sha256: `mock-cap-${tempId}`,
      }
      stagedCaptures.set(tempId, staged)
      return ctx.later(staged, 15)
    },
    captureCommitAnnotated: (
      annotation: ScreenCaptureAnnotation,
      _flattenedPngBase64: string | null = null,
    ): Promise<ScreenCaptureCommitResult> => {
      const staged = stagedCaptures.get(annotation.tempId)
      if (!staged) return ctx.fail(err('notFound', '临时截图不存在或已取消'))
      stagedCaptures.delete(annotation.tempId)
      return ctx.later({
        attachmentId: `att-${ctx.newId()}`,
        sha256: staged.sha256,
        width: staged.width,
        height: staged.height,
      }, 15)
    },
    captureCancelTemp: (tempId: string) => {
      const existed = stagedCaptures.delete(tempId)
      return ctx.later(existed, 10)
    },

    // ---- B01 artifact tab layouts
    artifactTabsGet: (conversationId: string) =>
      ctx.later(
        tabLayouts.get(conversationId) ?? {
          conversationId,
          tabIds: [],
          pinned: [],
          split: false,
          activeId: null,
          expanded: false,
        },
        10,
      ),
    artifactTabsSave: (layout: ArtifactTabLayout) => {
      tabLayouts.set(layout.conversationId, structuredClone(layout))
      return ctx.later(structuredClone(layout), 10)
    },

    // ---- B02 message branching
    chatBranchRetry: (
      conversationId: string,
      parentMessageId: string,
      modelId: string,
      content: string | null = null,
      _requestId: string | null = null,
    ) => {
      const variant: Message = {
        id: ctx.newId(),
        conversationId,
        role: 'assistant',
        content: content ?? '',
        reasoningContent: null,
        status: content ? 'done' : 'pending',
        modelId,
        usage: null,
        error: null,
        toolCalls: [],
        blocks: [],
        sources: [],
        attachments: [],
        favorite: false,
        parentMessageId,
        variantId: ctx.newId(),
        createdAt: Date.now(),
      }
      ctx.messages.push(variant)
      return ctx.later(variant, 10)
    },
    messageSelectVariant: (conversationId: string, parentMessageId: string, variantId: string) => {
      if (variantId === '__original__') {
        const parent = ctx.messages.find(
          (m) => m.conversationId === conversationId && m.id === parentMessageId,
        )
        if (!parent) return ctx.fail(err('notFound', '父消息不存在'))
        return ctx.later({ ...parent }, 10)
      }
      const found = ctx.messages.find(
        (m) => m.conversationId === conversationId && m.parentMessageId === parentMessageId && m.variantId === variantId,
      )
      if (!found) return ctx.fail(err('notFound', '分支变体不存在'))
      return ctx.later({ ...found }, 10)
    },

    // ---- B03 @-mentions
    mentionSearchCandidates: (
      conversationId: string,
      query: string,
      kind: MentionKind | null = null,
    ): Promise<MentionReference[]> => {
      const q = query.trim().toLowerCase()
      const items: MentionReference[] = ctx.conversations
        .filter((c) => (!kind || kind === 'conversation') && (!q || c.title.toLowerCase().includes(q)))
        .map((c) => ({
          kind: 'conversation',
          id: c.id,
          versionId: null,
          scope: `conversation:${conversationId}`,
          excerptHash: `hash-${c.id}`,
          label: `${c.title} (${c.id.slice(-6)})`,
          valid: !c.deletedAt,
          error: c.deletedAt ? '会话已移入回收站' : null,
        }))
      return ctx.later(items, 10)
    },
    mentionResolveAndVerify: (_conversationId: string, mentions: MentionReference[]) =>
      ctx.later(
        mentions.map((m) => {
          if (m.kind === 'conversation') {
            const c = ctx.conversations.find((x) => x.id === m.id)
            if (!c || c.deletedAt) {
              return { ...m, valid: false, error: '引用的会话不存在或已移入回收站' }
            }
            return { ...m, valid: true, error: null }
          }
          if (m.id.includes('missing') || m.id.includes('expired')) {
            return { ...m, valid: false, error: '引用的资料已失权或过期' }
          }
          return { ...m, valid: m.valid ?? true, error: m.error ?? null }
        }),
        10,
      ),

    // ---- B04 project brands
    projectBrandGet: (projectId: string) =>
      ctx.later(
        projectBrands.get(projectId) ?? {
          projectId,
          palette: {},
          fontRefs: [],
          assetIds: [],
          missingFonts: [],
          updatedAt: 0,
        },
        10,
      ),
    projectBrandSave: (
      projectId: string,
      palette: Record<string, unknown>,
      fontRefs: string[],
      assetIds: string[],
    ) => {
      const profile: ProjectBrandProfile = {
        projectId,
        palette: structuredClone(palette),
        fontRefs: [...fontRefs],
        assetIds: [...assetIds],
        missingFonts: [],
        updatedAt: Date.now(),
      }
      projectBrands.set(projectId, profile)
      return ctx.later(structuredClone(profile), 10)
    },
    projectBrandPreviewDiff: (
      projectId: string,
      _palette: Record<string, unknown>,
      fontRefs: string[],
      _assetIds: string[],
    ): Promise<ProjectBrandDiffPreview> =>
      ctx.later({
        projectId,
        changes: ['品牌色板与字体规范预览已更新'],
        fontFallbacks: fontRefs
          .filter((f) => f && !['Google Sans', 'Noto Sans SC', 'sans-serif'].includes(f))
          .map((f) => `缺少字体「${f}」，将回退至 Google Sans / Noto Sans SC`),
      }, 10),

    // ---- B05 local templates
    templateList: () => ctx.later(structuredClone(templates), 10),
    templateSave: (input: TemplateSaveInput) => {
      const now = Date.now()
      const tpl: LocalTemplate = {
        id: input.id ?? ctx.newId(),
        name: input.name.trim(),
        schemaVersion: 1,
        artifactType: input.artifactType,
        content: input.content,
        params: input.params ?? [],
        defaults: input.defaults ?? {},
        assetHashes: input.assetHashes ?? [],
        createdAt: now,
        updatedAt: now,
      }
      const idx = templates.findIndex((t) => t.id === tpl.id)
      if (idx >= 0) templates[idx] = tpl
      else templates.unshift(tpl)
      return ctx.later(structuredClone(tpl), 10)
    },
    templateRender: (id: string, values: Record<string, string>): Promise<TemplateRenderResult> => {
      const tpl = templates.find((t) => t.id === id)
      if (!tpl) return ctx.fail(err('notFound', '模板不存在'))
      let out = tpl.content
      const escaped: Record<string, string> = {}
      const escapeHtml = (s: string) =>
        s
          .replaceAll('&', '&amp;')
          .replaceAll('<', '&lt;')
          .replaceAll('>', '&gt;')
          .replaceAll('"', '&quot;')
          .replaceAll("'", '&#39;')
      for (const p of tpl.params) {
        const raw = values[p.key] ?? tpl.defaults[p.key] ?? p.defaultValue ?? ''
        if (p.required && !raw.trim()) return ctx.fail(err('invalid', `缺少必填模板参数：${p.key}`))
        const rendered = tpl.artifactType === 'html' ? escapeHtml(raw) : raw
        escaped[p.key] = rendered
        out = out.replaceAll(`{{${p.key}}}`, rendered)
      }
      return ctx.later({ content: out, artifactType: tpl.artifactType, escapedParams: escaped }, 10)
    },
    templateExport: (id: string) => {
      const tpl = templates.find((t) => t.id === id)
      if (!tpl) return ctx.fail(err('notFound', '模板不存在'))
      return ctx.later(JSON.stringify(tpl, null, 2), 10)
    },
    templateImport: (rawJson: string) => {
      const parsed = JSON.parse(rawJson) as LocalTemplate
      const collision = templates.some((t) => t.name.toLowerCase() === parsed.name.toLowerCase())
      const copy: LocalTemplate = {
        ...parsed,
        id: ctx.newId(),
        name: collision ? `${parsed.name} (导入副本)` : parsed.name,
        updatedAt: Date.now(),
      }
      templates.unshift(copy)
      return ctx.later(structuredClone(copy), 10)
    },

    // ---- B06 context control
    contextPlanInspect: (conversationId: string) =>
      ctx.later(
        contextPlans.get(conversationId) ?? {
          conversationId,
          budgetTokens: defaultBudgetFor(conversationId),
          tokenEstimate: 0,
          pinned: [],
          excluded: [],
          summaryRevision: 1,
          summaryText: '',
          blockedReason: null,
          items: [],
        },
        10,
      ),
    contextItemSetPolicy: (
      conversationId: string,
      itemId: string,
      itemKind: string,
      pinned: boolean,
      excluded: boolean,
      tokenEstimate: number | null = null,
    ) => {
      const plan: ContextPlan = contextPlans.get(conversationId) ?? {
        conversationId,
        budgetTokens: defaultBudgetFor(conversationId),
        tokenEstimate: 0,
        pinned: [],
        excluded: [],
        summaryRevision: 1,
        summaryText: '',
        blockedReason: null,
        items: [],
      }
      const effPinned = excluded ? false : pinned
      const rest = plan.items.filter((i) => i.itemId !== itemId)
      const nextItems = [...rest, { itemId, itemKind, pinned: effPinned, excluded, tokenEstimate: tokenEstimate ?? 256 }]
      const pinnedIds = nextItems.filter((i) => i.pinned && !i.excluded).map((i) => i.itemId)
      const excludedIds = nextItems.filter((i) => i.excluded).map((i) => i.itemId)
      const est = nextItems.filter((i) => !i.excluded).reduce((a, b) => a + b.tokenEstimate, 0)
      const pinnedTok = nextItems.filter((i) => i.pinned && !i.excluded).reduce((a, b) => a + b.tokenEstimate, 0)
      const updated: ContextPlan = {
        ...plan,
        items: nextItems,
        pinned: pinnedIds,
        excluded: excludedIds,
        tokenEstimate: est,
        blockedReason: pinnedTok > plan.budgetTokens ? '固定项已超出预算上限' : null,
      }
      contextPlans.set(conversationId, updated)
      return ctx.later(structuredClone(updated), 10)
    },
    contextSummaryUpdate: (conversationId: string, summaryText: string, _undo = false) => {
      const plan = contextPlans.get(conversationId) ?? {
        conversationId,
        budgetTokens: defaultBudgetFor(conversationId),
        tokenEstimate: 0,
        pinned: [],
        excluded: [],
        summaryRevision: 1,
        summaryText: '',
        blockedReason: null,
        items: [],
      }
      const updated: ContextPlan = {
        ...plan,
        summaryRevision: plan.summaryRevision + 1,
        summaryText,
      }
      contextPlans.set(conversationId, updated)
      return ctx.later(structuredClone(updated), 10)
    },

    // ---- B07 ephemeral sessions & redacted preview
    ephemeralSessionCreate: (title: string | null = null) => {
      const now = Date.now()
      const conv: Conversation = {
        id: `ephemeral-${ctx.newId()}`,
        title: title?.trim() || '临时会话（零落盘）',
        projectId: null,
        systemPromptMode: 'inherit',
        systemPromptOverride: null,
        contextBudgetTokens: null,
        preferredModelId: null,
        toolApprovalPolicy: 'ask',
        webSearchEnabled: false,
        archived: false,
        archivedAt: null,
        ephemeral: true,
        createdAt: now,
        updatedAt: now,
      }
      ephemeralSessions.set(conv.id, conv)
      ephemeralMessages.set(conv.id, [])
      return ctx.later(conv, 10)
    },
    ephemeralSessionClose: (conversationId: string) => {
      ephemeralMessages.delete(conversationId)
      return ctx.later(ephemeralSessions.delete(conversationId), 10)
    },
    chatPreviewRedactedRequest: (
      conversationId: string,
      modelId: string,
      draftContent: string,
      ephemeral = false,
      attachments: SendPreviewSliceInput[] = [],
      sources: AttachedSearchSource[] = [],
      editTarget: ArtifactEditTargetRef | null = null,
      activeArtifact: { artifactId: string; displayedVersionId?: string | null } | null = null,
      _searchProviderId: string | null = null,
      _webSearchEnabled: boolean | null = null,
      _toolApprovalPolicy: string | null = null,
    ): Promise<RedactedRequestPreview> => {
      const isEphemeral = ephemeral || ephemeralSessions.has(conversationId)
      if (
        isEphemeral &&
        (attachments.length > 0 ||
          sources.length > 0 ||
          editTarget !== null ||
          activeArtifact !== null)
      ) {
        return ctx.fail(
          err(
            'invalid',
            'Ephemeral sessions do not support attachments, sources, artifacts, or edit targets',
          ),
        )
      }
      let redactedSegments = 0
      const mask = (text: string, re: RegExp, repl: string) =>
        text.replace(re, () => {
          redactedSegments += 1
          return repl
        })
      const redact = (raw: string) => {
        let clean = raw
        clean = mask(clean, /-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----/g, '[redacted-private-key]')
        clean = mask(clean, /\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]+/gi, '$1 [redacted-token]')
        clean = mask(clean, /\b(?:sk-[A-Za-z0-9_-]{4,}|ghp_[A-Za-z0-9]{4,}|xox[baprs]-[A-Za-z0-9-]{4,})\b/g, '[redacted-secret]')
        clean = mask(clean, /\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/g, '[redacted-email]')
        return clean
      }
      interface PreviewMessageLike {
        id: string
        role: string
        content: string
        sources?: AttachedSearchSource[]
        attachmentCount?: number
      }
      const project = (m: PreviewMessageLike): Record<string, unknown> => ({
        role: m.role,
        content: redact(
          m.role === 'user' ? formatUserContentWithSources(m.content, m.sources ?? []) : m.content,
        ),
        attachmentCount: m.attachmentCount ?? 0,
        sourceCount: m.sources?.length ?? 0,
      })
      if (isEphemeral) {
        // Mirror Rust get_ephemeral_messages: history lives only in memory (empty after close)
        // and ephemeral previews are never budget-trimmed or attached to persisted context plans.
        const rawHistory: PreviewMessageLike[] = (ephemeralMessages.get(conversationId) ?? []).map(
          (m) => ({
            id: m.id,
            role: m.role,
            content: m.content,
            sources: m.sources ?? [],
            attachmentCount: m.attachments?.length ?? 0,
          }),
        )
        if (draftContent.trim().length > 0) {
          rawHistory.push({
            id: 'draft',
            role: 'user',
            content: draftContent,
            sources: [],
            attachmentCount: 0,
          })
        }
        const payload = {
          modelId,
          ephemeral: true,
          system: null,
          messages: rawHistory.map(project),
          contextNotes: [],
        }
        return ctx.later({
          requestId: ctx.newId(),
          conversationId,
          ephemeral: true,
          modelId,
          redactedPreview: payload,
          redactedSegments,
          estimatedBytes: JSON.stringify(payload).length,
          blockedReason: null,
          budgetTokens: null,
          trimmed: false,
        }, 10)
      }
      if (conversationId.startsWith('ephemeral-')) {
        return ctx.fail(err('notFound', '会话不存在'))
      }
      if (!ctx.conversations.some((c) => c.id === conversationId)) {
        return ctx.fail(err('notFound', '会话不存在'))
      }
      const plan = contextPlans.get(conversationId)
      let blockedReason: string | null = plan?.blockedReason ?? null
      const excluded = new Set(plan?.excluded ?? [])
      const rawMessages: PreviewMessageLike[] = ctx.messages
        .filter((m) => m.conversationId === conversationId && !excluded.has(m.id))
        .sort((a, b) => (a.createdAt !== b.createdAt ? a.createdAt - b.createdAt : a.id.localeCompare(b.id)))
        .map((m) => ({
          id: m.id,
          role: m.role,
          content: m.content,
          sources: m.sources ?? [],
          attachmentCount: m.attachments?.length ?? 0,
        }))
      // Mirror real send: context notes are appended to the current user message content, and
      // contextNotes stays empty so the preview UI never displays duplicates.
      const contextNotes: string[] = []
      for (const item of attachments) {
        contextNotes.push(`[attachment: ${item.assetId}]`)
      }
      if (draftContent.trim().length > 0 || contextNotes.length > 0 || sources.length > 0) {
        let content = draftContent
        if (contextNotes.length > 0) {
          if (content) content += '\n\n'
          content += contextNotes.join('\n\n')
        }
        rawMessages.push({
          id: 'draft',
          role: 'user',
          content,
          sources,
          attachmentCount: attachments.length,
        })
      }
      const systemParts: string[] = []
      if (plan?.summaryText?.trim()) {
        systemParts.push(`[confirmed context summary rev=${plan.summaryRevision}]:\n${plan.summaryText.trim()}`)
      }
      if (activeArtifact) {
        systemParts.push(
          `[active artifact id=${activeArtifact.artifactId} version=${activeArtifact.displayedVersionId ?? 'current'}]`,
        )
      }
      if (editTarget) {
        systemParts.push(`[edit-target: ${editTarget.artifactTitle ?? editTarget.artifactId ?? 'artifact'}]`)
      }
      const rawSystem = systemParts.length > 0 ? systemParts.join('\n\n') : null
      const budgetTokens = plan?.budgetTokens ?? defaultBudgetFor(conversationId)
      const inputBudget = Math.max(1, budgetTokens - OUTPUT_TOKEN_RESERVE)
      const systemCost = rawSystem ? estimatePreviewTokens(rawSystem) : 0
      if (systemCost >= inputBudget && !blockedReason) {
        blockedReason =
          'system instructions exceed the conservative context budget; shorten them or raise the assistant budget'
      }
      const messageCost = (m: PreviewMessageLike): number => {
        const content =
          m.role === 'user' ? formatUserContentWithSources(m.content, m.sources ?? []) : m.content
        return estimatePreviewTokens(content) + 4
      }
      // Mirror Rust trim_preview_messages: pinned turns + the current turn are mandatory,
      // older non-pinned turns are kept newest-first only while they fit the budget. Budget
      // blocks return an Ok preview carrying blockedReason (and retain the built history).
      const turns: Array<{ messages: PreviewMessageLike[]; pinned: boolean }> = []
      const pinnedSet = new Set(plan?.pinned ?? [])
      for (const msg of rawMessages) {
        const isPinned = pinnedSet.has(msg.id)
        if (msg.role === 'user' || turns.length === 0) {
          turns.push({ messages: [msg], pinned: isPinned })
        } else {
          const last = turns[turns.length - 1]!
          last.messages.push(msg)
          last.pinned = last.pinned || isPinned
        }
      }
      let trimmed = false
      let keptMessages = rawMessages
      if (!blockedReason && turns.length > 0) {
        const costs = turns.map((turn) =>
          turn.messages.reduce((sum, msg) => sum + messageCost(msg), 0),
        )
        const lastIdx = turns.length - 1
        const keep = new Array<boolean>(turns.length).fill(false)
        let used = systemCost
        for (let i = turns.length - 1; i >= 0; i--) {
          const mandatory = turns[i]!.pinned || i === lastIdx
          if (!mandatory) continue
          if (used + costs[i]! > inputBudget) {
            blockedReason =
              i === lastIdx
                ? 'the current message exceeds the conservative context budget; shorten it or raise the assistant budget'
                : '已固定的上下文项与当前消息超出保守上下文预算；请取消部分固定项或调高预算后再发送'
            break
          }
          keep[i] = true
          used += costs[i]!
        }
        if (!blockedReason) {
          for (let i = turns.length - 1; i >= 0; i--) {
            if (keep[i]) continue
            if (used + costs[i]! <= inputBudget) {
              keep[i] = true
              used += costs[i]!
            }
          }
          trimmed = keep.some((k) => !k)
          if (trimmed) {
            keptMessages = []
            turns.forEach((turn, i) => {
              if (keep[i]) keptMessages.push(...turn.messages)
            })
          }
        }
      }
      const cleanSystem = rawSystem ? redact(rawSystem) : null
      const payload = {
        modelId,
        ephemeral: false,
        system: cleanSystem,
        messages: keptMessages.map(project),
        contextNotes: [],
      }
      return ctx.later({
        requestId: ctx.newId(),
        conversationId,
        ephemeral: false,
        modelId,
        redactedPreview: payload,
        redactedSegments,
        estimatedBytes: JSON.stringify(payload).length,
        blockedReason,
        budgetTokens,
        trimmed: blockedReason ? false : trimmed,
      }, 10)
    },

    
    artifactApplyVisualPatch: (
      conversationId: string,
      artifactId: string,
      baseVersionId: string,
      patch: CompositionVisualPatch,
    ): Promise<ArtifactDocument> => {
      if (patch.nodeIds.length === 0) return ctx.fail(err('invalid', '至少选择一个节点'))
      if (patch.stylePatch) {
        const allowed = new Set(['tone', 'size', 'level', 'columns', 'gap', 'direction', 'align'])
        for (const k of Object.keys(patch.stylePatch)) {
          if (!allowed.has(k) || /^on/i.test(k) || k === '__proto__') {
            return ctx.fail(err('invalid', `拒绝非法或不安全的可视化样式属性：${k}`))
          }
        }
      }
      const now = Date.now()
      const current = ctx.readArtifactDoc?.(artifactId)
      let nextContent = current?.content ?? JSON.stringify({ schemaVersion: 1, root: { id: 'page-1', type: 'Page', children: [] } })
      try {
        const parsed = JSON.parse(nextContent) as { root?: Record<string, unknown> }
        const targetSet = new Set(patch.nodeIds)
        const visit = (node: Record<string, unknown>) => {
          if (typeof node.id === 'string' && targetSet.has(node.id)) {
            if (patch.text !== null && patch.text !== undefined) node.text = patch.text
            if (patch.stylePatch) Object.assign(node, patch.stylePatch)
            if (patch.assetId) node.assetId = patch.assetId
          }
          if (Array.isArray(node.children)) {
            for (const c of node.children) {
              if (c && typeof c === 'object') visit(c as Record<string, unknown>)
            }
          }
        }
        if (parsed.root) visit(parsed.root)
        nextContent = JSON.stringify(parsed, null, 2)
      } catch {
        /* keep fallback content */
      }
      const committed = ctx.commitArtifactVersion?.(artifactId, nextContent, current?.title, '可视化选区编辑')
      if (committed) return ctx.later(committed, 10)
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'composition',
        title: current?.title ?? '视觉编辑作品',
        language: null,
        content: nextContent,
        versionId: ctx.newId(),
        versionNumber: (current?.versionNumber ?? 1) + 1,
        versionCount: (current?.versionNumber ?? 1) + 1,
        source: 'user',
        sha256: 'mock-sha256-visual-patch',
        changeSummary: '可视化选区编辑',
        parentVersionId: baseVersionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    artifactApplyNodeOps: (
      conversationId: string,
      artifactId: string,
      baseVersionId: string,
      operations: VisualNodeOperation[],
    ): Promise<ArtifactDocument> => {
      if (operations.length === 0) return ctx.fail(err('invalid', '操作列表不能为空'))
      for (const op of operations) {
        if (op.op.toLowerCase() === 'move' && op.parentId && op.parentId === op.nodeId) {
          return ctx.fail(err('invalid', '禁止环形嵌套：不能将节点移入自身'))
        }
      }
      const now = Date.now()
      const current = ctx.readArtifactDoc?.(artifactId)
      let nextContent = current?.content ?? JSON.stringify({ schemaVersion: 1, root: { id: 'page-1', type: 'Page', children: [] } })
      try {
        const parsed = JSON.parse(nextContent) as { root?: Record<string, unknown> }
        const applyOp = (node: Record<string, unknown>, op: VisualNodeOperation): boolean => {
          if (node.id === op.nodeId) {
            if (op.op === 'lock') {
              node.locked = Boolean(op.locked)
            } else if (op.op === 'resize' && op.rect) {
              node.rect = op.rect
            }
            return true
          }
          if (Array.isArray(node.children)) {
            const children = node.children as Array<Record<string, unknown>>
            const idx = children.findIndex((c) => c.id === op.nodeId)
            if (idx >= 0) {
              if (op.op === 'duplicate') {
                const cloned = JSON.parse(JSON.stringify(children[idx])) as Record<string, unknown>
                cloned.id = `${op.nodeId}-copy-${ctx.newId().slice(-4)}`
                children.splice(idx + 1, 0, cloned)
                return true
              }
              if (op.op === 'delete') {
                children.splice(idx, 1)
                return true
              }
            }
            for (const c of children) {
              if (applyOp(c, op)) return true
            }
          }
          return false
        }
        if (parsed.root) {
          for (const op of operations) applyOp(parsed.root, op)
        }
        nextContent = JSON.stringify(parsed, null, 2)
      } catch {
        /* keep fallback content */
      }
      const committed = ctx.commitArtifactVersion?.(artifactId, nextContent, current?.title, '画布节点布局调整')
      if (committed) return ctx.later(committed, 10)
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'composition',
        title: current?.title ?? '视觉编辑作品',
        language: null,
        content: nextContent,
        versionId: ctx.newId(),
        versionNumber: (current?.versionNumber ?? 1) + 1,
        versionCount: (current?.versionNumber ?? 1) + 1,
        source: 'user',
        sha256: 'mock-sha256-node-ops',
        changeSummary: '画布节点布局调整',
        parentVersionId: baseVersionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    artifactRegionAnnotationsBatch: (
      _conversationId: string,
      artifactId: string,
      baseVersionId: string,
      items: RegionAnnotationDraft[],
    ): Promise<ArtifactRegionAnnotation[]> =>
      ctx.later(
        items.map((it) => ({
          id: ctx.newId(),
          artifactId,
          baseVersionId,
          region: it.region,
          note: it.note,
          proposalId: it.proposedFragment ? ctx.newId() : null,
          status: 'open',
        })),
        10,
      ),
    artifactProposalResolveBatch: (
      input: ArtifactProposalBatchDecisionInput,
    ): Promise<ArtifactProposalBatchDecisionResult> =>
      ctx.later({
        appliedVersionId: input.decisions.some((d) => d.decision === 'accept') ? ctx.newId() : null,
        acceptedIds: input.decisions.filter((d) => d.decision === 'accept').map((d) => d.proposalId),
        rejectedIds: input.decisions.filter((d) => d.decision === 'reject').map((d) => d.proposalId),
        keptIds: input.decisions.filter((d) => d.decision === 'keep').map((d) => d.proposalId),
      }, 10),
    artifactIsolatedInspectTree: (
      _conversationId: string,
      _artifactId: string,
      _versionId: string | null = null,
    ): Promise<IsolatedNodeSelection[]> =>
      ctx.later([
        {
          tag: 'p',
          idAttr: 'intro',
          sourceRange: { start: 6, end: 27 },
          nodeFingerprint: 'mock-fp-intro',
          dynamicReadonly: false,
          textPreview: '<p id="intro">Hello</p>',
        },
      ], 10),
    artifactIsolatedIssueNonce: (): Promise<string> => {
      const nonce = `issued-${ctx.newId()}`
      issuedOverlayNonces.add(nonce)
      return ctx.later(nonce, 5)
    },
    artifactIsolatedApplyEdits: (input: IsolatedVisualEditInput): Promise<ArtifactDocument> => {
      const trimmedNonce = input.nonce.trim()
      if (!trimmedNonce || !issuedOverlayNonces.delete(trimmedNonce)) {
        return ctx.fail(err('invalid', '缺少、伪造或已失效的覆盖层消息 nonce，已拒绝编辑'))
      }
      for (const op of input.operations) {
        if (op.op.toLowerCase() === 'setattr') {
          const name = (op.attrName ?? '').trim()
          if (
            !/^[a-zA-Z][a-zA-Z0-9_-]*$/.test(name) ||
            /^on/i.test(name) ||
            /^(href|src|srcdoc|srcset|formaction|action|data|ping|xmlns)$/i.test(name)
          ) {
            return ctx.fail(err('invalid', `禁止写入非法或危险属性：${name}`))
          }
        }
      }
      const now = Date.now()
      const nextText = input.operations.find((o) => o.op.toLowerCase() === 'settext')?.text ?? 'Updated'
      return ctx.later({
        id: input.artifactId,
        conversationId: input.conversationId,
        messageId: null,
        type: 'html',
        title: '隔离编辑作品',
        language: null,
        content: `<main><p>${nextText.replace(/</g, '&lt;').replace(/>/g, '&gt;')}</p></main>`,
        versionId: ctx.newId(),
        versionNumber: 2,
        versionCount: 2,
        source: 'user',
        sha256: 'mock-sha256-isolated-edit',
        changeSummary: '隔离可视化编辑',
        parentVersionId: input.baseVersionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },

    // ---- D01-D05 agent routing, parallel compare, task control & evidence
    routingRulesGet: () => ctx.later(structuredClone(routingRules), 10),
    routingRulesSave: (rules: TaskRoutingRule[]) => {
      routingRules = rules.map((r) => ({ ...r, updatedAt: Date.now() }))
      return ctx.later(structuredClone(routingRules), 10)
    },
    routingResolveFallback: (
      taskKind: string,
      errorKind: ErrorKind,
      availableModelIds: string[],
    ): Promise<RoutingFallbackDecision> => {
      if (errorKind === 'auth') {
        return ctx.later({
          selectedModelId: null,
          switched: false,
          reason: '认证失败，请重新授权凭据',
          requiresReauth: true,
        }, 10)
      }
      const rule = routingRules.find((r) => r.taskKind === taskKind)
      if (!rule || !rule.consent || errorKind !== 'rateLimit') {
        return ctx.later({
          selectedModelId: null,
          switched: false,
          reason: '未授权备用切换或非限流错误',
          requiresReauth: false,
        }, 10)
      }
      const next = rule.allowedFallbacks.find((id) => availableModelIds.includes(id)) ?? null
      return ctx.later({
        selectedModelId: next,
        switched: Boolean(next),
        reason: next ? '限流后切至获准备用模型' : '无可用备用模型',
        requiresReauth: false,
      }, 10)
    },
    compareRunStart: (
      conversationId: string,
      modelIds: string[],
      budgetTokens: number,
      perRunEstimate: number | null = null,
      synthesisReserve: number | null = null,
      projectId: string | null = null,
    ): Promise<ParallelCompareRun> => {
      if (modelIds.length < 2) return ctx.fail(err('invalid', '并行比较至少需要选择 2 个模型'))
      const scopeConversation = ctx.conversations.find((c) => c.id === conversationId)
      if (!scopeConversation) {
        return ctx.fail(err('notFound', '会话不存在'))
      }
      if (projectId && (scopeConversation.projectId ?? null) !== projectId) {
        return ctx.fail(err('notFound', '并行比较不属于当前会话或项目'))
      }
      const req = (perRunEstimate ?? 2000) * modelIds.length + (synthesisReserve ?? 1500)
      if (req > budgetTokens) {
        return ctx.fail(err('invalid', '并行比较与综合预留用量超出预算上限，已阻止发起'))
      }
      const now = Date.now()
      const branches: ParallelCompareBranch[] = modelIds.map((modelId) => ({
        runId: ctx.newId(),
        modelId,
        status: 'running',
        content: null,
        usageTokens: 0,
        error: null,
      }))
      const run: ParallelCompareRun = {
        id: ctx.newId(),
        conversationId,
        runIds: branches.map((b) => b.runId),
        budget: budgetTokens,
        reserved: req,
        usage: 0,
        synthesisId: null,
        status: 'running',
        branches,
        createdAt: now,
        updatedAt: now,
      }
      compareRuns.set(run.id, run)
      // Simulate the real background branch task: branches settle asynchronously while the run
      // row stays queryable (status running with reserved budget held for synthesis/cancel).
      const runId = run.id
      setTimeout(() => {
        const current = compareRuns.get(runId)
        if (!current || current.status !== 'running') return
        if (!current.branches.some((b) => b.status === 'running')) return
        // A run is only marked completed when all of its branches settle together, so
        // every branch is still running here and is finalized in one pass.
        const settled: ParallelCompareBranch[] = current.branches.map((branch) => ({
          ...branch,
          status: 'done',
          content: `模型 ${branch.modelId} 的并行比较结果`,
          usageTokens: 240,
          error: null,
        }))
        const hasSuccess = settled.some((b) => b.status === 'done' && (b.content ?? '').trim().length > 0)
        const usage = settled.reduce((sum, b) => sum + b.usageTokens, 0)
        compareRuns.set(runId, {
          ...current,
          branches: settled,
          usage,
          status: hasSuccess ? 'awaiting_synthesis' : 'failed',
          reserved: hasSuccess ? current.reserved : 0,
          updatedAt: Date.now(),
        })
      }, 25)
      return ctx.later(structuredClone(run), 10)
    },
    compareRunGet: (
      compareId: string,
      conversationId: string | null = null,
      projectId: string | null = null,
    ): Promise<ParallelCompareRun> => {
      const run = compareRuns.get(compareId)
      if (!run) return ctx.fail(err('notFound', '比较任务不存在'))
      if (conversationId && run.conversationId !== conversationId) {
        return ctx.fail(err('notFound', '并行比较不属于当前会话或项目'))
      }
      if (projectId) {
        const conv = ctx.conversations.find((c) => c.id === run.conversationId)
        if (!conv || (conv.projectId ?? null) !== projectId) {
          return ctx.fail(err('notFound', '并行比较不属于当前会话或项目'))
        }
      }
      return ctx.later(structuredClone(run), 10)
    },
    compareRunList: (
      conversationId: string,
      projectId: string | null = null,
    ): Promise<ParallelCompareRun[]> => {
      const conv = ctx.conversations.find((c) => c.id === conversationId)
      if (!conv) return ctx.fail(err('notFound', '会话不存在'))
      if (projectId && (conv.projectId ?? null) !== projectId) {
        return ctx.fail(err('notFound', '会话不属于当前项目'))
      }
      const runs = [...compareRuns.values()]
        .filter((run) => run.conversationId === conversationId)
        .sort((a, b) => (b.createdAt - a.createdAt) || b.id.localeCompare(a.id))
        .map((run) => structuredClone(run))
      return ctx.later(runs, 10)
    },
    compareRunSynthesize: (
      compareId: string,
      _branchResults: ParallelCompareBranch[],
      synthesisTokens: number | null = null,
      conversationId: string | null = null,
      projectId: string | null = null,
    ): Promise<ParallelCompareRun> => {
      const run = compareRuns.get(compareId)
      if (!run) return ctx.fail(err('notFound', '比较任务不存在'))
      if (conversationId && run.conversationId !== conversationId) {
        return ctx.fail(err('notFound', '并行比较不属于当前会话或项目'))
      }
      if (projectId) {
        const conv = ctx.conversations.find((c) => c.id === run.conversationId)
        if (!conv || (conv.projectId ?? null) !== projectId) {
          return ctx.fail(err('notFound', '并行比较不属于当前会话或项目'))
        }
      }
      if (run.status === 'cancelled') {
        return ctx.fail(err('invalid', '并行比较已取消，无法继续综合'))
      }
      if (run.status === 'completed' && run.synthesisId) {
        return ctx.later(structuredClone(run), 10)
      }
      // Authoritative inputs come ONLY from the persisted run, never from the caller payload.
      const surviving = run.branches.filter(
        (branch) => branch.status === 'done' && (branch.content ?? '').trim().length > 0,
      )
      if (surviving.length === 0) {
        return ctx.fail(err('invalid', '没有可用的成功候选结果，无法执行综合'))
      }
      const branchUsage = run.branches.reduce((sum, branch) => sum + branch.usageTokens, 0)
      const outputChars = surviving.reduce((sum, branch) => sum + (branch.content?.length ?? 0), 0)
      const reservedSynth =
        synthesisTokens == null ? 500 : synthesisTokens === 0 ? 500 : synthesisTokens
      if (branchUsage + reservedSynth > run.budget) {
        return ctx.fail(err('invalid', '包含综合阶段的总用量已超出预算上限'))
      }
      // Missing/non-positive usage estimate falls back to output-byte estimate (never zero).
      const synthUsage = Math.max(reservedSynth, Math.ceil(outputChars / 4), 1)
      const usage = branchUsage + synthUsage
      if (usage > run.budget) {
        return ctx.fail(err('invalid', '包含综合阶段的总用量已超出预算上限'))
      }
      const updated: ParallelCompareRun = {
        ...run,
        reserved: 0,
        usage,
        synthesisId: `synth-${ctx.newId()}`,
        status: 'completed',
        updatedAt: Date.now(),
      }
      compareRuns.set(compareId, updated)
      return ctx.later(structuredClone(updated), 10)
    },
    compareRunCancel: (
      compareId: string,
      conversationId: string | null = null,
      projectId: string | null = null,
    ): Promise<ParallelCompareRun> => {
      const run = compareRuns.get(compareId)
      if (!run) return ctx.fail(err('notFound', '比较任务不存在'))
      if (conversationId && run.conversationId !== conversationId) {
        return ctx.fail(err('notFound', '并行比较不属于当前会话或项目'))
      }
      if (projectId) {
        const conv = ctx.conversations.find((c) => c.id === run.conversationId)
        if (!conv || (conv.projectId ?? null) !== projectId) {
          return ctx.fail(err('notFound', '并行比较不属于当前会话或项目'))
        }
      }
      // Terminal completed/failed runs must never be overwritten as cancelled.
      if (run.status === 'completed' || run.status === 'failed' || run.status === 'cancelled') {
        return ctx.later(structuredClone(run), 10)
      }
      const updated: ParallelCompareRun = {
        ...run,
        reserved: 0,
        status: 'cancelled',
        branches: run.branches.map((branch) =>
          branch.status === 'running'
            ? { ...branch, status: 'cancelled', error: '并行比较已取消' }
            : branch,
        ),
        updatedAt: Date.now(),
      }
      compareRuns.set(compareId, updated)
      return ctx.later(structuredClone(updated), 10)
    },
    taskProgressPause: (
      conversationId: string,
      taskId: string,
      checkpoint: string | null = null,
      outputVersionId: string | null = null,
    ): Promise<ConversationTask> => {
      const task = ensureTask(conversationId, taskId)
      const now = Date.now()
      task.status = 'interrupted'
      task.updatedAt = now
      for (const s of task.steps) {
        if (s.status === 'running') {
          s.status = 'interrupted'
          s.checkpoint = checkpoint ?? s.checkpoint ?? null
          s.outputVersionId = outputVersionId ?? s.outputVersionId ?? null
          s.updatedAt = now
        }
      }
      return ctx.later(structuredClone(task), 10)
    },
    taskProgressResume: (conversationId: string, taskId: string): Promise<ConversationTask> => {
      const task = ensureTask(conversationId, taskId)
      const now = Date.now()
      const next = task.steps.find((s) => (s.status === 'interrupted' || s.status === 'pending') && !s.sideEffectCommitted)
      if (next) {
        next.status = 'running'
        next.attempt = (next.attempt ?? 0) + 1
        next.updatedAt = now
        task.status = 'running'
      }
      task.updatedAt = now
      return ctx.later(structuredClone(task), 10)
    },
    taskProgressSkipStep: (
      conversationId: string,
      taskId: string,
      stepId: string,
    ): Promise<ConversationTask> => {
      const task = ensureTask(conversationId, taskId)
      const step = task.steps.find((s) => s.id === stepId)
      if (!step) return ctx.fail(err('notFound', '步骤不存在'))
      if (step.status === 'completed') return ctx.fail(err('invalid', '已完成的步骤不能跳过'))
      step.status = 'cancelled'
      step.updatedAt = Date.now()
      task.updatedAt = Date.now()
      return ctx.later(structuredClone(task), 10)
    },
    taskProgressRetryStep: (
      conversationId: string,
      taskId: string,
      stepId: string,
    ): Promise<ConversationTask> => {
      const task = ensureTask(conversationId, taskId)
      const step = task.steps.find((s) => s.id === stepId)
      if (!step) return ctx.fail(err('notFound', '步骤不存在'))
      if (step.sideEffectCommitted) return ctx.fail(err('invalid', '该步骤已产生不可逆副作用，严禁重复执行'))
      step.status = 'running'
      step.attempt = (step.attempt ?? 0) + 1
      step.updatedAt = Date.now()
      task.status = 'running'
      task.updatedAt = Date.now()
      return ctx.later(structuredClone(task), 10)
    },
    taskProgressEditSteps: (
      conversationId: string,
      taskId: string,
      edits: Array<[string, string]>,
    ): Promise<ConversationTask> => {
      const task = ensureTask(conversationId, taskId)
      const now = Date.now()
      for (const [id, title] of edits) {
        const step = task.steps.find((s) => s.id === id)
        if (!step) return ctx.fail(err('notFound', `步骤 ${id} 不存在`))
        if (step.sideEffectCommitted) return ctx.fail(err('invalid', '已提交副作用的步骤不可编辑重放'))
        step.title = title
        step.revision = (step.revision ?? 1) + 1
        step.status = 'pending'
        step.updatedAt = now
      }
      task.updatedAt = now
      return ctx.later(structuredClone(task), 10)
    },
    taskProgressSupplement: (
      conversationId: string,
      taskId: string,
      note: string,
    ): Promise<ConversationTask> => {
      const task = ensureTask(conversationId, taskId)
      const now = Date.now()
      for (const s of task.steps) {
        if ((s.status === 'pending' || s.status === 'interrupted') && !s.sideEffectCommitted) {
          s.detail = s.detail ? `${s.detail} | ${note}` : note
          s.revision = (s.revision ?? 1) + 1
          s.updatedAt = now
        }
      }
      task.updatedAt = now
      return ctx.later(structuredClone(task), 10)
    },
    evidenceVerifyClaims: (
      _conversationId: string,
      claims: ClaimVerifyInput[],
    ): Promise<EvidenceClaimCheck[]> =>
      ctx.later(
        claims.map((c) => ({
          claimId: c.claimId,
          snapshotId: c.snapshotIds[0] ?? null,
          range: c.snapshotIds.length > 0 ? { start: 0, end: c.claimText.length, quote: c.claimText } : null,
          fetchedAt: c.snapshotIds.length > 0 ? Date.now() : null,
          publishedAt: null,
          verdict: c.snapshotIds.length === 0 ? 'unverified' : c.snapshotIds.length > 1 ? 'conflicting' : 'verified',
          detail: c.snapshotIds.length === 0 ? '缺少来源快照' : '已核验',
        })),
        10,
      ),
    evidenceLocateQuote: (
      snapshotId: string,
      quote: string,
      scope: {
        conversationId?: string | null
        projectId?: string | null
        bindingId?: string | null
        messageId?: string | null
        artifactId?: string | null
        versionId?: string | null
      } = {},
    ): Promise<EvidenceRange> => {
      if (!snapshotId.trim()) return ctx.fail(err('notFound', '来源快照不存在或不属于当前会话'))
      const hasScope = [
        scope.conversationId,
        scope.projectId,
        scope.bindingId,
        scope.messageId,
        scope.artifactId,
      ].some((value) => typeof value === 'string' && value.trim().length > 0)
      if (!hasScope) {
        return ctx.fail(err('invalid', '证据定位必须限定当前会话或绑定作用域'))
      }
      const needle = quote.trim()
      if (!needle) return ctx.fail(err('invalid', '引文片段不能为空'))
      return ctx.later({ start: 0, end: needle.length, quote: needle }, 10)
    },
    sourceSnapshotRefresh: (
      bindingId: string,
      oldSnapshotId: string,
      fetchedContent: string | null = null,
      conversationId: string | null = null,
    ): Promise<SourceRefreshPreview> => {
      if (!bindingId.trim()) return ctx.fail(err('invalid', '缺少来源绑定 ID'))
      if (!oldSnapshotId.trim()) return ctx.fail(err('invalid', '缺少旧来源快照 ID'))
      if (conversationId && !ctx.conversations.some((c) => c.id === conversationId)) {
        return ctx.fail(err('notFound', '来源绑定不属于当前会话'))
      }
      const currentBound = bindingSnapshots.get(bindingId)
      if (currentBound && currentBound !== oldSnapshotId) {
        return ctx.fail(err('invalid', '来源绑定已指向新快照，请重新加载后再刷新'))
      }
      const offline = fetchedContent === null || Boolean(ctx.isStrictOffline?.())
      const nextText = offline ? null : (fetchedContent ?? '')
      const changed = nextText !== null && nextText.length > 0
      const newSnapshotId = changed ? `snap-${ctx.newId()}` : null
      const preview: SourceRefreshPreview = {
        id: ctx.newId(),
        oldSnapshotId,
        newHash: nextText !== null ? `hash-${nextText.length}` : 'hash-unchanged',
        diff: changed && nextText ? [{ kind: 'added', text: nextText }] : [],
        bindingId,
        changed,
        offlineFallback: !changed,
        confirmed: false,
      }
      refreshRecords.set(preview.id, {
        preview,
        oldSnapshotId,
        bindingId,
        newSnapshotId,
        confirmed: false,
      })
      return ctx.later(structuredClone(preview), 10)
    },
    sourceBindingConfirmUpdate: (
      refreshId: string,
      confirm: boolean,
      scope?: { bindingId?: string | null; oldSnapshotId?: string | null },
    ): Promise<SourceRefreshPreview> => {
      const rec = refreshRecords.get(refreshId)
      if (!rec) return ctx.fail(err('notFound', '刷新记录不存在'))
      if (scope?.bindingId && scope.bindingId !== rec.bindingId) {
        return ctx.fail(err('invalid', '刷新记录与来源绑定不匹配'))
      }
      if (scope?.oldSnapshotId && scope.oldSnapshotId !== rec.oldSnapshotId) {
        return ctx.fail(err('invalid', '刷新记录与旧快照不匹配'))
      }
      if (!confirm) {
        return ctx.later(structuredClone(rec.preview), 10)
      }
      if (rec.confirmed) {
        return ctx.fail(err('invalid', '该刷新记录已确认，不能重复换绑'))
      }
      if (!rec.preview.changed || !rec.newSnapshotId) {
        return ctx.fail(err('invalid', '该刷新记录无新版本快照可供换绑'))
      }
      const currentBound = bindingSnapshots.get(rec.bindingId)
      if (currentBound && currentBound !== rec.oldSnapshotId) {
        return ctx.fail(err('invalid', '来源绑定已变更，请重新抓取后再确认'))
      }
      bindingSnapshots.set(rec.bindingId, rec.newSnapshotId)
      rec.confirmed = true
      rec.preview = { ...rec.preview, confirmed: true }
      return ctx.later(structuredClone(rec.preview), 10)
    },

    // ---- E01-E06 Image, Sheet, Chart Binding, Slides & PPTX
    imageGenerateCandidates: (input: ImageGenerateInput): Promise<ImageGenerateResult> => {
      if (ctx.isStrictOffline?.()) {
        ctx.recordOutboundAudit?.({
          destination: 'api.image.local',
          category: 'model',
          bytes: 0,
          outcome: 'blocked_offline',
          conversationId: input.conversationId,
        })
        return ctx.fail(err('network', '严格离线模式已开启，已阻止外部图片生成请求'))
      }
      if (input.referenceIds.length > 0 && !input.consentGranted) {
        return ctx.fail(err('invalid', '使用参考图生成前必须先授权'))
      }
      const base = input.seed ?? 1001
      const candidates = Array.from({ length: input.count }, (_, idx) => ({
        id: ctx.newId(),
        index: idx,
        status: 'ready' as const,
        seed: base + idx,
        pngBase64: 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8DwnwEIGBihgAEABfYBAf1R4yQAAAAASUVORK5CYII=',
        width: 2,
        height: 2,
        error: null,
      }))
      return ctx.later({ candidates, partialFailure: false }, 15)
    },
    imageCommitCandidate: (
      conversationId: string,
      _candidateId: string,
      title: string | null = null,
    ): Promise<ArtifactDocument> => {
      const now = Date.now()
      return ctx.later({
        id: ctx.newId(),
        conversationId,
        messageId: null,
        type: 'image',
        title: title ?? '生成图片',
        language: null,
        content: JSON.stringify({ width: 2, height: 2, pngBase64: 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8DwnwEIGBihgAEABfYBAf1R4yQAAAAASUVORK5CYII=' }),
        versionId: ctx.newId(),
        versionNumber: 1,
        versionCount: 1,
        source: 'user',
        sha256: 'mock-image-sha',
        changeSummary: '保存生成图片',
        parentVersionId: null,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    imageEditApply: (input: ImageEditInput): Promise<ArtifactDocument> => {
      const now = Date.now()
      return ctx.later({
        id: input.artifactId,
        conversationId: input.conversationId,
        messageId: null,
        type: 'image',
        title: '编辑后图片',
        language: null,
        content: JSON.stringify({
          width: 4,
          height: 4,
          pngBase64: MOCK_EDITED_PNG_BASE64,
          lastEditParams: input.params,
        }),
        versionId: ctx.newId(),
        versionNumber: 2,
        versionCount: 2,
        source: 'user',
        sha256: 'mock-image-edit-sha',
        changeSummary: '图像编辑',
        parentVersionId: input.versionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    imageCapabilitiesGet: (modelId: string | null = null): Promise<ImageCapabilities> => {
      const key = (modelId ?? '').trim().toLowerCase()
      // Mirrors src-tauri/src/commands/image.rs: only recognized image editing model families
      // declare advanced capabilities; unknown/limited models stay restricted to crop/upscale.
      const knownEditor = [
        'gpt-image',
        'gemini-2.5-flash-image',
        'gemini-2.0-flash-preview-image-generation',
        'gemini-2.0-flash-exp-image-generation',
        'flux',
        'imagen',
        'stable-diffusion',
        'seedream',
        'qwen-image',
      ].some((family) => key.includes(family))
      const limited =
        !knownEditor ||
        key.includes('basic') ||
        key.includes('readonly') ||
        key.includes('dall-e-2') ||
        key.includes('embedding') ||
        key.includes('whisper') ||
        key.includes('tts')
      return ctx.later({
        inpaint: !limited,
        outpaint: !limited,
        crop: true,
        upscale: true,
        matting: !limited,
      }, 10)
    },
    sheetImportFile: (
      conversationId: string,
      title: string,
      format: string,
      rawContent: string,
    ): Promise<ArtifactDocument> => {
      if (format.toLowerCase() === 'xlsx') {
        const trimmed = rawContent.trim()
        if (trimmed.includes('\\') || trimmed.startsWith('/') || trimmed.includes('..') || /^[a-zA-Z]:/.test(trimmed)) {
          return ctx.fail(err('invalid', '出于文件安全边界限制，禁止直接传入本机文件路径'))
        }
      }
      const now = Date.now()
      const parseCsvLine = (line: string): string[] => {
        const out: string[] = []
        let cur = ''
        let inQuotes = false
        for (let i = 0; i < line.length; i++) {
          const ch = line[i]
          if (ch === '"') {
            if (inQuotes && line[i + 1] === '"') {
              cur += '"'
              i += 1
            } else {
              inQuotes = !inQuotes
            }
          } else if (ch === ',' && !inQuotes) {
            out.push(cur)
            cur = ''
          } else {
            cur += ch
          }
        }
        out.push(cur)
        return out
      }
      const cells = rawContent
        .split(/\r?\n/)
        .filter((l) => l.length > 0)
        .map(parseCsvLine)
      const colTypes = (cells[0] ?? []).map((_, ci) => {
        const vals = cells.slice(1).map((r) => (r[ci] ?? '').trim()).filter(Boolean)
        return vals.length > 0 && vals.every((v) => !Number.isNaN(Number(v))) ? 'number' : 'text'
      })
      const spec: SheetWorkbookSpec = {
        sheets: [{ name: 'Sheet1', columnTypes: colTypes, cells }],
        columnTypes: colTypes,
        cells,
      }
      const artId = ctx.newId()
      const versionId = ctx.newId()
      sheetWorkbooks.set(artId, structuredClone(spec))
      sheetVersions.set(artId, versionId)
      return ctx.later({
        id: artId,
        conversationId,
        messageId: null,
        type: 'sheet',
        title,
        language: null,
        content: JSON.stringify(spec),
        versionId,
        versionNumber: 1,
        versionCount: 1,
        source: 'user',
        sha256: 'mock-sheet-sha',
        changeSummary: '导入表格',
        parentVersionId: null,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    sheetUpdateCells: (
      conversationId: string,
      artifactId: string,
      baseVersionId: string,
      workbook: SheetWorkbookSpec,
    ): Promise<ArtifactDocument> => {
      const now = Date.now()
      const versionId = ctx.newId()
      sheetWorkbooks.set(artifactId, structuredClone(workbook))
      sheetVersions.set(artifactId, versionId)
      // E04: writing a new dataset version marks every chart bound to this sheet stale.
      for (const [bindingId, binding] of chartBindings.entries()) {
        if (binding.datasetArtifactId === artifactId) {
          chartBindings.set(bindingId, { ...binding, stale: true, updatedAt: now })
        }
      }
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'sheet',
        title: '表格',
        language: null,
        content: JSON.stringify(workbook),
        versionId,
        versionNumber: 2,
        versionCount: 2,
        source: 'user',
        sha256: 'mock-sheet-v2',
        changeSummary: '更新单元格',
        parentVersionId: baseVersionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    sheetQueryPivot: (
      _conversationId: string,
      artifactId: string,
      query: SheetQueryInput,
      _versionId: string | null = null,
    ): Promise<SheetQueryResult> => {
      const wb = sheetWorkbooks.get(artifactId)
      const tab = wb
        ? (query.sheetName ? wb.sheets.find((s) => s.name === query.sheetName) : wb.sheets[0]) ?? wb.sheets[0]
        : null
      const allRows = tab?.cells ?? wb?.cells ?? []
      const dataRows = allRows.slice(1).filter((row) =>
        (query.filters ?? []).every((f) => {
          const val = row[f.column] ?? ''
          if (f.op === 'eq') return val === f.value
          if (f.op === 'contains') return val.includes(f.value)
          return true
        }),
      )
      const pivotRows: SheetQueryResult['pivotRows'] = []
      let total = 0
      if (query.pivot) {
        const groups = new Map<string, { sum: number; count: number }>()
        for (const r of dataRows) {
          const key = r[query.pivot.groupBy] ?? ''
          const num = Number(r[query.pivot.valueColumn] ?? '0')
          const safeNum = Number.isFinite(num) ? num : 0
          total += safeNum
          const entry = groups.get(key) ?? { sum: 0, count: 0 }
          entry.sum += safeNum
          entry.count += 1
          groups.set(key, entry)
        }
        for (const [groupKey, agg] of groups.entries()) {
          const value =
            query.pivot.agg === 'avg'
              ? agg.sum / agg.count
              : query.pivot.agg === 'count'
                ? agg.count
                : agg.sum
          pivotRows.push({ groupKey, value, count: agg.count })
        }
      }
      return ctx.later({ filteredRows: dataRows, pivotRows, total }, 10)
    },
    sheetExportFile: (
      _conversationId: string,
      _artifactId: string,
      targetPath: string,
      format: 'csv' | 'xlsx',
      _allowOverwrite = false,
    ) => {
      const trimmed = targetPath.trim()
      if (!trimmed || (!trimmed.startsWith('/') && !/^[a-zA-Z]:[\\/]/.test(trimmed))) {
        return ctx.fail(err('invalid', '导出目标必须是经用户选择的绝对路径'))
      }
      return ctx.later({ path: trimmed, format, warnings: [] }, 10)
    },
    sheetRunPythonAnalysis: (
      _conversationId: string,
      datasetArtifactId: string,
      range: string,
      _script: string,
      _query: SheetQueryInput,
    ) => ctx.later({ datasetVersion: datasetArtifactId, range, scriptHash: 'mock-hash', isolated: true }, 10),
    chartBindDataset: (
      artifactId: string,
      datasetArtifactId: string | null,
      datasetVersion: string,
      range: string,
      scriptHash: string,
      seriesMap: Record<string, unknown>,
    ): Promise<ChartDataBinding> => {
      if (!datasetArtifactId) return ctx.fail(err('invalid', '缺少数据源表格作品'))
      if (artifactId === datasetArtifactId) {
        return ctx.fail(err('invalid', '图表不能绑定自身作为数据源'))
      }
      const chart = ctx.readArtifactDoc?.(artifactId)
      if (!chart) return ctx.fail(err('notFound', '图表作品不存在'))
      if (chart.type !== 'chart') return ctx.fail(err('invalid', '仅图表作品可绑定数据源'))
      const workbook = sheetWorkbooks.get(datasetArtifactId)
      if (!workbook) return ctx.fail(err('notFound', '数据源表格作品不存在'))
      const currentDatasetVersion = sheetVersions.get(datasetArtifactId)
      if (currentDatasetVersion && currentDatasetVersion !== datasetVersion) {
        return ctx.fail(err('invalid', '数据源表格版本不存在'))
      }
      const rangeTrimmed = range.trim()
      if (!/^(?:[A-Za-z0-9_\u4e00-\u9fff]+!)?[A-Z]+\d+(?::[A-Z]+\d+)?$/.test(rangeTrimmed)) {
        return ctx.fail(err('invalid', '无效的数据范围，应为 A1:C4 或 Sheet1!A1:C4'))
      }
      if (!seriesMap || typeof seriesMap !== 'object' || Array.isArray(seriesMap)) {
        return ctx.fail(err('invalid', 'seriesMap 必须是 JSON 对象'))
      }
      let chartSpec: Record<string, unknown>
      try {
        const parsed = JSON.parse(chart.content) as unknown
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
          return ctx.fail(err('invalid', '图表配置无效'))
        }
        chartSpec = parsed as Record<string, unknown>
      } catch (e) {
        return ctx.fail(err('invalid', `图表配置无效：${e instanceof Error ? e.message : 'JSON 解析失败'}`))
      }
      const now = Date.now()
      const binding: ChartDataBinding = {
        id: ctx.newId(),
        artifactId,
        datasetArtifactId,
        datasetVersion,
        range: rangeTrimmed,
        scriptHash,
        seriesMap: structuredClone(seriesMap),
        stale: false,
        updatedAt: now,
      }
      // Record datasetBindingId in chart content (mirrors Rust chart_bind_dataset_inner) and
      // supersede older bindings on the same chart as stale.
      chartSpec.datasetBindingId = binding.id
      const serialized = JSON.stringify(chartSpec, null, 2)
      if (ctx.commitArtifactVersion) {
        const committed = ctx.commitArtifactVersion(artifactId, serialized, chart.title, '绑定图表数据源')
        if (!committed) return ctx.fail(err('notFound', '图表作品不存在'))
      }
      for (const [otherId, other] of chartBindings.entries()) {
        if (other.artifactId === artifactId && otherId !== binding.id) {
          chartBindings.set(otherId, { ...other, stale: true, updatedAt: now })
        }
      }
      chartBindings.set(binding.id, binding)
      return ctx.later(structuredClone(binding), 10)
    },
    chartDataBindingGet: (bindingId: string): Promise<ChartDataBinding> => {
      const binding = chartBindings.get(bindingId)
      if (!binding) return ctx.fail(err('notFound', '图表数据绑定不存在'))
      return ctx.later(structuredClone(binding), 10)
    },
    chartRecomputeBinding: (
      bindingId: string,
      _newDatasetVersion: string | null = null,
      _newSeriesMap: Record<string, unknown> | null = null,
    ): Promise<ChartDataBinding> => {
      const base = chartBindings.get(bindingId)
      if (!base) return ctx.fail(err('notFound', '图表数据绑定不存在'))
      const chart = ctx.readArtifactDoc?.(base.artifactId)
      if (!chart) return ctx.fail(err('notFound', '图表作品不存在'))
      let chartSpec: Record<string, unknown>
      try {
        const parsed = JSON.parse(chart.content) as unknown
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
          return ctx.fail(err('invalid', '图表配置无效'))
        }
        chartSpec = parsed as Record<string, unknown>
      } catch (e) {
        return ctx.fail(err('invalid', `图表配置无效：${e instanceof Error ? e.message : 'JSON 解析失败'}`))
      }
      if (chartSpec.datasetBindingId !== bindingId) {
        return ctx.fail(err('invalid', '图表内容已不再引用该数据绑定，无法重算'))
      }
      const datasetId = base.datasetArtifactId
      const workbook = datasetId ? sheetWorkbooks.get(datasetId) : null
      if (!workbook) return ctx.fail(err('notFound', '数据源表格作品不存在'))
      // Mirror Rust slice_workbook_by_range: recompute only from the bound range's slice
      // (header row preserved when the range starts below row 1).
      const tabs = (workbook.sheets ?? []).map((s) => ({ name: s.name, cells: s.cells ?? [] }))
      const sliced = sliceSheetCellsByRange(tabs, workbook.cells ?? [], base.range)
      if (sliced.error) return ctx.fail(err(sliced.error.kind, sliced.error.message))
      const rows = sliced.cells ?? []
      const header = rows[0] ?? []
      const parseSheetNumber = (raw: string | undefined): number => {
        if (raw === undefined) return 0
        const cleaned = raw.replace(/,/g, '').trim()
        if (!cleaned) return 0
        const n = Number(cleaned)
        return Number.isFinite(n) ? n : 0
      }
      const resolveCol = (key: unknown, fallback: number): number => {
        if (typeof key !== 'string') return fallback
        const raw = key.trim()
        if (!raw) return fallback
        if (raw.startsWith('col')) {
          const suffix = raw.slice(3)
          if (/^\d+$/.test(suffix)) return Number(suffix)
        }
        if (/^\d+$/.test(raw)) return Number(raw)
        const found = header.findIndex((h) => h.trim() === raw)
        return found >= 0 ? found : fallback
      }
      // chartBindDataset rejects non-object seriesMap, so the stored binding map is always
      // a plain JSON object here.
      const sourceSeriesMap = base.seriesMap as Record<string, unknown>
      const xCol = resolveCol(sourceSeriesMap.x, 0)
      const yCol = resolveCol(sourceSeriesMap.y, xCol === 0 ? 1 : 0)
      const categories: string[] = []
      const values: number[] = []
      for (const row of rows.slice(1)) {
        if (row.every((c) => (c ?? '').trim() === '')) continue
        const label = (row[xCol] ?? '').trim()
        categories.push(label || String(categories.length + 1))
        values.push(parseSheetNumber(row[yCol]))
      }
      if (categories.length === 0) {
        return ctx.fail(err('invalid', '所选数据范围没有可重算的数据行'))
      }
      const headerSeriesName = (header[yCol] ?? '').trim()
      const seriesName = headerSeriesName
        ? headerSeriesName
        : typeof sourceSeriesMap.y === 'string'
          ? sourceSeriesMap.y
          : '数值'
      const kind = typeof chartSpec.kind === 'string' ? chartSpec.kind : null
      if (kind === null) return ctx.fail(err('invalid', '图表配置缺少 kind'))
      const datasetVersion = (datasetId ? sheetVersions.get(datasetId) : undefined) ?? base.datasetVersion
      const nextSeriesMap: Record<string, unknown> = { ...sourceSeriesMap }
      nextSeriesMap.x = sourceSeriesMap.x !== undefined ? sourceSeriesMap.x : 'col0'
      nextSeriesMap.y = sourceSeriesMap.y !== undefined ? sourceSeriesMap.y : 'col1'
      nextSeriesMap.datasetVersion = datasetVersion
      switch (kind) {
        case 'line':
        case 'area':
        case 'bar':
        case 'stackedBar': {
          const series = [{ name: seriesName, values }]
          nextSeriesMap.categories = categories
          nextSeriesMap.series = series
          chartSpec.categories = categories
          chartSpec.series = series
          break
        }
        case 'pie':
        case 'donut': {
          if (values.some((v) => v < 0)) {
            return ctx.fail(err('invalid', '饼图/环形图重算值不能为负数'))
          }
          const data = categories.map((name, idx) => ({ name, value: values[idx] ?? 0 }))
          nextSeriesMap.categories = categories
          nextSeriesMap.data = data
          chartSpec.data = data
          break
        }
        case 'scatter': {
          const points = categories.map((label, idx) => {
            const trimmed = label.trim()
            const numeric = Number(trimmed)
            const x = trimmed !== '' && Number.isFinite(numeric) ? numeric : idx + 1
            return [x, values[idx] ?? 0]
          })
          const series = [{ name: seriesName, points }]
          nextSeriesMap.categories = categories
          nextSeriesMap.series = series
          chartSpec.series = series
          break
        }
        case 'radar': {
          if (categories.length < 3) {
            return ctx.fail(err('invalid', '雷达图重算至少需要 3 个指标行'))
          }
          if (values.some((v) => v < 0)) {
            return ctx.fail(err('invalid', '雷达图重算值不能为负数'))
          }
          const rawMax = values.reduce((max, v) => Math.max(max, v), 0)
          const maxValue = rawMax > 0 && Number.isFinite(rawMax) ? rawMax : 1
          const indicators = categories.map((name) => ({ name, max: maxValue }))
          const series = [{ name: seriesName, values }]
          nextSeriesMap.categories = categories
          nextSeriesMap.indicators = indicators
          nextSeriesMap.series = series
          chartSpec.indicators = indicators
          chartSpec.series = series
          break
        }
        case 'heatmap': {
          const yCategories = [seriesName]
          const cells = values.map((value, idx) => [idx, 0, value])
          nextSeriesMap.xCategories = categories
          nextSeriesMap.yCategories = yCategories
          nextSeriesMap.values = cells
          chartSpec.xCategories = categories
          chartSpec.yCategories = yCategories
          chartSpec.values = cells
          break
        }
        default:
          return ctx.fail(err('invalid', `不支持的图表类型，无法重算：${kind}`))
      }
      const serialized = JSON.stringify(chartSpec, null, 2)
      if (ctx.commitArtifactVersion) {
        ctx.commitArtifactVersion(base.artifactId, serialized, chart.title, '数据源更新后重算图表')
      }
      const updated: ChartDataBinding = {
        ...base,
        // Recompute always uses the sheet's real current version, never caller-provided data.
        datasetVersion,
        seriesMap: nextSeriesMap,
        stale: false,
        updatedAt: Date.now(),
      }
      chartBindings.set(updated.id, updated)
      return ctx.later(structuredClone(updated), 10)
    },
    slidesReorder: (
      conversationId: string,
      artifactId: string,
      baseVersionId: string,
      slideIds: string[],
    ): Promise<ArtifactDocument> => {
      const now = Date.now()
      const current = ctx.readArtifactDoc?.(artifactId)
      let pages: SlidePageSpec[] = []
      let theme = 'editorial'
      if (current) {
        try {
          const parsed = JSON.parse(current.content) as { pages?: SlidePageSpec[]; theme?: string }
          pages = parsed.pages ?? []
          theme = parsed.theme ?? 'editorial'
        } catch {
          /* ignore */
        }
      }
      const nextContent = JSON.stringify({ slideIds, theme, pages })
      const committed = ctx.commitArtifactVersion?.(artifactId, nextContent, current?.title, '重排幻灯片')
      if (committed) return ctx.later(committed, 10)
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'slides',
        title: current?.title ?? '演示文稿',
        language: null,
        content: nextContent,
        versionId: ctx.newId(),
        versionNumber: 2,
        versionCount: 2,
        source: 'user',
        sha256: 'mock-slides-reorder',
        changeSummary: '重排幻灯片',
        parentVersionId: baseVersionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    slidesUpdatePage: (
      conversationId: string,
      artifactId: string,
      baseVersionId: string,
      page: SlidePageSpec,
      theme: string | null = null,
    ): Promise<ArtifactDocument> => {
      const now = Date.now()
      const current = ctx.readArtifactDoc?.(artifactId)
      let slideIds: string[] = [page.id]
      let pages: SlidePageSpec[] = [page]
      let prevTheme = 'editorial'
      if (current) {
        try {
          const parsed = JSON.parse(current.content) as { slideIds?: string[]; pages?: SlidePageSpec[]; theme?: string }
          prevTheme = parsed.theme ?? 'editorial'
          slideIds = parsed.slideIds?.length ? parsed.slideIds : [page.id]
          if (!slideIds.includes(page.id)) slideIds = [...slideIds, page.id]
          const existingPages = parsed.pages ?? []
          const idx = existingPages.findIndex((p) => p.id === page.id)
          pages = idx >= 0
            ? existingPages.map((p, i) => (i === idx ? page : p))
            : [...existingPages, page]
        } catch {
          /* ignore */
        }
      }
      const nextContent = JSON.stringify({ slideIds, theme: theme ?? prevTheme, pages })
      const committed = ctx.commitArtifactVersion?.(artifactId, nextContent, current?.title, '更新幻灯片')
      if (committed) return ctx.later(committed, 10)
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'slides',
        title: current?.title ?? '演示文稿',
        language: null,
        content: nextContent,
        versionId: ctx.newId(),
        versionNumber: 2,
        versionCount: 2,
        source: 'user',
        sha256: 'mock-slides-update',
        changeSummary: '更新幻灯片',
        parentVersionId: baseVersionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    slidesRedoSinglePage: (
      conversationId: string,
      artifactId: string,
      baseVersionId: string,
      slideId: string,
      newTitle: string,
      newNotes: string | null = null,
    ): Promise<ArtifactDocument> => {
      const now = Date.now()
      const current = ctx.readArtifactDoc?.(artifactId)
      let slideIds: string[] = [slideId]
      let pages: SlidePageSpec[] = [{ id: slideId, title: newTitle, shapes: [], notes: newNotes ?? '', script: '', slideRevision: 2 }]
      let theme = 'editorial'
      if (current) {
        try {
          const parsed = JSON.parse(current.content) as { slideIds?: string[]; pages?: SlidePageSpec[]; theme?: string }
          theme = parsed.theme ?? 'editorial'
          slideIds = parsed.slideIds?.length ? parsed.slideIds : [slideId]
          const existingPages = parsed.pages ?? []
          if (existingPages.some((p) => p.id === slideId)) {
            pages = existingPages.map((p) =>
              p.id === slideId
                ? {
                    ...p,
                    title: newTitle,
                    notes: newNotes ?? p.notes,
                    slideRevision: (p.slideRevision ?? 1) + 1,
                  }
                : p,
            )
          }
        } catch {
          /* ignore */
        }
      }
      const nextContent = JSON.stringify({ slideIds, theme, pages })
      const committed = ctx.commitArtifactVersion?.(artifactId, nextContent, current?.title, '单页重做')
      if (committed) return ctx.later(committed, 10)
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'slides',
        title: current?.title ?? '演示文稿',
        language: null,
        content: nextContent,
        versionId: ctx.newId(),
        versionNumber: 2,
        versionCount: 2,
        source: 'user',
        sha256: 'mock-slides-redo',
        changeSummary: '单页重做',
        parentVersionId: baseVersionId,
        revertedFromVersionId: null,
        createdAt: now,
        updatedAt: now,
      }, 10)
    },
    artifactExportPptx: (
      _conversationId: string,
      _artifactId: string,
      targetPath: string,
      _options: SlidesExportOptions,
      _versionId: string | null = null,
      _allowOverwrite = false,
    ): Promise<ArtifactExportResult> =>
      ctx.later({
        path: targetPath,
        bytesWritten: 2048,
        sha256: 'mock-pptx-sha',
        mode: 'pptx',
        sidecarPath: null,
        warnings: [],
      }, 10),

    // ---- F01-F08 Project Board, Dependencies, Workflows, Storage, Transfer, Custom Types & Sync
    projectBoardGet: (projectId: string): Promise<ProjectBoardState> =>
      ctx.later(
        boards.get(projectId) ?? {
          projectId,
          nodes: [],
          edges: [],
          transform: { x: 0, y: 0, scale: 1 },
          updatedAt: 0,
        },
        10,
      ),
    projectBoardSave: (board: ProjectBoardState): Promise<ProjectBoardState> => {
      const saved = { ...structuredClone(board), updatedAt: Date.now() }
      boards.set(board.projectId, saved)
      return ctx.later(structuredClone(saved), 10)
    },
    projectBoardBuildAiPreview: (
      projectId: string,
      selection: string[],
    ): Promise<ProjectBoardSelectionPayload> => {
      const board = boards.get(projectId)
      const items = (board?.nodes ?? []).filter((n) => selection.includes(n.id))
      return ctx.later({ projectId, selection, previewItems: items, consentRequired: true }, 10)
    },
    artifactDependencyLink: (
      sourceArtifactId: string,
      targetArtifactId: string,
      pinnedVersionId: string | null = null,
    ) => {
      if (sourceArtifactId === targetArtifactId) {
        return ctx.fail(err('invalid', '禁止作品自我依赖形成环路'))
      }
      // Check cycle: can target reach source?
      const visited = new Set<string>()
      const stack = [targetArtifactId]
      while (stack.length > 0) {
        const cur = stack.pop()!
        if (cur === sourceArtifactId) {
          return ctx.fail(err('invalid', '检测到依赖环路，已拒绝建立连接'))
        }
        if (visited.has(cur)) continue
        visited.add(cur)
        for (const e of depEdges) {
          if (e.source === cur) stack.push(e.target)
        }
      }
      const existing = depEdges.find((e) => e.source === sourceArtifactId && e.target === targetArtifactId)
      if (existing) existing.pinnedVersionId = pinnedVersionId
      else depEdges.push({ source: sourceArtifactId, target: targetArtifactId, pinnedVersionId })
      return ctx.later(true, 10)
    },
    artifactDependencyImpact: (
      sourceArtifactId: string,
      fromVersion: string,
      toVersion: string,
    ): Promise<DependencyImpactPreview> => {
      const affected = new Set<string>()
      const queue = [sourceArtifactId]
      while (queue.length > 0) {
        const cur = queue.shift()!
        for (const e of depEdges) {
          if (e.source === cur && !affected.has(e.target)) {
            affected.add(e.target)
            queue.push(e.target)
          }
        }
      }
      return ctx.later({
        fromVersion,
        toVersion,
        affectedIds: [...affected],
        cycleDetected: false,
        warnings: [],
      }, 10)
    },
    artifactDependencyUpdateSelected: (
      input: DependencyUpdateInput,
    ): Promise<DependencyUpdateResult> => {
      const downstream = depEdges.filter((e) => e.source === input.artifactId)
      const updatedIds: string[] = []
      const staleIds: string[] = []
      const preservedOldPointers: string[] = []
      for (const e of downstream) {
        if (input.updateSet.includes(e.target)) {
          e.pinnedVersionId = input.toVersion
          updatedIds.push(e.target)
        } else {
          staleIds.push(e.target)
          preservedOldPointers.push(e.target)
        }
      }
      return ctx.later({ updatedIds, staleIds, preservedOldPointers }, 10)
    },
    workflowSaveFromSession: (
      projectId: string | null,
      name: string,
      steps: WorkflowStepDef[],
      paramsDef: WorkflowParamDef[],
    ): Promise<ProjectWorkflow> => {
      const trimmedName = name.trim()
      if (!trimmedName) return ctx.fail(err('invalid', '流程名称不能为空'))
      if (trimmedName.length > 160) return ctx.fail(err('invalid', '流程名称超过 160 个字符'))
      const normalizedProjectId = projectId == null ? null : projectId.trim()
      if (projectId != null && !normalizedProjectId) {
        return ctx.fail(err('invalid', '流程所属项目 ID 不能为空'))
      }
      if (steps.length === 0) return ctx.fail(err('invalid', '流程至少需要一个步骤'))
      const seenStepIds = new Set<string>()
      const normalizedSteps: WorkflowStepDef[] = []
      for (const step of steps) {
        const id = step.id.trim()
        const title = step.title.trim()
        if (!id) return ctx.fail(err('invalid', '步骤 ID 不能为空'))
        if (id.length > 64) return ctx.fail(err('invalid', `步骤 ID 超过 64 个字符：${id}`))
        if (seenStepIds.has(id)) return ctx.fail(err('invalid', `流程步骤 ID 重复：${id}`))
        seenStepIds.add(id)
        if (!title) return ctx.fail(err('invalid', `步骤「${id}」标题不能为空`))
        const toolName = step.toolName?.trim() || null
        if (toolName && !['artifact.create', 'artifact.write'].includes(toolName)) {
          return ctx.fail(err('invalid', `步骤「${id}」引用了未受支持或未授权的工具：${toolName}`))
        }
        normalizedSteps.push({ id, title, toolName })
      }
      const seenKeys = new Set<string>()
      const normalizedParams: WorkflowParamDef[] = []
      for (const param of paramsDef) {
        const key = param.key.trim()
        if (!key) return ctx.fail(err('invalid', '参数 key 不能为空'))
        if (key.length > 64) return ctx.fail(err('invalid', `参数键名超过 64 个字符：${key}`))
        if (/[\s\p{C}{}]/u.test(key)) {
          return ctx.fail(err('invalid', `参数键名「${key}」不能包含空白、控制字符或花括号`))
        }
        if (seenKeys.has(key)) return ctx.fail(err('invalid', `流程参数键名重复：${key}`))
        seenKeys.add(key)
        normalizedParams.push({
          key,
          label: param.label,
          required: param.required,
          defaultValue: param.defaultValue ?? null,
        })
      }
      const now = Date.now()
      const wf: ProjectWorkflow = {
        id: ctx.newId(),
        projectId: normalizedProjectId,
        name: trimmedName,
        steps: normalizedSteps,
        params: normalizedParams,
        createdAt: now,
        updatedAt: now,
      }
      workflows.unshift(wf)
      return ctx.later(structuredClone(wf), 10)
    },
    workflowList: (projectId: string | null = null) =>
      ctx.later(
        projectId
          ? workflows.filter((w) => w.projectId === projectId.trim())
          : structuredClone(workflows),
        10,
      ),
    workflowRunStart: (input: WorkflowRunInput): Promise<WorkflowRunState> => {
      const wf = workflows.find((w) => w.id === input.workflowId)
      if (!wf) return ctx.fail(err('notFound', '工作流定义不存在'))
      const conversationId =
        input.paramValues.conversationId?.trim() ||
        input.inputRefs
          .map((ref) => ref.trim().replace(/^conversation:/, ''))
          .find((cid) => ctx.conversations.some((c) => c.id === cid)) ||
        null
      if (conversationId) {
        const conv = ctx.conversations.find((c) => c.id === conversationId)
        if (wf.projectId && conv && (conv.projectId ?? null) !== wf.projectId) {
          return ctx.fail(err('invalid', '目标会话不属于该工作流所属项目，已拒绝执行工作流'))
        }
      }
      for (const p of wf.params) {
        if (p.required) {
          const val = input.paramValues[p.key] ?? p.defaultValue ?? ''
          if (!val.trim()) {
            return ctx.fail(err('invalid', `缺少必填参数「${p.key}」，运行已提前停止`))
          }
        }
      }
      const requiredTools = wf.steps
        .map((step) => step.toolName?.trim())
        .filter((tool): tool is string => Boolean(tool))
      if (requiredTools.length > 0) {
        if (!input.toolAuthorized) {
          return ctx.fail(err('invalid', '每次运行流程都需要重新确认工具授权'))
        }
        if (!conversationId) {
          return ctx.fail(err('invalid', '工作流步骤需要可写的目标会话（请传入 conversationId 或 inputRefs）'))
        }
        // workflow_save_from_session validates tools against this exact allow-list before
        // persisting, so saved workflow steps can only reference supported tools.
      }
      const batchLimit = Math.min(
        wf.steps.length,
        Math.max(1, input.maxStepsBeforeCheckpoint ?? 1),
      )
      const completedStepIds = wf.steps.slice(0, batchLimit).map((s) => s.id)
      const state: WorkflowRunState = {
        runId: ctx.newId(),
        workflowId: input.workflowId,
        status: completedStepIds.length < wf.steps.length ? 'paused' : 'completed',
        completedStepIds,
        checkpoint: completedStepIds.at(-1) ?? null,
        outputs: {
          params: input.paramValues,
          inputRefs: input.inputRefs,
          steps: completedStepIds.map((id) => ({ stepId: id })),
        },
      }
      workflowRuns.set(state.runId, { state, projectId: wf.projectId ?? null })
      return ctx.later(structuredClone(state), 10)
    },
    workflowRunResume: (runId: string, toolAuthorized: boolean): Promise<WorkflowRunState> => {
      if (!toolAuthorized) return ctx.fail(err('invalid', '续跑流程需要再次确认工具授权'))
      const rec = workflowRuns.get(runId)
      if (!rec) return ctx.fail(err('notFound', '未找到该工作流运行记录'))
      const wf = workflows.find((w) => w.id === rec.state.workflowId)
      if (!wf) return ctx.fail(err('notFound', '工作流定义不存在或已被删除'))
      const remaining = wf.steps.filter((s) => !rec.state.completedStepIds.includes(s.id))
      const nextId = remaining[0]?.id
      const completed = nextId
        ? [...rec.state.completedStepIds, nextId]
        : [...rec.state.completedStepIds]
      rec.state = {
        ...rec.state,
        status: completed.length >= wf.steps.length ? 'completed' : 'paused',
        completedStepIds: completed,
        checkpoint: completed.at(-1) ?? null,
      }
      return ctx.later(structuredClone(rec.state), 10)
    },
    storageUsageReport: (): Promise<StorageBlobEntry[]> => ctx.later([], 10),
    storageCleanupPreview: (): Promise<StorageCleanupPreview> =>
      ctx.later({
        previewId: ctx.newId(),
        reclaimableBytes: 0,
        quarantinedHashes: [],
        committed: false,
      }, 10),
    storageCleanupCommit: (previewId: string): Promise<StorageCleanupPreview> =>
      ctx.later({ previewId, reclaimableBytes: 0, quarantinedHashes: [], committed: true }, 10),
    backupRetentionApply: (_policy: BackupRetentionPolicy): Promise<string[]> => ctx.later([], 10),
    projectTransferExport: (
      projectId: string,
      targetPath: string,
      _allowOverwrite = false,
    ): Promise<ProjectTransferManifest> => {
      const manifest: ProjectTransferManifest = {
        schemaVersion: 2,
        projectId,
        projectName: '项目导出',
        checksums: { 'project.json': 'mock-sha256' },
        counts: { conversations: 0, artifacts: 0, boards: 1, workflows: 0 },
        excludedCategories: ['credentials', 'oauthTokens'],
      }
      exportedTransfers.set(targetPath, manifest)
      return ctx.later(structuredClone(manifest), 10)
    },
    projectTransferInspect: (archivePath: string): Promise<ProjectTransferManifest> => {
      const saved = exportedTransfers.get(archivePath)
      return ctx.later(
        structuredClone(
          saved ?? {
            schemaVersion: 2,
            projectId: 'proj-1',
            projectName: '项目迁移包',
            checksums: { 'project.json': 'mock-sha256' },
            counts: { conversations: 0, artifacts: 0 },
            excludedCategories: ['credentials', 'oauthTokens'],
          },
        ),
        10,
      )
    },
    projectTransferImport: (archivePath: string): Promise<ProjectTransferImportResult> => {
      const saved = exportedTransfers.get(archivePath) ?? {
        schemaVersion: 2,
        projectId: 'proj-1',
        projectName: '项目迁移包',
        checksums: { 'project.json': 'mock-sha256' },
        counts: {},
        excludedCategories: ['credentials'],
      }
      const importedProjectId = ctx.newId()
      return ctx.later({
        manifest: structuredClone(saved),
        idMap: { [saved.projectId]: importedProjectId },
        importedProjectId,
        remappedForCollision: true,
      }, 10)
    },
    customArtifactTypeRegister: (
      definition: CustomArtifactTypeDefinition,
    ): Promise<CustomArtifactTypeDefinition> => {
      const typeKey = (definition.typeKey ?? '').trim()
      if (!typeKey || typeKey.length > 48 || !/^[a-z0-9_-]+$/.test(typeKey)) {
        return ctx.fail(err('invalid', '自定义作品类型键仅允许小写字母、数字、下划线或短横线'))
      }
      const renderer = definition.renderer as Record<string, unknown> | null
      if (!renderer || typeof renderer !== 'object' || Array.isArray(renderer)) {
        return ctx.fail(err('invalid', '自定义作品渲染声明必须为 JSON 对象'))
      }
      const allowedKeys = new Set([
        'layout',
        'fields',
        'theme',
        'cardStyle',
        'columns',
        'sections',
        'titleField',
        'subtitleField',
      ])
      const layouts = ['card', 'list', 'table', 'grid', 'stack', 'kanban']
      const safeField = (value: unknown): boolean =>
        typeof value === 'string' &&
        value.length > 0 &&
        new TextEncoder().encode(value).length <= 48 &&
        !/[<>(){}[\]"'`=\\]/.test(value)
      const safeScalar = (value: unknown): boolean => {
        if (typeof value === 'number' || typeof value === 'boolean') return true
        if (typeof value !== 'string' || value.length > 128) return false
        const lower = value.toLowerCase()
        if (/[<>`\\{}]/.test(value)) return false
        return !['javascript:', 'vbscript:', 'data:', 'expression(', 'url(', 'srcdoc', 'iframe', 'script'].some((f) => lower.includes(f))
      }
      const validateFields = (value: unknown): boolean => Array.isArray(value) && value.length <= 64 && value.every(safeField)
      const validateStyle = (value: unknown, allowed: string[]): boolean => {
        if (!value || typeof value !== 'object' || Array.isArray(value)) return false
        const entries = Object.entries(value as Record<string, unknown>)
        if (entries.length > 24) return false
        return entries.every(([k, v]) => !k.toLowerCase().startsWith('on') && allowed.includes(k) && safeScalar(v))
      }
      const themeKeys = ['background', 'surface', 'foreground', 'muted', 'accent', 'border', 'font', 'fontFamily', 'radius', 'mode', 'primary', 'secondary']
      const cardStyleKeys = ['radius', 'padding', 'border', 'background', 'borderColor', 'shadow', 'density']
      for (const [k, v] of Object.entries(renderer)) {
        if (!allowedKeys.has(k) || k.toLowerCase().startsWith('on')) {
          return ctx.fail(err('invalid', `自定义作品类型仅允许声明式白名单字段，已拒绝未知或可执行字段 (${k})`))
        }
        if (k === 'layout') {
          if (typeof v !== 'string' || !layouts.includes(v)) {
            return ctx.fail(err('invalid', `不支持的声明式布局类型：${String(v)}`))
          }
        } else if (k === 'fields') {
          if (!validateFields(v)) {
            return ctx.fail(err('invalid', 'fields 必须为合法字段名称数组'))
          }
        } else if (k === 'columns') {
          if (typeof v !== 'number' || !Number.isInteger(v) || v < 1 || v > 12) {
            return ctx.fail(err('invalid', 'columns 必须为 1..=12 的整数'))
          }
        } else if (k === 'titleField' || k === 'subtitleField') {
          if (!safeField(v)) {
            return ctx.fail(err('invalid', `${k} 字段名非法`))
          }
        } else if (k === 'theme') {
          if (!validateStyle(v, themeKeys)) {
            return ctx.fail(err('invalid', 'theme 仅允许声明式白名单字段'))
          }
        } else if (k === 'cardStyle') {
          if (!validateStyle(v, cardStyleKeys)) {
            return ctx.fail(err('invalid', 'cardStyle 仅允许声明式白名单字段'))
          }
        } else if (k === 'sections') {
          if (!Array.isArray(v) || v.length > 48) {
            return ctx.fail(err('invalid', 'sections 必须为数组'))
          }
          for (const [idx, section] of v.entries()) {
            if (!section || typeof section !== 'object' || Array.isArray(section)) {
              return ctx.fail(err('invalid', `sections[${idx}] 必须为对象`))
            }
            for (const [sk, sv] of Object.entries(section as Record<string, unknown>)) {
              if (sk === 'title') {
                if (!safeScalar(sv)) return ctx.fail(err('invalid', `sections[${idx}].title 非法`))
              } else if (sk === 'fields') {
                if (!validateFields(sv)) return ctx.fail(err('invalid', `sections[${idx}].fields 非法`))
              } else {
                return ctx.fail(err('invalid', `sections[${idx}] 含未知字段 (${sk})`))
              }
            }
          }
        }
      }
      const raw = JSON.stringify(renderer).toLowerCase()
      for (const forbidden of [
        '<script',
        '</',
        'javascript:',
        'vbscript:',
        'data:text/html',
        'eval(',
        'function(',
        'new function',
        'onload',
        'onerror',
        'onclick',
        'onmouseover',
        'onfocus',
        'onpointer',
        'oninput',
        'onchange',
        'iframe',
        'srcdoc',
        'url(',
      ]) {
        if (raw.includes(forbidden)) {
          return ctx.fail(
            err('invalid', `自定义作品类型仅允许声明式渲染配置，已拒绝包含可执行代码的字段 (${forbidden})`),
          )
        }
      }
      const saved = { ...structuredClone(definition), typeKey, active: true }
      customTypes.set(typeKey, saved)
      return ctx.later(structuredClone(saved), 10)
    },
    customArtifactTypeList: () => ctx.later([...customTypes.values()], 10),
    customArtifactTypeUnregister: (typeKey: string) => {
      const normalizedKey = typeKey.trim()
      const existing = customTypes.get(normalizedKey)
      if (existing) customTypes.set(normalizedKey, { ...existing, active: false })
      return ctx.later(Boolean(existing), 10)
    },
    syncConfigGet: () => ctx.later(structuredClone(buildSyncConfig()), 10),
    syncPreviewScope: (
      projectId: string,
      selectedVersionIds: string[],
      includeBoard = false,
      includeAssets = false,
    ): Promise<SyncScopePreview> => {
      return ctx.later({
        projectId,
        includedVersions: [...selectedVersionIds],
        includedAssets: includeAssets ? ['asset-preview'] : [],
        includedBoard: includeBoard,
        excludedCategories: ['chatHistory', 'rawSources', 'privateBrandAssets', 'credentials', 'userMemories', 'auditLogs', 'toolApprovals', 'localSettings'],
        missingDependencies: [],
      }, 10)
    },
    syncEnable: (
      endpoint: string,
      projectIds: string[],
      pairedDeviceId: string,
      selectedVersionIds: string[] | null = null,
      includeAssets = false,
      includeBoard = false,
      _pairingSecret: string | null = null,
      projectScopes: SyncProjectScopeInput[] | null = null,
    ): Promise<SyncConfig> => {
      const cleanEndpoint = endpoint.trim()
      let parsed: URL
      try {
        parsed = new URL(cleanEndpoint)
      } catch {
        return ctx.fail(err('invalid', '同步端点 URL 格式无效'))
      }
      if (parsed.username || parsed.password) {
        return ctx.fail(err('invalid', '同步端点禁止包含用户名或密码'))
      }
      if (parsed.hash) {
        return ctx.fail(err('invalid', '同步端点禁止包含片段标识'))
      }
      const host = parsed.hostname.toLowerCase()
      const loopback = host === 'localhost' || host === '127.0.0.1' || host === '[::1]'
      if (parsed.protocol !== 'https:' && !(parsed.protocol === 'http:' && loopback)) {
        return ctx.fail(err('invalid', '跨设备同步端点必须使用 HTTPS（仅本机回环允许 HTTP）'))
      }
      if (!pairedDeviceId.trim()) {
        return ctx.fail(err('invalid', '启用跨设备同步前必须完成新设备配对'))
      }
      const rawScopes = projectScopes ?? projectIds.map((pid) => ({
        projectId: pid,
        selectedVersionIds: [...(selectedVersionIds ?? [])],
        includeAssets,
        includeBoard,
      }))
      const allowedProjectIds = new Set(projectIds)
      const normalizedScopes = new Map<string, SyncProjectScopeInput>()
      for (const scope of rawScopes) {
        const projectId = scope.projectId.trim()
        if (!projectId) return ctx.fail(err('invalid', '待同步项目不存在'))
        if (allowedProjectIds.size > 0 && !allowedProjectIds.has(projectId)) {
          return ctx.fail(err('invalid', `同步配置包含未在项目清单中的项目：${projectId}`))
        }
        const nextVersions = Array.from(
          new Set(scope.selectedVersionIds.map((id) => id.trim()).filter(Boolean)),
        )
        normalizedScopes.set(projectId, {
          projectId,
          selectedVersionIds: nextVersions,
          includeAssets: Boolean(scope.includeAssets),
          includeBoard: Boolean(scope.includeBoard),
        })
      }
      // Transactional: all validation above completes before any config/map mutation below.
      syncScopeConfigs.clear()
      for (const [projectId, scope] of normalizedScopes.entries()) {
        syncScopeConfigs.set(projectId, {
          selectedVersionIds: [...scope.selectedVersionIds],
          includeAssets: scope.includeAssets,
          includeBoard: scope.includeBoard,
        })
      }
      syncConfig = {
        enabled: true,
        endpoint: cleanEndpoint.replace(/\/+$/, ''),
        projectIds: [...normalizedScopes.keys()].sort((a, b) => a.localeCompare(b)),
        pairedDeviceId: pairedDeviceId.trim().replace(/\/+$/, ''),
      }
      return ctx.later(structuredClone(buildSyncConfig()), 10)
    },
    syncRunOnce: (): Promise<SyncState> => {
      if (ctx.isStrictOffline?.()) {
        return ctx.later({
          cursor: 'paused',
          tombstones: structuredClone(syncTombstones),
          conflicts: [],
          pausedOffline: true,
          syncedObjects: 0,
        }, 10)
      }
      return ctx.later({
        cursor: syncConfig.enabled ? `cur-${Date.now()}` : 'disabled',
        tombstones: structuredClone(syncTombstones),
        conflicts: [],
        pausedOffline: false,
        syncedObjects: syncConfig.enabled ? syncConfig.projectIds.length : 0,
      }, 10)
    },
    syncDisableAndRevoke: (): Promise<SyncConfig> => {
      syncConfig = {
        enabled: false,
        endpoint: null,
        projectIds: [],
        pairedDeviceId: null,
        projectScopes: [],
      }
      syncScopeConfigs.clear()
      return ctx.later(structuredClone(buildSyncConfig()), 10)
    },
    syncConfirmRemoteDelete: (
      projectId: string,
      objectId: string,
      confirmed: boolean,
      _remoteReceiptId: string | null = null,
    ): Promise<SyncTombstone> => {
      if (!confirmed) return ctx.fail(err('invalid', '远端删除需二次确认'))
      if (!syncConfig.enabled) {
        return ctx.fail(err('invalid', '跨设备同步未启用，无法确认远端删除'))
      }
      // syncEnable validates and persists a non-empty endpoint; disabling clears enabled in
      // the same assignment, so an enabled config always has an endpoint here.
      if (ctx.isStrictOffline?.()) {
        ctx.recordOutboundAudit?.({
          destination: syncConfig.endpoint!,
          category: 'sync',
          bytes: 0,
          outcome: 'blocked_offline',
          requestId: `sync-delete:${objectId}`,
        })
        return ctx.fail(err('network', '严格离线模式已开启，已阻止远端删除确认'))
      }
      const cleanObjectId = objectId.trim()
      if (!cleanObjectId) return ctx.fail(err('invalid', '缺少远端对象 ID'))
      // Client-provided receipts are ignored; only a successful server DELETE yields a server
      // receipt and `remoteConfirmed: true` (matches sync_confirm_remote_delete_inner).
      const serverReceipt = `server-delete-${ctx.newId()}`
      ctx.recordOutboundAudit?.({
        destination: syncConfig.endpoint!,
        category: 'sync',
        bytes: cleanObjectId.length,
        outcome: 'allowed',
        requestId: `sync-delete:${cleanObjectId}`,
      })
      const t: SyncTombstone = {
        id: ctx.newId(),
        projectId,
        objectId: cleanObjectId,
        deletedAt: Date.now(),
        remoteConfirmed: true,
        receiptId: serverReceipt,
      }
      syncTombstones.unshift(t)
      return ctx.later(structuredClone(t), 10)
    },
    __ephemeralBridge: ephemeralBridge,
  }
}
