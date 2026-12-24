// TypeScript mirror of `src-tauri/src/contract.rs`. Keep the two in lockstep.
// Ids are UUID v7 strings; timestamps are unix milliseconds.

export type ErrorKind =
  | 'notFound'
  | 'invalid'
  | 'auth'
  | 'network'
  | 'rateLimit'
  | 'provider'
  | 'internal'

/** Rejection value of every command. */
export interface AppError {
  kind: ErrorKind
  message: string
}

export type SystemPromptMode = 'inherit' | 'append' | 'replace' | 'empty'

export type WebSearchMode = 'off' | 'manual' | 'model'

export type ToolApprovalPolicy = 'ask' | 'allow' | 'deny'

export type ReasoningSummaryMode = 'off' | 'concise' | 'detailed'

export type LanguageStyle = 'default' | 'direct' | 'warm' | 'professional' | 'candid' | 'expressive'

export type WorkStyle = 'default' | 'actionFirst' | 'clarifyFirst' | 'structured' | 'exploratory'

export type ResponseLength = 'default' | 'concise' | 'detailed'

export type ReplyLanguage = 'auto' | 'zhCn' | 'en'

export type EmojiPolicy = 'default' | 'minimal' | 'moderate'

export interface StyleConfig {
  languageStyle: LanguageStyle
  workStyle: WorkStyle
  responseLength: ResponseLength
  replyLanguage: ReplyLanguage
  directConclusion: boolean
  proactiveCritique: boolean
  emojiPolicy: EmojiPolicy
  extraNote: string
}

export interface StyleProfile {
  activePackId: string | null
  config: StyleConfig
}

export interface CustomStylePack {
  id: string
  name: string
  description: string
  config: StyleConfig
  createdAt: number
  updatedAt: number
}

export interface CustomStylePackInput {
  name: string
  description: string
  config: StyleConfig
}

export interface StylePackDeleteImpact {
  packId: string
  name: string
  usedByGlobal: boolean
  projectNames: string[]
}

export interface StylePackDeleteResult {
  deletedPackId: string
  detachedGlobal: boolean
  detachedProjectCount: number
}

export type ProjectStyleOverride =
  | {
      mode: 'pack'
      packId: string
      snapshot: StyleConfig
    }
  | {
      mode: 'custom'
      config: StyleConfig
    }

export type SearchProviderKind = 'tavily' | 'exa' | 'brave'

export type SearchTestStatus = 'ok' | 'authFailed' | 'rateLimited' | 'error'

export interface SearchProviderInfo {
  id: string
  kind: SearchProviderKind
  name: string
  revision: number
  hasKey: boolean
  isDefault: boolean
  lastTestAt: number | null
  lastTestStatus: SearchTestStatus | null
  lastTestError: string | null
  createdAt: number
  updatedAt: number
}

export interface SearchProviderCreateInput {
  kind: SearchProviderKind
  name: string
  apiKey: string
  setDefault: boolean
}

export interface SearchProviderUpdateInput {
  id: string
  name?: string
  setDefault?: boolean
}

export interface SearchProviderTestResult {
  provider: SearchProviderInfo
  status: SearchTestStatus
  durationMs: number
  message: string
}

export type FetchProviderKind =
  | 'firecrawl'
  | 'jina'
  | 'tavily'
  | 'exa'
  | 'zhipu'
  | 'unifuncs'
  | 'spider'
  | 'olostep'
  | 'parallel'
  | 'cloudflare'
  | 'crawl4ai'

export type FetchCostTier = 'freeLocal' | 'freeRemote' | 'reusedQuota' | 'paidApi'

export type FetchPaidFallbackPolicy = 'askBeforePaid' | 'autoFallback' | 'localOnly'

export type FetchTestStatus = 'ok' | 'authFailed' | 'rateLimited' | 'error'

export type FetchReuseSourceCategory = 'modelProvider' | 'searchProvider'

export type FetchStepTarget =
  | { kind: 'localHttp' }
  | { kind: 'localBrowser' }
  | { kind: 'reusedModelProvider'; providerId: string; adapterKind: FetchProviderKind }
  | { kind: 'reusedSearchProvider'; searchProviderId: string; adapterKind: FetchProviderKind }
  | { kind: 'fetchProvider'; fetchProviderId: string }

export interface FetchPipelineStep {
  id: string
  target: FetchStepTarget
  enabled: boolean
}

export interface FetchPipelineConfig {
  paidFallbackPolicy: FetchPaidFallbackPolicy
  steps: FetchPipelineStep[]
}

export interface FetchProviderInfo {
  id: string
  kind: FetchProviderKind
  name: string
  baseUrl: string | null
  accountId: string | null
  authOptional: boolean
  revision: number
  hasKey: boolean
  costTier: FetchCostTier
  lastTestAt: number | null
  lastTestStatus: FetchTestStatus | null
  lastTestError: string | null
  createdAt: number
  updatedAt: number
}

export interface FetchReusableCandidate {
  sourceCategory: FetchReuseSourceCategory
  sourceId: string
  sourceName: string
  adapterKind: FetchProviderKind
  hasKey: boolean
  available: boolean
  unavailableReason: string | null
  costTier: FetchCostTier
  stepId: string | null
  enabledInPipeline: boolean
}

export interface FetchOverview {
  config: FetchPipelineConfig
  modelCandidates: FetchReusableCandidate[]
  searchCandidates: FetchReusableCandidate[]
  fetchProviders: FetchProviderInfo[]
}

export interface FetchProviderCreateInput {
  kind: FetchProviderKind
  name: string
  apiKey?: string | null
  baseUrl?: string | null
  accountId?: string | null
  authOptional?: boolean
  addToPipeline?: boolean
}

export interface FetchProviderUpdateInput {
  id: string
  name?: string
  baseUrl?: string | null
  clearBaseUrl?: boolean
  accountId?: string | null
  clearAccountId?: boolean
  authOptional?: boolean
}

export interface FetchProviderTestPreview {
  providerName: string
  kind: FetchProviderKind
  costTier: FetchCostTier
  endpoint: string
  testUrl: string
  potentialCostNote: string
}

export interface FetchProviderTestResult {
  provider: FetchProviderInfo | null
  status: FetchTestStatus
  durationMs: number
  message: string
  title: string | null
  excerptChars: number
}

export interface RuntimePreferences {
  globalInstructions: string
  contextBudgetTokens: number | null
  defaultModelId: string | null
  manualModelId?: string | null
  strictOffline?: boolean
  toolsEnabled: boolean
  allowedTools: string[]
  artifactEnabled: boolean
  artifactPartialMigrationNotice: boolean
  webSearchEnabled: boolean
  webSearchMode: WebSearchMode
  defaultSearchProviderId: string | null
  reasoningSummaryMode: ReasoningSummaryMode
  styleProfile: StyleProfile
}

export interface RuntimePreferencesPatch {
  globalInstructions?: string
  contextBudgetTokens?: number | null
  clearContextBudget?: boolean
  defaultModelId?: string | null
  clearDefaultModel?: boolean
  manualModelId?: string | null
  clearManualModel?: boolean
  strictOffline?: boolean
  toolsEnabled?: boolean
  allowedTools?: string[]
  artifactEnabled?: boolean
  dismissArtifactPartialNotice?: boolean
  webSearchEnabled?: boolean
  webSearchMode?: WebSearchMode
  defaultSearchProviderId?: string | null
  clearDefaultSearchProvider?: boolean
  reasoningSummaryMode?: ReasoningSummaryMode
  styleProfile?: StyleProfile
}

export interface OutboundAuditEntry {
  id: string
  timestamp: number
  destination: string
  category: string
  bytes: number
  outcome: string
  conversationId?: string | null
  requestId?: string | null
}

export interface Conversation {
  id: string
  title: string
  projectId?: string | null
  systemPromptMode: SystemPromptMode
  /** Used for append / replace modes; empty string for explicit empty; null for inherit. */
  systemPromptOverride: string | null
  contextBudgetTokens: number | null
  preferredModelId: string | null
  toolApprovalPolicy: ToolApprovalPolicy
  webSearchEnabled: boolean
  archived: boolean
  archivedAt: number | null
  tags?: string[]
  deletedAt?: number | null
  originalProjectId?: string | null
  ephemeral?: boolean
  createdAt: number
  updatedAt: number
}

export interface ShortcutBinding {
  commandId: string
  scope: string
  chord: string
  conflictWith?: string | null
}

export interface SmartFilter {
  id: string
  name: string
  projectId?: string | null
  filterAst: Record<string, unknown>
  createdAt: number
  updatedAt: number
}

export interface ConversationBatchInput {
  ids: string[]
  action: 'archive' | 'unarchive' | 'move' | 'tag' | 'untag' | 'export' | string
  target?: string | null
  requestId: string
}

export interface ConversationBatchItemResult {
  id: string
  ok: boolean
  error?: string | null
}

export interface ConversationBatchResult {
  requestId: string
  idempotentReplay: boolean
  itemResults: ConversationBatchItemResult[]
}

export interface ConversationPurgeInput {
  conversationId: string
  purgeConfirmed: boolean
}

export interface WindowBounds {
  x: number
  y: number
  width: number
  height: number
}

export interface WindowWorkspaceState {
  windowId: string
  viewMode: 'normal' | 'focus' | 'fullscreen' | 'detached' | string
  bounds: WindowBounds
  conversationId?: string | null
  revision: number
}

export interface GlobalShortcutConfig {
  enabled: boolean
  chord: string
  registered: boolean
  lastError?: string | null
}

export interface CaptureRegion {
  x: number
  y: number
  width: number
  height: number
  displayId?: string | null
}

export interface ScreenCaptureRequest {
  region: CaptureRegion
  includeCursor?: boolean
  pngBase64?: string | null
}

export interface ScreenCaptureStageResult {
  tempId: string
  previewBase64: string
  width: number
  height: number
  sha256: string
}

export interface CaptureStroke {
  points: Array<[number, number]>
  color: string
  width: number
}

export interface CaptureRedaction {
  x: number
  y: number
  width: number
  height: number
}

export interface ScreenCaptureAnnotation {
  tempId: string
  strokes: CaptureStroke[]
  redactions: CaptureRedaction[]
}

export interface ScreenCaptureCommitResult {
  attachmentId: string
  sha256: string
  width: number
  height: number
}

export interface AgentConfig {
  enabledTools: string[]
  contextBudgetTokens: number | null
}

export interface Agent {
  id: string
  name: string
  systemPrompt: string
  modelId: string | null
  config: AgentConfig
  createdAt: number
  updatedAt: number
}

export interface AgentInput {
  name: string
  systemPrompt: string
  modelId: string | null
  config: AgentConfig
}

export interface AgentToolInfo {
  name: string
  description: string
  permission: string
  target: string
}

export type McpTransport = 'stdio' | 'streamableHttp'

export interface McpServerConfig {
  id: string
  name: string
  transport: McpTransport
  enabled: boolean
  command: string | null
  args: string[]
  workingDirectory: string | null
  environmentVariables: string[]
  url: string | null
  allowPrivateNetwork: boolean
}

export interface McpServerInput extends Omit<McpServerConfig, 'id'> {
  id: string | null
}

export interface McpToolInfo {
  name: string
  registryName: string | null
  title: string | null
  description: string
  inputSchema: Record<string, unknown>
  supported: boolean
  unsupportedReason: string | null
}

export interface McpServerInfo {
  config: McpServerConfig
  connected: boolean
  protocolVersion: string | null
  configuredCredentials: string[]
  tools: McpToolInfo[]
  statusMessage: string | null
}

export interface WebSearchSource {
  id: string
  title: string
  url: string
  snippet: string
  publishedAt: string | null
  retrievedAt: number
  providerId?: string | null
  providerName?: string | null
  snippetBasis?: string | null
  supportsFacts?: boolean | null
  domain?: string | null
  canonicalUrl?: string | null
  warnings?: string[]
  sourceId?: string | null
  localLabel?: string | null
  duplicateOf?: string | null
  republicationOf?: string | null
}

export interface AttachedSearchSource {
  id: string
  title: string
  url: string
  snippet: string
  publishedAt: string | null
  retrievedAt: number
  providerId: string
  providerName: string
  query: string
}

export interface WebSearchResult {
  provider: string
  searchDepth: string
  retrievedAt: number
  sources: WebSearchSource[]
  providerId?: string | null
  providerName?: string | null
  providerRevision?: number | null
  query?: string | null
  unsupportedFilters?: string[]
}

export type ArtifactType =
  | 'markdown'
  | 'code'
  | 'html'
  | 'svg'
  | 'chart'
  | 'composition'
  | 'image'
  | 'sheet'
  | 'slides'
  | 'webapp'
  | `custom:${string}`

export interface ArtifactSummary {
  id: string
  conversationId: string
  type: ArtifactType
  title: string
  currentVersionId: string
  updatedAt: number
}

export interface ArtifactDocument {
  id: string
  conversationId: string
  type: ArtifactType
  title: string
  versionId: string
  versionNumber: number
  parentVersionId: string | null
  source: string
  messageId: string | null
  language: string | null
  content: string
  sha256: string
  changeSummary: string | null
  revertedFromVersionId: string | null
  createdAt: number
}

/**
 * Result of registering an isolated HTML or imported-webapp preview document.
 * `url` is produced by the backend because a custom protocol origin differs per platform.
 * The registration must be released through the same API namespace that created it.
 */
export interface ArtifactPreviewRegistration {
  id: string
  url: string
}

/** Imported frames must unload when the backend's short-lived capability expires. */
export interface WebAppPreviewRegistration extends ArtifactPreviewRegistration {
  /** Unix milliseconds; the frontend must not extend this deadline. */
  expiresAt: number
}

/** Frozen imported build-output metadata. No source text or host paths are embedded. */
export interface WebAppFile {
  path: string
  sha256: string
  sizeBytes: number
  mimeType: string
  text: boolean
}

export interface WebAppManifest {
  formatVersion: 1
  payloadKind: 'importedDist'
  entryPoint: string
  treeHash: string
  files: WebAppFile[]
}

export interface WebAppImportPreview {
  importId: string
  entryPoint: string
  files: WebAppFile[]
  totalBytes: number
  warnings: string[]
  expiresAt: number
}

/** Text is UTF-8 and limited to 256 KiB; binary content is never returned as Base64. */
export interface WebAppFileContent {
  path: string
  mimeType: string
  sizeBytes: number
  text: string | null
  truncated: boolean
}

export interface ArtifactVersion {
  id: string
  versionNumber: number
  parentId: string | null
  source: string
  messageId: string | null
  language: string | null
  title: string | null
  changeSummary: string | null
  revertedFromVersionId: string | null
  sha256: string
  label?: string | null
  milestone?: boolean
  branchId?: string | null
  createdAt: number
}

export interface ArtifactPreviewViewport {
  paneId: string
  width: number
  height: number
  rotated?: boolean
  theme: 'light' | 'dark' | 'system' | string
}

export interface OverflowRect {
  selector: string
  left: number
  right: number
  top: number
  height: number
  overflowPx: number
}

export interface HtmlCaptureMetrics {
  viewportWidth: number
  viewportHeight: number
  fullHeight: number
  requiresTiling: boolean
  tileCount: number
  overflowRects: OverflowRect[]
}

export interface ActiveArtifactContext {
  artifactId: string
  displayedVersionId: string | null
}

export type MessageRole = 'system' | 'user' | 'assistant' | 'tool'

export type MessageStatus = 'pending' | 'streaming' | 'done' | 'error' | 'cancelled'

export interface Usage {
  inputTokens: number
  outputTokens: number
  reasoningTokens?: number | null
  durationMs?: number | null
  tps?: number | null
}

export type ToolCallStatus = 'preparing' | 'awaitingApproval' | 'running' | 'completed' | 'rejected' | 'failed' | 'cancelled'

export interface ToolCallSummary {
  callId: string
  toolName: string
  toolDisplayName?: string | null
  status: ToolCallStatus
  summary: string
  sideEffectCommitted: boolean
  outcomeUncertain: boolean
  artifactId: string | null
  artifactVersionId: string | null
  artifactTitle: string | null
  artifactType: ArtifactType | null
  artifactOperation: string | null
  computeResult?: ComputeResultDetail | null
}

export type MessageBlock =
  | { type: 'thinking'; text: string }
  | { type: 'text'; text: string }
  | { type: 'toolCall'; callId: string }

export interface Message {
  id: string
  conversationId: string
  role: MessageRole
  content: string
  reasoningContent?: string | null
  status: MessageStatus
  /** Local `Model.id` that produced an assistant message. */
  modelId: string | null
  usage: Usage | null
  error: AppError | null
  toolCalls: ToolCallSummary[]
  blocks?: MessageBlock[]
  sources?: AttachedSearchSource[]
  attachments?: MessageAssetSummary[]
  projectInstructionRevisionId?: string | null
  projectInstructionRevision?: number | null
  favorite?: boolean
  parentMessageId?: string | null
  variantId?: string | null
  createdAt: number
}

export interface ArtifactTabLayout {
  conversationId: string
  tabIds: string[]
  pinned: string[]
  split: boolean
  activeId?: string | null
  expanded?: boolean
}

export type MentionKind =
  | 'artifactVersion'
  | 'file'
  | 'conversation'
  | 'project'
  | 'message'
  | 'source'
  | 'memory'

export interface MentionReference {
  kind: MentionKind
  id: string
  versionId?: string | null
  scope: string
  excerptHash: string
  label?: string
  valid?: boolean
  error?: string | null
}

export interface ProjectBrandProfile {
  projectId: string
  palette: Record<string, unknown>
  fontRefs: string[]
  assetIds: string[]
  missingFonts?: string[]
  updatedAt: number
}

export interface ProjectBrandDiffPreview {
  projectId: string
  changes: string[]
  fontFallbacks: string[]
}

export interface TemplateParamDef {
  key: string
  label: string
  kind: string
  required?: boolean
  defaultValue?: string | null
}

export interface LocalTemplate {
  id: string
  name: string
  schemaVersion: number
  artifactType: string
  content: string
  params: TemplateParamDef[]
  defaults: Record<string, string>
  assetHashes: string[]
  createdAt: number
  updatedAt: number
}

export interface TemplateSaveInput {
  id?: string | null
  name: string
  artifactType: string
  content: string
  params?: TemplateParamDef[]
  defaults?: Record<string, string>
  assetHashes?: string[]
}

export interface TemplateRenderResult {
  content: string
  artifactType: string
  escapedParams: Record<string, string>
}

export interface ContextItemPolicy {
  itemId: string
  itemKind: string
  pinned: boolean
  excluded: boolean
  tokenEstimate: number
}

export interface ContextPlan {
  conversationId: string
  budgetTokens: number
  tokenEstimate: number
  pinned: string[]
  excluded: string[]
  summaryRevision: number
  summaryText: string
  blockedReason?: string | null
  items: ContextItemPolicy[]
}

export interface RedactedRequestPreview {
  requestId: string
  conversationId: string
  ephemeral: boolean
  modelId: string
  redactedPreview: Record<string, unknown>
  redactedSegments: number
  estimatedBytes: number
  /** Context-plan/budget block reason mirrored from the real send gate, when applicable. */
  blockedReason?: string | null
  /** Effective context budget used for trimming, when the backend reports it. */
  budgetTokens?: number | null
  /** Whether context trimming was applied to produce this preview. */
  trimmed?: boolean
}

export interface MessageCursor {
  createdAt: number
  id: string
}

export interface MessagePage {
  messages: Message[]
  hasOlder: boolean
  hasNewer: boolean
  oldestCursor: MessageCursor | null
  newestCursor: MessageCursor | null
}

export type Protocol = 'openai-chat' | 'openai-responses' | 'anthropic' | 'gemini'

export type AuthMode = 'api-key' | 'codex-oauth'

export interface AccountMeta {
  email: string | null
  planType: string | null
  accountId: string | null
  expiresAt: number | null
}

export interface Provider {
  id: string
  presetId: string | null
  name: string
  protocol: Protocol
  baseUrl: string
  authMode: AuthMode
  accountMeta: AccountMeta | null
  enabled: boolean
  /** Whether an API key or OAuth token is stored; secrets are never exposed. */
  hasKey: boolean
  createdAt: number
}

export interface NewProvider {
  name: string
  protocol: Protocol
  baseUrl: string
  presetId?: string | null
  apiKey?: string | null
  authMode?: AuthMode | null
}

export interface CodexAuthStart {
  loginId: string
  authUrl: string
  redirectUri: string
}

export type CodexAuthState = 'pending' | 'succeeded' | 'failed' | 'cancelled'

export interface CodexAuthStatus {
  state: CodexAuthState
  provider: Provider | null
  error: AppError | null
}

export interface SettingEntry {
  key: string
  value: string
}

/** Partial update; omitted fields are unchanged. */
export interface ProviderPatch {
  name?: string
  protocol?: Protocol
  baseUrl?: string
  enabled?: boolean
}

export interface Model {
  id: string
  providerId: string
  /** Model id as the provider API knows it, e.g. `gpt-4o`. */
  remoteId: string
  name: string
}

export interface RemoteModel {
  remoteId: string
  name: string
  contextTokens?: number | null
  maxInputTokens?: number | null
  maxOutputTokens?: number | null
  reasoningLevels?: string[]
  isChatModel?: boolean | null
}

export type ModelSyncSource = 'preset' | 'remote' | 'unknown'

export interface ModelSyncStatus {
  lastSyncedAt: number | null
  lastAttemptAt: number | null
  source: ModelSyncSource
  stale: boolean
  lastError: string | null
}

export type CapabilityState = 'supported' | 'unknown' | 'unsupported'

export type CapabilitySource =
  | 'officialRule'
  | 'providerMetadata'
  | 'thirdPartyCatalog'
  | 'protocolDefault'
  | 'unknown'

export interface CapabilityCatalogStatus {
  source: string
  entryCount: number
  lastSyncedAt: number | null
}

export interface CapabilityDetail {
  state: CapabilityState
  source: CapabilitySource
  reason: string
}

export interface ModelCapabilityDetails {
  streaming: CapabilityDetail
  systemInstruction: CapabilityDetail
  toolCalling: CapabilityDetail
  temperature: CapabilityDetail
  thinking: CapabilityDetail
  vision?: CapabilityDetail
}

export type FeatureState =
  | 'available'
  | 'disabled'
  | 'needsSetup'
  | 'manualOnly'
  | 'disconnected'
  | 'noEnabledTools'
  | 'unsupported'

export interface FeatureStatus {
  state: FeatureState
  label: string
  detail: string
  settingsTarget: string | null
}

export interface ToolBlocker {
  code: string
  message: string
  settingsTarget: string | null
}

export interface ToolAvailability {
  available: boolean
  effectiveTools: string[]
  blockers: ToolBlocker[]
  artifactAvailable?: boolean
  webSearchAvailable?: boolean
  webSearchProviderName?: string | null
  artifactStatus?: FeatureStatus | null
  webSearchStatus?: FeatureStatus | null
  mcpStatus?: FeatureStatus | null
}

export type ThinkingSetting =
  | { kind: 'effort'; value: string }
  | { kind: 'budget'; tokens: number }
  | { kind: 'level'; value: string }

export interface ThinkingOption {
  id: string
  label: string
  setting: ThinkingSetting
}

export interface ModelCapabilities {
  streaming: CapabilityState
  systemInstruction: CapabilityState
  toolCalling: CapabilityState
  temperature: CapabilityState
  vision?: CapabilityState
  thinkingOptions: ThinkingOption[]
  contextTokens: number | null
  maxInputTokens?: number | null
  maxOutputTokens: number | null
  evidence: string
  checkedAt: string
  ruleVersion: string
  normalizedModelId: string
  isChatModel: CapabilityState
  details: ModelCapabilityDetails
  metadataFetchedAt?: number | null
  metadataSource?: string | null
  metadataStale?: boolean
  refreshError?: string | null
}

export interface ModelProbeResult {
  requestAccepted: boolean
  responseTextObserved: boolean
  durationMs: number
  note: string
}

export interface ChatSendResult {
  requestId: string
  userMessageId: string
  assistantMessageId: string
}

export interface RestoredMessageAttachment {
  asset: AssetRecord
  slice: AssetSliceSelector | null
  selectedForSend: boolean
}

export interface ChatRollbackResult {
  conversationId: string
  removedMessageIds: string[]
  restoredContent: string
  restoredSources: AttachedSearchSource[]
  restoredAttachments: RestoredMessageAttachment[]
  restoredEditTarget: ArtifactEditTargetRef | null
  cancelledProposalCount: number
}

/** Streamed over the per-request channel. `done` also follows a cancellation. */
export type ToolApprovalDecision = 'allowOnce' | 'deny'

export type ChatEvent =
  | { type: 'artifactDraft'; requestId: string; artifactId: string; seq: number; title: string; content: string }
  | { type: 'delta'; text: string }
  | { type: 'reasoningDelta'; text: string }
  | {
      type: 'usage'
      inputTokens: number
      outputTokens: number
      reasoningTokens?: number | null
      durationMs?: number | null
      tps?: number | null
    }
  | {
      type: 'toolApprovalRequired'
      requestId: string
      callId: string
      approvalId: string
      toolName: string
      permission: string
      summary: string
      target: string
      outboundFields: string[]
      parameterNames: string[]
      resultDestination: string
      headline?: string | null
      recipient?: string | null
      outboundPreview?: string | null
      costHint?: string | null
      riskNote?: string | null
    }
  | {
      type: 'toolStatus'
      callId: string
      toolName: string
      toolDisplayName?: string | null
      status: ToolCallStatus
      summary: string
      sideEffectCommitted: boolean
      outcomeUncertain: boolean
      artifactId: string | null
      artifactVersionId: string | null
      artifactTitle: string | null
      artifactType: ArtifactType | null
      artifactOperation: string | null
      computeResult?: ComputeResultDetail | null
    }
  | {
      type: 'researchProgress'
      runId: string
      batchId: string | null
      stage: ResearchStage
      budgetUsed: number
      budgetLimit: number
      reconfirmRequired: boolean
      message: string
    }
  | {
      type: 'sourcesUpdated'
      messageId: string
      sources: SourceBindingView[]
    }
  | {
      type: 'artifactProposalCreated'
      proposalId: string
      conversationId: string
      artifactId: string
      baseVersionId: string
      summary: string
    }
  | { type: 'memoryProposalCreated'; proposal: MemoryProposal }
  | { type: 'taskProgressUpdated'; task: ConversationTask }
  | { type: 'done' }
  | { type: 'error'; error: AppError }

// ---------------------------------------------------------------- S1: artifact targeted edits, diff & export

export type ArtifactTargetKind =
  | 'markdownParagraph'
  | 'codeLines'
  | 'compositionNode'
  | 'wholeDocument'

export interface ArtifactEditTarget {
  kind: ArtifactTargetKind
  nodeId?: string | null
  startLine?: number | null
  endLine?: number | null
  paragraphIndex?: number | null
  occurrence?: number | null
  headingPath?: string[]
  previewText?: string | null
}

export interface ArtifactEditTargetRef {
  conversationId: string
  artifactId: string
  versionId: string
  artifactTitle: string
  artifactType: ArtifactType
  target: ArtifactEditTarget
  originalHash: string
  originalFragment: string
}

export interface ArtifactTargetResolved {
  artifactId: string
  versionId: string
  target: ArtifactEditTarget
  originalFragment: string
  originalHash: string
  startLine: number | null
  endLine: number | null
  byteStart: number
  byteEnd: number
}

export type ArtifactProposalStatus = 'pending' | 'applied' | 'rejected' | 'stale' | 'cancelled'

export interface ArtifactEditProposal {
  id: string
  conversationId: string
  artifactId: string
  baseVersionId: string
  target: ArtifactEditTarget
  originalHash: string
  originalFragment: string
  proposedFragment: string
  proposedTitle: string | null
  changeSummary: string
  requestId: string | null
  callId: string | null
  status: ArtifactProposalStatus
  resultVersionId: string | null
  createdAt: number
  resolvedAt: number | null
}

export interface ArtifactEditProposalCreateInput {
  conversationId: string
  artifactId: string
  baseVersionId: string
  target: ArtifactEditTarget
  proposedFragment: string
  proposedTitle?: string | null
  changeSummary?: string | null
  requestId?: string | null
  callId?: string | null
}

export type DiffLineKind = 'context' | 'added' | 'removed'

export interface ArtifactDiffLine {
  kind: DiffLineKind
  fromLine: number | null
  toLine: number | null
  text: string
}

export type ArtifactNodeDiffKind = 'unchanged' | 'added' | 'removed' | 'modified'

export interface ArtifactNodeDiff {
  nodeId: string
  nodeType: string
  kind: ArtifactNodeDiffKind
  beforeJson: string | null
  afterJson: string | null
}

export interface ArtifactDiff {
  artifactId: string
  artifactType: ArtifactType
  fromVersionId: string
  fromVersionNumber: number
  toVersionId: string
  toVersionNumber: number
  fromTitle: string
  toTitle: string
  lines: ArtifactDiffLine[]
  nodes: ArtifactNodeDiff[]
  summaryItems?: string[]
  identical: boolean
  fromContent: string
  toContent: string
}

export interface ArtifactMultiCompareResult {
  artifactId: string
  baseVersionId: string
  compareIds: string[]
  diffs: ArtifactDiff[]
}

export type ArtifactExportMode = 'raw' | 'safeStatic' | 'png' | 'pdf' | 'zip' | 'pptx'

export interface ExportRiskItem {
  kind: string
  detail: string
  severity: string
}

export interface ArtifactExportPreview {
  artifactId: string
  versionId: string
  mode: ArtifactExportMode
  pageBreaks: number[]
  pageCount: number
  manifest: ExportRiskItem[]
  digest: string
  hasInlineScripts: boolean
  missingImages: string[]
  externalLinks: string[]
}

export interface OfflineZipEntry {
  relativePath: string
  sha256: string
  bytes: number
  sourceRef?: string | null
}

export interface OfflineZipManifest {
  writtenPath: string
  entries: OfflineZipEntry[]
  blocked: string[]
  sha256: string
}

export type ArtifactExportSourcesFormat = 'none' | 'markdown' | 'json'

export interface ArtifactExportInput {
  conversationId: string
  artifactId: string
  versionId?: string | null
  targetPath: string
  mode: ArtifactExportMode
  allowOverwrite?: boolean
  sourcesFormat?: ArtifactExportSourcesFormat
  acknowledgeRawUntrusted?: boolean
  pngBase64?: string | null
  pngTilesBase64?: string[]
  pdfHtml?: string | null
  previewDigest?: string | null
  previewPageBreaks?: number[]
  knownLocalPaths?: string[]
}

export interface ArtifactExportResult {
  path: string
  bytesWritten: number
  sha256: string
  mode: ArtifactExportMode
  sidecarPath: string | null
  warnings: string[]
}

// ---------------------------------------------------------------- S2: attachments & multimodal

export type AssetKind = 'image' | 'text' | 'markdown' | 'csv' | 'pdf' | 'xlsx' | 'docx' | 'other'

export type AssetParseStatus =
  | 'pending'
  | 'parsed'
  | 'partial'
  | 'unsupported'
  | 'failed'
  | 'cancelled'

export interface AssetRecord {
  id: string
  sha256: string
  originalName: string
  kind: AssetKind
  mime: string
  sizeBytes: number
  parseStatus: AssetParseStatus
  parseError: string | null
  meta: Record<string, unknown> | null
  refCount: number
  confirmed: boolean
  createdAt: number
  updatedAt: number
}

export interface AssetSliceSelector {
  pageStart?: number | null
  pageEnd?: number | null
  sheetName?: string | null
  rowStart?: number | null
  rowEnd?: number | null
  colStart?: number | null
  colEnd?: number | null
  lineStart?: number | null
  lineEnd?: number | null
  includeAsImage?: boolean
}

export interface AssetPreview {
  asset: AssetRecord
  textPreview: string | null
  pageCount: number | null
  sheetNames: string[]
  rowCount: number | null
  colCount: number | null
  width: number | null
  height: number | null
  imageDataUrl: string | null
  warnings: string[]
}

export interface AssetSliceContent {
  assetId: string
  sha256: string
  originalName: string
  kind: AssetKind
  slice: AssetSliceSelector
  text: string | null
  estimatedTokens: number
  byteSize: number
  locator: Record<string, unknown>
  warnings: string[]
}

export interface AssetReferenceImpact {
  assetId: string
  messageRefCount: number
  projectRefCount: number
  sourceSnapshotCount: number
  totalRefs: number
  canDeleteFile: boolean
}

export interface AssetSendPreview {
  modelId: string
  modelVisionState: CapabilityState
  slices: AssetSliceContent[]
  totalBytes: number
  estimatedTokens: number
  budgetLimitTokens: number
  overBudget: boolean
  warnings: string[]
  blockedReason: string | null
}

export interface ProjectAssetBinding {
  projectId: string
  asset: AssetRecord
  displayName: string
  selectedSlice: AssetSliceSelector | null
  selectedForContext: boolean
  addedAt: number
}

export interface RejectedAssetImport {
  name: string
  reason: string
}

export interface AssetImportResult {
  assets: AssetRecord[]
  rejected: RejectedAssetImport[]
}

// ---------------------------------------------------------------- S3: projects, local search & library

export interface Project {
  id: string
  name: string
  description: string
  icon: string
  archived: boolean
  currentInstructionRevisionId: string | null
  currentInstructionRevision: number | null
  styleOverride: ProjectStyleOverride | null
  createdAt: number
  updatedAt: number
}

export interface ProjectInstructionRevision {
  id: string
  projectId: string
  revision: number
  content: string
  createdAt: number
}

export interface ProjectSummary {
  project: Project
  conversationCount: number
  artifactCount: number
  assetCount: number
}

export interface LibraryArtifactItem {
  artifactId: string
  conversationId: string
  conversationTitle: string
  projectId: string | null
  projectName: string | null
  type: ArtifactType
  title: string
  currentVersionId: string
  versionCount: number
  updatedAt: number
  copiedFromArtifactId: string | null
  copiedFromVersionId: string | null
}

export interface ProjectDetail {
  project: Project
  currentInstructions: ProjectInstructionRevision | null
  instructionHistory: ProjectInstructionRevision[]
  conversations: Conversation[]
  artifacts: LibraryArtifactItem[]
  assets: ProjectAssetBinding[]
}

export interface ProjectDeleteImpact {
  projectId: string
  name: string
  conversationCount: number
  artifactCount: number
  assetCount: number
}

export interface ProjectDeleteResult {
  deletedProjectId: string
  unassignedConversations: number
}

export type SearchScope = 'all' | 'project' | 'conversation'

export type SearchEntityKind = 'all' | 'message' | 'artifact'

export type LocalSearchMode = 'fts5Trigram' | 'fts5Unicode' | 'likeFallback'

export interface LocalSearchCapability {
  mode: LocalSearchMode
  fts5Available: boolean
  trigramAvailable: boolean
  note: string
}

export interface LocalSearchQuery {
  query: string
  scope?: SearchScope
  projectId?: string | null
  conversationId?: string | null
  entityKind?: SearchEntityKind
  artifactType?: ArtifactType | null
  includeHistoricalVersions?: boolean
  fromMs?: number | null
  toMs?: number | null
  limit?: number
  offset?: number
  searchId?: string | null
}

export interface LocalSearchHit {
  docId: string
  entityKind: string
  entityId: string
  conversationId: string
  conversationTitle: string
  projectId: string | null
  projectName: string | null
  versionId: string | null
  versionNumber: number | null
  isCurrentVersion: boolean
  artifactType: ArtifactType | null
  title: string
  snippet: string
  timestamp: number
}

export interface LocalSearchResult {
  mode: LocalSearchMode
  hits: LocalSearchHit[]
  totalApprox: number
  hasMore: boolean
  durationMs: number
  cancelled: boolean
}

export interface LocalSearchRebuildResult {
  indexedMessages: number
  indexedArtifacts: number
  durationMs: number
  mode: LocalSearchMode
}

export interface LibraryListQuery {
  scope?: SearchScope
  projectId?: string | null
  conversationId?: string | null
  artifactType?: ArtifactType | null
  fromMs?: number | null
  toMs?: number | null
  query?: string | null
  limit?: number
  offset?: number
}

export interface LibraryListResult {
  items: LibraryArtifactItem[]
  total: number
  hasMore: boolean
}

export interface ArtifactCopyResult {
  artifact: ArtifactDocument
  copiedFromArtifactId: string
  copiedFromVersionId: string
  copiedFromConversationId: string
}

// ---------------------------------------------------------------- S4: research runs & citations

export type ResearchStage =
  | 'draft'
  | 'awaitingConfirm'
  | 'searching'
  | 'synthesizing'
  | 'generating'
  | 'completed'
  | 'rejected'
  | 'cancelled'
  | 'partial'
  | 'failed'

export type SourceKind = 'web' | 'manual' | 'attachmentPage' | 'tableRow'

export type SnippetBasis =
  | 'searchSnippet'
  | 'webPageBody'
  | 'linkLeadOnly'
  | 'attachmentExcerpt'
  | 'tableRow'
  | 'manualEntry'

export type CitationLabelGroup = 'manual' | 'autoBatch' | 'attachment'

export type SourceVerificationStatus = 'verified' | 'unverified' | 'assetMissing' | 'linkLeadOnly'

export interface ResearchRun {
  id: string
  conversationId: string
  requestId: string | null
  goal: string
  subquestions: string[]
  expectedOutput: string | null
  mode: string
  allowedProviderId: string | null
  allowedProviderName: string | null
  allowedProviderKind: SearchProviderKind | null
  allowedProviderRevision: number | null
  stage: ResearchStage
  budgetLimit: number
  budgetUsed: number
  turnCap: number
  currentTurn: number
  reconfirmRequired: boolean
  errorKind: ErrorKind | null
  errorMessage: string | null
  createdAt: number
  updatedAt: number
}

export interface SearchBatch {
  id: string
  runId: string
  seq: number
  turnIndex: number
  callId: string | null
  queryHash: string
  queryText: string
  filters: Record<string, unknown>
  providerId: string | null
  providerName: string | null
  providerKind: SearchProviderKind | null
  providerRevision: number | null
  status: string
  countedTowardBudget: boolean
  reusedFromBatchId: string | null
  durationMs: number
  errorKind: ErrorKind | null
  errorMessage: string | null
  resultCount: number
  createdAt: number
  completedAt: number | null
}

export interface SourceSnapshot {
  id: string
  kind: SourceKind
  title: string
  safeUrl: string | null
  canonicalUrl: string | null
  domain: string | null
  retrievedAt: number
  publishedAt: string | null
  providerId: string | null
  providerDisplayName: string | null
  providerKind: SearchProviderKind | null
  batchId: string | null
  runId: string | null
  queryText: string | null
  snippet: string
  snippetBasis: SnippetBasis
  supportsFacts: boolean
  assetId: string | null
  assetSha256: string | null
  assetName: string | null
  locator: Record<string, unknown> | null
  warnings: string[]
  duplicateOfSourceId: string | null
  republicationOfSourceId: string | null
  createdAt: number
}

export interface SourceBindingView {
  bindingId: string
  localLabel: string
  labelGroup: CitationLabelGroup
  position: number | null
  anchor: Record<string, unknown> | null
  verificationStatus: SourceVerificationStatus
  snapshot: SourceSnapshot
}

export interface ResearchRunDetail {
  run: ResearchRun
  batches: SearchBatch[]
  sources: SourceSnapshot[]
}

export interface SearchProviderTestPreview {
  providerId: string
  providerName: string
  kind: SearchProviderKind
  endpoint: string
  testQuery: string
  potentialCostNote: string
}

// ---------------------------------------------------------------- S5: backup

export interface BackupFileEntry {
  relativePath: string
  sha256: string
  sizeBytes: number
}

export interface BackupCounts {
  projects: number
  conversations: number
  messages: number
  artifacts: number
  artifactVersions: number
  assets: number
  researchRuns: number
  searchBatches: number
  sourceSnapshots: number
  searchProviders: number
}

export interface BackupManifest {
  formatVersion: number
  appVersion: string
  schemaVersion: number
  createdAt: number
  includesPrivateHistory: boolean
  fileProtectionNote: string
  excludedCategories: string[]
  counts: BackupCounts
  files: BackupFileEntry[]
}

export interface BackupSavePathSelection {
  path: string
  overwriteConfirmed: boolean
}

export interface ArtifactExportPathSelection {
  path: string
  overwriteConfirmed: boolean
}

export interface BackupExportResult {
  path: string
  sizeBytes: number
  sha256: string
  manifest: BackupManifest
}

export type BackupReconfigureKind = 'modelProvider' | 'searchProvider' | 'fetchProvider' | 'mcpServer'

export interface BackupReconfigureNotice {
  kind: BackupReconfigureKind
  id: string
  name: string
  message: string
}

export interface BackupPreview {
  archivePath: string
  archiveSha256: string
  manifest: BackupManifest
  integrityOk: boolean
  foreignKeysOk: boolean
  migrationsNeeded: boolean
  warnings: string[]
  reconfigureNotices: BackupReconfigureNotice[]
}

export interface BackupRestoreResult {
  restoredFromPath: string
  safetyBackupPath: string | null
  counts: BackupCounts
  schemaVersion: number
  reconfigureNotices: BackupReconfigureNotice[]
  warnings: string[]
}

// ---------------------------------------------------------------- Command helper DTOs

export interface AttachmentBytesInput {
  originalName: string
  base64Data: string
  confirmed?: boolean
}

export interface AttachmentLocator {
  kind: string
  pageStart?: number | null
  pageEnd?: number | null
  sheetIndex?: number | null
  sheetName?: string | null
  rowStart?: number | null
  rowEnd?: number | null
  colStart?: number | null
  colEnd?: number | null
  lineStart?: number | null
  lineEnd?: number | null
  paraStart?: number | null
  paraEnd?: number | null
  width?: number | null
  height?: number | null
}

export type SniffAssetKind =
  | 'png'
  | 'jpeg'
  | 'webp'
  | 'text'
  | 'markdown'
  | 'csv'
  | 'pdf'
  | 'xlsx'
  | 'docx'

export interface AssetCitation {
  sourceId: string
  assetId: string
  sha256: string
  originalName: string
  assetKind: SniffAssetKind
  sourceKind: string
  snippetBasis: string
  locator: AttachmentLocator
  snippet: string
  localLabel: string
  warnings: string[]
}

export interface VisionTarget {
  protocol: Protocol
  authMode: AuthMode
  presetId?: string | null
  baseUrl: string
  remoteModelId: string
  capabilityVision?: CapabilityState | null
}

export interface SendPreviewSliceInput {
  assetId: string
  slice: AssetSliceSelector
}

export interface ExportedSourceEntry {
  localLabel: string
  sourceId: string
  kind: SourceKind
  title: string
  safeUrl: string | null
  canonicalUrl: string | null
  domain: string | null
  publishedAt: string | null
  retrievedAt: number
  providerDisplayName: string | null
  snippetBasis: SnippetBasis
  supportsFacts: boolean
  verificationStatus: SourceVerificationStatus
  snippet: string
  assetName: string | null
  assetSha256: string | null
  locator: Record<string, unknown> | null
  warnings: string[]
}

export interface ExportedSourceManifest {
  entityKind: string
  entityId: string
  versionId: string | null
  attributionNote: string
  sources: ExportedSourceEntry[]
  unverifiedLabels: string[]
}

// ---------------------------------------------------------------- Agent capabilities (A/C/E/G)

export type MemoryCategory = 'creative_style' | 'workflow_format' | 'profile_context' | 'constraints' | 'name' | 'language' | 'style' | 'preference'

export interface MemoryChange { messageId: string; memory: UserMemory; updated: boolean }
export interface SmartSettings { enabled: boolean; privateSessions: string[] }
export interface UserMemory {
  hitCount: number
  sourceSessionId: string | null
  sourceSessionTitle: string | null
  id: string
  category: MemoryCategory
  content: string
  enabled: boolean
  sendToModel: boolean
  sourceConversationId: string | null
  createdAt: number
  updatedAt: number
}

export interface UserMemoryInput {
  category: MemoryCategory
  content: string
  enabled?: boolean | null
  sendToModel?: boolean | null
}

export interface UserMemoryPatch {
  id: string
  category?: MemoryCategory | null
  content?: string | null
  enabled?: boolean | null
  sendToModel?: boolean | null
}

export type MemoryProposalStatus = 'pending' | 'confirmed' | 'rejected'

export interface MemoryProposal {
  id: string
  conversationId: string
  messageId: string | null
  category: MemoryCategory
  proposedContent: string
  existingMemoryId: string | null
  existingContent: string | null
  status: MemoryProposalStatus
  createdAt: number
  resolvedAt: number | null
}

export type ComputeRunStatus =
  | 'ok'
  | 'syntaxError'
  | 'runtimeError'
  | 'timeout'
  | 'memoryLimit'
  | 'outputLimit'
  | 'cancelled'

export interface ComputeResultDetail {
  code: string
  inputLabel?: string | null
  inputSha256?: string | null
  status: ComputeRunStatus
  stdout: string
  stderr: string
  structuredResult?: unknown | null
  durationMs: number
  runtimeVersion: string
  truncated: boolean
  verified: boolean
}

export interface ComputePlatformStatus {
  available: boolean
  platform: string
  runtimeName?: string | null
  runtimeVersion?: string | null
  reason?: string | null
}

export interface MessageAssetSummary {
  assetId: string
  originalName: string
  kind: AssetKind
  mime: string
  sizeBytes: number
  localLabel?: string | null
  slice?: AssetSliceSelector | null
  selectedForSend: boolean
}

export interface ConversationAssetItem {
  asset: AssetRecord
  source: string
  displayName: string
  lastSlice?: AssetSliceSelector | null
  revoked: boolean
  updatedAt: number
}

export type TaskStepStatus =
  | 'pending'
  | 'running'
  | 'completed'
  | 'failed'
  | 'cancelled'
  | 'interrupted'

export interface TaskProgressStep {
  id: string
  seq: number
  title: string
  status: TaskStepStatus
  detail?: string | null
  toolCallId?: string | null
  sideEffectCommitted?: boolean
  revision?: number
  checkpoint?: string | null
  attempt?: number
  outputVersionId?: string | null
  updatedAt: number
}

export interface ConversationTask {
  id: string
  conversationId: string
  title: string
  status: TaskStepStatus
  requestId?: string | null
  assistantMessageId?: string | null
  completedCount: number
  totalCount: number
  steps: TaskProgressStep[]
  createdAt: number
  updatedAt: number
}

export interface TaskResumeContext {
  task: ConversationTask
  resumePrompt: string
}

// ---------------------------------------------------------------- Visual Editing (C01-C04)

export interface CompositionVisualPatch {
  nodeIds: string[]
  stylePatch?: Record<string, unknown> | null
  text?: string | null
  assetId?: string | null
}

export interface VisualNodeRect {
  x: number
  y: number
  width: number
  height: number
}

export interface VisualNodeOperation {
  op: 'move' | 'resize' | 'duplicate' | 'delete' | 'lock' | 'unlock'
  nodeId: string
  parentId?: string | null
  index?: number | null
  rect?: VisualNodeRect | null
  locked?: boolean | null
}

export interface AnnotationRegion {
  x: number
  y: number
  width: number
  height: number
  label?: string | null
}

export interface RegionAnnotationDraft {
  region: AnnotationRegion
  note: string
  proposedFragment?: string | null
}

export interface ArtifactRegionAnnotation {
  id: string
  artifactId: string
  baseVersionId: string
  region: AnnotationRegion
  note: string
  proposalId?: string | null
  status: string
}

export interface ProposalDecisionEntry {
  proposalId: string
  decision: 'accept' | 'reject' | 'keep'
}

export interface ArtifactProposalBatchDecisionInput {
  conversationId: string
  artifactId: string
  baseVersionId: string
  proposalIds: string[]
  decisions: ProposalDecisionEntry[]
}

export interface ArtifactProposalBatchDecisionResult {
  appliedVersionId?: string | null
  acceptedIds: string[]
  rejectedIds: string[]
  keptIds: string[]
}

export interface SourceByteRange {
  start: number
  end: number
}

export interface IsolatedNodeSelection {
  tag: string
  idAttr?: string | null
  sourceRange: SourceByteRange
  nodeFingerprint: string
  dynamicReadonly: boolean
  textPreview: string
}

export interface IsolatedEditOp {
  op: 'setText' | 'setAttr'
  text?: string | null
  attrName?: string | null
  attrValue?: string | null
}

export interface IsolatedVisualEditInput {
  conversationId: string
  artifactId: string
  baseVersionId: string
  sourceRange: SourceByteRange
  nodeFingerprint: string
  nonce: string
  operations: IsolatedEditOp[]
}

// ---------------------------------------------------------------- Agent Routing, Parallel Compare & Evidence (D01-D05)

export interface TaskRoutingRule {
  taskKind: string
  primaryId?: string | null
  allowedFallbacks: string[]
  consent: boolean
  updatedAt?: number
}

export interface RoutingFallbackDecision {
  selectedModelId?: string | null
  switched: boolean
  reason: string
  requiresReauth: boolean
}

export interface ParallelCompareBranch {
  runId: string
  modelId: string
  status: 'running' | 'done' | 'failed' | 'cancelled'
  content?: string | null
  usageTokens: number
  error?: string | null
}

export interface ParallelCompareRun {
  id: string
  conversationId: string
  runIds: string[]
  budget: number
  reserved: number
  usage: number
  synthesisId?: string | null
  status: 'running' | 'awaiting_synthesis' | 'completed' | 'cancelled' | 'failed'
  branches: ParallelCompareBranch[]
  createdAt: number
  updatedAt: number
}

export interface EvidenceLocateScope {
  conversationId?: string | null
  projectId?: string | null
  bindingId?: string | null
  messageId?: string | null
  artifactId?: string | null
  versionId?: string | null
}

export interface EvidenceRange {
  start: number
  end: number
  quote: string
}

export interface ClaimVerifyInput {
  claimId: string
  claimText: string
  snapshotIds: string[]
  maxAgeDays?: number | null
}

export interface EvidenceSnapshotRef {
  snapshotId: string
  bindingId?: string | null
  range?: EvidenceRange | null
  fetchedAt?: number | null
  publishedAt?: string | null
  supportsClaim: boolean
}

export interface EvidenceClaimCheck {
  claimId: string
  snapshotId?: string | null
  bindingId?: string | null
  range?: EvidenceRange | null
  fetchedAt?: number | null
  publishedAt?: string | null
  verdict: 'verified' | 'conflicting' | 'stale' | 'unverified'
  detail: string
  snapshotRefs?: EvidenceSnapshotRef[]
}

export interface SourceRefreshDiffLine {
  kind: 'added' | 'removed' | 'context'
  text: string
}

export interface SourceRefreshPreview {
  id: string
  oldSnapshotId: string
  newHash: string
  diff: SourceRefreshDiffLine[]
  bindingId: string
  changed: boolean
  offlineFallback: boolean
  confirmed: boolean
}

// ---------------------------------------------------------------- New Artifacts: Image, Sheet, Chart Binding, Slides & PPTX (E01-E06)

export interface ImageGenerateInput {
  conversationId: string
  prompt: string
  referenceIds: string[]
  count: number
  seed?: number | null
  modelId: string
  consentGranted?: boolean
}

export interface ImageCandidate {
  id: string
  index: number
  status: 'ready' | 'failed'
  seed: number
  pngBase64?: string | null
  width?: number | null
  height?: number | null
  error?: string | null
}

export interface ImageGenerateResult {
  candidates: ImageCandidate[]
  partialFailure: boolean
}

export interface ImageCropRect {
  x: number
  y: number
  width: number
  height: number
}

export interface ImagePadding {
  top: number
  right: number
  bottom: number
  left: number
}

export interface ImageCapabilities {
  inpaint: boolean
  outpaint: boolean
  crop: boolean
  upscale: boolean
  matting: boolean
}

export interface ImageEditInput {
  conversationId: string
  artifactId: string
  versionId: string
  maskId?: string | null
  crop?: ImageCropRect | null
  padding?: ImagePadding | null
  scale?: number | null
  alpha?: boolean | null
  params: Record<string, unknown>
}

export interface SheetTabSpec {
  name: string
  columnTypes: string[]
  cells: string[][]
}

export interface SheetWorkbookSpec {
  sheets: SheetTabSpec[]
  columnTypes: string[]
  cells: string[][]
  warnings?: string[]
}

export interface SheetFilterRule {
  column: number
  op: 'eq' | 'neq' | 'contains' | 'gt' | 'gte'
  value: string
}

export interface SheetPivotSpec {
  groupBy: number
  valueColumn: number
  agg: 'sum' | 'avg' | 'count'
}

export interface SheetQueryInput {
  sheetName?: string | null
  filters: SheetFilterRule[]
  pivot?: SheetPivotSpec | null
}

export interface SheetPivotRow {
  groupKey: string
  value: number
  count: number
}

export interface SheetQueryResult {
  filteredRows: string[][]
  pivotRows: SheetPivotRow[]
  total: number
}

export interface ChartDataBinding {
  id: string
  artifactId: string
  datasetArtifactId?: string | null
  datasetVersion: string
  range: string
  scriptHash: string
  seriesMap: Record<string, unknown>
  stale: boolean
  updatedAt: number
}

export interface SlideShapeSpec {
  id: string
  kind: string
  x: number
  y: number
  width: number
  height: number
  text?: string | null
  rasterized?: boolean
}

export interface SlidePageSpec {
  id: string
  title: string
  shapes: SlideShapeSpec[]
  notes: string
  script: string
  slideRevision: number
  contentHash?: string
}

export interface SlideDeckSpec {
  slideIds: string[]
  theme: string
  pages: SlidePageSpec[]
}

export interface SlidesExportOptions {
  pageSize: '16:9' | '4:3'
  shapes: SlideShapeSpec[]
  notesMode: 'speaker' | 'none'
  fontMap: Record<string, string>
}

// ---------------------------------------------------------------- Project Platform, Transfer, Custom Types & Opt-in Sync (F01-F08)

export interface BoardTransform {
  x: number
  y: number
  scale: number
}

export interface BoardNode {
  id: string
  kind: 'note' | 'asset' | 'artifact'
  label: string
  x: number
  y: number
  width: number
  height: number
  refId?: string | null
}

export interface BoardEdge {
  id: string
  fromId: string
  toId: string
  label?: string | null
}

export interface ProjectBoardState {
  projectId: string
  nodes: BoardNode[]
  edges: BoardEdge[]
  transform: BoardTransform
  updatedAt?: number
}

export interface ProjectBoardSelectionPayload {
  projectId: string
  selection: string[]
  previewItems: BoardNode[]
  consentRequired: boolean
}

export interface DependencyImpactPreview {
  fromVersion: string
  toVersion: string
  affectedIds: string[]
  cycleDetected: boolean
  warnings?: string[]
}

export interface DependencyUpdateInput {
  artifactId: string
  fromVersion: string
  toVersion: string
  updateSet: string[]
}

export interface DependencyUpdateResult {
  updatedIds: string[]
  staleIds: string[]
  preservedOldPointers: string[]
}

export interface WorkflowParamDef {
  key: string
  label: string
  required: boolean
  defaultValue?: string | null
}

export interface WorkflowStepDef {
  id: string
  title: string
  toolName?: string | null
}

export interface ProjectWorkflow {
  id: string
  projectId?: string | null
  name: string
  steps: WorkflowStepDef[]
  params: WorkflowParamDef[]
  createdAt: number
  updatedAt: number
}

export interface WorkflowRunInput {
  workflowId: string
  inputRefs: string[]
  paramValues: Record<string, string>
  toolAuthorized: boolean
  maxStepsBeforeCheckpoint?: number | null
}

export interface WorkflowRunState {
  runId: string
  workflowId: string
  status: string
  completedStepIds: string[]
  checkpoint?: string | null
  outputs: Record<string, unknown>
}

export interface StorageBlobEntry {
  hash: string
  refCount: number
  bytes: number
  projectIds: string[]
}

export interface BackupRetentionPolicy {
  retention: number
  keepLatest: boolean
}

export interface StorageCleanupPreview {
  previewId: string
  reclaimableBytes: number
  quarantinedHashes: string[]
  committed: boolean
}

export interface ProjectTransferManifest {
  schemaVersion: number
  projectId: string
  projectName: string
  checksums: Record<string, string>
  counts: Record<string, number>
  excludedCategories: string[]
}

export interface ProjectTransferImportResult {
  manifest: ProjectTransferManifest
  idMap: Record<string, string>
  importedProjectId: string
  remappedForCollision: boolean
}

export interface CustomArtifactTypeDefinition {
  typeKey: string
  schemaVersion: number
  renderer: Record<string, unknown>
  exportModes: string[]
  active?: boolean
}

export interface SyncConfig {
  enabled: boolean
  endpoint?: string | null
  projectIds: string[]
  pairedDeviceId?: string | null
  /** Persisted per-project sync scopes (versions/assets/board) so reopening settings restores them. */
  projectScopes?: SyncProjectScopeInput[]
}

export interface SyncProjectScopeInput {
  projectId: string
  selectedVersionIds: string[]
  includeAssets: boolean
  includeBoard: boolean
}

export interface SyncScopePreview {
  projectId: string
  includedVersions: string[]
  includedAssets: string[]
  includedBoard: boolean
  excludedCategories: string[]
  missingDependencies: string[]
}

export interface SyncConflictEntry {
  objectId: string
  localVersion: string
  remoteVersion: string
  keptBoth: boolean
}

export interface SyncTombstone {
  id: string
  projectId: string
  objectId: string
  deletedAt: number
  remoteConfirmed: boolean
  receiptId?: string | null
}

export interface SyncState {
  cursor: string
  tombstones: SyncTombstone[]
  conflicts: SyncConflictEntry[]
  pausedOffline: boolean
  syncedObjects: number
}

export function isAppError(e: unknown): e is AppError {
  return typeof e === 'object' && e !== null && 'kind' in e && 'message' in e
}
