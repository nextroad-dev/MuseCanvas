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

const err = (kind: AppError['kind'], message: string): AppError => ({ kind, message })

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
  const issuedOverlayNonces = new Set<string>()
  const sheetWorkbooks = new Map<string, SheetWorkbookSpec>()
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
  const refreshRecords = new Map<string, SourceRefreshPreview>()
  const boards = new Map<string, ProjectBoardState>()
  const depEdges: Array<{ source: string; target: string; pinnedVersionId: string | null }> = []
  const workflows: ProjectWorkflow[] = []
  const customTypes = new Map<string, CustomArtifactTypeDefinition>()
  let syncConfig: SyncConfig = { enabled: false, endpoint: null, projectIds: [], pairedDeviceId: null }
  const syncScopeConfigs = new Map<
    string,
    { selectedVersionIds: string[]; includeAssets: boolean; includeBoard: boolean }
  >()
  const syncTombstones: SyncTombstone[] = []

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
          budgetTokens: 24000,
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
        budgetTokens: 24000,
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
        budgetTokens: 24000,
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
      return ctx.later(conv, 10)
    },
    ephemeralSessionClose: (conversationId: string) =>
      ctx.later(ephemeralSessions.delete(conversationId), 10),
    chatPreviewRedactedRequest: (
      conversationId: string,
      modelId: string,
      draftContent: string,
      ephemeral = false,
      attachments: SendPreviewSliceInput[] = [],
      sources: AttachedSearchSource[] = [],
      editTarget: ArtifactEditTargetRef | null = null,
    ): Promise<RedactedRequestPreview> => {
      if (ephemeral && (attachments.length > 0 || sources.length > 0 || editTarget !== null)) {
        return ctx.fail(err('invalid', 'Ephemeral sessions do not support attachments, sources or edit targets'))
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
      const clean = redact(draftContent)
      const contextNotes: string[] = []
      for (const item of attachments) {
        contextNotes.push(redact(`[attachment: ${item.assetId}]`))
      }
      for (const src of sources) {
        contextNotes.push(redact(`[source: ${src.title ?? ''} ${src.url ?? ''}]`))
      }
      if (editTarget) {
        contextNotes.push(redact(`[edit-target: ${editTarget.artifactTitle ?? editTarget.artifactId ?? 'artifact'}]`))
      }
      const payload = {
        modelId,
        ephemeral,
        system: null,
        messages: [
          {
            role: 'user',
            content: clean,
            attachmentCount: attachments.length,
            sourceCount: sources.length,
          },
        ],
        contextNotes,
      }
      return ctx.later({
        requestId: ctx.newId(),
        conversationId,
        ephemeral,
        modelId,
        redactedPreview: payload,
        redactedSegments,
        estimatedBytes: JSON.stringify(payload).length,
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
    ): Promise<ParallelCompareRun> => {
      const req = (perRunEstimate ?? 2000) * modelIds.length + (synthesisReserve ?? 1500)
      if (req > budgetTokens) return ctx.fail(err('invalid', '并行比较预留用量超出预算'))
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
      return ctx.later(structuredClone(run), 10)
    },
    compareRunSynthesize: (
      compareId: string,
      branchResults: ParallelCompareBranch[],
      synthesisTokens: number | null = null,
    ): Promise<ParallelCompareRun> => {
      const run = compareRuns.get(compareId)
      if (!run) return ctx.fail(err('notFound', '比较任务不存在'))
      const usage = branchResults.reduce((s, b) => s + b.usageTokens, 0) + (synthesisTokens ?? 500)
      if (usage > run.budget) return ctx.fail(err('invalid', '总用量超出预算'))
      const updated: ParallelCompareRun = {
        ...run,
        branches: branchResults,
        reserved: 0,
        usage,
        synthesisId: `synth-${ctx.newId()}`,
        status: 'completed',
        updatedAt: Date.now(),
      }
      compareRuns.set(compareId, updated)
      return ctx.later(structuredClone(updated), 10)
    },
    compareRunCancel: (compareId: string): Promise<ParallelCompareRun> => {
      const run = compareRuns.get(compareId)
      if (!run) return ctx.fail(err('notFound', '比较任务不存在'))
      const updated: ParallelCompareRun = { ...run, reserved: 0, status: 'cancelled', updatedAt: Date.now() }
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
    evidenceLocateQuote: (_snapshotId: string, quote: string): Promise<EvidenceRange> =>
      ctx.later({ start: 0, end: quote.length, quote }, 10),
    sourceSnapshotRefresh: (
      bindingId: string,
      oldSnapshotId: string,
      fetchedContent: string | null = null,
    ): Promise<SourceRefreshPreview> => {
      const preview: SourceRefreshPreview = {
        id: ctx.newId(),
        oldSnapshotId,
        newHash: fetchedContent ? `hash-${fetchedContent.length}` : 'hash-unchanged',
        diff: fetchedContent ? [{ kind: 'added', text: fetchedContent }] : [],
        bindingId,
        changed: Boolean(fetchedContent),
        offlineFallback: fetchedContent === null,
        confirmed: false,
      }
      refreshRecords.set(preview.id, preview)
      return ctx.later(structuredClone(preview), 10)
    },
    sourceBindingConfirmUpdate: (refreshId: string, confirm: boolean): Promise<SourceRefreshPreview> => {
      const rec = refreshRecords.get(refreshId)
      if (!rec) return ctx.fail(err('notFound', '刷新记录不存在'))
      const updated = { ...rec, confirmed: confirm }
      refreshRecords.set(refreshId, updated)
      return ctx.later(structuredClone(updated), 10)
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
        content: JSON.stringify({ width: 4, height: 4, lastEditParams: input.params }),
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
      const limited = (modelId ?? '').toLowerCase().includes('basic')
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
      sheetWorkbooks.set(artId, structuredClone(spec))
      return ctx.later({
        id: artId,
        conversationId,
        messageId: null,
        type: 'sheet',
        title,
        language: null,
        content: JSON.stringify(spec),
        versionId: ctx.newId(),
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
      sheetWorkbooks.set(artifactId, structuredClone(workbook))
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'sheet',
        title: '表格',
        language: null,
        content: JSON.stringify(workbook),
        versionId: ctx.newId(),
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
              ? agg.count > 0
                ? agg.sum / agg.count
                : 0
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
      const binding: ChartDataBinding = {
        id: ctx.newId(),
        artifactId,
        datasetArtifactId,
        datasetVersion,
        range,
        scriptHash,
        seriesMap,
        stale: false,
        updatedAt: Date.now(),
      }
      chartBindings.set(binding.id, binding)
      return ctx.later(binding, 10)
    },
    chartDataBindingGet: (bindingId: string): Promise<ChartDataBinding> => {
      const binding = chartBindings.get(bindingId)
      if (!binding) return ctx.fail(err('notFound', '图表数据绑定不存在'))
      return ctx.later(structuredClone(binding), 10)
    },
    chartRecomputeBinding: (
      bindingId: string,
      newDatasetVersion: string | null = null,
      newSeriesMap: Record<string, unknown> | null = null,
    ): Promise<ChartDataBinding> => {
      const existing = chartBindings.get(bindingId)
      const base: ChartDataBinding = existing ?? {
        id: bindingId,
        artifactId: 'art-chart',
        datasetArtifactId: 'art-sheet',
        datasetVersion: newDatasetVersion ?? 'v-latest',
        range: 'A1:D10',
        scriptHash: 'mock-hash',
        seriesMap: {},
        stale: false,
        updatedAt: Date.now(),
      }
      const workbook = base.datasetArtifactId ? sheetWorkbooks.get(base.datasetArtifactId) : null
      let nextSeriesMap: Record<string, unknown> = { ...base.seriesMap, ...(newSeriesMap ?? {}) }
      if (workbook) {
        const rows = workbook.sheets[0]?.cells ?? workbook.cells ?? []
        const dataRows = rows.slice(1)
        nextSeriesMap = {
          ...nextSeriesMap,
          categories: dataRows.map((r) => r[0] ?? ''),
          series: [{ name: rows[0]?.[1] ?? '数值', values: dataRows.map((r) => Number(r[1] ?? 0) || 0) }],
        }
      }
      const updated: ChartDataBinding = {
        ...base,
        datasetVersion: newDatasetVersion ?? base.datasetVersion,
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
      const now = Date.now()
      const wf: ProjectWorkflow = {
        id: ctx.newId(),
        projectId,
        name,
        steps,
        params: paramsDef,
        createdAt: now,
        updatedAt: now,
      }
      workflows.unshift(wf)
      return ctx.later(structuredClone(wf), 10)
    },
    workflowList: (projectId: string | null = null) =>
      ctx.later(
        projectId ? workflows.filter((w) => w.projectId === projectId) : structuredClone(workflows),
        10,
      ),
    workflowRunStart: (input: WorkflowRunInput): Promise<WorkflowRunState> => {
      const wf = workflows.find((w) => w.id === input.workflowId)
      if (wf) {
        for (const p of wf.params) {
          if (p.required) {
            const val = input.paramValues[p.key] ?? p.defaultValue ?? ''
            if (!val.trim()) {
              return ctx.fail(err('invalid', `缺少必填参数「${p.key}」，运行已提前停止`))
            }
          }
        }
      }
      if (!input.toolAuthorized) return ctx.fail(err('invalid', '运行流程前必须重新确认工具授权'))
      return ctx.later({
        runId: ctx.newId(),
        workflowId: input.workflowId,
        status: 'completed',
        completedStepIds: wf ? wf.steps.map((s) => s.id) : ['step-1'],
        checkpoint: wf?.steps.at(-1)?.id ?? 'step-1',
        outputs: { params: input.paramValues },
      }, 10)
    },
    workflowRunResume: (runId: string, toolAuthorized: boolean): Promise<WorkflowRunState> => {
      if (!toolAuthorized) return ctx.fail(err('invalid', '续跑前须重新确认工具授权'))
      return ctx.later({
        runId,
        workflowId: 'wf-1',
        status: 'completed',
        completedStepIds: ['step-1'],
        checkpoint: 'step-1',
        outputs: {},
      }, 10)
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
      const existing = customTypes.get(typeKey)
      if (existing) customTypes.set(typeKey, { ...existing, active: false })
      return ctx.later(Boolean(existing), 10)
    },
    syncConfigGet: () => ctx.later(structuredClone(syncConfig), 10),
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
      const scopes = projectScopes ?? projectIds.map((pid) => ({
        projectId: pid,
        selectedVersionIds: [...(selectedVersionIds ?? [])],
        includeAssets,
        includeBoard,
      }))
      const effectiveProjectIds = projectIds.filter((pid) => scopes.some((s) => s.projectId === pid))
      for (const scope of scopes) {
        if (effectiveProjectIds.length > 0 && !effectiveProjectIds.includes(scope.projectId)) continue
        syncScopeConfigs.set(scope.projectId, {
          selectedVersionIds: [...scope.selectedVersionIds],
          includeAssets: scope.includeAssets,
          includeBoard: scope.includeBoard,
        })
      }
      syncConfig = {
        enabled: true,
        endpoint: cleanEndpoint.replace(/\/+$/, ''),
        projectIds: effectiveProjectIds.length > 0 ? [...effectiveProjectIds] : [...projectIds],
        pairedDeviceId: pairedDeviceId.trim().replace(/\/+$/, ''),
      }
      return ctx.later(structuredClone(syncConfig), 10)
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
      syncConfig = { enabled: false, endpoint: null, projectIds: [], pairedDeviceId: null }
      syncScopeConfigs.clear()
      return ctx.later(structuredClone(syncConfig), 10)
    },
    syncConfirmRemoteDelete: (
      projectId: string,
      objectId: string,
      confirmed: boolean,
      remoteReceiptId: string | null = null,
    ): Promise<SyncTombstone> => {
      if (!confirmed) return ctx.fail(err('invalid', '远端删除需二次确认'))
      const t: SyncTombstone = {
        id: ctx.newId(),
        projectId,
        objectId,
        deletedAt: Date.now(),
        remoteConfirmed: Boolean(remoteReceiptId),
        receiptId: remoteReceiptId,
      }
      syncTombstones.unshift(t)
      return ctx.later(t, 10)
    },
  }
}
