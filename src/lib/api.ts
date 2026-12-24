// Typed wrappers around the Tauri commands in `src-tauri/src/commands`.
// Every function rejects with an `AppError` (see ./contract).

import { Channel, invoke } from '@tauri-apps/api/core'
import type {
  ActiveArtifactContext,
  AgentToolInfo,
  ArtifactCopyResult,
  ArtifactDiff,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactEditProposalCreateInput,
  ArtifactEditTarget,
  ArtifactEditTargetRef,
  ArtifactExportInput,
  ArtifactExportMode,
  ArtifactExportPathSelection,
  ArtifactExportPreview,
  ArtifactExportResult,
  ArtifactMultiCompareResult,
  ArtifactPreviewRegistration,
  ArtifactProposalBatchDecisionInput,
  ArtifactProposalBatchDecisionResult,
  ArtifactRegionAnnotation,
  ArtifactSummary,
  ArtifactTabLayout,
  ArtifactTargetResolved,
  ArtifactType,
  ArtifactVersion,
  WebAppFileContent,
  WebAppImportPreview,
  WebAppPreviewRegistration,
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
  BackupRetentionPolicy,
  BackupSavePathSelection,
  CapabilityCatalogStatus,
  ChartDataBinding,
  ChatEvent,
  ChatRollbackResult,
  ChatSendResult,
  ClaimVerifyInput,
  CodexAuthStart,
  CodexAuthStatus,
  CompositionVisualPatch,
  ComputePlatformStatus,
  ContextPlan,
  Conversation,
  ConversationAssetItem,
  ConversationBatchInput,
  ConversationBatchResult,
  ConversationPurgeInput,
  ConversationTask,
  CustomArtifactTypeDefinition,
  CustomStylePack,
  CustomStylePackInput,
  DependencyImpactPreview,
  DependencyUpdateInput,
  DependencyUpdateResult,
  ErrorKind,
  EvidenceClaimCheck,
  EvidenceLocateScope,
  EvidenceRange,
  ExportedSourceManifest,
  FetchOverview,
  FetchPipelineConfig,
  FetchProviderCreateInput,
  FetchProviderInfo,
  FetchProviderTestPreview,
  FetchProviderTestResult,
  FetchProviderUpdateInput,
  FetchStepTarget,
  GlobalShortcutConfig,
  HtmlCaptureMetrics,
  ImageCapabilities,
  ImageEditInput,
  ImageGenerateInput,
  ImageGenerateResult,
  IsolatedNodeSelection,
  IsolatedVisualEditInput,
  LibraryListQuery,
  LibraryListResult,
  LocalSearchCapability,
  LocalSearchQuery,
  LocalSearchRebuildResult,
  LocalSearchResult,
  LocalTemplate,
  MemoryCategory, MemoryChange, SmartSettings,
  MemoryProposal,
  MentionKind,
  MentionReference,
  Message,
  MessageCursor,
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
  ParallelCompareBranch,
  ParallelCompareRun,
  Project,
  ProjectAssetBinding,
  ProjectBoardSelectionPayload,
  ProjectBoardState,
  ProjectBrandDiffPreview,
  ProjectBrandProfile,
  ProjectDeleteImpact,
  ProjectDeleteResult,
  ProjectDetail,
  ProjectInstructionRevision,
  ProjectStyleOverride,
  ProjectSummary,
  ProjectTransferImportResult,
  ProjectTransferManifest,
  ProjectWorkflow,
  Provider,
  ProviderPatch,
  RedactedRequestPreview,
  RegionAnnotationDraft,
  RemoteModel,
  ResearchRun,
  ResearchRunDetail,
  ResearchStage,
  RoutingFallbackDecision,
  RuntimePreferences,
  RuntimePreferencesPatch,
  ScreenCaptureAnnotation,
  ScreenCaptureCommitResult,
  ScreenCaptureRequest,
  ScreenCaptureStageResult,
  SearchProviderCreateInput,
  SearchProviderInfo,
  SearchProviderTestPreview,
  SearchProviderTestResult,
  SearchProviderUpdateInput,
  SendPreviewSliceInput,
  SettingEntry,
  SheetQueryInput,
  SheetQueryResult,
  SheetWorkbookSpec,
  ShortcutBinding,
  SlidePageSpec,
  SlidesExportOptions,
  SourceRefreshPreview,
  StorageBlobEntry,
  StorageCleanupPreview,
  SyncConfig,
  SyncProjectScopeInput,
  SyncScopePreview,
  SyncState,
  SyncTombstone,
  TaskRoutingRule,
  WorkflowParamDef,
  WorkflowRunInput,
  WorkflowRunState,
  WorkflowStepDef,
  SmartFilter,
  SourceBindingView,
  StylePackDeleteImpact,
  StylePackDeleteResult,
  SystemPromptMode,
  TaskResumeContext,
  TemplateRenderResult,
  TemplateSaveInput,
  ThinkingSetting,
  ToolApprovalDecision,
  ToolApprovalPolicy,
  UserMemory,
  UserMemoryInput,
  UserMemoryPatch,
  VisionTarget,
  VisualNodeOperation,
  WebSearchResult,
  WindowBounds,
  WindowWorkspaceState,
} from './contract'

// ---- conversations

export const conversationList = () => invoke<Conversation[]>('conversation_list')

export const conversationCreate = (title?: string, projectId?: string | null) =>
  invoke<Conversation>('conversation_create', {
    title: title ?? null,
    projectId: projectId ?? null,
  })

export const conversationSetArchived = (conversationId: string, archived: boolean) =>
  invoke<Conversation>('conversation_set_archived', { conversationId, archived })

export const conversationRename = (id: string, title: string) =>
  invoke<Conversation>('conversation_rename', { id, title })

export const conversationDelete = (id: string) => invoke<void>('conversation_delete', { id })

export const conversationConfigure = (
  conversationId: string,
  systemPromptMode: SystemPromptMode,
  systemPromptOverride: string | null,
) =>
  invoke<Conversation>('conversation_configure', {
    conversationId,
    systemPromptMode,
    systemPromptOverride,
  })

export const conversationSetToolApprovalPolicy = (
  conversationId: string,
  policy: ToolApprovalPolicy,
) =>
  invoke<Conversation>('conversation_set_tool_approval_policy', {
    conversationId,
    policy,
  })

export const conversationSetWebSearchEnabled = (
  conversationId: string,
  enabled: boolean,
) =>
  invoke<Conversation>('conversation_set_web_search_enabled', {
    conversationId,
    enabled,
  })

export const conversationSetPreferredModel = (
  conversationId: string,
  modelId: string | null,
) =>
  invoke<Conversation>('conversation_set_preferred_model', {
    conversationId,
    modelId,
  })

export const messageList = (conversationId: string) =>
  invoke<Message[]>('message_list', { conversationId })

export const messageListPage = (
  conversationId: string,
  before: MessageCursor | null = null,
  after: MessageCursor | null = null,
  limit: number | null = null,
) =>
  invoke<MessagePage>('message_list_page', {
    conversationId,
    before,
    after,
    limit,
  })

export const messageListAround = (
  conversationId: string,
  targetMessageId: string,
  beforeLimit: number | null = null,
  afterLimit: number | null = null,
) =>
  invoke<MessagePage>('message_list_around', {
    conversationId,
    targetMessageId,
    beforeLimit,
    afterLimit,
  })

// ---- built-in runtime tools

export const agentToolList = () => invoke<AgentToolInfo[]>('agent_tool_list')

// ---- artifacts

export const artifactList = (conversationId: string) =>
  invoke<ArtifactSummary[]>('artifact_list', { conversationId })

export const artifactRead = (artifactId: string, versionId: string | null = null) =>
  invoke<ArtifactDocument>('artifact_read', { artifactId, versionId })

export const artifactHistory = (artifactId: string) =>
  invoke<ArtifactVersion[]>('artifact_history', { artifactId })

export const artifactCreate = (
  conversationId: string,
  artifactType: ArtifactType,
  title: string,
  content: string,
  language: string | null = null,
) => invoke<ArtifactDocument>('artifact_create', {
  conversationId,
  artifactType,
  title,
  content,
  language,
})

export const artifactUpdate = (
  artifactId: string,
  baseVersionId: string,
  content: string,
  title: string | null = null,
  changeSummary: string | null = null,
) =>
  invoke<ArtifactDocument>('artifact_update', {
    artifactId,
    baseVersionId,
    content,
    title,
    changeSummary,
  })

export const artifactRevert = (
  artifactId: string,
  baseVersionId: string,
  targetVersionId: string,
) => invoke<ArtifactDocument>('artifact_revert', { artifactId, baseVersionId, targetVersionId })

export const artifactDiff = (
  conversationId: string,
  artifactId: string,
  fromVersionId: string,
  toVersionId: string,
) =>
  invoke<ArtifactDiff>('artifact_diff', {
    conversationId,
    artifactId,
    fromVersionId,
    toVersionId,
  })

export const artifactLocateTarget = (
  conversationId: string,
  artifactId: string,
  versionId: string,
  target: ArtifactEditTarget,
) =>
  invoke<ArtifactTargetResolved>('artifact_locate_target', {
    conversationId,
    artifactId,
    versionId,
    target,
  })

export const artifactProposalList = (
  conversationId: string,
  artifactId: string | null = null,
) =>
  invoke<ArtifactEditProposal[]>('artifact_proposal_list', {
    conversationId,
    artifactId,
  })

export const artifactProposalCreate = (input: ArtifactEditProposalCreateInput) =>
  invoke<ArtifactEditProposal>('artifact_proposal_create', { input })

export const artifactProposalApply = (conversationId: string, proposalId: string) =>
  invoke<ArtifactDocument>('artifact_proposal_apply', { conversationId, proposalId })

export const artifactProposalReject = (conversationId: string, proposalId: string) =>
  invoke<ArtifactEditProposal>('artifact_proposal_reject', { conversationId, proposalId })

export const artifactExport = (input: ArtifactExportInput) =>
  invoke<ArtifactExportResult>('artifact_export', { input })

export const artifactExportPng = (input: ArtifactExportInput) =>
  invoke<ArtifactExportResult>('artifact_export_png', { input })

export const artifactExportPdf = (input: ArtifactExportInput) =>
  invoke<ArtifactExportResult>('artifact_export_pdf', { input })

export const artifactPickExportPath = (
  defaultFileName: string | null = null,
  extension: string | null = null,
) => invoke<ArtifactExportPathSelection | null>('artifact_pick_export_path', { defaultFileName, extension })

// ---- HTML artifact preview channel (in-memory, own origin; see src-tauri/src/artifact_preview.rs)

export const artifactPreviewRegister = (html: string, allowNetwork = false) =>
  invoke<ArtifactPreviewRegistration>('artifact_preview_register', { html, ...(allowNetwork ? { allowNetwork } : {}) })

export const artifactPreviewRelease = (id: string) =>
  invoke<void>('artifact_preview_release', { id })

// ---- Imported webapp snapshots (separate registration / release namespace from HTML)

export const artifactWebappPickImport = (conversationId: string) =>
  invoke<WebAppImportPreview | null>('artifact_webapp_pick_import', { conversationId })

export const artifactWebappCommitImport = (
  conversationId: string,
  importId: string,
  title: string,
  artifactId: string | null = null,
  baseVersionId: string | null = null,
) => invoke<ArtifactDocument>('artifact_webapp_commit_import', {
  conversationId, importId, title, artifactId, baseVersionId,
})

export const artifactWebappCancelImport = (importId: string) =>
  invoke<void>('artifact_webapp_cancel_import', { importId })

export const artifactWebappReadFile = (conversationId: string, artifactId: string, versionId: string, path: string) =>
  invoke<WebAppFileContent>('artifact_webapp_read_file', { conversationId, artifactId, versionId, path })

export const artifactWebappPreviewRegister = (conversationId: string, artifactId: string, versionId: string) =>
  invoke<WebAppPreviewRegistration>('artifact_webapp_preview_register', { conversationId, artifactId, versionId })

export const artifactWebappPreviewRelease = (id: string) =>
  invoke<void>('artifact_webapp_preview_release', { id })

export const artifactWebappExport = (
  conversationId: string, artifactId: string, versionId: string, path: string, allowOverwrite: boolean,
) => invoke<ArtifactExportResult>('artifact_webapp_export', { conversationId, artifactId, versionId, path, allowOverwrite })

// ---- attachments & multimodal (S2)

export const attachmentImport = (
  paths: string[],
  jobId: string | null = null,
  confirmed: boolean | null = null,
) => invoke<AssetImportResult>('attachment_import', { paths, jobId, confirmed })

export const attachmentImportBytes = (
  items: AttachmentBytesInput[],
  jobId: string | null = null,
) => invoke<AssetImportResult>('attachment_import_bytes', { items, jobId })

export const attachmentCancelParse = (jobId: string) =>
  invoke<boolean>('attachment_cancel_parse', { jobId })

export const attachmentPreview = (assetId: string) =>
  invoke<AssetPreview>('attachment_preview', { assetId })

export const attachmentExtractSlice = (assetId: string, slice: AssetSliceSelector) =>
  invoke<AssetSliceContent>('attachment_extract_slice', { assetId, slice })

export const attachmentBuildSendPreview = (
  target: VisionTarget,
  slices: SendPreviewSliceInput[],
  budgetChars: number | null = null,
) => invoke<AssetSendPreview>('attachment_build_send_preview', { target, slices, budgetChars })

export const attachmentListProject = (projectId: string) =>
  invoke<ProjectAssetBinding[]>('attachment_list_project', { projectId })

export const attachmentAttachProject = (
  projectId: string,
  assetId: string,
  displayName: string | null = null,
  selectedSlice: AssetSliceSelector | null = null,
  selectedForContext: boolean | null = null,
) =>
  invoke<ProjectAssetBinding>('attachment_attach_project', {
    projectId,
    assetId,
    displayName,
    selectedSlice,
    selectedForContext,
  })

export const attachmentDetachProject = (projectId: string, assetId: string) =>
  invoke<AssetReferenceImpact>('attachment_detach_project', { projectId, assetId })

export const attachmentReferenceImpact = (assetId: string) =>
  invoke<AssetReferenceImpact>('attachment_reference_impact', { assetId })

export const attachmentDeleteIfUnreferenced = (assetId: string) =>
  invoke<boolean>('attachment_delete_if_unreferenced', { assetId })

export const attachmentRenderPdfPageImage = (assetId: string, page: number) =>
  invoke<number[]>('attachment_render_pdf_page_image', { assetId, page })

export const attachmentBuildCitation = (
  assetId: string,
  locator: AttachmentLocator,
  snippet: string,
  localLabel: string,
  warnings: string[] | null = null,
) =>
  invoke<AssetCitation>('attachment_build_citation', {
    assetId,
    locator,
    snippet,
    localLabel,
    warnings,
  })

// ---- projects, local search & library (S3)

export const projectList = (includeArchived: boolean | null = null) =>
  invoke<ProjectSummary[]>('project_list', { includeArchived })

export const projectGet = (projectId: string) =>
  invoke<ProjectDetail>('project_get', { projectId })

export const projectCreate = (
  name: string,
  description: string | null = null,
  initialInstructions: string | null = null,
  icon: string | null = null,
) => invoke<Project>('project_create', { name, description, initialInstructions, icon })

export const projectUpdateIcon = (projectId: string, icon: string) =>
  invoke<Project>('project_update_icon', { projectId, icon })

export const projectRename = (projectId: string, name: string) =>
  invoke<Project>('project_rename', { projectId, name })

export const projectUpdateDescription = (projectId: string, description: string) =>
  invoke<Project>('project_update_description', { projectId, description })

export const projectSetArchived = (projectId: string, archived: boolean) =>
  invoke<Project>('project_set_archived', { projectId, archived })

export const projectUpdateStyleOverride = (
  projectId: string,
  styleOverride: ProjectStyleOverride | null,
) => invoke<Project>('project_update_style_override', { projectId, styleOverride })

export const projectDeleteImpact = (projectId: string) =>
  invoke<ProjectDeleteImpact>('project_delete_impact', { projectId })

export const projectDelete = (projectId: string) =>
  invoke<ProjectDeleteResult>('project_delete', { projectId })

export const projectUpdateInstructions = (projectId: string, content: string) =>
  invoke<ProjectInstructionRevision>('project_update_instructions', { projectId, content })

export const projectListInstructionRevisions = (projectId: string) =>
  invoke<ProjectInstructionRevision[]>('project_list_instruction_revisions', { projectId })

export const projectMoveConversation = (
  conversationId: string,
  projectId: string | null,
) => invoke<Conversation>('project_move_conversation', { conversationId, projectId })

export const projectListAssets = (projectId: string) =>
  invoke<ProjectAssetBinding[]>('project_list_assets', { projectId })

export const projectAttachAsset = (
  projectId: string,
  assetId: string,
  displayName: string | null = null,
  selectedSlice: AssetSliceSelector | null = null,
  selectedForContext: boolean | null = null,
) =>
  invoke<ProjectAssetBinding>('project_attach_asset', {
    projectId,
    assetId,
    displayName,
    selectedSlice,
    selectedForContext,
  })

export const projectDetachAsset = (projectId: string, assetId: string) =>
  invoke<number>('project_detach_asset', { projectId, assetId })

export const projectSetAssetSelected = (
  projectId: string,
  assetId: string,
  selectedForContext: boolean,
  selectedSlice: AssetSliceSelector | null = null,
) =>
  invoke<ProjectAssetBinding>('project_set_asset_selected', {
    projectId,
    assetId,
    selectedForContext,
    selectedSlice,
  })

export const librarySearchCapability = () =>
  invoke<LocalSearchCapability>('library_search_capability')

export const librarySearch = (query: LocalSearchQuery) =>
  invoke<LocalSearchResult>('library_search', { query })

export const librarySearchCancel = (searchId: string) =>
  invoke<boolean>('library_search_cancel', { searchId })

export const librarySearchRebuild = (searchId: string | null = null) =>
  invoke<LocalSearchRebuildResult>('library_search_rebuild', { searchId })

export const libraryListArtifacts = (query: LibraryListQuery) =>
  invoke<LibraryListResult>('library_list_artifacts', { query })

export const libraryCopyArtifact = (
  sourceArtifactId: string,
  sourceVersionId: string | null,
  targetConversationId: string,
) =>
  invoke<ArtifactCopyResult>('library_copy_artifact', {
    sourceArtifactId,
    sourceVersionId,
    targetConversationId,
  })

// ---- providers & models

export const providerList = () => invoke<Provider[]>('provider_list')

export const providerCreate = (input: NewProvider, endpointConfirmed = false) => invoke<Provider>('provider_create', { input, ...(endpointConfirmed ? { endpointConfirmed } : {}) })

export const providerUpdate = (id: string, patch: ProviderPatch, endpointConfirmed = false) =>
  invoke<Provider>('provider_update', { id, patch, ...(endpointConfirmed ? { endpointConfirmed } : {}) })

export const providerDelete = (id: string) => invoke<void>('provider_delete', { id })

export const providerSetKey = (id: string, key: string, endpointConfirmed = false) =>
  invoke<Provider>('provider_set_key', { id, key, ...(endpointConfirmed ? { endpointConfirmed } : {}) })

export const providerClearKey = (id: string) => invoke<Provider>('provider_clear_key', { id })

export const providerFetchModels = (id: string) =>
  invoke<RemoteModel[]>('provider_fetch_models', { id })

export const providerSyncStatus = (id: string) =>
  invoke<ModelSyncStatus>('provider_sync_status', { id })

export const modelList = (providerId: string) => invoke<Model[]>('model_list', { providerId })

export const modelAdd = (providerId: string, remoteId: string, name?: string) =>
  invoke<Model>('model_add', { providerId, remoteId, name: name ?? null })

export const modelDelete = (id: string) => invoke<void>('model_delete', { id })

export const modelCapabilities = (modelId: string) =>
  invoke<ModelCapabilities>('model_capabilities', { modelId })

export const modelProbe = (modelId: string, thinking: ThinkingSetting | null = null) =>
  invoke<ModelProbeResult>('model_probe', { modelId, thinking })

export const chatToolAvailability = (
  modelId: string,
  searchProviderId: string | null = null,
  conversationId: string | null = null,
  webSearchEnabled: boolean | null = null,
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
) =>
  invoke<import('./contract').ToolAvailability>('chat_tool_availability', {
    modelId,
    searchProviderId,
    conversationId,
    webSearchEnabled,
    toolApprovalPolicy,
  })

// ---- chat

function channel(onEvent: (event: ChatEvent) => void): Channel<ChatEvent> {
  const ch = new Channel<ChatEvent>()
  ch.onmessage = onEvent
  return ch
}

export const chatSend = (
  conversationId: string,
  modelId: string,
  content: string,
  thinking: ThinkingSetting | null,
  onEvent: (event: ChatEvent) => void,
  activeArtifact: ActiveArtifactContext | null = null,
  sources: AttachedSearchSource[] = [],
  searchProviderId: string | null = null,
  attachments: SendPreviewSliceInput[] = [],
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
  webSearchEnabled: boolean | null = null,
  editTarget: ArtifactEditTargetRef | null = null,
  taskKind: string | null = null,
) =>
  invoke<ChatSendResult>('chat_send', {
    conversationId,
    modelId,
    content,
    thinking,
    activeArtifact,
    sources,
    searchProviderId,
    attachments,
    toolApprovalPolicy,
    webSearchEnabled,
    editTarget,
    taskKind,
    onEvent: channel(onEvent),
  })

/** Regenerates a failed/cancelled assistant message. */
export const chatRetry = (
  assistantMessageId: string,
  modelId: string,
  thinking: ThinkingSetting | null,
  onEvent: (event: ChatEvent) => void,
  activeArtifact: ActiveArtifactContext | null = null,
  searchProviderId: string | null = null,
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
  webSearchEnabled: boolean | null = null,
  taskKind: string | null = null,
) =>
  invoke<ChatSendResult>('chat_retry', {
    assistantMessageId,
    modelId,
    thinking,
    activeArtifact,
    searchProviderId,
    toolApprovalPolicy,
    webSearchEnabled,
    taskKind,
    onEvent: channel(onEvent),
  })

/** Rewinds a conversation to right before `userMessageId` and returns its restorable payload. */
export const chatRollback = (conversationId: string, userMessageId: string) =>
  invoke<ChatRollbackResult>('chat_rollback', { conversationId, userMessageId })

/** Edits a user message in place, truncates subsequent messages, and streams a new reply. */
export const chatEditResend = (
  conversationId: string,
  userMessageId: string,
  content: string,
  modelId: string,
  thinking: ThinkingSetting | null,
  onEvent: (event: ChatEvent) => void,
  activeArtifact: ActiveArtifactContext | null = null,
  searchProviderId: string | null = null,
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
  webSearchEnabled: boolean | null = null,
  taskKind: string | null = null,
) =>
  invoke<ChatSendResult>('chat_edit_resend', {
    conversationId,
    userMessageId,
    content,
    modelId,
    thinking,
    activeArtifact,
    searchProviderId,
    toolApprovalPolicy,
    webSearchEnabled,
    taskKind,
    onEvent: channel(onEvent),
  })

export const componentHistory = (artifactId: string, componentId: string, versionId: string) =>
  invoke<{ question: string; answer: string; versionId: string }[]>('component_history', {
    artifactId,
    componentId,
    versionId,
  })
export const componentAsk = (input: {
  artifactId: string
  conversationId: string
  componentId: string
  versionId: string
  modelId: string
  prompt: string
  requestId: string
  read: string[]
  update: string[]
  create: boolean
  createParentId?: string
}) => invoke<{ answer: string; versionId: string | null }>('component_ask', { input })
export const chatCancel = (requestId: string) => invoke<void>('chat_cancel', { requestId })

export const chatApproveTool = (
  requestId: string,
  callId: string,
  approvalId: string,
  decision: ToolApprovalDecision,
) => invoke<void>('chat_approve_tool', { requestId, callId, approvalId, decision })

// ---- settings

export const settingsGet = (key: string) => invoke<string | null>('settings_get', { key })

export const settingsSet = (key: string, value: string) =>
  invoke<void>('settings_set', { key, value })

export const settingsGetAll = () => invoke<SettingEntry[]>('settings_get_all')

export const runtimePreferencesGet = () => invoke<RuntimePreferences>('runtime_preferences_get')

export const runtimePreferencesUpdate = (patch: RuntimePreferencesPatch) =>
  invoke<RuntimePreferences>('runtime_preferences_update', { patch })

// ---- custom style packs

export const stylePackList = () => invoke<CustomStylePack[]>('style_pack_list')

export const stylePackCreate = (input: CustomStylePackInput) =>
  invoke<CustomStylePack>('style_pack_create', { input })

export const stylePackUpdate = (id: string, input: CustomStylePackInput) =>
  invoke<CustomStylePack>('style_pack_update', { id, input })

export const stylePackDeleteImpact = (id: string) =>
  invoke<StylePackDeleteImpact>('style_pack_delete_impact', { id })

export const stylePackDelete = (id: string) =>
  invoke<StylePackDeleteResult>('style_pack_delete', { id })

// ---- multi-provider web search

export const searchProviderList = () => invoke<SearchProviderInfo[]>('search_provider_list')

export const searchProviderCreate = (input: SearchProviderCreateInput) =>
  invoke<SearchProviderInfo>('search_provider_create', { input })

export const searchProviderUpdate = (input: SearchProviderUpdateInput) =>
  invoke<SearchProviderInfo>('search_provider_update', { input })

export const searchProviderDelete = (id: string) => invoke<void>('search_provider_delete', { id })

export const searchProviderSetKey = (id: string, key: string) =>
  invoke<SearchProviderInfo>('search_provider_set_key', { id, key })

export const searchProviderClearKey = (id: string) =>
  invoke<SearchProviderInfo>('search_provider_clear_key', { id })

export const searchProviderTestPreview = (id: string) =>
  invoke<SearchProviderTestPreview>('search_provider_test_preview', { id })

export const searchProviderTest = (id: string) =>
  invoke<SearchProviderTestResult>('search_provider_test', { id })

export const webSearchCancel = (searchId: string) =>
  invoke<void>('web_search_cancel', { searchId })

// ---- multi-provider web fetch

export const fetchOverviewGet = () => invoke<FetchOverview>('fetch_overview_get')

export const fetchPipelineUpdate = (config: FetchPipelineConfig) =>
  invoke<FetchOverview>('fetch_pipeline_update', { config })

export const fetchProviderCreate = (input: FetchProviderCreateInput) =>
  invoke<FetchProviderInfo>('fetch_provider_create', { input })

export const fetchProviderUpdate = (input: FetchProviderUpdateInput) =>
  invoke<FetchProviderInfo>('fetch_provider_update', { input })

export const fetchProviderSetKey = (id: string, key: string) =>
  invoke<FetchProviderInfo>('fetch_provider_set_key', { id, key })

export const fetchProviderClearKey = (id: string) =>
  invoke<FetchProviderInfo>('fetch_provider_clear_key', { id })

export const fetchProviderDelete = (id: string) => invoke<void>('fetch_provider_delete', { id })

export const fetchProviderTestPreview = (id: string) =>
  invoke<FetchProviderTestPreview>('fetch_provider_test_preview', { id })

export const fetchProviderTest = (id: string) =>
  invoke<FetchProviderTestResult>('fetch_provider_test', { id })

export const fetchReusedTestPreview = (target: FetchStepTarget) =>
  invoke<FetchProviderTestPreview>('fetch_reused_test_preview', { target })

export const fetchReusedTest = (target: FetchStepTarget) =>
  invoke<FetchProviderTestResult>('fetch_reused_test', { target })

export const webSearchExecute = (
  providerId: string | null,
  expectedRevision: number | null,
  query: string,
  language: string | null = null,
  timeRange: string | null = null,
  maxResults: number | null = null,
  strictLanguageFilter: boolean | null = null,
  searchId: string | null = null,
) =>
  invoke<WebSearchResult>('web_search_execute', {
    providerId,
    expectedRevision,
    query,
    language,
    timeRange,
    maxResults,
    strictLanguageFilter,
    searchId,
  })

// ---- staged research & citations (S4)

export const researchRunCreate = (
  conversationId: string,
  goal: string,
  subquestions: string[] | null = null,
  expectedOutput: string | null = null,
  providerId: string | null = null,
  budgetLimit: number | null = null,
  requestId: string | null = null,
) =>
  invoke<ResearchRun>('research_run_create', {
    conversationId,
    goal,
    subquestions,
    expectedOutput,
    providerId,
    budgetLimit,
    requestId,
  })

export const researchRunGet = (runId: string) =>
  invoke<ResearchRunDetail>('research_run_get', { runId })

export const researchRunList = (conversationId: string) =>
  invoke<ResearchRun[]>('research_run_list', { conversationId })

export const researchRunConfirm = (runId: string, budgetLimit: number | null = null) =>
  invoke<ResearchRun>('research_run_confirm', { runId, budgetLimit })

export const researchRunExecute = (
  runId: string,
  modelId: string,
  thinking: ThinkingSetting | null,
  onEvent: (event: ChatEvent) => void,
) =>
  invoke<ResearchRunDetail>('research_run_execute', {
    runId,
    modelId,
    thinking,
    onEvent: channel(onEvent),
  })

export const researchRunAdvance = (runId: string, stage: ResearchStage) =>
  invoke<ResearchRun>('research_run_advance', { runId, stage })

export const researchRunUpdateBudget = (runId: string, budgetLimit: number) =>
  invoke<ResearchRun>('research_run_update_budget', { runId, budgetLimit })

export const researchRunResumeConfirm = (
  runId: string,
  goal: string | null = null,
  budgetLimit: number | null = null,
) => invoke<ResearchRun>('research_run_resume_confirm', { runId, goal, budgetLimit })

export const researchRunCancel = (runId: string) =>
  invoke<ResearchRun>('research_run_cancel', { runId })

export const researchRunReject = (runId: string) =>
  invoke<ResearchRun>('research_run_reject', { runId })

export const sourcesForMessage = (messageId: string) =>
  invoke<SourceBindingView[]>('sources_for_message', { messageId })

export const sourcesForMessages = (conversationId: string, messageIds: string[]) =>
  invoke<Record<string, SourceBindingView[]>>('sources_for_messages', {
    conversationId,
    messageIds,
  })

export const sourcesForArtifactVersion = (artifactId: string, versionId: string) =>
  invoke<SourceBindingView[]>('sources_for_artifact_version', { artifactId, versionId })

export const sourcesExportManifest = (
  entityKind: string,
  entityId: string,
  versionId: string | null,
  content: string,
) =>
  invoke<ExportedSourceManifest>('sources_export_manifest', {
    entityKind,
    entityId,
    versionId,
    content,
  })

export const manualSearchWithSnapshot = (
  conversationId: string,
  runId: string | null,
  callId: string | null,
  providerId: string | null,
  expectedRevision: number | null,
  query: string,
  language: string | null = null,
  timeRange: string | null = null,
  maxResults: number | null = null,
  strictLanguageFilter: boolean | null = null,
) =>
  invoke<SourceBindingView[]>('manual_search_with_snapshot', {
    conversationId,
    runId,
    callId,
    providerId,
    expectedRevision,
    query,
    language,
    timeRange,
    maxResults,
    strictLanguageFilter,
  })

// ---- capability catalog & backup/restore (S5)

export const capabilityCatalogStatus = () =>
  invoke<CapabilityCatalogStatus>('capability_catalog_status')

export const capabilityCatalogSync = () =>
  invoke<CapabilityCatalogStatus>('capability_catalog_sync')

export const backupPickExportPath = (defaultFileName: string | null = null) =>
  invoke<BackupSavePathSelection | null>('backup_pick_export_path', { defaultFileName })

export const backupPickRestorePath = () =>
  invoke<string | null>('backup_pick_restore_path')

export const backupExport = (destinationPath: string, allowOverwrite = false) =>
  invoke<BackupExportResult>('backup_export', { destinationPath, allowOverwrite })

export const backupInspectArchive = (archivePath: string) =>
  invoke<BackupPreview>('backup_inspect_archive', { archivePath })

export const backupRestoreConfirm = (
  archivePath: string,
  expectedArchiveSha256: string,
) => invoke<BackupRestoreResult>('backup_restore_confirm', { archivePath, expectedArchiveSha256 })

// ---- MCP client configurations and sessions

export const mcpServerList = () => invoke<McpServerInfo[]>('mcp_server_list')

export const mcpServerSave = (input: McpServerInput) =>
  invoke<McpServerInfo>('mcp_server_save', { input })

export const mcpServerRemove = (serverId: string) =>
  invoke<void>('mcp_server_remove', { serverId })

export const mcpServerConnect = (serverId: string) =>
  invoke<McpServerInfo>('mcp_server_connect', { serverId })

export const mcpServerDisconnect = (serverId: string) =>
  invoke<McpServerInfo>('mcp_server_disconnect', { serverId })

export const mcpServerSetCredential = (serverId: string, name: string, secret: string) =>
  invoke<void>('mcp_server_set_credential', { serverId, name, secret })

export const mcpServerClearCredential = (serverId: string, name: string) =>
  invoke<void>('mcp_server_clear_credential', { serverId, name })

// ---- codex oauth

export const openExternalUrl = (url: string) => invoke<void>('open_external_url', { url })

export const codexLoginStart = (providerId?: string | null) =>
  invoke<CodexAuthStart>('codex_login_start', { providerId: providerId ?? null })

export const codexLoginStatus = (loginId: string) =>
  invoke<CodexAuthStatus>('codex_login_status', { loginId })

export const codexLoginCompleteUrl = (loginId: string, callbackUrl: string) =>
  invoke<Provider>('codex_login_complete_url', { loginId, callbackUrl })

export const codexLoginCancel = (loginId: string) =>
  invoke<void>('codex_login_cancel', { loginId })

export const codexLogout = (providerId: string) => invoke<Provider>('codex_logout', { providerId })

// ---- user memories & proposals

export const smartSettings = (session: string | null = null, value: boolean | null = null) =>
  invoke<SmartSettings>('smart_settings', { session, value })
export const memoryChanges = (session: string) => invoke<MemoryChange[]>('memory_changes', { session })
export const memoryUndo = (messageId: string, id: string) => invoke<void>('memory_undo', { messageId, id })

export const memoryList = () => invoke<UserMemory[]>('memory_list')

export const memoryCreate = (input: UserMemoryInput, sourceConversationId?: string | null) =>
  invoke<UserMemory>('memory_create', {
    input,
    sourceConversationId: sourceConversationId ?? null,
  })

export const memoryUpdate = (patch: UserMemoryPatch) =>
  invoke<UserMemory>('memory_update', { patch })

export const memoryDelete = (id: string) => invoke<void>('memory_delete', { id })

export const memoryClearAll = () => invoke<number>('memory_clear_all')

export const memoryProposalList = (conversationId: string) =>
  invoke<MemoryProposal[]>('memory_proposal_list', { conversationId })

export const memoryProposalConfirm = (
  proposalId: string,
  editedContent?: string | null,
  editedCategory?: MemoryCategory | null,
) =>
  invoke<UserMemory>('memory_proposal_confirm', {
    proposalId,
    editedContent: editedContent ?? null,
    editedCategory: editedCategory ?? null,
  })

export const memoryProposalReject = (proposalId: string) =>
  invoke<MemoryProposal>('memory_proposal_reject', { proposalId })

// ---- conversation task progress

export const taskProgressList = (conversationId: string) =>
  invoke<ConversationTask[]>('task_progress_list', { conversationId })

export const taskProgressCancel = (conversationId: string, taskId: string) =>
  invoke<ConversationTask>('task_progress_cancel', { conversationId, taskId })

export const taskProgressPrepareResume = (conversationId: string, taskId: string) =>
  invoke<TaskResumeContext>('task_progress_prepare_resume', { conversationId, taskId })

export const taskProgressDismiss = (conversationId: string, taskId: string) =>
  invoke<void>('task_progress_dismiss', { conversationId, taskId })

// ---- conversation-scoped attachments

export const attachmentListConversation = (conversationId: string) =>
  invoke<ConversationAssetItem[]>('attachment_list_conversation', { conversationId })

export const attachmentRevokeConversation = (conversationId: string, assetId: string) =>
  invoke<boolean>('attachment_revoke_conversation', { conversationId, assetId })

export const attachmentPickFiles = () => invoke<string[]>('attachment_pick_files')

// ---- isolated compute status

export const computePlatformStatus = () =>
  invoke<ComputePlatformStatus>('compute_platform_status')

// ---- privacy, strict offline & outbound audit (F06)

export const strictOfflineSet = (offline: boolean) =>
  invoke<RuntimePreferences>('strict_offline_set', { offline })

export const outboundAuditList = (limit: number | null = null) =>
  invoke<OutboundAuditEntry[]>('outbound_audit_list', { limit })

export const outboundAuditClear = () =>
  invoke<number>('outbound_audit_clear')

// ---- artifact version meta, branching, multi-compare, preview measure, export preview & offline zip (A02-A07)

export const artifactSetVersionMeta = (
  conversationId: string,
  artifactId: string,
  versionId: string,
  label: string | null = null,
  clearLabel = false,
  milestone: boolean | null = null,
) =>
  invoke<ArtifactVersion>('artifact_set_version_meta', {
    conversationId,
    artifactId,
    versionId,
    label,
    clearLabel,
    milestone,
  })

export const artifactBranch = (
  conversationId: string,
  artifactId: string,
  fromVersionId: string,
  content: string,
  branchLabel: string | null = null,
  title: string | null = null,
) =>
  invoke<ArtifactDocument>('artifact_branch', {
    conversationId,
    artifactId,
    fromVersionId,
    branchLabel,
    content,
    title,
  })

export const artifactCompareMulti = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  compareIds: string[],
) =>
  invoke<ArtifactMultiCompareResult>('artifact_compare_multi', {
    conversationId,
    artifactId,
    baseVersionId,
    compareIds,
  })

export const artifactPreviewMeasure = (
  html: string,
  viewportWidth: number,
  viewportHeight: number,
  maxSingleHeight: number | null = null,
) =>
  invoke<HtmlCaptureMetrics>('artifact_preview_measure', {
    html,
    viewportWidth,
    viewportHeight,
    maxSingleHeight,
  })

export const artifactExportPreview = (
  conversationId: string,
  artifactId: string,
  mode: ArtifactExportMode,
  versionId: string | null = null,
  pageBreaks: number[] | null = null,
  knownLocalPaths: string[] | null = null,
  pdfHtml: string | null = null,
) =>
  invoke<ArtifactExportPreview>('artifact_export_preview', {
    conversationId,
    artifactId,
    versionId,
    mode,
    pageBreaks,
    knownLocalPaths,
    pdfHtml,
  })

export const artifactExportZip = (
  conversationId: string,
  artifactId: string,
  targetPath: string,
  versionId: string | null = null,
  allowOverwrite = false,
  localAssets: Array<[string, string]> | null = null,
) =>
  invoke<OfflineZipManifest>('artifact_export_zip', {
    conversationId,
    artifactId,
    versionId,
    targetPath,
    allowOverwrite,
    localAssets,
  })

// ---- shortcuts, favorites, smart filters, batch ops, trash, detached windows & screen capture (A08-A13)

export const shortcutBindingsGet = () =>
  invoke<ShortcutBinding[]>('shortcut_bindings_get')

export const shortcutBindingsSet = (bindings: ShortcutBinding[]) =>
  invoke<ShortcutBinding[]>('shortcut_bindings_set', { bindings })

export const messageSetFavorite = (messageId: string, favorite: boolean) =>
  invoke<Message>('message_set_favorite', { messageId, favorite })

export const messageListFavorites = (projectId: string | null = null) =>
  invoke<Message[]>('message_list_favorites', { projectId })

export const smartFilterList = (projectId: string | null = null) =>
  invoke<SmartFilter[]>('smart_filter_list', { projectId })

export const smartFilterSave = (
  name: string,
  filterAst: Record<string, unknown>,
  projectId: string | null = null,
  id: string | null = null,
) =>
  invoke<SmartFilter>('smart_filter_save', { id, name, projectId, filterAst })

export const smartFilterDelete = (id: string) =>
  invoke<void>('smart_filter_delete', { id })

export const conversationBatchAction = (input: ConversationBatchInput) =>
  invoke<ConversationBatchResult>('conversation_batch_action', { input })

export const conversationPickExportDir = () =>
  invoke<string | null>('conversation_pick_export_dir')

export const conversationListTrash = () =>
  invoke<Conversation[]>('conversation_list_trash')

export const conversationTrash = (conversationId: string) =>
  invoke<Conversation>('conversation_trash', { conversationId })

export const conversationRestore = (
  conversationId: string,
  fallbackProjectId: string | null = null,
) =>
  invoke<Conversation>('conversation_restore', { conversationId, fallbackProjectId })

export const conversationPurge = (input: ConversationPurgeInput) =>
  invoke<void>('conversation_purge', { input })

export const windowDetachConversation = (
  conversationId: string,
  viewMode: string | null = null,
  bounds: WindowBounds | null = null,
) =>
  invoke<WindowWorkspaceState>('window_detach_conversation', {
    conversationId,
    viewMode,
    bounds,
  })

export const windowReclaimBounds = (
  windowId: string,
  bounds: WindowBounds,
  screenWidth: number | null = null,
  screenHeight: number | null = null,
) =>
  invoke<WindowWorkspaceState>('window_reclaim_bounds', {
    windowId,
    bounds,
    screenWidth,
    screenHeight,
  })

export const windowSummonMain = () =>
  invoke<WindowWorkspaceState>('window_summon_main')

export const windowGlobalShortcutGet = () =>
  invoke<GlobalShortcutConfig>('window_global_shortcut_get')

export const windowGlobalShortcutSet = (enabled: boolean, chord: string) =>
  invoke<GlobalShortcutConfig>('window_global_shortcut_set', { enabled, chord })

export const captureScreenRegion = (request: ScreenCaptureRequest) =>
  invoke<ScreenCaptureStageResult>('capture_screen_region', { request })

export const captureCommitAnnotated = (
  annotation: ScreenCaptureAnnotation,
  flattenedPngBase64: string | null = null,
) =>
  invoke<ScreenCaptureCommitResult>('capture_commit_annotated', {
    annotation,
    flattenedPngBase64,
  })

export const captureCancelTemp = (tempId: string) =>
  invoke<boolean>('capture_cancel_temp', { tempId })

// ---- creative assets: tabs, message branching, @-mentions, brands, templates, context & ephemeral (B01-B07)

export const artifactTabsGet = (conversationId: string) =>
  invoke<ArtifactTabLayout>('artifact_tabs_get', { conversationId })

export const artifactTabsSave = (layout: ArtifactTabLayout) =>
  invoke<ArtifactTabLayout>('artifact_tabs_save', { layout })

export const chatBranchRetry = (
  conversationId: string,
  parentMessageId: string,
  modelId: string,
  content: string | null = null,
  requestId: string | null = null,
) =>
  invoke<Message>('chat_branch_retry', {
    conversationId,
    parentMessageId,
    modelId,
    content,
    requestId,
  })

export const messageSelectVariant = (
  conversationId: string,
  parentMessageId: string,
  variantId: string,
) =>
  invoke<Message>('message_select_variant', {
    conversationId,
    parentMessageId,
    variantId,
  })

export const mentionSearchCandidates = (
  conversationId: string,
  query: string,
  kind: MentionKind | null = null,
) =>
  invoke<MentionReference[]>('mention_search_candidates', {
    conversationId,
    query,
    kind,
  })

export const mentionResolveAndVerify = (
  conversationId: string,
  mentions: MentionReference[],
) =>
  invoke<MentionReference[]>('mention_resolve_and_verify', {
    conversationId,
    mentions,
  })

export const projectBrandGet = (projectId: string) =>
  invoke<ProjectBrandProfile>('project_brand_get', { projectId })

export const projectBrandSave = (
  projectId: string,
  palette: Record<string, unknown>,
  fontRefs: string[],
  assetIds: string[],
) =>
  invoke<ProjectBrandProfile>('project_brand_save', {
    projectId,
    palette,
    fontRefs,
    assetIds,
  })

export const projectBrandPreviewDiff = (
  projectId: string,
  palette: Record<string, unknown>,
  fontRefs: string[],
  assetIds: string[],
) =>
  invoke<ProjectBrandDiffPreview>('project_brand_preview_diff', {
    projectId,
    palette,
    fontRefs,
    assetIds,
  })

export const templateList = () => invoke<LocalTemplate[]>('template_list')

export const templateSave = (input: TemplateSaveInput) =>
  invoke<LocalTemplate>('template_save', { input })

export const templateRender = (id: string, values: Record<string, string>) =>
  invoke<TemplateRenderResult>('template_render', { id, values })

export const templateExport = (id: string) =>
  invoke<string>('template_export', { id })

export const templateImport = (rawJson: string) =>
  invoke<LocalTemplate>('template_import', { rawJson })

export const contextPlanInspect = (conversationId: string, modelId: string | null = null) =>
  invoke<ContextPlan>('context_plan_inspect', { conversationId, modelId })

export const contextItemSetPolicy = (
  conversationId: string,
  itemId: string,
  itemKind: string,
  pinned: boolean,
  excluded: boolean,
  tokenEstimate: number | null = null,
  modelId: string | null = null,
) =>
  invoke<ContextPlan>('context_item_set_policy', {
    conversationId,
    itemId,
    itemKind,
    pinned,
    excluded,
    tokenEstimate,
    modelId,
  })

export const contextSummaryUpdate = (
  conversationId: string,
  summaryText: string,
  undo = false,
  modelId: string | null = null,
) =>
  invoke<ContextPlan>('context_summary_update', {
    conversationId,
    summaryText,
    undo,
    modelId,
  })

export const ephemeralSessionCreate = (title: string | null = null) =>
  invoke<Conversation>('ephemeral_session_create', { title })

export const ephemeralSessionClose = (conversationId: string) =>
  invoke<boolean>('ephemeral_session_close', { conversationId })

export const chatPreviewRedactedRequest = (
  conversationId: string,
  modelId: string,
  draftContent: string,
  ephemeral = false,
  attachments: SendPreviewSliceInput[] = [],
  sources: AttachedSearchSource[] = [],
  editTarget: ArtifactEditTargetRef | null = null,
  activeArtifact: ActiveArtifactContext | null = null,
  searchProviderId: string | null = null,
  webSearchEnabled: boolean | null = null,
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
) =>
  invoke<RedactedRequestPreview>('chat_preview_redacted_request', {
    conversationId,
    modelId,
    draftContent,
    ephemeral,
    attachments,
    sources,
    editTarget,
    activeArtifact,
    searchProviderId,
    webSearchEnabled,
    toolApprovalPolicy,
  })

// ---- visual editing: Composition, node ops, region annotations/batch proposals & isolated HTML/SVG (C01-C04)

export const artifactApplyVisualPatch = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  patch: CompositionVisualPatch,
) =>
  invoke<ArtifactDocument>('artifact_apply_visual_patch', {
    conversationId,
    artifactId,
    baseVersionId,
    patch,
  })

export const artifactApplyNodeOps = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  operations: VisualNodeOperation[],
) =>
  invoke<ArtifactDocument>('artifact_apply_node_ops', {
    conversationId,
    artifactId,
    baseVersionId,
    operations,
  })

export const artifactRegionAnnotationsBatch = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  items: RegionAnnotationDraft[],
) =>
  invoke<ArtifactRegionAnnotation[]>('artifact_region_annotations_batch', {
    conversationId,
    artifactId,
    baseVersionId,
    items,
  })

export const artifactProposalResolveBatch = (input: ArtifactProposalBatchDecisionInput) =>
  invoke<ArtifactProposalBatchDecisionResult>('artifact_proposal_resolve_batch', { input })

export const artifactIsolatedInspectTree = (
  conversationId: string,
  artifactId: string,
  versionId: string | null = null,
) =>
  invoke<IsolatedNodeSelection[]>('artifact_isolated_inspect_tree', {
    conversationId,
    artifactId,
    versionId,
  })

export const artifactIsolatedIssueNonce = () =>
  invoke<string>('artifact_isolated_issue_nonce')

export const artifactIsolatedApplyEdits = (input: IsolatedVisualEditInput) =>
  invoke<ArtifactDocument>('artifact_isolated_apply_edits', { input })

// ---- agent routing, parallel compare, task control & evidence (D01-D05)

export const routingRulesGet = () => invoke<TaskRoutingRule[]>('routing_rules_get')

export const routingRulesSave = (rules: TaskRoutingRule[]) =>
  invoke<TaskRoutingRule[]>('routing_rules_save', { rules })

export const routingResolveFallback = (
  taskKind: string,
  errorKind: ErrorKind,
  availableModelIds: string[],
) =>
  invoke<RoutingFallbackDecision>('routing_resolve_fallback', {
    taskKind,
    errorKind,
    availableModelIds,
  })

export const compareRunStart = (
  conversationId: string,
  modelIds: string[],
  budgetTokens: number,
  perRunEstimate: number | null = null,
  synthesisReserve: number | null = null,
  projectId: string | null = null,
) =>
  invoke<ParallelCompareRun>('compare_run_start', {
    conversationId,
    modelIds,
    budgetTokens,
    perRunEstimate,
    synthesisReserve,
    projectId,
  })

export const compareRunGet = (
  compareId: string,
  conversationId: string | null = null,
  projectId: string | null = null,
) =>
  invoke<ParallelCompareRun>('compare_run_get', {
    compareId,
    conversationId,
    projectId,
  })

export const compareRunList = (
  conversationId: string,
  projectId: string | null = null,
) =>
  invoke<ParallelCompareRun[]>('compare_run_list', {
    conversationId,
    projectId,
  })

export const compareRunSynthesize = (
  compareId: string,
  branchResults: ParallelCompareBranch[],
  synthesisTokens: number | null = null,
  conversationId: string | null = null,
  projectId: string | null = null,
) =>
  invoke<ParallelCompareRun>('compare_run_synthesize', {
    compareId,
    branchResults,
    synthesisTokens,
    conversationId,
    projectId,
  })

export const compareRunCancel = (
  compareId: string,
  conversationId: string | null = null,
  projectId: string | null = null,
) =>
  invoke<ParallelCompareRun>('compare_run_cancel', {
    compareId,
    conversationId,
    projectId,
  })

export const taskProgressPause = (
  conversationId: string,
  taskId: string,
  checkpoint: string | null = null,
  outputVersionId: string | null = null,
) =>
  invoke<ConversationTask>('task_progress_pause', {
    conversationId,
    taskId,
    checkpoint,
    outputVersionId,
  })

export const taskProgressResume = (conversationId: string, taskId: string) =>
  invoke<ConversationTask>('task_progress_resume', { conversationId, taskId })

export const taskProgressSkipStep = (
  conversationId: string,
  taskId: string,
  stepId: string,
) =>
  invoke<ConversationTask>('task_progress_skip_step', {
    conversationId,
    taskId,
    stepId,
  })

export const taskProgressRetryStep = (
  conversationId: string,
  taskId: string,
  stepId: string,
) =>
  invoke<ConversationTask>('task_progress_retry_step', {
    conversationId,
    taskId,
    stepId,
  })

export const taskProgressEditSteps = (
  conversationId: string,
  taskId: string,
  edits: Array<[string, string]>,
) =>
  invoke<ConversationTask>('task_progress_edit_steps', {
    conversationId,
    taskId,
    edits,
  })

export const taskProgressSupplement = (
  conversationId: string,
  taskId: string,
  note: string,
) =>
  invoke<ConversationTask>('task_progress_supplement', {
    conversationId,
    taskId,
    note,
  })

export const evidenceVerifyClaims = (
  conversationId: string,
  claims: ClaimVerifyInput[],
) =>
  invoke<EvidenceClaimCheck[]>('evidence_verify_claims', {
    conversationId,
    claims,
  })

export const evidenceLocateQuote = (
  snapshotId: string,
  quote: string,
  scope: EvidenceLocateScope = {},
) =>
  invoke<EvidenceRange>('evidence_locate_quote', {
    snapshotId,
    quote,
    conversationId: scope.conversationId ?? null,
    projectId: scope.projectId ?? null,
    bindingId: scope.bindingId ?? null,
    messageId: scope.messageId ?? null,
    artifactId: scope.artifactId ?? null,
    versionId: scope.versionId ?? null,
  })

export const sourceSnapshotRefresh = (
  bindingId: string,
  oldSnapshotId: string,
  fetchedContent: string | null = null,
  conversationId: string | null = null,
) =>
  invoke<SourceRefreshPreview>('source_snapshot_refresh', {
    bindingId,
    oldSnapshotId,
    fetchedContent,
    conversationId,
  })

export const sourceBindingConfirmUpdate = (refreshId: string, confirm: boolean) =>
  invoke<SourceRefreshPreview>('source_binding_confirm_update', {
    refreshId,
    confirm,
  })

// ---- new artifact types: Image, Sheet, Chart Data Binding, Slides & PPTX (E01-E06)

export const imageGenerateCandidates = (input: ImageGenerateInput) =>
  invoke<ImageGenerateResult>('image_generate_candidates', { input })

export const imageCommitCandidate = (
  conversationId: string,
  candidateId: string,
  title: string | null = null,
) =>
  invoke<ArtifactDocument>('image_commit_candidate', {
    conversationId,
    candidateId,
    title,
  })

export const imageEditApply = (input: ImageEditInput) =>
  invoke<ArtifactDocument>('image_edit_apply', { input })

export const imageCapabilitiesGet = (modelId: string | null = null) =>
  invoke<ImageCapabilities>('image_capabilities_get', { modelId })

export const sheetImportFile = (
  conversationId: string,
  title: string,
  format: string,
  rawContent: string,
) =>
  invoke<ArtifactDocument>('sheet_import_file', {
    conversationId,
    title,
    format,
    rawContent,
  })

export const sheetUpdateCells = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  workbook: SheetWorkbookSpec,
) =>
  invoke<ArtifactDocument>('sheet_update_cells', {
    conversationId,
    artifactId,
    baseVersionId,
    workbook,
  })

export const sheetQueryPivot = (
  conversationId: string,
  artifactId: string,
  query: SheetQueryInput,
  versionId: string | null = null,
) =>
  invoke<SheetQueryResult>('sheet_query_pivot', {
    conversationId,
    artifactId,
    versionId,
    query,
  })

export const sheetExportFile = (
  conversationId: string,
  artifactId: string,
  targetPath: string,
  format: 'csv' | 'xlsx',
  allowOverwrite = false,
) =>
  invoke<{ path: string; format: string; warnings: string[] }>('sheet_export_file', {
    conversationId,
    artifactId,
    targetPath,
    format,
    allowOverwrite,
  })

export const sheetRunPythonAnalysis = (
  conversationId: string,
  datasetArtifactId: string,
  range: string,
  script: string,
  query: SheetQueryInput,
) =>
  invoke<Record<string, unknown>>('sheet_run_python_analysis', {
    conversationId,
    datasetArtifactId,
    range,
    script,
    query,
  })

export const chartBindDataset = (
  artifactId: string,
  datasetArtifactId: string | null,
  datasetVersion: string,
  range: string,
  scriptHash: string,
  seriesMap: Record<string, unknown>,
) =>
  invoke<ChartDataBinding>('chart_bind_dataset', {
    artifactId,
    datasetArtifactId,
    datasetVersion,
    range,
    scriptHash,
    seriesMap,
  })

export const chartDataBindingGet = (bindingId: string) =>
  invoke<ChartDataBinding>('chart_data_binding_get', { bindingId })

export const chartRecomputeBinding = (
  bindingId: string,
  newDatasetVersion: string | null = null,
  newSeriesMap: Record<string, unknown> | null = null,
) =>
  invoke<ChartDataBinding>('chart_recompute_binding', {
    bindingId,
    newDatasetVersion,
    newSeriesMap,
  })

export const slidesReorder = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  slideIds: string[],
) =>
  invoke<ArtifactDocument>('slides_reorder', {
    conversationId,
    artifactId,
    baseVersionId,
    slideIds,
  })

export const slidesUpdatePage = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  page: SlidePageSpec,
  theme: string | null = null,
) =>
  invoke<ArtifactDocument>('slides_update_page', {
    conversationId,
    artifactId,
    baseVersionId,
    page,
    theme,
  })

export const slidesRedoSinglePage = (
  conversationId: string,
  artifactId: string,
  baseVersionId: string,
  slideId: string,
  newTitle: string,
  newNotes: string | null = null,
) =>
  invoke<ArtifactDocument>('slides_redo_single_page', {
    conversationId,
    artifactId,
    baseVersionId,
    slideId,
    newTitle,
    newNotes,
  })

export const artifactExportPptx = (
  conversationId: string,
  artifactId: string,
  targetPath: string,
  options: SlidesExportOptions,
  versionId: string | null = null,
  allowOverwrite = false,
) =>
  invoke<ArtifactExportResult>('artifact_export_pptx', {
    conversationId,
    artifactId,
    versionId,
    targetPath,
    options,
    allowOverwrite,
  })

// ---- project board, dependencies, workflows, storage, transfer, custom types & sync (F01-F08)

export const projectBoardGet = (projectId: string) =>
  invoke<ProjectBoardState>('project_board_get', { projectId })

export const projectBoardSave = (board: ProjectBoardState) =>
  invoke<ProjectBoardState>('project_board_save', { board })

export const projectBoardBuildAiPreview = (projectId: string, selection: string[]) =>
  invoke<ProjectBoardSelectionPayload>('project_board_build_ai_preview', {
    projectId,
    selection,
  })

export const artifactDependencyLink = (
  sourceArtifactId: string,
  targetArtifactId: string,
  pinnedVersionId: string | null = null,
) =>
  invoke<boolean>('artifact_dependency_link', {
    sourceArtifactId,
    targetArtifactId,
    pinnedVersionId,
  })

export const artifactDependencyImpact = (
  sourceArtifactId: string,
  fromVersion: string,
  toVersion: string,
) =>
  invoke<DependencyImpactPreview>('artifact_dependency_impact', {
    sourceArtifactId,
    fromVersion,
    toVersion,
  })

export const artifactDependencyUpdateSelected = (input: DependencyUpdateInput) =>
  invoke<DependencyUpdateResult>('artifact_dependency_update_selected', { input })

export const workflowSaveFromSession = (
  projectId: string | null,
  name: string,
  steps: WorkflowStepDef[],
  paramsDef: WorkflowParamDef[],
) =>
  invoke<ProjectWorkflow>('workflow_save_from_session', {
    projectId,
    name,
    steps,
    paramsDef,
  })

export const workflowList = (projectId: string | null = null) =>
  invoke<ProjectWorkflow[]>('workflow_list', { projectId })

export const workflowRunStart = (input: WorkflowRunInput) =>
  invoke<WorkflowRunState>('workflow_run_start', { input })

export const workflowRunResume = (runId: string, toolAuthorized: boolean) =>
  invoke<WorkflowRunState>('workflow_run_resume', { runId, toolAuthorized })

export const storageUsageReport = () => invoke<StorageBlobEntry[]>('storage_usage_report')

export const storageCleanupPreview = () =>
  invoke<StorageCleanupPreview>('storage_cleanup_preview')

export const storageCleanupCommit = (previewId: string) =>
  invoke<StorageCleanupPreview>('storage_cleanup_commit', { previewId })

export const backupRetentionApply = (policy: BackupRetentionPolicy) =>
  invoke<string[]>('backup_retention_apply', { policy })

export const projectTransferExport = (
  projectId: string,
  targetPath: string,
  allowOverwrite = false,
) =>
  invoke<ProjectTransferManifest>('project_transfer_export', {
    projectId,
    targetPath,
    allowOverwrite,
  })

export const projectTransferInspect = (archivePath: string) =>
  invoke<ProjectTransferManifest>('project_transfer_inspect', { archivePath })

export const projectTransferImport = (archivePath: string) =>
  invoke<ProjectTransferImportResult>('project_transfer_import', { archivePath })

export const customArtifactTypeRegister = (definition: CustomArtifactTypeDefinition) =>
  invoke<CustomArtifactTypeDefinition>('custom_artifact_type_register', {
    definition: { ...definition, typeKey: definition.typeKey.trim() },
  })

export const customArtifactTypeList = () =>
  invoke<CustomArtifactTypeDefinition[]>('custom_artifact_type_list')

export const customArtifactTypeUnregister = (typeKey: string) =>
  invoke<boolean>('custom_artifact_type_unregister', { typeKey: typeKey.trim() })

export const syncConfigGet = () => invoke<SyncConfig>('sync_config_get')

export const syncPreviewScope = (
  projectId: string,
  selectedVersionIds: string[],
  includeBoard = false,
  includeAssets = false,
) =>
  invoke<SyncScopePreview>('sync_preview_scope', {
    projectId,
    selectedVersionIds,
    includeBoard,
    includeAssets,
  })

export const syncEnable = (
  endpoint: string,
  projectIds: string[],
  pairedDeviceId: string,
  selectedVersionIds: string[] | null = null,
  includeAssets = false,
  includeBoard = false,
  pairingSecret: string | null = null,
  projectScopes: SyncProjectScopeInput[] | null = null,
) =>
  invoke<SyncConfig>('sync_enable', {
    endpoint,
    projectIds,
    pairedDeviceId,
    selectedVersionIds,
    includeAssets,
    includeBoard,
    pairingSecret,
    projectScopes,
  })

export const syncRunOnce = () =>
  invoke<SyncState>('sync_run_once', {})

export const syncDisableAndRevoke = () => invoke<SyncConfig>('sync_disable_and_revoke')

export const syncConfirmRemoteDelete = (
  projectId: string,
  objectId: string,
  confirmed: boolean,
) =>
  // Never forward a client-provided receipt: remote deletion is only "verified" when the
  // backend's own DELETE request succeeds and it returns the server receipt id.
  invoke<SyncTombstone>('sync_confirm_remote_delete', {
    projectId,
    objectId,
    confirmed,
    remoteReceiptId: null,
  })
