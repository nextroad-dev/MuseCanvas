/**
 * Browser-preview mock implementations for 082 creative workspace commands (A08-F08).
 * Strictly typed against `src/lib/contract.ts`, offline-only, zero `any`.
 */
import type {
  AppError,
  ArtifactDocument,
  ArtifactProposalBatchDecisionInput,
  ArtifactProposalBatchDecisionResult,
  ArtifactRegionAnnotation,
  ArtifactTabLayout,
  CompositionVisualPatch,
  ContextPlan,
  Conversation,
  ConversationBatchInput,
  ConversationBatchResult,
  ConversationPurgeInput,
  IsolatedNodeSelection,
  IsolatedVisualEditInput,
  LocalTemplate,
  MentionKind,
  MentionReference,
  Message,
  ProjectBrandDiffPreview,
  ProjectBrandProfile,
  RedactedRequestPreview,
  RegionAnnotationDraft,
  ScreenCaptureAnnotation,
  ScreenCaptureCommitResult,
  ScreenCaptureRequest,
  ScreenCaptureStageResult,
  ShortcutBinding,
  SmartFilter,
  TemplateRenderResult,
  TemplateSaveInput,
  VisualNodeOperation,
  WindowBounds,
  WindowWorkspaceState,
} from './contract'

export interface Mock082Context {
  conversations: Conversation[]
  messages: Message[]
  newId: () => string
  later: <T>(value: T, ms?: number) => Promise<T>
  fail: (e: AppError, ms?: number) => Promise<never>
}

const err = (kind: AppError['kind'], message: string): AppError => ({ kind, message })

export function createWorkspace082Mock(ctx: Mock082Context) {
  let shortcuts: ShortcutBinding[] = []
  const smartFilters: SmartFilter[] = []
  const batchCache = new Map<string, ConversationBatchResult>()
  const windowStates: WindowWorkspaceState[] = []
  const stagedCaptures = new Map<string, ScreenCaptureStageResult>()
  const tabLayouts = new Map<string, ArtifactTabLayout>()
  const projectBrands = new Map<string, ProjectBrandProfile>()
  const templates: LocalTemplate[] = []
  const contextPlans = new Map<string, ContextPlan>()
  const ephemeralSessions = new Map<string, Conversation>()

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
          label: `${c.title} (${c.id.slice(0, 8)})`,
          valid: !c.deletedAt,
          error: c.deletedAt ? '会话已移入回收站' : null,
        }))
      return ctx.later(items, 10)
    },
    mentionResolveAndVerify: (_conversationId: string, mentions: MentionReference[]) =>
      ctx.later(mentions.map((m) => ({ ...m, valid: m.valid ?? true, error: m.error ?? null })), 10),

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
      for (const p of tpl.params) {
        const raw = values[p.key] ?? tpl.defaults[p.key] ?? p.defaultValue ?? ''
        if (p.required && !raw.trim()) return ctx.fail(err('invalid', `缺少必填模板参数：${p.key}`))
        escaped[p.key] = raw
        out = out.replaceAll(`{{${p.key}}}`, raw)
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
    ): Promise<RedactedRequestPreview> => {
      const clean = draftContent.replace(/\bsk-[A-Za-z0-9_-]+\b/g, '[已脱敏]')
      const payload = { modelId, ephemeral, messages: [{ role: 'user', content: clean }] }
      return ctx.later({
        requestId: ctx.newId(),
        conversationId,
        ephemeral,
        modelId,
        redactedPreview: payload,
        redactedSegments: clean === draftContent ? 0 : 1,
        estimatedBytes: JSON.stringify(payload).length,
      }, 10)
    },

    // ---- C01-C04 visual editing
    artifactApplyVisualPatch: (
      conversationId: string,
      artifactId: string,
      baseVersionId: string,
      patch: CompositionVisualPatch,
    ): Promise<ArtifactDocument> => {
      if (patch.nodeIds.length === 0) return ctx.fail(err('invalid', '至少选择一个节点'))
      const now = Date.now()
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'composition',
        title: '视觉编辑作品',
        language: null,
        content: JSON.stringify({ schemaVersion: 1, root: { id: 'page-1', type: 'Page', children: [] } }),
        versionId: ctx.newId(),
        versionNumber: 2,
        versionCount: 2,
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
      const now = Date.now()
      return ctx.later({
        id: artifactId,
        conversationId,
        messageId: null,
        type: 'composition',
        title: '视觉编辑作品',
        language: null,
        content: JSON.stringify({ schemaVersion: 1, root: { id: 'page-1', type: 'Page', children: [] } }),
        versionId: ctx.newId(),
        versionNumber: 2,
        versionCount: 2,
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
      ctx.later([], 10),
    artifactIsolatedApplyEdits: (input: IsolatedVisualEditInput): Promise<ArtifactDocument> => {
      const now = Date.now()
      return ctx.later({
        id: input.artifactId,
        conversationId: input.conversationId,
        messageId: null,
        type: 'html',
        title: '隔离编辑作品',
        language: null,
        content: '<main><p>Updated</p></main>',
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
  }
}
