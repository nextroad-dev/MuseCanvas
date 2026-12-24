// Dev-only in-memory stand-in for `./api`, used when `bun run dev` runs in a plain
// browser. Never imported in production (see ./backend.ts).
//
// Handy triggers: a message containing `/error` fails mid-stream with a
// rateLimit error (retrying it succeeds). Open the app with `?seed` to start
// with a provider, models and a sample conversation.

import { parseChartSpec, parseCompositionSpec } from '@/features/artifact/spec'
import { monthlyReportJson, monthlyReportBarJson } from './monthly-report-demo'
import chartAllKindsRaw from '../../src-tauri/tests/fixtures/artifact/chart_all_kinds.json?raw'
import mockSvgInfographic from '../../src-tauri/tests/fixtures/artifact/architecture_infographic.svg?raw'
import type { Api } from './backend'
import { createWorkspace082Mock } from './mock-workspace-082'
import { createWebAppMock } from './mock-webapp'
import type {
  ActiveArtifactContext,
  AgentToolInfo,
  AppError,
  ArtifactCopyResult,
  ArtifactDiff,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactEditProposalCreateInput,
  ArtifactEditTarget,
  ArtifactExportInput,
  ArtifactExportMode,
  ArtifactExportPathSelection,
  ArtifactExportPreview,
  ArtifactExportResult,
  ArtifactMultiCompareResult,
  ArtifactPreviewRegistration,
  ArtifactSummary,
  ArtifactTargetResolved,
  ArtifactType,
  ArtifactVersion,
  AssetCitation,
  AssetImportResult,
  AssetPreview,
  AssetReferenceImpact,
  AssetSendPreview,
  AssetSliceContent,
  AssetSliceSelector,
  AttachedSearchSource,
  AttachmentBytesInput,
  AttachmentLocator,
  BackupExportResult,
  BackupPreview,
  BackupRestoreResult,
  BackupSavePathSelection,
  CapabilityCatalogStatus,
  CapabilityState,
  ChatEvent,
  ChatRollbackResult,
  ChatSendResult,
  CodexAuthStart,
  CodexAuthStatus,
  ComputePlatformStatus,
  Conversation,
  ConversationAssetItem,
  ConversationTask,
  CustomStylePack,
  CustomStylePackInput,
  ExportedSourceManifest,
  FeatureStatus,
  FetchCostTier,
  FetchOverview,
  FetchPipelineConfig,
  FetchProviderCreateInput,
  FetchProviderInfo,
  FetchProviderKind,
  FetchProviderTestPreview,
  FetchProviderTestResult,
  FetchProviderUpdateInput,
  FetchReusableCandidate,
  FetchStepTarget,
  HtmlCaptureMetrics,
  LibraryListQuery,
  LibraryListResult,
  LocalSearchCapability,
  LocalSearchQuery,
  LocalSearchRebuildResult,
  LocalSearchResult,
  MemoryCategory,
  MemoryProposal,
  Message,
  MessagePage,
  Model,
  ModelCapabilities,
  ModelProbeResult,
  ModelSyncStatus,
  McpServerInfo,
  McpServerInput,
  NewProvider,
  OfflineZipManifest,
  OutboundAuditEntry,
  Project,
  ProjectAssetBinding,
  ProjectDeleteImpact,
  ProjectDeleteResult,
  ProjectDetail,
  ProjectInstructionRevision,
  ProjectStyleOverride,
  ProjectSummary,
  Provider,
  ProviderPatch,
  RemoteModel,
  ResearchRun,
  ResearchRunDetail,
  ResearchStage,
  RuntimePreferences,
  RuntimePreferencesPatch,
  SearchProviderCreateInput,
  SearchProviderInfo,
  SearchProviderKind,
  SearchProviderTestPreview,
  SearchProviderTestResult,
  SearchProviderUpdateInput,
  ThinkingSetting,
  SendPreviewSliceInput,
  StyleConfig,
  StylePackDeleteImpact,
  StylePackDeleteResult,
  SettingEntry,
  SourceBindingView,
  SystemPromptMode,
  ToolApprovalDecision,
  TaskResumeContext,
  UserMemory,
  UserMemoryInput,
  UserMemoryPatch,
  VisionTarget,
  WebSearchResult,
} from './contract'

const MOCK_MARKDOWN_REPORT = `# Q2 产品规划摘要

> 以下为本地演示文档，用于验证 Markdown 排版与版本历史。

## 本期重点

- [x] 建立单一内置 Agent Runtime 与分层设置
- [x] 打通会话级 Artifact 展示页与右上角菜单
- [ ] 在真实模型通道完成端到端回归

## 版本策略

| 操作 | 行为 |
| --- | --- |
| 创建 | 生成不可变 \`v1\` 快照 |
| Agent 更新 | 校验 \`baseVersionId\` 后追加下一版 |
| 用户恢复 | 保留历史，追加新版本并记录恢复来源 |

\`\`\`ts
export const workspaceMode = 'single-conversation-showcase'
\`\`\`
`

const CHUNK_MS = 45

const REPLY = `好的，下面是一个简短的示例，演示 **Markdown** 渲染与流式输出。

## 要点

1. 回复会逐字出现，可以随时点击「停止」。
2. 停止后，已生成的内容会保留。
3. 代码块右上角有复制按钮。

\`\`\`ts
export function greet(name: string): string {
  return \`你好，\${name}！\`
}
\`\`\`

| 协议 | 默认地址 |
| --- | --- |
| OpenAI Chat | https://api.openai.com/v1 |
| Anthropic | https://api.anthropic.com/v1 |

> 提示：在设置中可以添加更多厂商与模型。

希望这些对你有帮助，如有其他问题请继续提问。`

const REMOTE: Record<string, RemoteModel[]> = {
  'openai-chat': [
    { remoteId: 'gpt-4o', name: 'GPT-4o' },
    { remoteId: 'gpt-4o-mini', name: 'GPT-4o mini' },
    { remoteId: 'o3-mini', name: 'o3-mini' },
    { remoteId: 'gpt-4.1', name: 'GPT-4.1' },
  ],
  anthropic: [
    { remoteId: 'claude-sonnet-4-20250514', name: 'Claude Sonnet 4' },
    { remoteId: 'claude-3-5-haiku-latest', name: 'Claude 3.5 Haiku' },
  ],
}

const err = (kind: AppError['kind'], message: string): AppError => ({ kind, message })

let seq = 0
const id = () => `mock-${Date.now().toString(36)}-${(seq++).toString(36)}`
const later = <T,>(value: T, ms = 60) => new Promise<T>((r) => setTimeout(() => r(structuredClone(value)), ms))
const fail = (e: AppError, ms = 60) => new Promise<never>((_, j) => setTimeout(() => j(e), ms))

export function createMockApi(): Api {
  const providers: Provider[] = []
  const keys = new Map<string, string>()
  const models: Model[] = []
  const conversations: Conversation[] = []
  const messages: Message[] = []
  const runtimePrefs: RuntimePreferences = {
    globalInstructions: '',
    contextBudgetTokens: null,
    defaultModelId: null,
    manualModelId: null,
    strictOffline: false,
    toolsEnabled: true,
    allowedTools: ['artifact.list', 'artifact.read', 'artifact.create', 'artifact.update', 'artifact.patch', 'web.search'],
    artifactEnabled: true,
    artifactPartialMigrationNotice: false,
    webSearchEnabled: true,
    webSearchMode: 'model',
    defaultSearchProviderId: null,
    reasoningSummaryMode: 'concise',
    styleProfile: {
      activePackId: null,
      config: {
        languageStyle: 'default',
        workStyle: 'default',
        responseLength: 'default',
        replyLanguage: 'auto',
        directConclusion: false,
        proactiveCritique: false,
        emojiPolicy: 'default',
        extraNote: '',
      },
    },
  }
  const stylePacks: CustomStylePack[] = []
  const ARTIFACT_TOOLS = ['artifact.list', 'artifact.read', 'artifact.create', 'artifact.update', 'artifact.patch']
  const builtInTools: AgentToolInfo[] = [
    { name: 'artifact.list', description: '列出当前会话作品元数据', permission: '读取本地作品列表', target: '当前会话本地作品' },
    { name: 'artifact.read', description: '读取当前会话指定作品内容', permission: '读取本地作品内容', target: '当前会话本地作品' },
    { name: 'artifact.create', description: '在当前会话创建新作品', permission: '写入新本地作品', target: '当前会话本地作品' },
    { name: 'artifact.patch', description: '编排组件', permission: '写入本地作品新版本', target: '当前会话本地作品' },
    { name: 'artifact.update', description: '更新当前会话已有作品的新版本', permission: '写入本地作品新版本', target: '当前会话本地作品' },
    { name: 'conversation.search', description: '检索本机非无痕历史会话标题与消息摘要', permission: '检索本机非无痕历史会话摘要', target: '本地历史会话' },
    { name: 'conversation.read', description: '读取指定非无痕历史会话的局部消息上下文', permission: '读取本机非无痕历史会话消息片段', target: '本地历史会话' },
    { name: 'web.search', description: '通过用户配置的搜索服务检索网页摘要', permission: '发送检索词到已配置的搜索服务', target: '当前选定搜索服务' },
  ]
  const artifacts = new Map<string, ArtifactDocument>()
  const artifactVersions = new Map<string, ArtifactDocument>()
  const artifactHistory = new Map<string, ArtifactVersion[]>()
  const inflight = new Map<string, { cancelled: boolean }>()
  const pendingApprovals = new Map<string, (decision: ToolApprovalDecision) => void>()
  const settings = new Map<string, string>()
  const outboundAudit: OutboundAuditEntry[] = []
  const mcpServers: McpServerInfo[] = []
  const mcpCredentials = new Map<string, string>()
  const searchProviders: SearchProviderInfo[] = []
  const searchKeys = new Map<string, string>()
  const fetchProviders: FetchProviderInfo[] = []
  const fetchKeys = new Map<string, string>()
  let fetchPipeline: FetchPipelineConfig = {
    paidFallbackPolicy: 'askBeforePaid',
    steps: [
      { id: 'local-http', target: { kind: 'localHttp' }, enabled: true },
      { id: 'local-browser', target: { kind: 'localBrowser' }, enabled: true },
    ],
  }
  const mockFetchCostTier = (
    kind: FetchProviderKind,
    baseUrl: string | null,
    authOptional: boolean,
    hasKey: boolean,
  ): FetchCostTier => {
    const isLocal = Boolean(baseUrl && /^https?:\/\/(localhost|127\.0\.0\.1|10\.|192\.168\.)/i.test(baseUrl))
    if (kind === 'crawl4ai' || kind === 'firecrawl') return isLocal ? 'freeLocal' : 'paidApi'
    if (kind === 'jina') return authOptional && !hasKey ? 'freeRemote' : 'paidApi'
    return 'paidApi'
  }
  const mockBuildFetchOverview = (): FetchOverview => {
    const modelCandidates: FetchReusableCandidate[] = providers
      .filter((p) => p.authMode === 'api-key' && (p.presetId === 'zhipu' || p.baseUrl.includes('bigmodel.cn')))
      .map((p) => {
        const step = fetchPipeline.steps.find(
          (s) => s.target.kind === 'reusedModelProvider' && s.target.providerId === p.id,
        )
        return {
          sourceCategory: 'modelProvider',
          sourceId: p.id,
          sourceName: p.name,
          adapterKind: 'zhipu',
          hasKey: p.hasKey,
          available: p.enabled && p.hasKey,
          unavailableReason: !p.enabled ? '该模型厂商已停用' : !p.hasKey ? '尚未设置 API Key' : null,
          costTier: 'reusedQuota',
          stepId: step?.id ?? null,
          enabledInPipeline: Boolean(step?.enabled),
        }
      })
    const searchCandidates: FetchReusableCandidate[] = searchProviders
      .filter((sp) => sp.kind === 'tavily' || sp.kind === 'exa')
      .map((sp) => {
        const adapterKind: FetchProviderKind = sp.kind === 'exa' ? 'exa' : 'tavily'
        const step = fetchPipeline.steps.find(
          (s) => s.target.kind === 'reusedSearchProvider' && s.target.searchProviderId === sp.id,
        )
        return {
          sourceCategory: 'searchProvider',
          sourceId: sp.id,
          sourceName: sp.name,
          adapterKind,
          hasKey: sp.hasKey,
          available: sp.hasKey,
          unavailableReason: sp.hasKey ? null : '尚未设置 API Key',
          costTier: 'reusedQuota',
          stepId: step?.id ?? null,
          enabledInPipeline: Boolean(step?.enabled),
        }
      })
    return {
      config: { ...fetchPipeline, steps: [...fetchPipeline.steps] },
      modelCandidates,
      searchCandidates,
      fetchProviders: [...fetchProviders],
    }
  }
  const codexSync = new Map<string, ModelSyncStatus>()
  const codexMeta = new Map<string, RemoteModel[]>()
  const codexLogins = new Map<string, CodexAuthStatus & { providerId?: string; timer?: ReturnType<typeof setTimeout> }>()

  const isNonChatModelId = (raw: string): boolean => {
    const m = raw.trim().replace(/^models\//i, '').toLowerCase()
    return [
      'embedding-',
      'text-embedding-',
      'gemini-embedding-',
      'whisper-',
      'tts-',
      'dall-e-',
      'gpt-image-',
      'moderation-',
      'omni-moderation-',
      'text-moderation-',
      'rerank-',
      'imagen-',
      'veo-',
      'babbage-',
      'davinci-',
    ].some((prefix) => m.startsWith(prefix)) || m.includes('-tts') || m.includes('-embedding') || m.endsWith('-image')
  }

  const effectiveToolCalling = (p: Provider | undefined, m: Model | undefined): CapabilityState => {
    if (!p || !m) return 'unknown'
    if (isNonChatModelId(m.remoteId)) return 'unsupported'
    if (p.authMode === 'codex-oauth') return 'unknown'
    const isOfficial = p.baseUrl === 'https://api.openai.com/v1' || p.baseUrl === 'https://api.anthropic.com/v1'
    return isOfficial ? 'supported' : 'unknown'
  }

  const findConv = (cid: string) => conversations.find((c) => c.id === cid)
  const findProvider = (pid: string) => providers.find((p) => p.id === pid)

  function stream(msg: Message, userContent: string, onEvent: (e: ChatEvent) => void, requestId: string, failMidway: boolean) {
    const flag = { cancelled: false }
    inflight.set(requestId, flag)
    msg.status = 'streaming'
    msg.blocks = []
    const showReasoning = runtimePrefs.reasoningSummaryMode !== 'off'
    const splitPoint = Math.floor(REPLY.length / 2)
    const steps: Array<{ kind: 'reasoning' | 'text'; text: string }> = showReasoning
      ? [
          { kind: 'reasoning', text: '分析用户意图并拆解回答要点。' },
          { kind: 'text', text: REPLY.slice(0, splitPoint) },
          { kind: 'reasoning', text: '核对细节并补充后半段内容。' },
          { kind: 'text', text: REPLY.slice(splitPoint) },
        ]
      : [{ kind: 'text', text: REPLY }]
    let stepIdx = 0
    let pos = 0
    let emittedChars = 0
    const startedAt = Date.now()
    const tick = () => {
      if (flag.cancelled) {
        msg.status = 'cancelled'
        inflight.delete(requestId)
        onEvent({ type: 'done' })
        return
      }
      if (failMidway && emittedChars > 40) {
        msg.status = 'error'
        msg.error = err('rateLimit', '429 Too Many Requests：请求过于频繁，请稍后重试。')
        inflight.delete(requestId)
        onEvent({ type: 'error', error: msg.error })
        return
      }
      if (stepIdx >= steps.length) {
        const durationMs = Math.max(100, Date.now() - startedAt)
        const outputTokens = Math.round(REPLY.length / 1.6)
        const reasoningLen = steps
          .filter((s) => s.kind === 'reasoning')
          .reduce((acc, s) => acc + s.text.length, 0)
        const reasoningTokens = reasoningLen > 0 ? Math.round(reasoningLen / 1.6) : null
        const tps = Math.round(((outputTokens + (reasoningTokens ?? 0)) / (durationMs / 1000)) * 10) / 10
        msg.status = 'done'
        msg.usage = {
          inputTokens: 12 + userContent.length,
          outputTokens: outputTokens + (reasoningTokens ?? 0),
          reasoningTokens,
          durationMs,
          tps,
        }
        inflight.delete(requestId)
        onEvent({ type: 'usage', ...msg.usage })
        onEvent({ type: 'done' })
        return
      }
      const step = steps[stepIdx]
      const size = step.kind === 'reasoning' ? 4 : 3
      const chunk = step.text.slice(pos, pos + size)
      pos += size
      if (pos >= step.text.length) {
        stepIdx += 1
        pos = 0
      }
      const blocks = msg.blocks ?? (msg.blocks = [])
      if (step.kind === 'reasoning') {
        const last = blocks[blocks.length - 1]
        if (last && last.type === 'thinking') {
          last.text += chunk
        } else {
          blocks.push({ type: 'thinking', text: chunk })
          if (msg.reasoningContent) msg.reasoningContent += '\n\n'
        }
        msg.reasoningContent = (msg.reasoningContent ?? '') + chunk
        onEvent({ type: 'reasoningDelta', text: chunk })
      } else {
        emittedChars += chunk.length
        const last = blocks[blocks.length - 1]
        if (last && last.type === 'text') {
          last.text += chunk
        } else {
          blocks.push({ type: 'text', text: chunk })
        }
        msg.content += chunk
        onEvent({ type: 'delta', text: chunk })
      }
      setTimeout(tick, CHUNK_MS)
    }
    setTimeout(tick, 300)
  }

  function requireModel(modelId: string): Model | AppError {
    const model = models.find((m) => m.id === modelId)
    if (!model) return err('notFound', '模型不存在')
    const provider = findProvider(model.providerId)
    if (!provider || !keys.has(provider.id)) return err('auth', '该厂商尚未设置 API Key')
    return model
  }

  let learning = false
  const privateSessions = new Set<string>()
  const chatRequestDebug = new Map<string, { taskKind: string | null; editTargetArtifactId: string | null }>()
  const workspace082MockWithBridge = createWorkspace082Mock({
    conversations,
    messages,
    newId: id,
    later,
    fail,
    readArtifactDoc: (artifactId) => artifacts.get(artifactId),
    commitArtifactVersion: (artifactId, content, title, summary) => {
      const existing = artifacts.get(artifactId)
      if (!existing || existing.type === 'webapp') return null
      return updateArtifactSync(artifactId, content, title ?? existing.title, 'user', summary ?? '更新作品', null, null)
    },
    isStrictOffline: () => Boolean(runtimePrefs.strictOffline),
    recordOutboundAudit: (entry) => {
      outboundAudit.unshift({
        id: id(),
        timestamp: Date.now(),
        destination: entry.destination,
        category: entry.category,
        bytes: entry.bytes,
        outcome: entry.outcome,
        conversationId: entry.conversationId ?? null,
        requestId: entry.requestId ?? null,
      })
    },
  })
  const { __ephemeralBridge: ephemeralBridge, ...workspace082Mock } = workspace082MockWithBridge
  const webappMock = createWebAppMock({
    hasConversation: (conversationId) => Boolean(findConv(conversationId)),
    read: (artifactId, versionId) => versionId ? artifactVersions.get(versionId) : artifacts.get(artifactId),
    create: (conversationId, title, content) => createArtifactSync(conversationId, 'webapp', title, content, null, 'user', null, '导入网页产物'),
    update: (artifactId, title, content) => updateArtifactSync(artifactId, content, title, 'user', '重新导入网页产物', null, null),
    isStrictOffline: () => Boolean(runtimePrefs.strictOffline),
  })
  const mock: Omit<Api, keyof typeof extendedMock | keyof typeof workspace082Mock | keyof typeof webappMock | 'memoryList' | 'memoryCreate' | 'memoryUpdate' | 'memoryDelete' | 'memoryClearAll' | 'memoryProposalList' | 'memoryProposalConfirm' | 'memoryProposalReject' | 'taskProgressList' | 'taskProgressCancel' | 'taskProgressPrepareResume' | 'taskProgressDismiss' | 'attachmentListConversation' | 'attachmentRevokeConversation' | 'attachmentPickFiles' | 'computePlatformStatus' | 'strictOfflineSet' | 'outboundAuditList' | 'outboundAuditClear' | 'artifactSetVersionMeta' | 'artifactBranch' | 'artifactCompareMulti' | 'artifactPreviewMeasure' | 'artifactExportPreview' | 'artifactExportZip'> = {
    smartSettings: async (session, value) => {
      if (value != null) {
        if (!session) learning = value
        else if (value) privateSessions.add(session)
        else privateSessions.delete(session)
      }
      return { enabled: learning, privateSessions: [...privateSessions] }
    },
    memoryChanges: async () => [],
    memoryUndo: async () => {},
    conversationList: () => later([...conversations].sort((a, b) => b.updatedAt - a.updatedAt)),
    conversationCreate: (title, projectId = null) => {
      const now = Date.now()
      const normalized = title?.trim() || '新会话'
      const targetProject = projectId?.trim() || null
      const isDefault = normalized === '新会话' || normalized === 'New chat'
      const isReusableBlank = (conv: Conversation) =>
        !conv.archived &&
        (conv.title === '新会话' || conv.title === 'New chat') &&
        conv.systemPromptMode === 'inherit' &&
        !privateSessions.has(conv.id) &&
        !messages.some((m) => m.conversationId === conv.id) &&
        ![...artifacts.values()].some((a) => a.conversationId === conv.id)

      if (isDefault) {
        const sorted = [...conversations].sort((a, b) => b.updatedAt - a.updatedAt)
        const exact = sorted.find(
          (conv) => isReusableBlank(conv) && (conv.projectId ?? null) === targetProject,
        )
        const fallbackGlobal =
          !exact && targetProject
            ? sorted.find((conv) => isReusableBlank(conv) && (conv.projectId ?? null) === null)
            : undefined
        const reused = exact ?? fallbackGlobal
        if (reused) {
          reused.title = normalized
          if (targetProject) reused.projectId = targetProject
          reused.updatedAt = now
          return later({ ...reused })
        }
      }

      const c: Conversation = {
        id: id(),
        title: normalized,
        projectId: targetProject,
        systemPromptMode: 'inherit',
        systemPromptOverride: null,
        contextBudgetTokens: null,
        preferredModelId: null,
        toolApprovalPolicy: 'ask',
        webSearchEnabled: true,
        archived: false,
        archivedAt: null,
        createdAt: now,
        updatedAt: now,
      }
      conversations.push(c)
      return later(c)
    },
    conversationSetArchived: (conversationId, archived) => {
      const c = findConv(conversationId)
      if (!c) return fail(err('notFound', '会话不存在'))
      c.archived = archived
      c.archivedAt = archived ? Date.now() : null
      return later({ ...c })
    },
    conversationRename: (cid, title) => {
      const c = findConv(cid)
      if (!c) return fail(err('notFound', '会话不存在'))
      c.title = title
      c.updatedAt = Date.now()
      return later(c)
    },
    conversationDelete: (cid) => {
      const i = conversations.findIndex((c) => c.id === cid)
      if (i >= 0) conversations.splice(i, 1)
      for (let j = messages.length - 1; j >= 0; j--) if (messages[j].conversationId === cid) messages.splice(j, 1)
      for (const [artifactId, artifact] of artifacts) {
        if (artifact.conversationId === cid) {
          artifacts.delete(artifactId)
          for (const version of artifactHistory.get(artifactId) ?? []) artifactVersions.delete(version.id)
          artifactHistory.delete(artifactId)
        }
      }
      return later(undefined)
    },
    conversationConfigure: (conversationId, systemPromptMode: SystemPromptMode, systemPromptOverride) => {
      const conversation = findConv(conversationId)
      if (!conversation) return fail(err('notFound', '会话不存在'))
      conversation.systemPromptMode = systemPromptMode
      conversation.systemPromptOverride =
        systemPromptMode === 'inherit' ? null : systemPromptMode === 'empty' ? '' : (systemPromptOverride ?? '')
      return later(conversation)
    },
    conversationSetToolApprovalPolicy: (conversationId, policy) => {
      const conversation = findConv(conversationId)
      if (!conversation) return fail(err('notFound', '会话不存在'))
      conversation.toolApprovalPolicy = policy
      return later(conversation)
    },
    conversationSetWebSearchEnabled: (conversationId, enabled) => {
      const conversation = findConv(conversationId)
      if (!conversation) return fail(err('notFound', '会话不存在'))
      conversation.webSearchEnabled = enabled
      return later(conversation)
    },
    conversationSetPreferredModel: (conversationId, modelId) => {
      const conversation = findConv(conversationId)
      if (!conversation) return fail(err('notFound', '会话不存在'))
      conversation.preferredModelId = modelId?.trim() || null
      return later(conversation)
    },
    messageList: (cid) => later(messages.filter((m) => m.conversationId === cid)),
    messageListPage: (cid, before = null, after = null, limit = 100) => {
      if (before && after) return fail(err('invalid', 'before 和 after 游标不能同时指定'))
      const sorted = messages
        .filter((m) => m.conversationId === cid)
        .sort((a, b) => (a.createdAt !== b.createdAt ? a.createdAt - b.createdAt : a.id.localeCompare(b.id)))
      const pageSize = Math.min(Math.max(limit ?? 100, 1), 500)
      if (after) {
        const filtered = sorted.filter(
          (m) => m.createdAt > after.createdAt || (m.createdAt === after.createdAt && m.id > after.id),
        )
        const hasNewer = filtered.length > pageSize
        const slice = filtered.slice(0, pageSize)
        const page: MessagePage = {
          messages: slice,
          hasOlder: true,
          hasNewer,
          oldestCursor: slice.length > 0 ? { createdAt: slice[0].createdAt, id: slice[0].id } : null,
          newestCursor: slice.length > 0 ? { createdAt: slice[slice.length - 1].createdAt, id: slice[slice.length - 1].id } : null,
        }
        return later(page)
      }
      const filtered = before
        ? sorted.filter(
            (m) => m.createdAt < before.createdAt || (m.createdAt === before.createdAt && m.id < before.id),
          )
        : sorted
      const hasOlder = filtered.length > pageSize
      const slice = hasOlder ? filtered.slice(filtered.length - pageSize) : filtered
      const page: MessagePage = {
        messages: slice,
        hasOlder,
        hasNewer: Boolean(before),
        oldestCursor: slice.length > 0 ? { createdAt: slice[0].createdAt, id: slice[0].id } : null,
        newestCursor: slice.length > 0 ? { createdAt: slice[slice.length - 1].createdAt, id: slice[slice.length - 1].id } : null,
      }
      return later(page)
    },
    messageListAround: (cid, targetMessageId, beforeLimit = 50, afterLimit = 50) => {
      const sorted = messages
        .filter((m) => m.conversationId === cid)
        .sort((a, b) => (a.createdAt !== b.createdAt ? a.createdAt - b.createdAt : a.id.localeCompare(b.id)))
      const idx = sorted.findIndex((m) => m.id === targetMessageId)
      if (idx === -1) return fail(err('notFound', '目标消息不存在或已被删除'))
      const bLim = Math.min(Math.max(beforeLimit ?? 50, 0), 500)
      const aLim = Math.min(Math.max(afterLimit ?? 50, 0), 500)
      const start = Math.max(0, idx - bLim)
      const end = Math.min(sorted.length, idx + 1 + aLim)
      const slice = sorted.slice(start, end)
      const page: MessagePage = {
        messages: slice,
        hasOlder: start > 0,
        hasNewer: end < sorted.length,
        oldestCursor: slice.length > 0 ? { createdAt: slice[0].createdAt, id: slice[0].id } : null,
        newestCursor: slice.length > 0 ? { createdAt: slice[slice.length - 1].createdAt, id: slice[slice.length - 1].id } : null,
      }
      return later(page)
    },

    agentToolList: () => later([...builtInTools]),

    artifactList: (conversationId) => later([...artifacts.values()]
      .filter((artifact) => artifact.conversationId === conversationId)
      .sort((a, b) => b.createdAt - a.createdAt)
      .map((artifact): ArtifactSummary => ({
        id: artifact.id,
        conversationId: artifact.conversationId,
        type: artifact.type,
        title: artifact.title,
        currentVersionId: artifact.versionId,
        updatedAt: artifact.createdAt,
      }))),
    artifactRead: (artifactId, versionId) => {
      const artifact = versionId ? artifactVersions.get(versionId) : artifacts.get(artifactId)
      if (!artifact || artifact.id !== artifactId) return fail(err('notFound', '作品版本不存在'))
      return later(artifact)
    },
    artifactHistory: (artifactId) => {
      if (!artifacts.has(artifactId)) return fail(err('notFound', '作品不存在'))
      return later([...(artifactHistory.get(artifactId) ?? [])].reverse())
    },
    artifactCreate: (conversationId, artifactType: ArtifactType, title, content, language) => {
      if (!findConv(conversationId)) return fail(err('notFound', '会话不存在'))
      if (artifactType === 'webapp') return fail(err('invalid', '网页产物只能通过目录预检和确认导入创建'))
      if (artifactType === 'chart') {
        const parsed = parseChartSpec(content)
        if (!parsed.ok) return fail(err('invalid', parsed.error))
      } else if (artifactType === 'composition') {
        const parsed = parseCompositionSpec(content)
        if (!parsed.ok) return fail(err('invalid', parsed.error))
      }
      return later(createArtifactSync(conversationId, artifactType, title, content, language ?? null, 'user', null, null))
    },
    artifactUpdate: (artifactId, baseVersionId, content, title, changeSummary) => {
      const current = artifacts.get(artifactId)
      if (!current) return fail(err('notFound', '作品不存在'))
      if (current.type === 'webapp') return fail(err('invalid', '产物文件·只读，请重新导入以创建新版本'))
      if (current.versionId !== baseVersionId) return fail(err('invalid', '作品已更改，请重新加载'))
      if (current.type === 'chart') {
        const parsed = parseChartSpec(content)
        if (!parsed.ok) return fail(err('invalid', parsed.error))
      } else if (current.type === 'composition') {
        const parsed = parseCompositionSpec(content)
        if (!parsed.ok) return fail(err('invalid', parsed.error))
      }
      const nextTitle = title?.trim() ? title.trim() : current.title
      if (content === current.content && nextTitle === current.title) {
        return later(current)
      }
      const summary = changeSummary?.trim()
        || (nextTitle !== current.title && content === current.content
          ? '修改标题'
          : nextTitle !== current.title
            ? '修改标题与内容'
            : '编辑内容')
      return later(updateArtifactSync(artifactId, content, nextTitle, 'user', summary, null, null))
    },
    artifactRevert: (artifactId, baseVersionId, targetVersionId) => {
      const current = artifacts.get(artifactId)
      const target = artifactVersions.get(targetVersionId)
      if (!current || !target || target.id !== artifactId) return fail(err('notFound', '作品版本不存在'))
      if (current.versionId !== baseVersionId) return fail(err('invalid', '作品已更改，请重新加载'))
      if (targetVersionId === baseVersionId) return fail(err('invalid', '不能恢复当前版本'))
      return later(updateArtifactSync(
        artifactId,
        target.content,
        target.title,
        'user',
        `恢复自 v${target.versionNumber}`,
        targetVersionId,
        null,
      ))
    },

    providerList: () => later(providers.map((p) => ({ ...p, hasKey: keys.has(p.id) }))),
    providerCreate: (input: NewProvider) => {
      const p: Provider = {
        id: id(),
        presetId: input.presetId ?? null,
        name: input.name,
        protocol: input.protocol,
        baseUrl: input.baseUrl,
        authMode: input.authMode ?? 'api-key',
        accountMeta: null,
        enabled: true,
        hasKey: false,
        createdAt: Date.now(),
      }
      providers.push(p)
      if (input.apiKey) keys.set(p.id, input.apiKey)
      return later({ ...p, hasKey: keys.has(p.id) })
    },
    providerUpdate: (pid, patch: ProviderPatch) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      Object.assign(p, Object.fromEntries(Object.entries(patch).filter(([, v]) => v !== undefined)))
      return later({ ...p, hasKey: keys.has(p.id) })
    },
    providerDelete: (pid) => {
      const i = providers.findIndex((p) => p.id === pid)
      if (i >= 0) providers.splice(i, 1)
      keys.delete(pid)
      for (let j = models.length - 1; j >= 0; j--) if (models[j].providerId === pid) models.splice(j, 1)
      return later(undefined)
    },
    providerSetKey: (pid, key) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      keys.set(pid, key)
      return later({ ...p, hasKey: true })
    },
    providerClearKey: (pid) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      keys.delete(pid)
      return later({ ...p, hasKey: false })
    },
    providerFetchModels: (pid) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      if (!keys.has(pid)) return fail(err('auth', '401 Unauthorized：未设置 API Key'), 400)
      if (p.authMode === 'codex-oauth') {
        const list: RemoteModel[] = [
          {
            remoteId: 'gpt-5.4',
            name: 'GPT-5.4',
            contextTokens: 400000,
            maxInputTokens: 272000,
            maxOutputTokens: 128000,
            reasoningLevels: ['low', 'medium', 'high', 'xhigh'],
            isChatModel: true,
          },
          {
            remoteId: 'gpt-5.1-codex-mini',
            name: 'GPT-5.1 Codex Mini',
            contextTokens: 200000,
            maxInputTokens: 160000,
            maxOutputTokens: 64000,
            reasoningLevels: ['low', 'high'],
            isChatModel: true,
          },
        ]
        codexMeta.set(pid, list)
        const now = Date.now()
        codexSync.set(pid, {
          lastSyncedAt: now,
          lastAttemptAt: now,
          source: 'remote',
          stale: false,
          lastError: null,
        })
        return later(list, 300)
      }
      return later(REMOTE[p.protocol] ?? [], 300)
    },
    providerSyncStatus: (pid) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      return later(codexSync.get(pid) ?? {
        lastSyncedAt: null,
        lastAttemptAt: null,
        source: p.authMode === 'codex-oauth' ? 'preset' : 'unknown',
        stale: false,
        lastError: null,
      })
    },
    modelList: (pid) => later(models.filter((m) => m.providerId === pid)),
    modelAdd: (pid, remoteId, name) => {
      if (models.some((m) => m.providerId === pid && m.remoteId === remoteId))
        return fail(err('invalid', `模型 ${remoteId} 已存在`))
      const m: Model = { id: id(), providerId: pid, remoteId, name: name?.trim() || remoteId }
      models.push(m)
      return later(m)
    },
    modelDelete: (mid) => {
      const i = models.findIndex((m) => m.id === mid)
      if (i >= 0) models.splice(i, 1)
      return later(undefined)
    },
    modelCapabilities: (modelId) => {
      const model = models.find((m) => m.id === modelId)
      const provider = model ? findProvider(model.providerId) : undefined
      if (model && isNonChatModelId(model.remoteId)) {
        const reason = '该模型标识属于嵌入、语音、图像或审核模型，不适合对话或工具调用。'
        return later<ModelCapabilities>({
          streaming: 'unknown',
          systemInstruction: 'unsupported',
          toolCalling: 'unsupported',
          temperature: 'unsupported',
          thinkingOptions: [],
          contextTokens: null,
          maxInputTokens: null,
          maxOutputTokens: null,
          evidence: reason,
          checkedAt: 'mock',
          ruleVersion: '2026-12-19.2',
          normalizedModelId: model.remoteId,
          isChatModel: 'unsupported',
          details: {
            streaming: { state: 'unknown', source: 'officialRule', reason },
            systemInstruction: { state: 'unsupported', source: 'officialRule', reason },
            toolCalling: { state: 'unsupported', source: 'officialRule', reason },
            temperature: { state: 'unsupported', source: 'officialRule', reason },
            thinking: { state: 'unsupported', source: 'officialRule', reason },
          },
          metadataFetchedAt: null,
          metadataSource: null,
          metadataStale: false,
          refreshError: null,
        })
      }
      if (model && provider?.authMode === 'codex-oauth') {
        const meta = codexMeta.get(provider.id)?.find((rm) => rm.remoteId === model.remoteId)
        const sync = codexSync.get(provider.id)
        const labelMap: Record<string, string> = { none: '关闭', minimal: '极低', low: '低', medium: '中', high: '高', xhigh: '极高' }
        const levels = meta?.reasoningLevels ?? []
        return later<ModelCapabilities>({
          streaming: 'supported',
          systemInstruction: 'supported',
          toolCalling: 'unknown',
          temperature: 'unsupported',
          thinkingOptions: levels.map((lvl) => ({
            id: lvl,
            label: labelMap[lvl] ?? lvl,
            setting: { kind: 'effort', value: lvl },
          })),
          contextTokens: meta?.contextTokens ?? null,
          maxInputTokens: meta?.maxInputTokens ?? null,
          maxOutputTokens: meta?.maxOutputTokens ?? null,
          evidence: meta
            ? `ChatGPT / Codex 订阅 OAuth 通道独立管理。已从模拟账户同步元数据，思考档位：${levels.join(' / ')}。`
            : '尚未从账户刷新该型号的能力元数据。',
          checkedAt: 'mock',
          ruleVersion: '2026-12-19.2',
          normalizedModelId: model.remoteId,
          isChatModel: 'supported',
          details: {
            streaming: { state: 'supported', source: 'protocolDefault', reason: '适配器默认使用 SSE 流式请求。' },
            systemInstruction: { state: 'supported', source: 'protocolDefault', reason: 'Codex Responses 请求体包含 instructions 字段。' },
            toolCalling: { state: 'unknown', source: 'unknown', reason: '当前订阅模型的工具能力尚未确认；开启并授权工具后可在对话中直接尝试（不根据思考档位推断）。' },
            temperature: { state: 'unsupported', source: 'protocolDefault', reason: 'Codex 订阅端点不发送 temperature 参数。' },
            thinking: levels.length
              ? { state: 'supported', source: 'providerMetadata', reason: `根据账户模型列表元数据支持 ${levels.join(' / ')} 思考档位。` }
              : { state: 'unknown', source: 'unknown', reason: '尚未从账户刷新思考档位元数据。' },
          },
          metadataFetchedAt: sync?.lastSyncedAt ?? null,
          metadataSource: meta ? 'remote' : (sync?.source === 'preset' ? 'preset' : null),
          metadataStale: sync?.stale ?? false,
          refreshError: sync?.lastError ?? null,
        })
      }
      const isOfficialTool = provider?.baseUrl === 'https://api.openai.com/v1' || provider?.baseUrl === 'https://api.anthropic.com/v1'
      const toolState: CapabilityState = isOfficialTool ? 'supported' : 'unknown'
      return later<ModelCapabilities>({
        streaming: 'supported',
        systemInstruction: isOfficialTool ? 'supported' : 'unknown',
        toolCalling: toolState,
        temperature: 'unknown',
        thinkingOptions: model?.remoteId === 'gpt-4o'
          ? []
          : [{ id: 'low', label: '低', setting: { kind: 'effort', value: 'low' } }, { id: 'high', label: '高', setting: { kind: 'effort', value: 'high' } }],
        contextTokens: isOfficialTool ? 128000 : null,
        maxInputTokens: null,
        maxOutputTokens: isOfficialTool ? 16384 : null,
        evidence: '开发预览模拟数据；实际能力由 Rust 后端识别。',
        checkedAt: 'mock',
        ruleVersion: '2026-12-19.2',
        normalizedModelId: model?.remoteId ?? 'mock',
        isChatModel: 'supported',
        details: {
          streaming: { state: 'supported', source: 'protocolDefault', reason: '开发预览模拟数据。' },
          systemInstruction: { state: isOfficialTool ? 'supported' : 'unknown', source: isOfficialTool ? 'officialRule' : 'unknown', reason: '开发预览模拟数据。' },
          toolCalling: isOfficialTool
            ? { state: 'supported', source: 'officialRule', reason: '模拟官方规则匹配。' }
            : { state: 'unknown', source: 'unknown', reason: '工具能力未知；开启并授权工具后可在对话中直接尝试。' },
          temperature: { state: 'unknown', source: 'unknown', reason: '开发预览模拟数据。' },
          thinking: { state: 'unknown', source: 'unknown', reason: '开发预览模拟数据。' },
        },
        metadataFetchedAt: null,
        metadataSource: null,
        metadataStale: false,
        refreshError: null,
      })
    },
    modelProbe: (_modelId, _thinking = null) => later<ModelProbeResult>({
      requestAccepted: true,
      responseTextObserved: true,
      durationMs: 420,
      note: '开发预览模拟结果；未向模型服务发送请求。',
    }),
    chatToolAvailability: (modelId, searchProviderId = null, conversationId = null, webSearchEnabled = null, toolApprovalPolicy = null) => {
      const model = models.find((m) => m.id === modelId)
      const provider = model ? findProvider(model.providerId) : undefined
      const providerTarget = provider ? `models:provider:${provider.id}` : 'models'
      const nonChat = Boolean(model && isNonChatModelId(model.remoteId))
      const toolCalling = effectiveToolCalling(provider, model)
      const modelAllowsTools = !nonChat && toolCalling !== 'unsupported'
      const conv = conversationId ? findConv(conversationId) : undefined
      const effectivePolicy = toolApprovalPolicy ?? conv?.toolApprovalPolicy ?? 'ask'
      const sessionWebSearchEnabled = webSearchEnabled ?? conv?.webSearchEnabled ?? true
      const policyDenied = effectivePolicy === 'deny'
      const blockers = []
      if (policyDenied) {
        blockers.push({ code: 'policy_denied', message: '当前输入框已设为拒绝工具', settingsTarget: null })
      } else if (!runtimePrefs.toolsEnabled) {
        blockers.push({ code: 'global_disabled', message: '全局工具开关未开启', settingsTarget: 'tools' })
      }
      if (provider && !provider.enabled) {
        blockers.push({ code: 'provider_disabled', message: '当前模型所属厂商已停用', settingsTarget: providerTarget })
      }
      if (nonChat) {
        blockers.push({ code: 'non_chat_model', message: '当前模型属于非对话模型，不支持对话或工具调用', settingsTarget: providerTarget })
      } else if (toolCalling === 'unsupported') {
        blockers.push({ code: 'model_unsupported', message: '当前模型不支持工具调用', settingsTarget: providerTarget })
      }
      if (runtimePrefs.allowedTools.length === 0) {
        blockers.push({ code: 'no_allowed_tools', message: '尚未在「工具与连接」中开启任何工具', settingsTarget: 'tools' })
      }
      const chosenId = searchProviderId || runtimePrefs.defaultSearchProviderId
      const chosenSp = searchProviders.find((sp) => sp.id === chosenId)
      const searchHasKey = Boolean(chosenSp && searchKeys.has(chosenSp.id))
      const searchReady = sessionWebSearchEnabled && runtimePrefs.webSearchMode === 'model' && searchHasKey
      const providerEnabled = provider ? provider.enabled : true
      const effectiveTools = !policyDenied && runtimePrefs.toolsEnabled && providerEnabled && modelAllowsTools && runtimePrefs.allowedTools.length > 0
        ? runtimePrefs.allowedTools.filter((t) => t !== 'web.search' || searchReady)
        : []
      const artifactAvailable = effectiveTools.some((t) => t.startsWith('artifact.'))
      const webSearchAvailable = effectiveTools.includes('web.search')
      const isUnknownAttempt = modelAllowsTools && toolCalling === 'unknown'

      const artifactStatus: FeatureStatus = !runtimePrefs.artifactEnabled
        ? { state: 'disabled', label: '已关闭', detail: '在「工具与连接」中开启 Artifact', settingsTarget: 'tools' }
        : !runtimePrefs.toolsEnabled
          ? { state: 'disabled', label: '总开关已关闭', detail: 'Artifact 已开启，需先打开「启用工具」总开关', settingsTarget: 'tools' }
          : !providerEnabled
            ? { state: 'disabled', label: '厂商已停用', detail: '当前模型所属厂商已停用', settingsTarget: providerTarget }
            : nonChat
              ? { state: 'unsupported', label: '非对话模型', detail: '当前模型属于非对话模型，不支持对话或工具调用', settingsTarget: providerTarget }
              : toolCalling === 'unsupported'
                ? { state: 'unsupported', label: '不支持', detail: '当前模型不支持工具调用', settingsTarget: providerTarget }
                : isUnknownAttempt
                  ? { state: 'available', label: '可尝试', detail: '当前模型工具能力未知；已开启并授权工具，将在对话中直接尝试，每次创建或修改需单独批准', settingsTarget: null }
                  : { state: 'available', label: '可用', detail: '已开启，每次创建或修改需单独批准', settingsTarget: null }

      const webSearchStatus: FeatureStatus = !sessionWebSearchEnabled
        ? { state: 'disabled', label: '已关闭', detail: '当前会话已在输入栏关闭联网搜索', settingsTarget: null }
        : runtimePrefs.webSearchMode === 'off'
          ? { state: 'disabled', label: '已关闭', detail: '可在「工具与连接」中配置联网检索', settingsTarget: 'tools:web-search' }
          : !chosenSp
            ? { state: 'needsSetup', label: '待配置', detail: '尚未选择默认联网检索服务商', settingsTarget: 'tools:web-search' }
            : !searchHasKey
              ? { state: 'needsSetup', label: '待配置', detail: `「${chosenSp.name}」缺少 API Key`, settingsTarget: 'tools:web-search' }
              : runtimePrefs.webSearchMode === 'manual'
                ? { state: 'manualOnly', label: '仅手动', detail: `可通过输入栏手动检索（${chosenSp.name}）；未允许模型自动请求`, settingsTarget: 'tools:web-search' }
                : !runtimePrefs.toolsEnabled
                  ? { state: 'disabled', label: '总开关已关闭', detail: `已配置「${chosenSp.name}」，需先打开「启用工具」总开关（当前仍可手动检索）`, settingsTarget: 'tools' }
                  : !providerEnabled
                    ? { state: 'disabled', label: '厂商已停用', detail: '当前模型所属厂商已停用', settingsTarget: providerTarget }
                    : nonChat
                      ? { state: 'unsupported', label: '非对话模型', detail: '当前模型属于非对话模型，不支持对话或工具调用', settingsTarget: providerTarget }
                      : toolCalling === 'unsupported'
                        ? { state: 'manualOnly', label: '仅手动', detail: `当前模型不支持工具调用；仍可使用「${chosenSp.name}」手动检索`, settingsTarget: 'tools:web-search' }
                        : isUnknownAttempt
                          ? { state: 'available', label: '可尝试', detail: `当前模型工具能力未知；已允许模型请求（${chosenSp.name}），将在对话中直接尝试，每次调用需单独批准`, settingsTarget: null }
                          : { state: 'available', label: '可用', detail: `已允许模型请求（${chosenSp.name}），每次调用需单独批准`, settingsTarget: null }

      const connectedServers = mcpServers.filter((s) => s.connected)
      const allowedMcp = runtimePrefs.allowedTools.filter((t) => t.startsWith('mcp.')).length
      const mcpStatus: FeatureStatus = mcpServers.length === 0
        ? { state: 'needsSetup', label: '未配置', detail: '尚未添加 MCP 服务', settingsTarget: 'tools:mcp' }
        : connectedServers.length === 0
          ? { state: 'disconnected', label: '未连接', detail: `已配置 ${mcpServers.length} 个服务，需手动连接后发现工具`, settingsTarget: 'tools:mcp' }
          : allowedMcp === 0
            ? { state: 'noEnabledTools', label: '未启用工具', detail: `已连接 ${connectedServers.length} 个服务，尚未允许任何 MCP 工具`, settingsTarget: 'tools:mcp' }
            : !runtimePrefs.toolsEnabled
              ? { state: 'disabled', label: '总开关已关闭', detail: `已允许 ${allowedMcp} 个 MCP 工具，需先打开「启用工具」总开关`, settingsTarget: 'tools' }
              : !providerEnabled
                ? { state: 'disabled', label: '厂商已停用', detail: '当前模型所属厂商已停用', settingsTarget: providerTarget }
                : nonChat
                  ? { state: 'unsupported', label: '非对话模型', detail: '当前模型属于非对话模型，不支持对话或工具调用', settingsTarget: providerTarget }
                  : toolCalling === 'unsupported'
                    ? { state: 'unsupported', label: '不支持', detail: '当前模型不支持工具调用', settingsTarget: providerTarget }
                    : isUnknownAttempt
                      ? { state: 'available', label: '可尝试', detail: `当前模型工具能力未知；已启用 ${allowedMcp} 个 MCP 工具，将在对话中直接尝试，每次调用需单独批准`, settingsTarget: null }
                      : { state: 'available', label: '可用', detail: `已启用 ${allowedMcp} 个 MCP 工具，每次调用需单独批准`, settingsTarget: null }

      return later({
        available: effectiveTools.length > 0,
        effectiveTools,
        blockers,
        artifactAvailable,
        webSearchAvailable,
        webSearchProviderName: chosenSp?.name ?? null,
        artifactStatus,
        webSearchStatus,
        mcpStatus,
      })
    },

    chatSend: (cid, modelId, content, _thinking, onEvent, activeArtifact = null, sources: AttachedSearchSource[] = [], _searchProviderId = null, attachments: SendPreviewSliceInput[] = [], toolApprovalPolicy = null, _webSearchEnabled = null, editTarget = null, taskKind = null) => {
      if (ephemeralBridge.isSession(cid)) {
        if (attachments.length > 0 || sources.length > 0 || editTarget !== null || activeArtifact !== null) {
          return fail(err('invalid', '临时会话不支持附件、来源、作品或编辑目标引用，请移除后再发送'))
        }
        const model = requireModel(modelId)
        if ('kind' in model) return fail(model)
        const now = Date.now()
        const user: Message = {
          id: id(), conversationId: cid, role: 'user', content, status: 'done',
          modelId: null, usage: null, error: null, toolCalls: [], sources: [], createdAt: now,
        }
        const assistant: Message = {
          id: id(), conversationId: cid, role: 'assistant', content: '', status: 'pending',
          modelId, usage: null, error: null, toolCalls: [], sources: [], createdAt: now + 1,
        }
        ephemeralBridge.pushMessage(cid, user)
        const requestId = id()
        chatRequestDebug.set(requestId, {
          taskKind,
          editTargetArtifactId: null,
        })
        const result: ChatSendResult = { requestId, userMessageId: user.id, assistantMessageId: assistant.id }
        // Ephemeral history lives only in memory: the assistant message becomes visible to
        // get_ephemeral_messages/getMessages once the stream reaches a terminal state.
        let assistantStored = false
        const storeAssistant = () => {
          if (assistantStored) return
          assistantStored = true
          ephemeralBridge.pushMessage(cid, assistant)
        }
        stream(assistant, content, (ev) => {
          if (ev.type === 'done' || ev.type === 'error') storeAssistant()
          onEvent(ev)
        }, requestId, content.includes('/error'))
        return later(result, 30)
      }
      if (cid.startsWith('ephemeral-')) {
        return fail(err('notFound', '临时会话不存在或已关闭'))
      }
      const c = findConv(cid)
      if (!c) return fail(err('notFound', '会话不存在'))
      const model = requireModel(modelId)
      if ('kind' in model) return fail(model)
      const now = Date.now()
      const user: Message = {
        id: id(), conversationId: cid, role: 'user', content, status: 'done',
        modelId: null, usage: null, error: null, toolCalls: [], sources, createdAt: now,
      }
      const assistant: Message = {
        id: id(), conversationId: cid, role: 'assistant', content: '', status: 'pending',
        modelId, usage: null, error: null, toolCalls: [], sources: [], createdAt: now + 1,
      }
      messages.push(user, assistant)
      c.updatedAt = now
      c.archived = false
      c.archivedAt = null
      const requestId = id()
      chatRequestDebug.set(requestId, {
        taskKind,
        editTargetArtifactId: editTarget?.artifactId ?? null,
      })
      const result: ChatSendResult = { requestId, userMessageId: user.id, assistantMessageId: assistant.id }
      const provider = findProvider(model.providerId)
      const effectivePolicy = toolApprovalPolicy ?? c.toolApprovalPolicy
      const canUseTools = effectivePolicy !== 'deny' && effectiveToolCalling(provider, model) === 'supported'
      const toolPlan = canUseTools ? planMockArtifactTool(cid, content, activeArtifact) : null
      if (toolPlan) {
        void runMockArtifactTurn(assistant, requestId, toolPlan, onEvent)
      } else {
        stream(assistant, content, onEvent, requestId, content.includes('/error'))
      }
      return later(result, 30)
    },
    chatRetry: (assistantMessageId, modelId, _thinking, onEvent, _activeArtifact = null, _searchProviderId = null, _toolApprovalPolicy = null, _webSearchEnabled = null, taskKind = null) => {
      if (ephemeralBridge.hasMessage(assistantMessageId)) {
        return fail(err('invalid', '临时会话消息不支持重试'))
      }
      const msg = messages.find((m) => m.id === assistantMessageId)
      if (!msg) return fail(err('notFound', '消息不存在'))
      const model = requireModel(modelId)
      if ('kind' in model) return fail(model)
      const idx = messages.indexOf(msg)
      const prevUser = messages.slice(0, idx).reverse().find((m) => m.role === 'user')
      const conv = findConv(msg.conversationId)
      if (conv) {
        conv.updatedAt = Date.now()
        conv.archived = false
        conv.archivedAt = null
      }
      Object.assign(msg, { content: '', status: 'pending', error: null, usage: null, modelId })
      const requestId = id()
      chatRequestDebug.set(requestId, { taskKind, editTargetArtifactId: null })
      stream(msg, prevUser?.content ?? '', onEvent, requestId, false)
      return later({ requestId, userMessageId: prevUser?.id ?? '', assistantMessageId: msg.id }, 30)
    },
    chatRollback: (conversationId, userMessageId) => {
      const c = findConv(conversationId)
      if (!c) return fail(err('notFound', '会话不存在'))
      const convMsgs = messages.filter((m) => m.conversationId === conversationId)
      const pos = convMsgs.findIndex((m) => m.id === userMessageId)
      if (pos === -1) return fail(err('notFound', '消息不存在'))
      const target = convMsgs[pos]
      if (target.role !== 'user') return fail(err('invalid', '只能对用户消息执行回退'))
      const removed = convMsgs.slice(pos)
      const removedIds = new Set(removed.map((m) => m.id))
      for (let i = messages.length - 1; i >= 0; i--) {
        if (removedIds.has(messages[i].id)) messages.splice(i, 1)
      }
      c.updatedAt = Date.now()
      const res: ChatRollbackResult = {
        conversationId,
        removedMessageIds: removed.map((m) => m.id),
        restoredContent: target.content,
        restoredSources: target.sources ?? [],
        restoredAttachments: [],
        restoredEditTarget: null,
        cancelledProposalCount: 0,
      }
      return later(res, 20)
    },
    chatEditResend: (conversationId, userMessageId, content, modelId, _thinking, onEvent, activeArtifact = null, _searchProviderId = null, toolApprovalPolicy = null, _webSearchEnabled = null, taskKind = null) => {
      if (
        ephemeralBridge.isSession(conversationId) ||
        ephemeralBridge.hasMessage(userMessageId) ||
        conversationId.startsWith('ephemeral-')
      ) {
        return fail(err('invalid', '临时会话不支持编辑重发'))
      }
      const c = findConv(conversationId)
      if (!c) return fail(err('notFound', '会话不存在'))
      const model = requireModel(modelId)
      if ('kind' in model) return fail(model)
      const trimmed = content.trim()
      if (!trimmed) return fail(err('invalid', '消息内容不能为空'))
      const convMsgs = messages.filter((m) => m.conversationId === conversationId)
      const pos = convMsgs.findIndex((m) => m.id === userMessageId)
      if (pos === -1) return fail(err('notFound', '消息不存在'))
      const target = convMsgs[pos]
      if (target.role !== 'user') return fail(err('invalid', '只能编辑用户消息'))
      const removedIds = new Set(convMsgs.slice(pos + 1).map((m) => m.id))
      for (let i = messages.length - 1; i >= 0; i--) {
        if (removedIds.has(messages[i].id)) messages.splice(i, 1)
      }
      target.content = trimmed
      const now = Date.now()
      const assistant: Message = {
        id: id(), conversationId, role: 'assistant', content: '', status: 'pending',
        modelId, usage: null, error: null, toolCalls: [], sources: [], createdAt: Math.max(now, target.createdAt + 1),
      }
      messages.push(assistant)
      c.updatedAt = now
      c.archived = false
      c.archivedAt = null
      const requestId = id()
      chatRequestDebug.set(requestId, { taskKind, editTargetArtifactId: null })
      const result: ChatSendResult = { requestId, userMessageId: target.id, assistantMessageId: assistant.id }
      const provider = findProvider(model.providerId)
      const effectivePolicy = toolApprovalPolicy ?? c.toolApprovalPolicy
      const canUseTools = effectivePolicy !== 'deny' && effectiveToolCalling(provider, model) === 'supported'
      const toolPlan = canUseTools ? planMockArtifactTool(conversationId, trimmed, activeArtifact) : null
      if (toolPlan) {
        void runMockArtifactTurn(assistant, requestId, toolPlan, onEvent)
      } else {
        stream(assistant, trimmed, onEvent, requestId, trimmed.includes('/error'))
      }
      return later(result, 30)
    },
    componentHistory: async()=>[],
    componentAsk: async()=>{throw new Error('请在桌面端使用作品助手')},
    chatCancel: (requestId) => {
      const flag = inflight.get(requestId)
      if (flag) flag.cancelled = true
      return later(undefined, 10)
    },
    chatApproveTool: (_requestId, _callId, approvalId, decision) => {
      const resolver = pendingApprovals.get(approvalId)
      if (resolver) {
        pendingApprovals.delete(approvalId)
        resolver(decision)
      }
      return later(undefined, 10)
    },

    settingsGet: (key) => later(settings.get(key) ?? null, 15),
    settingsSet: (key, value) => {
      settings.set(key, value)
      return later(undefined, 15)
    },
    runtimePreferencesGet: () => later(structuredClone(runtimePrefs), 15),
    runtimePreferencesUpdate: (patch: RuntimePreferencesPatch) => {
      if (patch.globalInstructions !== undefined) runtimePrefs.globalInstructions = patch.globalInstructions
      if (patch.clearContextBudget) runtimePrefs.contextBudgetTokens = null
      else if (patch.contextBudgetTokens !== undefined) runtimePrefs.contextBudgetTokens = patch.contextBudgetTokens
      if (patch.clearDefaultModel) runtimePrefs.defaultModelId = null
      else if (patch.defaultModelId !== undefined) runtimePrefs.defaultModelId = patch.defaultModelId
      if (patch.clearManualModel) runtimePrefs.manualModelId = null
      else if (patch.manualModelId !== undefined) runtimePrefs.manualModelId = patch.manualModelId
      if (patch.strictOffline !== undefined) runtimePrefs.strictOffline = patch.strictOffline
      if (patch.toolsEnabled !== undefined) runtimePrefs.toolsEnabled = patch.toolsEnabled
      if (patch.allowedTools !== undefined) {
        const nonArtifact = patch.allowedTools.filter((t) => !ARTIFACT_TOOLS.includes(t))
        runtimePrefs.allowedTools = [...new Set([
          ...nonArtifact,
          ...(runtimePrefs.artifactEnabled ? ARTIFACT_TOOLS : []),
        ])].sort()
      }
      if (patch.artifactEnabled !== undefined) {
        runtimePrefs.artifactEnabled = patch.artifactEnabled
        runtimePrefs.artifactPartialMigrationNotice = false
        const others = runtimePrefs.allowedTools.filter((t) => !ARTIFACT_TOOLS.includes(t))
        runtimePrefs.allowedTools = [...new Set([
          ...others,
          ...(patch.artifactEnabled ? ARTIFACT_TOOLS : []),
        ])].sort()
      }
      if (patch.dismissArtifactPartialNotice) {
        runtimePrefs.artifactPartialMigrationNotice = false
      }
      if (patch.webSearchMode !== undefined) {
        runtimePrefs.webSearchMode = patch.webSearchMode
        runtimePrefs.webSearchEnabled = patch.webSearchMode !== 'off'
        const others = runtimePrefs.allowedTools.filter((t) => t !== 'web.search')
        runtimePrefs.allowedTools = patch.webSearchMode === 'model'
          ? [...new Set([...others, 'web.search'])].sort()
          : others
      } else if (patch.webSearchEnabled !== undefined) {
        runtimePrefs.webSearchEnabled = patch.webSearchEnabled
        runtimePrefs.webSearchMode = patch.webSearchEnabled ? 'manual' : 'off'
      }
      if (patch.clearDefaultSearchProvider) runtimePrefs.defaultSearchProviderId = null
      else if (patch.defaultSearchProviderId !== undefined) runtimePrefs.defaultSearchProviderId = patch.defaultSearchProviderId
      if (patch.reasoningSummaryMode !== undefined) runtimePrefs.reasoningSummaryMode = patch.reasoningSummaryMode
      if (patch.styleProfile !== undefined) runtimePrefs.styleProfile = structuredClone(patch.styleProfile)
      return later(structuredClone(runtimePrefs), 15)
    },
    stylePackList: () => later(structuredClone(stylePacks), 15),
    stylePackCreate: (input: CustomStylePackInput) => {
      const name = input.name.trim()
      if (!name) return fail(err('invalid', '风格包名称不能为空'))
      if (stylePacks.some((p) => p.name.trim().toLowerCase() === name.toLowerCase())) {
        return fail(err('invalid', `已存在名为「${name}」的风格包`))
      }
      const now = Date.now()
      const pack: CustomStylePack = {
        id: id(),
        name,
        description: input.description.trim(),
        config: structuredClone(input.config),
        createdAt: now,
        updatedAt: now,
      }
      stylePacks.unshift(pack)
      return later(structuredClone(pack), 15)
    },
    stylePackUpdate: (packId: string, input: CustomStylePackInput) => {
      const idx = stylePacks.findIndex((p) => p.id === packId)
      if (idx < 0) return fail(err('notFound', '自定义风格包不存在'))
      const name = input.name.trim()
      if (!name) return fail(err('invalid', '风格包名称不能为空'))
      if (stylePacks.some((p) => p.id !== packId && p.name.trim().toLowerCase() === name.toLowerCase())) {
        return fail(err('invalid', `已存在名为「${name}」的风格包`))
      }
      const existing = stylePacks[idx]!
      const updated: CustomStylePack = {
        ...existing,
        name,
        description: input.description.trim(),
        config: structuredClone(input.config),
        updatedAt: Date.now(),
      }
      stylePacks[idx] = updated
      const packRef = `custom:${packId}`
      if (runtimePrefs.styleProfile.activePackId === packRef) {
        runtimePrefs.styleProfile = { activePackId: packRef, config: structuredClone(updated.config) }
      }
      for (const [pid, proj] of mockProjects.entries()) {
        if (proj.styleOverride?.mode === 'pack' && proj.styleOverride.packId === packRef) {
          mockProjects.set(pid, {
            ...proj,
            styleOverride: { mode: 'pack', packId: packRef, snapshot: structuredClone(updated.config) },
          })
        }
      }
      return later(structuredClone(updated), 15)
    },
    stylePackDeleteImpact: (packId: string) => {
      const pack = stylePacks.find((p) => p.id === packId)
      if (!pack) return fail(err('notFound', '自定义风格包不存在'))
      const packRef = `custom:${packId}`
      const projectNames = Array.from(mockProjects.values())
        .filter((p) => p.styleOverride?.mode === 'pack' && p.styleOverride.packId === packRef)
        .map((p) => p.name)
      const impact: StylePackDeleteImpact = {
        packId,
        name: pack.name,
        usedByGlobal: runtimePrefs.styleProfile.activePackId === packRef,
        projectNames,
      }
      return later(impact, 15)
    },
    stylePackDelete: (packId: string) => {
      const idx = stylePacks.findIndex((p) => p.id === packId)
      if (idx < 0) return fail(err('notFound', '自定义风格包不存在'))
      const pack = stylePacks[idx]!
      const packRef = `custom:${packId}`
      let detachedGlobal = false
      if (runtimePrefs.styleProfile.activePackId === packRef) {
        runtimePrefs.styleProfile = { activePackId: null, config: structuredClone(pack.config) }
        detachedGlobal = true
      }
      let detachedProjectCount = 0
      for (const [pid, proj] of mockProjects.entries()) {
        if (proj.styleOverride?.mode === 'pack' && proj.styleOverride.packId === packRef) {
          const downgraded: ProjectStyleOverride = { mode: 'custom', config: structuredClone(pack.config) }
          mockProjects.set(pid, { ...proj, styleOverride: downgraded, updatedAt: Date.now() })
          detachedProjectCount += 1
        }
      }
      stylePacks.splice(idx, 1)
      const result: StylePackDeleteResult = { deletedPackId: packId, detachedGlobal, detachedProjectCount }
      return later(result, 15)
    },
    searchProviderList: () => later(
      searchProviders.map((sp) => ({
        ...sp,
        hasKey: searchKeys.has(sp.id),
        isDefault: runtimePrefs.defaultSearchProviderId === sp.id,
      })),
    ),
    searchProviderCreate: (input: SearchProviderCreateInput) => {
      if (!input.apiKey.trim()) return fail(err('invalid', 'API Key 不能为空'))
      const now = Date.now()
      const sp: SearchProviderInfo = {
        id: id(),
        kind: input.kind,
        name: input.name.trim() || input.kind,
        revision: 1,
        hasKey: true,
        isDefault: input.setDefault,
        lastTestAt: null,
        lastTestStatus: null,
        lastTestError: null,
        createdAt: now,
        updatedAt: now,
      }
      searchProviders.push(sp)
      searchKeys.set(sp.id, input.apiKey.trim())
      if (input.setDefault) runtimePrefs.defaultSearchProviderId = sp.id
      return later({ ...sp, isDefault: runtimePrefs.defaultSearchProviderId === sp.id }, 25)
    },
    searchProviderUpdate: (input: SearchProviderUpdateInput) => {
      const sp = searchProviders.find((item) => item.id === input.id)
      if (!sp) return fail(err('notFound', '搜索服务不存在'))
      if (input.name !== undefined) {
        if (!input.name.trim()) return fail(err('invalid', '名称不能为空'))
        sp.name = input.name.trim()
        sp.revision += 1
        sp.updatedAt = Date.now()
      }
      if (input.setDefault === true) runtimePrefs.defaultSearchProviderId = sp.id
      if (input.setDefault === false && runtimePrefs.defaultSearchProviderId === sp.id) {
        runtimePrefs.defaultSearchProviderId = null
      }
      return later({ ...sp, hasKey: searchKeys.has(sp.id), isDefault: runtimePrefs.defaultSearchProviderId === sp.id }, 20)
    },
    searchProviderDelete: (spId) => {
      const idx = searchProviders.findIndex((item) => item.id === spId)
      if (idx >= 0) searchProviders.splice(idx, 1)
      searchKeys.delete(spId)
      if (runtimePrefs.defaultSearchProviderId === spId) runtimePrefs.defaultSearchProviderId = null
      return later(undefined, 20)
    },
    searchProviderSetKey: (spId, key) => {
      const sp = searchProviders.find((item) => item.id === spId)
      if (!sp) return fail(err('notFound', '搜索服务不存在'))
      if (!key.trim()) return fail(err('invalid', 'API Key 不能为空'))
      searchKeys.set(spId, key.trim())
      sp.revision += 1
      sp.updatedAt = Date.now()
      return later({ ...sp, hasKey: true, isDefault: runtimePrefs.defaultSearchProviderId === sp.id }, 20)
    },
    searchProviderClearKey: (spId) => {
      const sp = searchProviders.find((item) => item.id === spId)
      if (!sp) return fail(err('notFound', '搜索服务不存在'))
      searchKeys.delete(spId)
      sp.revision += 1
      sp.updatedAt = Date.now()
      return later({ ...sp, hasKey: false, isDefault: runtimePrefs.defaultSearchProviderId === sp.id }, 20)
    },
    searchProviderTest: (spId) => {
      const sp = searchProviders.find((item) => item.id === spId)
      if (!sp) return fail(err('notFound', '搜索服务不存在'))
      const hasKey = searchKeys.has(spId)
      const status = hasKey ? 'ok' as const : 'authFailed' as const
      sp.lastTestAt = Date.now()
      sp.lastTestStatus = status
      sp.lastTestError = hasKey ? null : '缺少 API Key'
      const result: SearchProviderTestResult = {
        provider: { ...sp, hasKey, isDefault: runtimePrefs.defaultSearchProviderId === sp.id },
        status,
        durationMs: 140,
        message: hasKey ? '模拟连接成功（未调用真实付费接口）。' : '缺少 API Key，请先配置。',
      }
      return later(result, 140)
    },
    webSearchExecute: (providerId, expectedRevision, query, language, _timeRange, maxResults) => {
      if (runtimePrefs.webSearchMode === 'off') {
        return fail(err('invalid', '联网检索当前已关闭，请在设置中切换为「仅手动」或「允许模型请求」。'))
      }
      const chosenId = providerId || runtimePrefs.defaultSearchProviderId
      const sp = searchProviders.find((item) => item.id === chosenId)
      if (!sp) return fail(err('invalid', '尚未选择可用的联网检索服务商。'))
      if (expectedRevision !== null && sp.revision !== expectedRevision) {
        return fail(err('invalid', '搜索服务配置已变更，请重新确认后再检索。'))
      }
      if (!searchKeys.has(sp.id)) return fail(err('auth', `${sp.name} 缺少 API Key。`))
      if (!query.trim()) return fail(err('invalid', '请输入检索关键词。'))
      const now = Date.now()
      const limit = Math.min(maxResults ?? 5, 5)
      const sources = Array.from({ length: Math.min(2, limit) }, (_, i) => ({
        id: `S${i + 1}`,
        title: i === 0 ? `${query.trim()} · 行业概览（模拟）` : `${query.trim()} · 数据摘要（模拟）`,
        url: `https://example.org/${sp.kind}/result-${i + 1}`,
        snippet: `来自 ${sp.name} 的本地模拟检索摘要（第 ${i + 1} 条）：仅供交互验收，未发起真实网络请求。`,
        publishedAt: '2026-12-18',
        retrievedAt: now,
        providerId: sp.id,
        providerName: sp.name,
      }))
      const result: WebSearchResult = {
        provider: sp.kind,
        searchDepth: sp.kind === 'exa' ? 'auto' : sp.kind === 'brave' ? 'web' : 'basic',
        retrievedAt: now,
        sources,
        providerId: sp.id,
        providerName: sp.name,
        providerRevision: sp.revision,
        query: query.trim(),
        unsupportedFilters: sp.kind === 'exa' && language ? ['language'] : [],
      }
      return later(result, 180)
    },
    mcpServerList: () => later(mcpServers.map((server) => ({ ...server, tools: [...server.tools] })), 15),
    mcpServerSave: (input: McpServerInput) => {
      const serverId = input.id ?? id()
      const config = { ...input, id: serverId }
      const current = mcpServers.find((server) => server.config.id === serverId)
      const server: McpServerInfo = current
        ? { ...current, config, connected: false, protocolVersion: null, tools: [], statusMessage: '已断开；模拟配置已保存' }
        : { config, connected: false, protocolVersion: null, configuredCredentials: [], tools: [], statusMessage: '尚未建立连接' }
      if (current) mcpServers[mcpServers.indexOf(current)] = server
      else mcpServers.push(server)
      return later({ ...server }, 15)
    },
    mcpServerRemove: (serverId) => {
      const index = mcpServers.findIndex((server) => server.config.id === serverId)
      if (index >= 0) mcpServers.splice(index, 1)
      return later(undefined, 15)
    },
    mcpServerConnect: (serverId) => {
      const server = mcpServers.find((item) => item.config.id === serverId)
      if (!server) return fail(err('notFound', 'MCP server not found'))
      server.connected = true
      server.protocolVersion = '2025-11-25'
      server.statusMessage = '仅模拟连接，未启动外部进程'
      return later({ ...server }, 15)
    },
    mcpServerDisconnect: (serverId) => {
      const server = mcpServers.find((item) => item.config.id === serverId)
      if (!server) return fail(err('notFound', 'MCP server not found'))
      server.connected = false
      return later({ ...server }, 15)
    },
    mcpServerSetCredential: (serverId, name, secret) => {
      mcpCredentials.set(`${serverId}:${name}`, secret)
      const server = mcpServers.find((item) => item.config.id === serverId)
      if (server && !server.configuredCredentials.includes(name)) server.configuredCredentials.push(name)
      return later(undefined, 15)
    },
    mcpServerClearCredential: (serverId, name) => {
      mcpCredentials.delete(`${serverId}:${name}`)
      const server = mcpServers.find((item) => item.config.id === serverId)
      if (server) server.configuredCredentials = server.configuredCredentials.filter((item) => item !== name)
      return later(undefined, 15)
    },
    settingsGetAll: () => {
      const entries: SettingEntry[] = [...settings.entries()]
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([key, value]) => ({ key, value }))
      return later(entries, 15)
    },

    openExternalUrl: (url) => {
      window.open(url, '_blank', 'noopener,noreferrer')
      return later(undefined, 10)
    },

    codexLoginStart: (providerId) => {
      const loginId = id()
      const redirectUri = 'http://localhost:1455/auth/callback'
      const finish = () => {
        const entry = codexLogins.get(loginId)
        if (!entry || entry.state !== 'pending') return
        let target = providerId ? findProvider(providerId) : providers.find((p) => p.presetId === 'codex')
        if (!target) {
          target = {
            id: id(),
            presetId: 'codex',
            name: 'ChatGPT / Codex',
            protocol: 'openai-responses',
            baseUrl: 'https://chatgpt.com/backend-api/codex',
            authMode: 'codex-oauth',
            accountMeta: null,
            enabled: true,
            hasKey: true,
            createdAt: Date.now(),
          }
          providers.push(target)
        }
        target.authMode = 'codex-oauth'
        target.accountMeta = {
          email: 'dev@musecanvas.local',
          planType: 'plus',
          accountId: 'acct_mock_codex',
          expiresAt: Date.now() + 3600_000,
        }
        keys.set(target.id, 'mock-codex-token')
        entry.state = 'succeeded'
        entry.provider = { ...target, hasKey: true }
      }
      const timer = setTimeout(finish, 1200)
      codexLogins.set(loginId, { state: 'pending', provider: null, error: null, providerId: providerId ?? undefined, timer })
      const res: CodexAuthStart = {
        loginId,
        authUrl: `https://auth.openai.com/oauth/authorize?state=${loginId}`,
        redirectUri,
      }
      return later(res, 40)
    },
    codexLoginStatus: (loginId) => {
      const entry = codexLogins.get(loginId)
      if (!entry) return fail(err('notFound', '登录会话不存在'))
      return later({ state: entry.state, provider: entry.provider, error: entry.error }, 20)
    },
    codexLoginCompleteUrl: (loginId, callbackUrl) => {
      const entry = codexLogins.get(loginId)
      if (!entry) return fail(err('notFound', '登录会话不存在'))
      if (!callbackUrl.includes('code=')) return fail(err('invalid', '回调 URL 缺少 code 参数'))
      if (entry.timer) clearTimeout(entry.timer)
      let target = entry.providerId ? findProvider(entry.providerId) : providers.find((p) => p.presetId === 'codex')
      if (!target) {
        target = {
          id: id(),
          presetId: 'codex',
          name: 'ChatGPT / Codex',
          protocol: 'openai-responses',
          baseUrl: 'https://chatgpt.com/backend-api/codex',
          authMode: 'codex-oauth',
          accountMeta: null,
          enabled: true,
          hasKey: true,
          createdAt: Date.now(),
        }
        providers.push(target)
      }
      target.accountMeta = {
        email: 'dev@musecanvas.local',
        planType: 'plus',
        accountId: 'acct_mock_codex',
        expiresAt: Date.now() + 3600_000,
      }
      keys.set(target.id, 'mock-codex-token')
      entry.state = 'succeeded'
      entry.provider = { ...target, hasKey: true }
      return later(entry.provider, 40)
    },
    codexLoginCancel: (loginId) => {
      const entry = codexLogins.get(loginId)
      if (entry) {
        if (entry.timer) clearTimeout(entry.timer)
        entry.state = 'cancelled'
      }
      return later(undefined, 20)
    },
    codexLogout: (providerId) => {
      const p = findProvider(providerId)
      if (!p) return fail(err('notFound', '厂商不存在'))
      keys.delete(providerId)
      p.accountMeta = null
      p.hasKey = false
      return later({ ...p }, 30)
    },
  }

  if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('seed')) seed()

  function seed() {
    const now = Date.now()
    const p1: Provider = {
      id: id(), presetId: null, name: 'OpenAI', protocol: 'openai-chat', baseUrl: 'https://api.openai.com/v1',
      authMode: 'api-key', accountMeta: null, enabled: true, hasKey: true, createdAt: now,
    }
      const p2: Provider = {
      id: id(), presetId: 'anthropic', name: 'Anthropic', protocol: 'anthropic', baseUrl: 'https://api.anthropic.com/v1',
      authMode: 'api-key', accountMeta: null, enabled: true, hasKey: false, createdAt: now + 1,
    }
    const pCodex: Provider = {
      id: id(), presetId: 'openai-codex', name: 'ChatGPT Codex', protocol: 'openai-responses', baseUrl: 'https://chatgpt.com/backend-api/codex',
      authMode: 'codex-oauth',
      accountMeta: { email: 'demo@musecanvas.local', planType: 'plus', accountId: 'acct_demo', expiresAt: now + 3600_000 },
      enabled: true, hasKey: true, createdAt: now + 2,
    }
    providers.push(p1, p2, pCodex)
    keys.set(p1.id, 'sk-mock')
    keys.set(pCodex.id, 'mock-codex-token')
    const defaultCodexModels: RemoteModel[] = [
      { remoteId: 'gpt-5.4', name: 'GPT-5.4', contextTokens: 400000, maxInputTokens: 272000, maxOutputTokens: 128000, reasoningLevels: ['low', 'medium', 'high', 'xhigh'], isChatModel: true },
      { remoteId: 'gpt-5.1-codex-mini', name: 'GPT-5.1 Codex Mini', contextTokens: 200000, maxInputTokens: 160000, maxOutputTokens: 64000, reasoningLevels: ['low', 'high'], isChatModel: true },
    ]
    codexMeta.set(pCodex.id, defaultCodexModels)
    codexSync.set(pCodex.id, { lastSyncedAt: now, lastAttemptAt: now, source: 'remote', stale: false, lastError: null })
    models.push(
      { id: id(), providerId: p1.id, remoteId: 'gpt-4o', name: 'GPT-4o' },
      { id: id(), providerId: p1.id, remoteId: 'gpt-4o-mini', name: 'GPT-4o mini' },
      { id: id(), providerId: p2.id, remoteId: 'claude-sonnet-4-20250514', name: 'Claude Sonnet 4' },
      { id: id(), providerId: pCodex.id, remoteId: 'gpt-5.4', name: 'GPT-5.4' },
      { id: id(), providerId: pCodex.id, remoteId: 'gpt-5.1-codex-mini', name: 'GPT-5.1 Codex Mini' },
    )
    // Seed 3 search provider instances (Exa default, Tavily configured, Brave missing key)
    const mkSp = (kind: SearchProviderKind, name: string, key?: string, setDefault = false) => {
      const sp: SearchProviderInfo = {
        id: id(), kind, name, revision: 1, hasKey: Boolean(key), isDefault: setDefault,
        lastTestAt: key ? now - 60_000 : null,
        lastTestStatus: key ? 'ok' : null,
        lastTestError: null,
        createdAt: now,
        updatedAt: now,
      }
      searchProviders.push(sp)
      if (key) searchKeys.set(sp.id, key)
      if (setDefault) runtimePrefs.defaultSearchProviderId = sp.id
    }
    mkSp('exa', 'Exa · 工作', 'exa-mock-key', true)
    mkSp('tavily', 'Tavily · 日常', 'tvly-mock-key', false)
    mkSp('brave', 'Brave Search', undefined, false)
    runtimePrefs.webSearchMode = 'manual'
    runtimePrefs.webSearchEnabled = true
    runtimePrefs.toolsEnabled = true
    runtimePrefs.artifactEnabled = true
    runtimePrefs.allowedTools = [...ARTIFACT_TOOLS]
    const titles = ['产品发布计划', '周报润色', 'SQL 查询优化']
    titles.forEach((title, i) => {
      const c: Conversation = {
        id: id(),
        title,
        systemPromptMode: 'inherit',
        systemPromptOverride: null,
        contextBudgetTokens: null,
        preferredModelId: null,
        toolApprovalPolicy: 'ask',
        webSearchEnabled: true,
        archived: false,
        archivedAt: null,
        createdAt: now - (i + 1) * 3.6e6,
        updatedAt: now - (i + 1) * 3.6e6,
      }
      conversations.push(c)
      messages.push(
        {
          id: id(), conversationId: c.id, role: 'user', content: `帮我起草一份「${title}」的提纲。`, status: 'done',
          modelId: null, usage: null, error: null, toolCalls: [], createdAt: c.createdAt,
        },
        {
          id: id(), conversationId: c.id, role: 'assistant',
          content: `当然，以下是「${title}」的提纲：\n\n1. 背景与目标\n2. 关键里程碑\n3. 风险与应对\n\n需要我展开其中某一部分吗？`,
          status: 'done', modelId: models[0].id, usage: { inputTokens: 38, outputTokens: 64 }, error: null, toolCalls: [],
          createdAt: c.createdAt + 1,
        },
      )
    })
  }

  function createArtifactSync(
    conversationId: string,
    artifactType: ArtifactType,
    title: string,
    content: string,
    language: string | null,
    source: 'agent' | 'user',
    messageId: string | null,
    changeSummary: string | null,
  ): ArtifactDocument {
    const now = Date.now()
    const versionId = id()
    const document: ArtifactDocument = {
      id: id(),
      conversationId,
      type: artifactType,
      title,
      versionId,
      versionNumber: 1,
      parentVersionId: null,
      source,
      messageId,
      language,
      content,
      sha256: `mock-${content.length}`,
      changeSummary,
      revertedFromVersionId: null,
      createdAt: now,
    }
    artifacts.set(document.id, document)
    artifactVersions.set(versionId, document)
    artifactHistory.set(document.id, [{
      id: versionId,
      versionNumber: 1,
      parentId: null,
      source,
      messageId,
      language,
      title,
      changeSummary,
      revertedFromVersionId: null,
      sha256: document.sha256,
      createdAt: now,
    }])
    return document
  }

  function updateArtifactSync(
    artifactId: string,
    content: string,
    nextTitle: string,
    source: 'agent' | 'user',
    changeSummary: string | null,
    revertedFromVersionId: string | null,
    messageId: string | null,
  ): ArtifactDocument {
    const current = artifacts.get(artifactId)!
    const list = artifactHistory.get(artifactId) ?? []
    const versionNumber = list.length + 1
    const now = Date.now()
    const versionId = id()
    const document: ArtifactDocument = {
      ...current,
      title: nextTitle,
      versionId,
      versionNumber,
      parentVersionId: current.versionId,
      source,
      messageId,
      content,
      sha256: `mock-${content.length}`,
      changeSummary,
      revertedFromVersionId,
      createdAt: now,
    }
    artifacts.set(artifactId, document)
    artifactVersions.set(versionId, document)
    artifactHistory.set(artifactId, [...list, {
      id: versionId,
      versionNumber,
      parentId: current.versionId,
      source,
      messageId,
      language: document.language,
      title: nextTitle,
      changeSummary,
      revertedFromVersionId,
      sha256: document.sha256,
      createdAt: now,
    }])
    return document
  }

  type MockToolPlan =
    | {
        operation: 'create'
        artifactType: ArtifactType
        title: string
        content: string
        language: string | null
        changeSummary: string
        reply: string
      }
    | {
        operation: 'update'
        artifactId: string
        title: string
        content: string
        changeSummary: string
        reply: string
      }

  function planMockArtifactTool(
    conversationId: string,
    prompt: string,
    activeArtifact: ActiveArtifactContext | null,
  ): MockToolPlan | null {
    if (!runtimePrefs.toolsEnabled) return null
    const canCreate = runtimePrefs.allowedTools.includes('artifact.create')
    const canUpdate = runtimePrefs.allowedTools.includes('artifact.update')
    const convArtifacts = [...artifacts.values()].filter((a) => a.conversationId === conversationId)

    if (canUpdate && /柱状图/.test(prompt)) {
      const target = (activeArtifact ? convArtifacts.find((a) => a.id === activeArtifact.artifactId && a.type !== 'webapp') : null)
        ?? convArtifacts.find((a) => a.type === 'composition')
      if (target) {
        return {
          operation: 'update',
          artifactId: target.id,
          title: target.title,
          content: monthlyReportBarJson,
          changeSummary: '将收入趋势改为柱状图',
          reply: '已将「' + target.title + '」中的收入趋势折线图更新为柱状图，其他指标、渠道占比与表格保持不变。',
        }
      }
    }
    if (canCreate && /(月报|报告|仪表盘)/.test(prompt)) {
      return {
        operation: 'create',
        artifactType: 'composition',
        title: '六月月报',
        content: monthlyReportJson,
        language: null,
        changeSummary: '创建六月经营概览组合报告',
        reply: '已整理收入、订单、客单价指标以及收入趋势与渠道占比图表，生成「六月月报」（合成演示数据）。',
      }
    }
    if (canCreate && /(svg|信息图|架构图)/i.test(prompt)) {
      return {
        operation: 'create',
        artifactType: 'svg',
        title: 'MuseCanvas 架构信息图',
        content: mockSvgInfographic,
        language: 'svg',
        changeSummary: '创建本地矢量信息图',
        reply: '已生成带渐变与内部引用的 SVG 信息图「MuseCanvas 架构信息图」。',
      }
    }
    if (canCreate && /(图表|echarts|热力图|雷达|散点|堆叠)/i.test(prompt)) {
      const allCharts = JSON.parse(chartAllKindsRaw) as { kind: string; title?: string }[]
      const match = /热力图/.test(prompt) ? 'heatmap'
        : /雷达/.test(prompt) ? 'radar'
        : /散点/.test(prompt) ? 'scatter'
        : /堆叠/.test(prompt) ? 'stackedBar'
        : 'line'
      const picked = allCharts.find((item) => item.kind === match) ?? allCharts[0]
      return {
        operation: 'create',
        artifactType: 'chart',
        title: picked.title ?? '数据图表',
        content: JSON.stringify(picked, null, 2),
        language: 'json',
        changeSummary: `创建 ${picked.kind} 图表`,
        reply: `已生成独立 ECharts 图表「${picked.title ?? '数据图表'}」（合成演示数据）。`,
      }
    }
    if (canCreate && /(markdown|文档|规划摘要)/i.test(prompt)) {
      return {
        operation: 'create',
        artifactType: 'markdown',
        title: 'Q2 产品规划摘要',
        content: MOCK_MARKDOWN_REPORT,
        language: 'markdown',
        changeSummary: '创建 Markdown 规划文档',
        reply: '已整理并创建 Markdown 文档「Q2 产品规划摘要」。',
      }
    }
    return null
  }

  async function runMockArtifactTurn(
    msg: Message,
    requestId: string,
    plan: MockToolPlan,
    onEvent: (e: ChatEvent) => void,
  ) {
    const flag = { cancelled: false }
    inflight.set(requestId, flag)
    msg.status = 'streaming'
    const callId = id()
    const approvalId = id()
    const toolName = plan.operation === 'create' ? 'artifact.create' : 'artifact.update'

    await new Promise((r) => setTimeout(r, 80))
    if (flag.cancelled) {
      msg.status = 'cancelled'
      inflight.delete(requestId)
      onEvent({ type: 'done' })
      return
    }
    onEvent({
      type: 'toolStatus',
      callId,
      toolName,
      status: 'preparing',
      summary: '正在准备调用参数，稍后确认授权',
      sideEffectCommitted: false,
      outcomeUncertain: false,
      artifactId: null,
      artifactVersionId: null,
      artifactTitle: null,
      artifactType: null,
      artifactOperation: plan.operation,
    })
    await new Promise((r) => setTimeout(r, 120))
    if (flag.cancelled) {
      onEvent({
        type: 'toolStatus',
        callId,
        toolName,
        status: 'cancelled',
        summary: '已取消工具调用',
        sideEffectCommitted: false,
        outcomeUncertain: false,
        artifactId: null,
        artifactVersionId: null,
        artifactTitle: null,
        artifactType: null,
        artifactOperation: plan.operation,
      })
      msg.status = 'cancelled'
      inflight.delete(requestId)
      onEvent({ type: 'done' })
      return
    }
    onEvent({
      type: 'toolApprovalRequired',
      requestId,
      callId,
      approvalId,
      toolName,
      summary: plan.changeSummary,
      permission: plan.operation === 'create' ? '写入新本地作品' : '写入本地作品新版本',
      target: '当前会话本地作品',
      parameterNames: plan.operation === 'create' ? ['type', 'title', 'content'] : ['artifactId', 'baseVersionId', 'content', 'changeSummary'],
      outboundFields: [],
      resultDestination: '本地保存；仅向当前模型返回简短状态',
      headline: plan.operation === 'create'
        ? `创建作品《${plan.title}》？`
        : `更新《${plan.title}》并保留上一版？`,
      recipient: '仅保存在当前会话的本地工作区',
      outboundPreview: '不向外发送任何内容',
      costHint: plan.operation === 'update' ? '会新增一个历史版本，原有版本可随时恢复' : null,
      riskNote: null,
    })
    const decision = await new Promise<ToolApprovalDecision>((resolve) => {
      pendingApprovals.set(approvalId, resolve)
    })
    if (flag.cancelled) {
      msg.status = 'cancelled'
      inflight.delete(requestId)
      onEvent({ type: 'done' })
      return
    }
    if (decision === 'deny') {
      const rejectedSummary = {
        callId,
        toolName,
        status: 'rejected' as const,
        summary: '已拒绝执行',
        sideEffectCommitted: false,
        outcomeUncertain: false,
        artifactId: null,
        artifactVersionId: null,
        artifactTitle: null,
        artifactType: null,
        artifactOperation: plan.operation,
      }
      msg.toolCalls = [...msg.toolCalls.filter((c) => c.callId !== callId), rejectedSummary]
      onEvent({ type: 'toolStatus', ...rejectedSummary })
      msg.content = '已按你的选择取消创建或修改作品。需要的话可以告诉我具体调整方式。'
      onEvent({ type: 'delta', text: msg.content })
      msg.status = 'done'
      inflight.delete(requestId)
      onEvent({ type: 'done' })
      return
    }

    const runningSummary = {
      callId,
      toolName,
      status: 'running' as const,
      summary: plan.operation === 'create' ? '正在创建作品…' : '正在更新作品…',
      sideEffectCommitted: false,
      outcomeUncertain: false,
      artifactId: null,
      artifactVersionId: null,
      artifactTitle: plan.title,
      artifactType: plan.operation === 'create' ? plan.artifactType : null,
      artifactOperation: plan.operation,
    }
    msg.toolCalls = [...msg.toolCalls.filter((c) => c.callId !== callId), runningSummary]
    onEvent({ type: 'toolStatus', ...runningSummary })
    await new Promise((r) => setTimeout(r, 120))
    if (flag.cancelled) {
      msg.status = 'cancelled'
      inflight.delete(requestId)
      onEvent({ type: 'done' })
      return
    }

    const doc = plan.operation === 'create'
      ? createArtifactSync(msg.conversationId, plan.artifactType, plan.title, plan.content, plan.language, 'agent', msg.id, plan.changeSummary)
      : updateArtifactSync(plan.artifactId, plan.content, plan.title, 'agent', plan.changeSummary, null, msg.id)

    const completedSummary = {
      callId,
      toolName,
      status: 'completed' as const,
      summary: `${plan.operation === 'create' ? '已创建' : '已更新'}「${doc.title}」：${plan.changeSummary}`,
      sideEffectCommitted: true,
      outcomeUncertain: false,
      artifactId: doc.id,
      artifactVersionId: doc.versionId,
      artifactTitle: doc.title,
      artifactType: doc.type,
      artifactOperation: plan.operation,
    }
    msg.toolCalls = [...msg.toolCalls.filter((c) => c.callId !== callId), completedSummary]
    onEvent({ type: 'toolStatus', ...completedSummary })
    msg.content = plan.reply
    onEvent({ type: 'delta', text: msg.content })
    msg.usage = { inputTokens: 86, outputTokens: 142 }
    onEvent({ type: 'usage', ...msg.usage })
    msg.status = 'done'
    inflight.delete(requestId)
    onEvent({ type: 'done' })
  }

  // ---- Creation workflow dev-mock implementations (S1-S5)
  const mockProjects = new Map<string, Project>()
  const mockProjectInstructions = new Map<string, ProjectInstructionRevision[]>()
  const mockProposals = new Map<string, ArtifactEditProposal>()
  const mockRuns = new Map<string, ResearchRun>()
  const mockMessageSources = new Map<string, SourceBindingView[]>()
  const mockArtifactSources = new Map<string, SourceBindingView[]>()
  const mockProjectAssets = new Map<string, ProjectAssetBinding[]>()

  const extendedMock = {
    async artifactDiff(
      _conversationId: string,
      artifactId: string,
      fromVersionId: string,
      toVersionId: string,
    ): Promise<ArtifactDiff> {
      const fromDoc = await mock.artifactRead(artifactId, fromVersionId)
      const toDoc = await mock.artifactRead(artifactId, toVersionId)
      if (fromDoc.type === 'webapp' || toDoc.type === 'webapp') throw err('invalid', '网页产物不支持全文差异编辑，请浏览对应版本的只读文件')
      const fromLines = fromDoc.content.split(/\r?\n/)
      const toLines = toDoc.content.split(/\r?\n/)
      const maxLen = Math.max(fromLines.length, toLines.length)
      const lines: ArtifactDiff['lines'] = []
      for (let i = 0; i < maxLen; i += 1) {
        const a = fromLines[i]
        const b = toLines[i]
        if (a === b && a !== undefined) {
          lines.push({ kind: 'context', fromLine: i + 1, toLine: i + 1, text: a })
        } else {
          if (a !== undefined) lines.push({ kind: 'removed', fromLine: i + 1, toLine: null, text: a })
          if (b !== undefined) lines.push({ kind: 'added', fromLine: null, toLine: i + 1, text: b })
        }
      }
      const nodes: ArtifactDiff['nodes'] = []
      if (toDoc.type === 'composition') {
        const collectNodes = (node: unknown, map: Map<string, { type: string; json: string }>) => {
          if (!node || typeof node !== 'object') return
          const rec = node as Record<string, unknown>
          if (typeof rec.id === 'string' && typeof rec.type === 'string') {
            map.set(rec.id, { type: rec.type, json: JSON.stringify(rec) })
          }
          if (Array.isArray(rec.children)) {
            for (const child of rec.children) collectNodes(child, map)
          }
        }
        try {
          const fromParsed = JSON.parse(fromDoc.content) as { root?: unknown }
          const toParsed = JSON.parse(toDoc.content) as { root?: unknown }
          const fromMap = new Map<string, { type: string; json: string }>()
          const toMap = new Map<string, { type: string; json: string }>()
          collectNodes(fromParsed.root, fromMap)
          collectNodes(toParsed.root, toMap)
          const allIds = new Set([...fromMap.keys(), ...toMap.keys()])
          for (const nodeId of allIds) {
            const a = fromMap.get(nodeId)
            const b = toMap.get(nodeId)
            if (a && !b) {
              nodes.push({ nodeId, nodeType: a.type, kind: 'removed', beforeJson: a.json, afterJson: null })
            } else if (!a && b) {
              nodes.push({ nodeId, nodeType: b.type, kind: 'added', beforeJson: null, afterJson: b.json })
            } else if (a && b) {
              nodes.push({
                nodeId,
                nodeType: b.type,
                kind: a.json === b.json ? 'unchanged' : 'modified',
                beforeJson: a.json,
                afterJson: b.json,
              })
            }
          }
        } catch {
          /* leave nodes empty when invalid JSON */
        }
      }
      return later({
        artifactId,
        artifactType: toDoc.type,
        fromVersionId,
        fromVersionNumber: fromDoc.versionNumber,
        toVersionId,
        toVersionNumber: toDoc.versionNumber,
        fromTitle: fromDoc.title,
        toTitle: toDoc.title,
        lines,
        nodes,
        identical: fromDoc.content === toDoc.content && fromDoc.title === toDoc.title,
        fromContent: fromDoc.content,
        toContent: toDoc.content,
      })
    },
    async artifactLocateTarget(
      _conversationId: string,
      artifactId: string,
      versionId: string,
      target: ArtifactEditTarget,
    ): Promise<ArtifactTargetResolved> {
      const doc = await mock.artifactRead(artifactId, versionId)
      return later({
        artifactId,
        versionId,
        target,
        originalFragment: target.previewText ?? doc.content.slice(0, 200),
        originalHash: `mock-sha-${doc.versionId}`,
        startLine: target.startLine ?? 1,
        endLine: target.endLine ?? 1,
        byteStart: 0,
        byteEnd: Math.min(doc.content.length, 200),
      })
    },
    async artifactProposalList(conversationId: string, artifactId: string | null = null): Promise<ArtifactEditProposal[]> {
      return later(
        [...mockProposals.values()].filter(
          (p) => p.conversationId === conversationId && (!artifactId || p.artifactId === artifactId),
        ),
      )
    },
    async artifactProposalCreate(input: ArtifactEditProposalCreateInput): Promise<ArtifactEditProposal> {
      const proposal: ArtifactEditProposal = {
        id: id(),
        conversationId: input.conversationId,
        artifactId: input.artifactId,
        baseVersionId: input.baseVersionId,
        target: input.target,
        originalHash: `mock-sha-${input.baseVersionId}`,
        originalFragment: input.target.previewText ?? '',
        proposedFragment: input.proposedFragment,
        proposedTitle: input.proposedTitle ?? null,
        changeSummary: input.changeSummary ?? '局部修改提案',
        requestId: input.requestId ?? null,
        callId: input.callId ?? null,
        status: 'pending',
        resultVersionId: null,
        createdAt: Date.now(),
        resolvedAt: null,
      }
      mockProposals.set(proposal.id, proposal)
      return later(proposal)
    },
    async artifactProposalApply(_conversationId: string, proposalId: string): Promise<ArtifactDocument> {
      const p = mockProposals.get(proposalId)
      if (!p) throw err('notFound', '提案不存在')
      const doc = await mock.artifactRead(p.artifactId)
      const nextContent = p.originalFragment && doc.content.includes(p.originalFragment)
        ? doc.content.replace(p.originalFragment, p.proposedFragment)
        : p.proposedFragment
      const updated = await mock.artifactUpdate(p.artifactId, p.baseVersionId, nextContent, p.proposedTitle, p.changeSummary)
      mockProposals.set(proposalId, { ...p, status: 'applied', resultVersionId: updated.versionId, resolvedAt: Date.now() })
      return updated
    },
    async artifactProposalReject(_conversationId: string, proposalId: string): Promise<ArtifactEditProposal> {
      const p = mockProposals.get(proposalId)
      if (!p) throw err('notFound', '提案不存在')
      const updated: ArtifactEditProposal = { ...p, status: 'rejected', resolvedAt: Date.now() }
      mockProposals.set(proposalId, updated)
      return later(updated)
    },
    async artifactExport(input: ArtifactExportInput): Promise<ArtifactExportResult> {
      if (artifacts.get(input.artifactId)?.type === 'webapp') throw err('invalid', '网页产物请使用可运行站点 ZIP 导出入口')
      return later({
        path: input.targetPath,
        bytesWritten: 0,
        sha256: 'mock-export-sha256',
        mode: input.mode,
        sidecarPath: input.sourcesFormat && input.sourcesFormat !== 'none' ? `${input.targetPath}.sources` : null,
        warnings: ['浏览器预览模式仅模拟导出，不会写入本地磁盘。'],
      })
    },
    async artifactExportPng(input: ArtifactExportInput): Promise<ArtifactExportResult> {
      return extendedMock.artifactExport({ ...input, mode: 'png' })
    },
    async artifactExportPdf(input: ArtifactExportInput): Promise<ArtifactExportResult> {
      return extendedMock.artifactExport({ ...input, mode: 'pdf' })
    },
    async artifactPreviewRegister(html: string): Promise<ArtifactPreviewRegistration> {
      // Browser preview has no custom protocol; the caller falls back to srcDoc.
      const id = `mock-preview-${html.length}`
      return later({ id, url: `musecanvas-artifact://localhost/${id}` })
    },
    async artifactPreviewRelease(_id: string): Promise<void> {
      return later(undefined, 0)
    },
    async artifactPickExportPath(
      _defaultFileName: string | null = null,
      _extension: string | null = null,
    ): Promise<ArtifactExportPathSelection | null> {
      throw err('internal', '系统文件选择器仅在桌面端可用')
    },
    async attachmentImport(_paths: string[], _jobId: string | null = null, _confirmed: boolean | null = null): Promise<AssetImportResult> {
      return later({ assets: [], rejected: [{ name: 'mock', reason: '浏览器预览模式不支持本地路径导入' }] })
    },
    async attachmentImportBytes(_items: AttachmentBytesInput[], _jobId: string | null = null): Promise<AssetImportResult> {
      return later({ assets: [], rejected: [] })
    },
    async attachmentCancelParse(_jobId: string): Promise<boolean> {
      return later(true)
    },
    async attachmentPreview(_assetId: string): Promise<AssetPreview> {
      throw err('notFound', '预览附件在浏览器模拟模式下不可用')
    },
    async attachmentExtractSlice(_assetId: string, _slice: AssetSliceSelector): Promise<AssetSliceContent> {
      throw err('notFound', '提取附件切片在浏览器模拟模式下不可用')
    },
    async attachmentBuildSendPreview(target: VisionTarget, _slices: SendPreviewSliceInput[], budgetChars: number | null = null): Promise<AssetSendPreview> {
      return later({
        modelId: target.remoteModelId,
        modelVisionState: target.capabilityVision ?? 'unknown',
        slices: [],
        totalBytes: 0,
        estimatedTokens: 0,
        budgetLimitTokens: Math.floor((budgetChars ?? 32000) / 4),
        overBudget: false,
        warnings: [],
        blockedReason: null,
      })
    },
    async attachmentListProject(projectId: string): Promise<ProjectAssetBinding[]> {
      return later(mockProjectAssets.get(projectId) ?? [])
    },
    async attachmentAttachProject(
      _projectId: string,
      _assetId: string,
      _displayName: string | null = null,
      _selectedSlice: AssetSliceSelector | null = null,
      _selectedForContext: boolean | null = null,
    ): Promise<ProjectAssetBinding> {
      throw err('notFound', '模拟模式暂无可绑定的本地附件')
    },
    async attachmentDetachProject(_projectId: string, assetId: string): Promise<AssetReferenceImpact> {
      return later({ assetId, messageRefCount: 0, projectRefCount: 0, sourceSnapshotCount: 0, totalRefs: 0, canDeleteFile: true })
    },
    async attachmentReferenceImpact(assetId: string): Promise<AssetReferenceImpact> {
      return later({ assetId, messageRefCount: 0, projectRefCount: 0, sourceSnapshotCount: 0, totalRefs: 0, canDeleteFile: true })
    },
    async attachmentDeleteIfUnreferenced(_assetId: string): Promise<boolean> {
      return later(false)
    },
    async attachmentRenderPdfPageImage(_assetId: string, _page: number): Promise<number[]> {
      throw err('invalid', '浏览器模拟模式不支持渲染 PDF 页面')
    },
    async attachmentBuildCitation(
      _assetId: string,
      _locator: AttachmentLocator,
      _snippet: string,
      _localLabel: string,
      _warnings: string[] | null = null,
    ): Promise<AssetCitation> {
      throw err('notFound', '模拟模式暂无本地附件')
    },
    async projectList(includeArchived: boolean | null = null): Promise<ProjectSummary[]> {
      return later(
        [...mockProjects.values()]
          .filter((p) => includeArchived || !p.archived)
          .map((project) => ({
            project,
            conversationCount: conversations.filter((c) => c.projectId === project.id).length,
            artifactCount: [...artifacts.values()].filter(
              (a) => conversations.find((c) => c.id === a.conversationId)?.projectId === project.id,
            ).length,
            assetCount: (mockProjectAssets.get(project.id) ?? []).length,
          })),
      )
    },
    async projectGet(projectId: string): Promise<ProjectDetail> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      const hist = mockProjectInstructions.get(projectId) ?? []
      return later({
        project,
        currentInstructions: hist[0] ?? null,
        instructionHistory: hist,
        conversations: conversations.filter((c) => c.projectId === projectId),
        artifacts: [...artifacts.values()]
          .filter((a) => conversations.find((c) => c.id === a.conversationId)?.projectId === projectId)
          .map((a) => {
            const conv = conversations.find((c) => c.id === a.conversationId)
            return {
              artifactId: a.id,
              conversationId: a.conversationId,
              conversationTitle: conv?.title ?? '未命名会话',
              projectId,
              projectName: project.name,
              type: a.type,
              title: a.title,
              currentVersionId: a.versionId,
              versionCount: (artifactHistory.get(a.id) ?? []).length,
              updatedAt: a.createdAt,
              copiedFromArtifactId: null,
              copiedFromVersionId: null,
            }
          }),
        assets: mockProjectAssets.get(projectId) ?? [],
      })
    },
    async projectCreate(
      name: string,
      description: string | null = null,
      initialInstructions: string | null = null,
      icon: string | null = null,
    ): Promise<Project> {
      const now = Date.now()
      const project: Project = {
        id: id(),
        name,
        description: description ?? '',
        icon: icon?.trim() || 'folder',
        archived: false,
        currentInstructionRevisionId: null,
        currentInstructionRevision: null,
        styleOverride: null,
        createdAt: now,
        updatedAt: now,
      }
      if (initialInstructions && initialInstructions.trim()) {
        const rev: ProjectInstructionRevision = {
          id: id(),
          projectId: project.id,
          revision: 1,
          content: initialInstructions,
          createdAt: now,
        }
        mockProjectInstructions.set(project.id, [rev])
        project.currentInstructionRevisionId = rev.id
        project.currentInstructionRevision = 1
      }
      mockProjects.set(project.id, project)
      return later(project)
    },
    async projectUpdateIcon(projectId: string, icon: string): Promise<Project> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      const updated = { ...project, icon: icon.trim() || 'folder', updatedAt: Date.now() }
      mockProjects.set(projectId, updated)
      return later(updated)
    },
    async projectRename(projectId: string, name: string): Promise<Project> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      const updated = { ...project, name, updatedAt: Date.now() }
      mockProjects.set(projectId, updated)
      return later(updated)
    },
    async projectUpdateDescription(projectId: string, description: string): Promise<Project> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      const updated = { ...project, description, updatedAt: Date.now() }
      mockProjects.set(projectId, updated)
      return later(updated)
    },
    async projectSetArchived(projectId: string, archived: boolean): Promise<Project> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      const updated = { ...project, archived, updatedAt: Date.now() }
      mockProjects.set(projectId, updated)
      return later(updated)
    },
    async projectUpdateStyleOverride(
      projectId: string,
      styleOverride: ProjectStyleOverride | null,
    ): Promise<Project> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      let nextOverride = styleOverride ? structuredClone(styleOverride) : null
      if (nextOverride?.mode === 'pack' && nextOverride.packId.startsWith('custom:')) {
        const customId = nextOverride.packId.slice('custom:'.length)
        const pack = stylePacks.find((p) => p.id === customId)
        if (!pack) throw err('notFound', '自定义风格包不存在')
        nextOverride = { mode: 'pack', packId: nextOverride.packId, snapshot: structuredClone(pack.config) as StyleConfig }
      }
      const updated = { ...project, styleOverride: nextOverride, updatedAt: Date.now() }
      mockProjects.set(projectId, updated)
      return later(updated)
    },
    async projectDeleteImpact(projectId: string): Promise<ProjectDeleteImpact> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      return later({ projectId, name: project.name, conversationCount: 0, artifactCount: 0, assetCount: (mockProjectAssets.get(projectId) ?? []).length })
    },
    async projectDelete(projectId: string): Promise<ProjectDeleteResult> {
      mockProjects.delete(projectId)
      return later({ deletedProjectId: projectId, unassignedConversations: 0 })
    },
    async projectUpdateInstructions(projectId: string, content: string): Promise<ProjectInstructionRevision> {
      const project = mockProjects.get(projectId)
      if (!project) throw err('notFound', '项目不存在')
      const prev = mockProjectInstructions.get(projectId) ?? []
      const rev: ProjectInstructionRevision = {
        id: id(),
        projectId,
        revision: (prev[0]?.revision ?? 0) + 1,
        content,
        createdAt: Date.now(),
      }
      mockProjectInstructions.set(projectId, [rev, ...prev])
      mockProjects.set(projectId, { ...project, currentInstructionRevisionId: rev.id, currentInstructionRevision: rev.revision, updatedAt: Date.now() })
      return later(rev)
    },
    async projectListInstructionRevisions(projectId: string): Promise<ProjectInstructionRevision[]> {
      return later(mockProjectInstructions.get(projectId) ?? [])
    },
    async projectMoveConversation(conversationId: string, projectId: string | null): Promise<Conversation> {
      const list = await mock.conversationList()
      const conv = list.find((c) => c.id === conversationId)
      if (!conv) throw err('notFound', '会话不存在')
      return later({ ...conv, projectId })
    },
    async projectListAssets(projectId: string): Promise<ProjectAssetBinding[]> {
      return later(mockProjectAssets.get(projectId) ?? [])
    },
    async projectAttachAsset(
      projectId: string,
      assetId: string,
      displayName: string | null = null,
      selectedSlice: AssetSliceSelector | null = null,
      selectedForContext: boolean | null = null,
    ): Promise<ProjectAssetBinding> {
      return extendedMock.attachmentAttachProject(projectId, assetId, displayName, selectedSlice, selectedForContext)
    },
    async projectDetachAsset(projectId: string, assetId: string): Promise<number> {
      await extendedMock.attachmentDetachProject(projectId, assetId)
      return later(0)
    },
    async projectSetAssetSelected(
      _projectId: string,
      _assetId: string,
      _selectedForContext: boolean,
      _selectedSlice: AssetSliceSelector | null = null,
    ): Promise<ProjectAssetBinding> {
      throw err('notFound', '模拟模式暂无本地附件')
    },
    async librarySearchCapability(): Promise<LocalSearchCapability> {
      return later({ mode: 'likeFallback', fts5Available: false, trigramAvailable: false, note: '浏览器模拟模式' })
    },
    async librarySearch(query: LocalSearchQuery): Promise<LocalSearchResult> {
      const qRaw = query.query.trim().toLowerCase()
      const terms = qRaw ? qRaw.split(/\s+/).filter(Boolean) : []
      const hits: LocalSearchResult['hits'] = []
      const convById = new Map(conversations.map((c) => [c.id, c]))
      const projNameById = new Map([...mockProjects.values()].map((p) => [p.id, p.name]))

      const matchesScope = (convId: string, projId: string | null) => {
        if (query.scope === 'conversation') return convId === query.conversationId
        if (query.scope === 'project') return projId !== null && projId === query.projectId
        return true
      }
      const matchesTime = (ts: number) => {
        if (query.fromMs != null && ts < query.fromMs) return false
        if (query.toMs != null && ts > query.toMs) return false
        return true
      }
      const matchesTerms = (text: string) => {
        if (terms.length === 0) return true
        const lower = text.toLowerCase()
        return terms.every((t) => lower.includes(t))
      }

      if (query.entityKind !== 'artifact' && !query.artifactType) {
        for (const msg of messages) {
          const conv = convById.get(msg.conversationId)
          if (!conv) continue
          const projId = conv.projectId ?? null
          if (!matchesScope(conv.id, projId) || !matchesTime(msg.createdAt)) continue
          if (!matchesTerms(`${conv.title} ${msg.content}`)) continue
          hits.push({
            docId: `msg:${msg.id}`,
            entityKind: 'message',
            entityId: msg.id,
            conversationId: conv.id,
            conversationTitle: conv.title,
            projectId: projId,
            projectName: projId ? (projNameById.get(projId) ?? null) : null,
            versionId: null,
            versionNumber: null,
            isCurrentVersion: true,
            artifactType: null,
            title: conv.title,
            snippet: msg.content.slice(0, 140),
            timestamp: msg.createdAt,
          })
        }
      }

      if (query.entityKind !== 'message') {
        for (const art of artifacts.values()) {
          const conv = convById.get(art.conversationId)
          if (!conv) continue
          const projId = conv.projectId ?? null
          if (!matchesScope(conv.id, projId)) continue
          if (query.artifactType && art.type !== query.artifactType) continue
          const history = artifactHistory.get(art.id) ?? []
          const candidates = query.includeHistoricalVersions
            ? history.map((v) => artifactVersions.get(v.id)).filter((d): d is ArtifactDocument => Boolean(d))
            : [art]
          for (const doc of candidates) {
            if (!matchesTime(doc.createdAt)) continue
            if (!matchesTerms(`${doc.title} ${doc.content}`)) continue
            let snippet = doc.content.replace(/\s+/g, ' ').slice(0, 140)
            if (doc.type === 'composition' || doc.type === 'chart') {
              const parts: string[] = []
              const walk = (v: unknown) => {
                if (parts.length >= 6 || !v || typeof v !== 'object') return
                if (Array.isArray(v)) {
                  for (const item of v) walk(item)
                  return
                }
                const obj = v as Record<string, unknown>
                for (const key of ['title', 'subtitle', 'label', 'text']) {
                  if (typeof obj[key] === 'string' && (obj[key] as string).trim()) {
                    const s = (obj[key] as string).trim()
                    if (!parts.includes(s)) parts.push(s)
                  }
                }
                for (const child of Object.values(obj)) {
                  if (child && typeof child === 'object') walk(child)
                }
              }
              try {
                walk(JSON.parse(doc.content))
                if (parts.length > 0) snippet = parts.join(' · ').slice(0, 140)
              } catch {
                /* keep raw snippet */
              }
            }
            hits.push({
              docId: `art:${doc.id}:${doc.versionId}`,
              entityKind: 'artifact',
              entityId: doc.id,
              conversationId: conv.id,
              conversationTitle: conv.title,
              projectId: projId,
              projectName: projId ? (projNameById.get(projId) ?? null) : null,
              versionId: doc.versionId,
              versionNumber: doc.versionNumber,
              isCurrentVersion: doc.versionId === art.versionId,
              artifactType: doc.type,
              title: doc.title,
              snippet,
              timestamp: doc.createdAt,
            })
          }
        }
      }

      hits.sort((a, b) => b.timestamp - a.timestamp)
      const offset = query.offset ?? 0
      const limit = query.limit ?? 30
      const paged = hits.slice(offset, offset + limit)
      return later({
        mode: 'likeFallback',
        hits: paged,
        totalApprox: hits.length,
        hasMore: offset + paged.length < hits.length,
        durationMs: 2,
        cancelled: false,
      })
    },
    async librarySearchCancel(_searchId: string): Promise<boolean> {
      return later(true)
    },
    async librarySearchRebuild(_searchId: string | null = null): Promise<LocalSearchRebuildResult> {
      return later({ indexedMessages: messages.length, indexedArtifacts: artifacts.size, durationMs: 8, mode: 'likeFallback' })
    },
    async libraryListArtifacts(query: LibraryListQuery): Promise<LibraryListResult> {
      const qRaw = (query.query ?? '').trim().toLowerCase()
      const convById = new Map(conversations.map((c) => [c.id, c]))
      const projNameById = new Map([...mockProjects.values()].map((p) => [p.id, p.name]))
      const items = [...artifacts.values()]
        .map((art) => {
          const conv = convById.get(art.conversationId)
          const projId = conv?.projectId ?? null
          const versions = artifactHistory.get(art.id) ?? []
          return {
            art,
            conv,
            projId,
            item: {
              artifactId: art.id,
              conversationId: art.conversationId,
              conversationTitle: conv?.title ?? '未命名会话',
              projectId: projId,
              projectName: projId ? (projNameById.get(projId) ?? null) : null,
              type: art.type,
              title: art.title,
              currentVersionId: art.versionId,
              versionCount: versions.length,
              updatedAt: art.createdAt,
              copiedFromArtifactId: null,
              copiedFromVersionId: null,
            },
          }
        })
        .filter(({ art, conv, projId }) => {
          if (!conv) return false
          if (query.scope === 'conversation' && conv.id !== query.conversationId) return false
          if (query.scope === 'project' && (!projId || projId !== query.projectId)) return false
          if (query.artifactType && art.type !== query.artifactType) return false
          if (query.fromMs != null && art.createdAt < query.fromMs) return false
          if (query.toMs != null && art.createdAt > query.toMs) return false
          if (qRaw && !`${art.title} ${art.content}`.toLowerCase().includes(qRaw)) return false
          return true
        })
        .sort((a, b) => b.item.updatedAt - a.item.updatedAt)
        .map((x) => x.item)
      const offset = query.offset ?? 0
      const limit = query.limit ?? 40
      const paged = items.slice(offset, offset + limit)
      return later({ items: paged, total: items.length, hasMore: offset + paged.length < items.length })
    },
    async libraryCopyArtifact(
      sourceArtifactId: string,
      sourceVersionId: string | null,
      targetConversationId: string,
    ): Promise<ArtifactCopyResult> {
      const src = await mock.artifactRead(sourceArtifactId, sourceVersionId)
      const created = await mock.artifactCreate(targetConversationId, src.type, src.title, src.content, src.language)
      return later({
        artifact: created,
        copiedFromArtifactId: sourceArtifactId,
        copiedFromVersionId: src.versionId,
        copiedFromConversationId: src.conversationId,
      })
    },
    async searchProviderTestPreview(providerId: string): Promise<SearchProviderTestPreview> {
      const list = await mock.searchProviderList()
      const sp = list.find((s) => s.id === providerId)
      if (!sp) throw err('notFound', '搜索服务不存在')
      return later({
        providerId: sp.id,
        providerName: sp.name,
        kind: sp.kind,
        endpoint: sp.kind === 'exa' ? 'https://api.exa.ai/search' : sp.kind === 'brave' ? 'https://api.search.brave.com/res/v1/web/search' : 'https://api.tavily.com/search',
        testQuery: 'MuseCanvas',
        potentialCostNote: '可能消耗 1 次搜索额度（按你的服务商计费）',
      })
    },
    async webSearchCancel(_searchId: string): Promise<void> {
      return later(undefined)
    },
    async fetchOverviewGet(): Promise<FetchOverview> {
      return later(mockBuildFetchOverview())
    },
    async fetchPipelineUpdate(config: FetchPipelineConfig): Promise<FetchOverview> {
      fetchPipeline = { ...config, steps: [...config.steps] }
      return later(mockBuildFetchOverview())
    },
    async fetchProviderCreate(input: FetchProviderCreateInput): Promise<FetchProviderInfo> {
      const now = Date.now()
      const hasKey = Boolean(input.apiKey?.trim())
      const rec: FetchProviderInfo = {
        id: id(),
        kind: input.kind,
        name: input.name.trim() || input.kind,
        baseUrl: input.baseUrl?.trim() || null,
        accountId: input.accountId?.trim() || null,
        authOptional: Boolean(input.authOptional),
        revision: 1,
        hasKey,
        costTier: mockFetchCostTier(input.kind, input.baseUrl?.trim() || null, Boolean(input.authOptional), hasKey),
        lastTestAt: null,
        lastTestStatus: null,
        lastTestError: null,
        createdAt: now,
        updatedAt: now,
      }
      fetchProviders.push(rec)
      if (input.apiKey?.trim()) fetchKeys.set(rec.id, input.apiKey.trim())
      if (input.addToPipeline !== false) {
        fetchPipeline.steps.push({
          id: `fetch-${rec.id}`,
          target: { kind: 'fetchProvider', fetchProviderId: rec.id },
          enabled: true,
        })
      }
      return later(rec)
    },
    async fetchProviderUpdate(input: FetchProviderUpdateInput): Promise<FetchProviderInfo> {
      const idx = fetchProviders.findIndex((f) => f.id === input.id)
      if (idx < 0) throw err('notFound', '抓取服务不存在')
      const cur = fetchProviders[idx]
      const baseUrl = input.clearBaseUrl ? null : (input.baseUrl !== undefined ? input.baseUrl : cur.baseUrl)
      const accountId = input.clearAccountId ? null : (input.accountId !== undefined ? input.accountId : cur.accountId)
      const authOptional = input.authOptional ?? cur.authOptional
      const next: FetchProviderInfo = {
        ...cur,
        name: input.name?.trim() || cur.name,
        baseUrl,
        accountId,
        authOptional,
        costTier: mockFetchCostTier(cur.kind, baseUrl, authOptional, cur.hasKey),
        revision: cur.revision + 1,
        updatedAt: Date.now(),
      }
      fetchProviders[idx] = next
      return later(next)
    },
    async fetchProviderSetKey(providerId: string, key: string): Promise<FetchProviderInfo> {
      const idx = fetchProviders.findIndex((f) => f.id === providerId)
      if (idx < 0) throw err('notFound', '抓取服务不存在')
      fetchKeys.set(providerId, key.trim())
      const cur = fetchProviders[idx]
      const next: FetchProviderInfo = {
        ...cur,
        hasKey: true,
        costTier: mockFetchCostTier(cur.kind, cur.baseUrl, cur.authOptional, true),
        revision: cur.revision + 1,
        updatedAt: Date.now(),
      }
      fetchProviders[idx] = next
      return later(next)
    },
    async fetchProviderClearKey(providerId: string): Promise<FetchProviderInfo> {
      const idx = fetchProviders.findIndex((f) => f.id === providerId)
      if (idx < 0) throw err('notFound', '抓取服务不存在')
      fetchKeys.delete(providerId)
      const cur = fetchProviders[idx]
      const next: FetchProviderInfo = {
        ...cur,
        hasKey: false,
        costTier: mockFetchCostTier(cur.kind, cur.baseUrl, cur.authOptional, false),
        revision: cur.revision + 1,
        updatedAt: Date.now(),
      }
      fetchProviders[idx] = next
      return later(next)
    },
    async fetchProviderDelete(providerId: string): Promise<void> {
      const idx = fetchProviders.findIndex((f) => f.id === providerId)
      if (idx >= 0) fetchProviders.splice(idx, 1)
      fetchKeys.delete(providerId)
      fetchPipeline.steps = fetchPipeline.steps.filter(
        (s) => !(s.target.kind === 'fetchProvider' && s.target.fetchProviderId === providerId),
      )
      return later(undefined)
    },
    async fetchProviderTestPreview(providerId: string): Promise<FetchProviderTestPreview> {
      const fp = fetchProviders.find((f) => f.id === providerId)
      if (!fp) throw err('notFound', '抓取服务不存在')
      return later({
        providerName: fp.name,
        kind: fp.kind,
        costTier: fp.costTier,
        endpoint: fp.baseUrl ?? `https://api.${fp.kind}.example`,
        testUrl: 'https://example.com',
        potentialCostNote: '将发送 1 次模拟测试请求（开发预览模式）。',
      })
    },
    async fetchProviderTest(providerId: string): Promise<FetchProviderTestResult> {
      const idx = fetchProviders.findIndex((f) => f.id === providerId)
      if (idx < 0) throw err('notFound', '抓取服务不存在')
      const cur = fetchProviders[idx]
      const ok = cur.hasKey || cur.authOptional
      const next: FetchProviderInfo = {
        ...cur,
        lastTestAt: Date.now(),
        lastTestStatus: ok ? 'ok' : 'authFailed',
        lastTestError: ok ? null : '缺少 API Key',
        updatedAt: Date.now(),
      }
      fetchProviders[idx] = next
      return later({
        provider: next,
        status: ok ? 'ok' : 'authFailed',
        durationMs: 120,
        message: ok ? '连接成功，提取正文约 320 字符。' : '缺少 API Key，请先配置。',
        title: ok ? 'Example Domain' : null,
        excerptChars: ok ? 320 : 0,
      })
    },
    async fetchReusedTestPreview(target: FetchStepTarget): Promise<FetchProviderTestPreview> {
      const kind: FetchProviderKind =
        target.kind === 'reusedModelProvider' || target.kind === 'reusedSearchProvider'
          ? target.adapterKind
          : 'tavily'
      return later({
        providerName: kind,
        kind,
        costTier: 'reusedQuota',
        endpoint: `https://api.${kind}.example`,
        testUrl: 'https://example.com',
        potentialCostNote: '将复用已有服务商凭据发送 1 次抓取测试请求。',
      })
    },
    async fetchReusedTest(_target: FetchStepTarget): Promise<FetchProviderTestResult> {
      return later({
        provider: null,
        status: 'ok',
        durationMs: 110,
        message: '复用连接成功，提取正文约 280 字符。',
        title: 'Example Domain',
        excerptChars: 280,
      })
    },
    async researchRunCreate(
      conversationId: string,
      goal: string,
      subquestions: string[] | null = null,
      expectedOutput: string | null = null,
      providerId: string | null = null,
      budgetLimit: number | null = null,
      requestId: string | null = null,
    ): Promise<ResearchRun> {
      const now = Date.now()
      const run: ResearchRun = {
        id: id(),
        conversationId,
        requestId,
        goal,
        subquestions: subquestions ?? [],
        expectedOutput,
        mode: 'research',
        allowedProviderId: providerId,
        allowedProviderName: null,
        allowedProviderKind: null,
        allowedProviderRevision: null,
        stage: 'draft',
        budgetLimit: budgetLimit ?? 2,
        budgetUsed: 0,
        turnCap: 2,
        currentTurn: 0,
        reconfirmRequired: false,
        errorKind: null,
        errorMessage: null,
        createdAt: now,
        updatedAt: now,
      }
      mockRuns.set(run.id, run)
      return later(run)
    },
    async researchRunGet(runId: string): Promise<ResearchRunDetail> {
      const run = mockRuns.get(runId)
      if (!run) throw err('notFound', '研究任务不存在')
      return later({ run, batches: [], sources: [] })
    },
    async researchRunList(conversationId: string): Promise<ResearchRun[]> {
      return later([...mockRuns.values()].filter((r) => r.conversationId === conversationId))
    },
    async researchRunConfirm(runId: string, budgetLimit: number | null = null): Promise<ResearchRun> {
      const run = mockRuns.get(runId)
      if (!run) throw err('notFound', '研究任务不存在')
      const next: ResearchRun = { ...run, stage: 'searching', budgetLimit: budgetLimit ?? run.budgetLimit, updatedAt: Date.now() }
      mockRuns.set(runId, next)
      return later(next)
    },
    async researchRunAdvance(runId: string, stage: ResearchStage): Promise<ResearchRun> {
      const run = mockRuns.get(runId)
      if (!run) throw err('notFound', '研究任务不存在')
      const next: ResearchRun = { ...run, stage, updatedAt: Date.now() }
      mockRuns.set(runId, next)
      return later(next)
    },
    async researchRunUpdateBudget(runId: string, budgetLimit: number): Promise<ResearchRun> {
      const run = mockRuns.get(runId)
      if (!run) throw err('notFound', '研究任务不存在')
      const next: ResearchRun = { ...run, budgetLimit: Math.min(6, Math.max(0, budgetLimit)), updatedAt: Date.now() }
      mockRuns.set(runId, next)
      return later(next)
    },
    async researchRunResumeConfirm(runId: string, goal: string | null = null, budgetLimit: number | null = null): Promise<ResearchRun> {
      const run = mockRuns.get(runId)
      if (!run) throw err('notFound', '研究任务不存在')
      const next: ResearchRun = { ...run, goal: goal ?? run.goal, budgetLimit: budgetLimit ?? run.budgetLimit, reconfirmRequired: false, updatedAt: Date.now() }
      mockRuns.set(runId, next)
      return later(next)
    },
    async researchRunExecute(
      runId: string,
      _modelId: string,
      _thinking: ThinkingSetting | null,
      onEvent: (event: ChatEvent) => void,
    ): Promise<ResearchRunDetail> {
      const run = mockRuns.get(runId)
      if (!run) throw err('notFound', '研究任务不存在')
      const next: ResearchRun = { ...run, stage: 'completed', updatedAt: Date.now() }
      mockRuns.set(runId, next)
      onEvent({ type: 'researchProgress', runId, batchId: null, stage: 'searching', budgetUsed: next.budgetUsed, budgetLimit: next.budgetLimit, reconfirmRequired: false, message: next.goal })
      onEvent({ type: 'sourcesUpdated', messageId: next.id, sources: [] })
      onEvent({ type: 'researchProgress', runId, batchId: null, stage: 'completed', budgetUsed: next.budgetUsed, budgetLimit: next.budgetLimit, reconfirmRequired: false, message: '研究回答已生成。' })
      return later({ run: next, batches: [], sources: [] })
    },
    async researchRunCancel(runId: string): Promise<ResearchRun> {
      return extendedMock.researchRunAdvance(runId, 'cancelled')
    },
    async researchRunReject(runId: string): Promise<ResearchRun> {
      return extendedMock.researchRunAdvance(runId, 'rejected')
    },
    async sourcesForMessage(messageId: string): Promise<SourceBindingView[]> {
      return later(mockMessageSources.get(messageId) ?? [])
    },
    async sourcesForMessages(
      conversationId: string,
      messageIds: string[],
    ): Promise<Record<string, SourceBindingView[]>> {
      const convMsgIds = new Set(messages.filter((m) => m.conversationId === conversationId).map((m) => m.id))
      const out: Record<string, SourceBindingView[]> = {}
      const seen = new Set<string>()
      for (const mid of messageIds) {
        if (!mid || seen.has(mid) || !convMsgIds.has(mid)) continue
        seen.add(mid)
        const list = mockMessageSources.get(mid)
        if (list && list.length > 0) out[mid] = list
      }
      return later(out)
    },
    async sourcesForArtifactVersion(_artifactId: string, versionId: string): Promise<SourceBindingView[]> {
      return later(mockArtifactSources.get(versionId) ?? [])
    },
    async sourcesExportManifest(entityKind: string, entityId: string, versionId: string | null, _content: string): Promise<ExportedSourceManifest> {
      return later({
        entityKind,
        entityId,
        versionId,
        attributionNote: '根据搜索摘要与本地资料快照（离线导出，未自动抓取原文）。',
        sources: [],
        unverifiedLabels: [],
      })
    },
    async manualSearchWithSnapshot(
      _conversationId: string,
      _runId: string | null,
      _callId: string | null,
      providerId: string | null,
      expectedRevision: number | null,
      query: string,
      language: string | null = null,
      timeRange: string | null = null,
      maxResults: number | null = null,
      _strictLanguageFilter: boolean | null = null,
    ): Promise<SourceBindingView[]> {
      const res = await mock.webSearchExecute(providerId, expectedRevision, query, language, timeRange, maxResults)
      return later(
        res.sources.map((s, idx) => ({
          bindingId: id(),
          localLabel: `A${idx + 1}`,
          labelGroup: 'manual',
          position: idx + 1,
          anchor: null,
          verificationStatus: 'verified',
          snapshot: {
            id: s.sourceId ?? id(),
            kind: 'manual',
            title: s.title,
            safeUrl: s.url,
            canonicalUrl: s.canonicalUrl ?? s.url,
            domain: s.domain ?? null,
            retrievedAt: s.retrievedAt,
            publishedAt: s.publishedAt,
            providerId: s.providerId ?? res.providerId ?? null,
            providerDisplayName: s.providerName ?? res.providerName ?? null,
            providerKind: null,
            batchId: null,
            runId: null,
            queryText: query,
            snippet: s.snippet,
            snippetBasis: 'searchSnippet',
            supportsFacts: true,
            assetId: null,
            assetSha256: null,
            assetName: null,
            locator: null,
            warnings: s.warnings ?? [],
            duplicateOfSourceId: null,
            republicationOfSourceId: null,
            createdAt: s.retrievedAt,
          },
        })),
      )
    },
    async capabilityCatalogStatus(): Promise<CapabilityCatalogStatus> {
      return later({ source: 'models.dev', entryCount: 1842, lastSyncedAt: Date.now() - 3_600_000 })
    },
    async capabilityCatalogSync(): Promise<CapabilityCatalogStatus> {
      return later({ source: 'models.dev', entryCount: 1842, lastSyncedAt: Date.now() })
    },
    async backupPickExportPath(_defaultFileName: string | null = null): Promise<BackupSavePathSelection | null> {
      throw err('internal', '系统文件选择器仅在桌面端可用')
    },
    async backupPickRestorePath(): Promise<string | null> {
      throw err('internal', '系统文件选择器仅在桌面端可用')
    },
    async backupExport(_destinationPath: string, _allowOverwrite = false): Promise<BackupExportResult> {
      throw err('invalid', '浏览器模拟模式不支持导出本地数据库备份。')
    },
    async backupInspectArchive(archivePath: string): Promise<BackupPreview> {
      const trimmed = archivePath.trim()
      if (new URLSearchParams(location.search).has('seed') && trimmed.endsWith('demo-backup.zip')) {
        return later({
          archivePath: trimmed,
          archiveSha256: 'a'.repeat(64),
          manifest: {
            formatVersion: 1,
            appVersion: '0.1.0',
            schemaVersion: 9,
            createdAt: Date.UTC(2026, 11, 19, 3, 0, 0),
            includesPrivateHistory: true,
            fileProtectionNote: '未加密本地归档',
            excludedCategories: ['credentials', 'oauthTokens', 'capabilityEvidence'],
            counts: {
              projects: 1,
              conversations: 3,
              messages: 18,
              artifacts: 4,
              artifactVersions: 7,
              assets: 2,
              researchRuns: 0,
              searchBatches: 0,
              sourceSnapshots: 0,
              searchProviders: 1,
            },
            files: [],
          },
          integrityOk: true,
          foreignKeysOk: true,
          migrationsNeeded: false,
          warnings: [],
          reconfigureNotices: [
            { kind: 'modelProvider', id: 'openai-demo', name: 'OpenAI', message: '请重新填写密钥' },
            { kind: 'modelProvider', id: 'codex-demo', name: 'ChatGPT Codex', message: '请重新登录' },
          ],
        })
      }
      throw err('invalid', '浏览器模拟模式不支持校验本地备份包。')
    },
    async backupRestoreConfirm(_archivePath: string, _expectedArchiveSha256: string): Promise<BackupRestoreResult> {
      throw err('invalid', '浏览器模拟模式不支持恢复本地备份。')
    },
  }

  if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('seed')) {
    const now = Date.now()
    const projId = id()
    const revId = id()
    const proj: Project = {
      id: projId,
      name: '季度经营复盘',
      description: '汇集本季度产品发布、营收指标与规划摘要。',
      icon: 'chart',
      archived: false,
      currentInstructionRevisionId: revId,
      currentInstructionRevision: 1,
      styleOverride: null,
      createdAt: now - 86_400_000 * 3,
      updatedAt: now - 3_600_000,
    }
    mockProjects.set(projId, proj)
    mockProjectInstructions.set(projId, [{
      id: revId,
      projectId: projId,
      revision: 1,
      content: '优先使用简洁结论和结构化要点，引用数据时标明来源。',
      createdAt: proj.createdAt,
    }])
    const firstConv = conversations[0]
    if (firstConv) {
      firstConv.projectId = projId
      const art1 = createArtifactSync(firstConv.id, 'composition', '六月月报', monthlyReportJson, null, 'agent', null, '创建六月经营概览')
      updateArtifactSync(art1.id, monthlyReportBarJson, '六月月报', 'agent', '将收入趋势改为柱状图', null, null)
      const art2 = createArtifactSync(firstConv.id, 'markdown', 'Q2 产品规划摘要', MOCK_MARKDOWN_REPORT, 'markdown', 'agent', null, '整理规划摘要')

      const sampleSources: SourceBindingView[] = [
        {
          bindingId: id(),
          localLabel: 'A1',
          labelGroup: 'manual',
          position: 1,
          anchor: null,
          verificationStatus: 'verified',
          snapshot: {
            id: id(),
            kind: 'manual',
            title: '2026 Q2 行业增速报告',
            safeUrl: 'https://example.org/q2-report',
            canonicalUrl: 'https://example.org/q2-report',
            domain: 'example.org',
            retrievedAt: now - 1_800_000,
            publishedAt: '2026-12-01',
            providerId: searchProviders[0]?.id ?? null,
            providerDisplayName: 'Exa · 工作',
            providerKind: 'exa',
            batchId: null,
            runId: null,
            queryText: 'Q2 行业增速',
            snippet: '二季度工具类桌面应用活跃率环比提升约 14%，本地优先架构关注度持续上升。',
            snippetBasis: 'searchSnippet',
            supportsFacts: true,
            assetId: null,
            assetSha256: null,
            assetName: null,
            locator: null,
            warnings: [],
            duplicateOfSourceId: null,
            republicationOfSourceId: null,
            createdAt: now - 1_800_000,
          },
        },
        {
          bindingId: id(),
          localLabel: 'F1',
          labelGroup: 'attachment',
          position: 2,
          anchor: null,
          verificationStatus: 'verified',
          snapshot: {
            id: id(),
            kind: 'tableRow',
            title: 'Q2-营收明细.csv',
            safeUrl: null,
            canonicalUrl: null,
            domain: null,
            retrievedAt: now - 900_000,
            publishedAt: null,
            providerId: null,
            providerDisplayName: null,
            providerKind: null,
            batchId: null,
            runId: null,
            queryText: null,
            snippet: '4 月营收 42.1 万，5 月营收 46.8 万，6 月营收 51.3 万。',
            snippetBasis: 'tableRow',
            supportsFacts: true,
            assetId: 'mock-asset-1',
            assetSha256: 'deadbeef0123456789abcdef',
            assetName: 'Q2-营收明细.csv',
            locator: { rowStart: 1, rowEnd: 4, colStart: 1, colEnd: 3 },
            warnings: [],
            duplicateOfSourceId: null,
            republicationOfSourceId: null,
            createdAt: now - 900_000,
          },
        },
      ]
      mockArtifactSources.set(art2.versionId, sampleSources)
      const assistantMsg = messages.find((m) => m.conversationId === firstConv.id && m.role === 'assistant')
      if (assistantMsg) {
        assistantMsg.content = `${assistantMsg.content}\n\n行业参考表明本地优先工作区持续升温 [A1]，本季度月度营收数据已整理完成 [F1]。`
        mockMessageSources.set(assistantMsg.id, sampleSources)
      }
    }
    mockProjectAssets.set(projId, [{
      projectId: projId,
      displayName: 'Q2-营收明细.csv',
      selectedSlice: { rowStart: 1, rowEnd: 30, colStart: 1, colEnd: 6 },
      selectedForContext: true,
      addedAt: now - 7_200_000,
      asset: {
        id: 'mock-asset-1',
        sha256: 'deadbeef0123456789abcdef',
        originalName: 'Q2-营收明细.csv',
        kind: 'csv',
        mime: 'text/csv',
        sizeBytes: 18432,
        parseStatus: 'parsed',
        parseError: null,
        meta: null,
        refCount: 1,
        confirmed: true,
        createdAt: now - 7_200_000,
        updatedAt: now - 7_200_000,
      },
    }])
  }

  const mockMemories: UserMemory[] = []
  const mockMemoryProposals: MemoryProposal[] = []
  const mockTasks: ConversationTask[] = []

  const completeMock: Api = {
    ...mock,
    ...extendedMock,
    ...workspace082Mock,
    ...webappMock,
    memoryList: async () => [...mockMemories],
    memoryCreate: async (input: UserMemoryInput, sourceConversationId?: string | null) => {
      const nowMs = Date.now()
      const mem: UserMemory = {
        id: crypto.randomUUID(),
        category: input.category,
        content: input.content.trim(),
        enabled: input.enabled ?? true,
        sendToModel: input.sendToModel ?? true,
        hitCount: 1, sourceSessionId: sourceConversationId ?? null, sourceSessionTitle: null, sourceConversationId: sourceConversationId ?? null,
        createdAt: nowMs,
        updatedAt: nowMs,
      }
      mockMemories.unshift(mem)
      return mem
    },
    memoryUpdate: async (patch: UserMemoryPatch) => {
      const idx = mockMemories.findIndex((m) => m.id === patch.id)
      if (idx === -1) throw { kind: 'notFound', message: 'memory not found' } as AppError
      const cur = mockMemories[idx]!
      const updated: UserMemory = {
        ...cur,
        category: patch.category ?? cur.category,
        content: patch.content !== undefined && patch.content !== null ? patch.content.trim() : cur.content,
        enabled: patch.enabled ?? cur.enabled,
        sendToModel: patch.sendToModel ?? cur.sendToModel,
        updatedAt: Date.now(),
      }
      mockMemories[idx] = updated
      return updated
    },
    memoryDelete: async (id: string) => {
      const idx = mockMemories.findIndex((m) => m.id === id)
      if (idx !== -1) mockMemories.splice(idx, 1)
    },
    memoryClearAll: async () => {
      const count = mockMemories.length
      mockMemories.length = 0
      return count
    },
    memoryProposalList: async (conversationId: string) =>
      mockMemoryProposals.filter((p) => p.conversationId === conversationId && p.status === 'pending'),
    memoryProposalConfirm: async (
      proposalId: string,
      editedContent?: string | null,
      editedCategory?: MemoryCategory | null,
    ) => {
      const prop = mockMemoryProposals.find((p) => p.id === proposalId)
      if (!prop) throw { kind: 'notFound', message: 'proposal not found' } as AppError
      prop.status = 'confirmed'
      prop.resolvedAt = Date.now()
      const mem: UserMemory = {
        id: crypto.randomUUID(),
        category: editedCategory ?? prop.category,
        content: (editedContent ?? prop.proposedContent).trim(),
        enabled: true,
        sendToModel: true,
        hitCount: 1, sourceSessionId: prop.conversationId, sourceSessionTitle: null, sourceConversationId: prop.conversationId,
        createdAt: Date.now(),
        updatedAt: Date.now(),
      }
      mockMemories.unshift(mem)
      return mem
    },
    memoryProposalReject: async (proposalId: string) => {
      const prop = mockMemoryProposals.find((p) => p.id === proposalId)
      if (!prop) throw { kind: 'notFound', message: 'proposal not found' } as AppError
      prop.status = 'rejected'
      prop.resolvedAt = Date.now()
      return { ...prop }
    },
    taskProgressList: async (conversationId: string) =>
      mockTasks.filter((t) => t.conversationId === conversationId),
    taskProgressCancel: async (conversationId: string, taskId: string) => {
      const task = mockTasks.find((t) => t.conversationId === conversationId && t.id === taskId)
      if (!task) throw { kind: 'notFound', message: 'task not found' } as AppError
      task.status = 'cancelled'
      task.updatedAt = Date.now()
      return { ...task }
    },
    taskProgressPrepareResume: async (conversationId: string, taskId: string): Promise<TaskResumeContext> => {
      const task = mockTasks.find((t) => t.conversationId === conversationId && t.id === taskId)
      if (!task) throw { kind: 'notFound', message: 'task not found' } as AppError
      return {
        task: { ...task, status: 'pending', updatedAt: Date.now() },
        resumePrompt: `继续执行任务：${task.title}`,
      }
    },
    taskProgressDismiss: async (conversationId: string, taskId: string) => {
      const idx = mockTasks.findIndex((t) => t.conversationId === conversationId && t.id === taskId)
      if (idx !== -1) mockTasks.splice(idx, 1)
    },
    attachmentListConversation: async (_conversationId: string): Promise<ConversationAssetItem[]> => [],
    attachmentRevokeConversation: async (_conversationId: string, _assetId: string) => false,
    attachmentPickFiles: async () => [],
    computePlatformStatus: async (): Promise<ComputePlatformStatus> => ({
      available: false,
      platform: 'browser-mock',
      runtimeVersion: null,
      reason: '浏览器预览模式不支持隔离 Python 计算',
    }),
    strictOfflineSet: (offline: boolean) => {
      runtimePrefs.strictOffline = offline
      if (offline) {
        for (const flag of inflight.values()) flag.cancelled = true
      }
      return later(structuredClone(runtimePrefs), 15)
    },
    outboundAuditList: (limit = 200) => {
      const cap = Math.max(1, Math.min(limit ?? 200, 1000))
      return later(structuredClone(outboundAudit.slice(0, cap)), 15)
    },
    outboundAuditClear: () => {
      const count = outboundAudit.length
      outboundAudit.length = 0
      return later(count, 15)
    },
    artifactSetVersionMeta: (_conversationId, artifactId, versionId, label = null, clearLabel = false, milestone = null) => {
      const hist = artifactHistory.get(artifactId) ?? []
      const target = hist.find((v) => v.id === versionId)
      if (!target) return fail(err('notFound', '作品版本不存在'))
      if (clearLabel) target.label = null
      else if (label !== null) target.label = label.trim() || null
      if (milestone !== null) target.milestone = milestone
      return later({ ...target }, 15)
    },
    artifactBranch: (conversationId, artifactId, fromVersionId, content, branchLabel = null, title = null) => {
      const base = artifactVersions.get(fromVersionId) ?? artifacts.get(artifactId)
      if (!base || base.id !== artifactId || base.conversationId !== conversationId) {
        return fail(err('notFound', '源版本不存在'))
      }
      if (base.type === 'webapp' && content !== base.content) return fail(err('invalid', '产物文件·只读，请重新导入以修改文件树'))
      const hist = artifactHistory.get(artifactId) ?? []
      const nextNum = hist.length + 1
      const versionId = id()
      const branchId = id()
      const now = Date.now()
      const doc: ArtifactDocument = {
        ...base,
        title: title?.trim() || base.title,
        versionId,
        versionNumber: nextNum,
        parentVersionId: fromVersionId,
        source: 'user',
        content,
        sha256: `mock-sha-${versionId}`,
        changeSummary: branchLabel ? `从 v${base.versionNumber} 分支：${branchLabel}` : `从 v${base.versionNumber} 派生新方案`,
        revertedFromVersionId: null,
        createdAt: now,
      }
      artifactVersions.set(versionId, doc)
      hist.push({
        id: versionId,
        versionNumber: nextNum,
        parentId: fromVersionId,
        source: 'user',
        messageId: null,
        language: base.language,
        title: doc.title,
        changeSummary: doc.changeSummary,
        revertedFromVersionId: null,
        sha256: doc.sha256,
        label: branchLabel,
        milestone: false,
        branchId,
        createdAt: now,
      })
      artifactHistory.set(artifactId, hist)
      return later(doc, 15)
    },
    artifactCompareMulti: async (conversationId, artifactId, baseVersionId, compareIds): Promise<ArtifactMultiCompareResult> => {
      const diffs = await Promise.all(
        compareIds.map((cid) => extendedMock.artifactDiff(conversationId, artifactId, baseVersionId, cid)),
      )
      return { artifactId, baseVersionId, compareIds: [...compareIds], diffs }
    },
    artifactPreviewMeasure: (html, viewportWidth, viewportHeight, maxSingleHeight = 4096): Promise<HtmlCaptureMetrics> => {
      const safeW = Math.max(1, viewportWidth)
      const safeH = Math.max(1, viewportHeight)
      const maxH = Math.max(safeH, maxSingleHeight ?? 4096)
      const overflowRects: HtmlCaptureMetrics['overflowRects'] = []
      const widthRe = /width\s*:\s*(\d+(?:\.\d+)?)px/gi
      let m: RegExpExecArray | null
      while ((m = widthRe.exec(html)) !== null) {
        const w = Number(m[1])
        if (w > safeW) {
          overflowRects.push({ selector: `style@${m.index}`, left: 0, right: w, top: 0, height: 40, overflowPx: Math.round(w - safeW) })
        }
      }
      let fullHeight = safeH
      const heightRe = /height\s*:\s*(\d+(?:\.\d+)?)px/gi
      while ((m = heightRe.exec(html)) !== null) {
        const h = Math.ceil(Number(m[1]))
        if (h > fullHeight) fullHeight = h
      }
      const requiresTiling = fullHeight > maxH
      return later({
        viewportWidth: safeW,
        viewportHeight: safeH,
        fullHeight,
        requiresTiling,
        tileCount: requiresTiling ? Math.ceil(fullHeight / maxH) : 1,
        overflowRects,
      }, 15)
    },
    artifactExportPreview: (_conversationId, artifactId, mode: ArtifactExportMode, versionId = null, pageBreaks = null, knownLocalPaths = null, pdfHtml: string | null = null): Promise<ArtifactExportPreview> => {
      const doc = (versionId ? artifactVersions.get(versionId) : null) ?? artifacts.get(artifactId)
      if (!doc) return fail(err('notFound', '作品版本不存在'))
      if (doc.type === 'webapp') return fail(err('invalid', '网页产物请使用可运行站点 ZIP 导出入口'))
      if (mode === 'pdf' && !pdfHtml?.trim()) {
        return fail(err('invalid', 'PDF 导出预览缺少打印页面内容（pdfHtml），无法签发绑定打印载荷的预览摘要'))
      }
      const lower = doc.content.toLowerCase()
      const hasInlineScripts = lower.includes('<script') || /on[a-z]+\s*=/.test(lower)
      const known = new Set(knownLocalPaths ?? [])
      const externalLinks: string[] = []
      const missingImages: string[] = []
      const manifest: ArtifactExportPreview['manifest'] = []
      if (hasInlineScripts) {
        manifest.push({ kind: 'inlineScript', detail: '包含内联脚本或事件处理器', severity: 'warning' })
      }
      const attrRe = /(?:src|href)\s*=\s*["']([^"']+)["']/gi
      let m: RegExpExecArray | null
      while ((m = attrRe.exec(doc.content)) !== null) {
        const val = m[1].trim()
        if (/^https?:\/\//i.test(val) || val.startsWith('//')) {
          if (!externalLinks.includes(val)) {
            externalLinks.push(val)
            manifest.push({ kind: 'externalLink', detail: `外链资源：${val}`, severity: 'warning' })
          }
        } else if (m[0].toLowerCase().startsWith('src') && !val.startsWith('data:') && !val.startsWith('blob:') && !known.has(val)) {
          if (!missingImages.includes(val)) {
            missingImages.push(val)
            manifest.push({ kind: 'missingImage', detail: `本地引用缺失：${val}`, severity: 'error' })
          }
        }
      }
      const breaks = [...new Set((pageBreaks ?? []).filter((n) => n > 0))].sort((a, b) => a - b)
      const pdfHash = (() => {
        let h = 2166136261
        for (let i = 0; i < (pdfHtml ?? '').length; i++) {
          h ^= (pdfHtml ?? '').charCodeAt(i)
          h = Math.imul(h, 16777619)
        }
        return (h >>> 0).toString(16).padStart(8, '0')
      })()
      return later({
        artifactId: doc.id,
        versionId: doc.versionId,
        mode,
        pageBreaks: breaks,
        pageCount: breaks.length + 1,
        manifest,
        digest: `${doc.versionId}:${doc.sha256}:${mode}:${breaks.join(',')}:${pdfHash}`,
        hasInlineScripts,
        missingImages,
        externalLinks,
      }, 15)
    },
    artifactExportZip: (_conversationId, artifactId, targetPath, versionId = null): Promise<OfflineZipManifest> => {
      const doc = (versionId ? artifactVersions.get(versionId) : null) ?? artifacts.get(artifactId)
      if (!doc) return fail(err('notFound', '作品版本不存在'))
      if (doc.type === 'webapp') return fail(err('invalid', '网页产物请使用可运行站点 ZIP 导出入口'))
      return later({
        writtenPath: targetPath,
        entries: [{ relativePath: 'index.html', sha256: doc.sha256, bytes: doc.content.length, sourceRef: null }],
        blocked: [],
        sha256: doc.sha256,
      }, 15)
    },
  }
  return completeMock
}
