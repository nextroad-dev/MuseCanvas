// App-wide state over the typed api. A tiny external store read through
// `useSyncExternalStore`; no state library needed at this size.

import { useSyncExternalStore } from 'react'
import { requestEditorLeave } from '@/lib/editor-leave-guard'
import { classifyChatTaskKind } from '@/features/chat/task-kind'
import { api as defaultApi, type Api } from '@/lib/backend'

let api: Api = defaultApi

/** @internal Test hook to override backend API methods without global module mocks. */
export function __setStoreApiForTest(override: Partial<Api> | null) {
  if (!override) {
    api = defaultApi
    return
  }
  let syntheticPage: Api['messageListPage'] | undefined
  // Backwards-compatible shim for unit tests that only mock `messageList`:
  // synthesize a single-page `messageListPage` response from `override.messageList`.
  if (override.messageList && !override.messageListPage) {
    const customList = override.messageList
    syntheticPage = async (
      cid: string,
      before: MessageCursor | null = null,
      after: MessageCursor | null = null,
    ): Promise<MessagePage> => {
      if (before || after) {
        return {
          messages: [],
          hasOlder: false,
          hasNewer: false,
          oldestCursor: null,
          newestCursor: null,
        }
      }
      const list = await customList(cid)
      return {
        messages: list,
        hasOlder: false,
        hasNewer: false,
        oldestCursor: list.length > 0 ? { createdAt: list[0].createdAt, id: list[0].id } : null,
        newestCursor:
          list.length > 0
            ? { createdAt: list[list.length - 1].createdAt, id: list[list.length - 1].id }
            : null,
      }
    }
  }
  api = {
    ...defaultApi,
    ...override,
    ...(syntheticPage ? { messageListPage: syntheticPage } : {}),
  } as Api
}
import type {
  ActiveArtifactContext,
  AgentToolInfo,
  AppError,
  ArtifactEditTargetRef,
  AttachedSearchSource,
  ChatEvent,
  ChatRollbackResult,
  ChatSendResult,
  Conversation,
  ConversationTask,
  CustomStylePack,
  CustomStylePackInput,
  FetchOverview,
  MemoryCategory,
  MemoryProposal,
  Message,
  MessageBlock,
  MessageCursor,
  MessagePage,
  Model,
  ProjectSummary,
  Provider,
  ResearchStage,
  RuntimePreferences,
  RuntimePreferencesPatch,
  SearchProviderInfo,
  SendPreviewSliceInput,
  SourceBindingView,
  StyleConfig,
  StylePackDeleteImpact,
  StylePackDeleteResult,
  StyleProfile,
  SystemPromptMode,
  ThinkingSetting,
  ToolApprovalDecision,
  ToolApprovalPolicy,
  ToolCallSummary,
} from '@/lib/contract'
import { isAppError } from '@/lib/contract'

export interface Inflight {
  conversationId: string
  requestId: string | null
  cancelRequested: boolean
  startedAt: number
  firstTokenAt: number | null
  estimatedTokens: number
  liveTps: number | null
}

function estimateChunkTokens(text: string): number {
  let est = 0
  for (let i = 0; i < text.length; i++) {
    est += text.charCodeAt(i) > 127 ? 0.7 : 0.25
  }
  return est
}

type BufferedStreamChunk =
  | { kind: 'delta'; text: string }
  | { kind: 'reasoningDelta'; text: string }

interface BufferedStreamEntry {
  conversationId: string
  chunks: BufferedStreamChunk[]
  tokenEstimateDelta: number
}

interface StreamTpsTracker {
  firstTokenAt: number | null
  estimatedTokens: number
}

type ConversationResource =
  | 'messages'
  | 'olderMessages'
  | 'newerMessages'
  | 'sources'
  | 'proposals'
  | 'tasks'

interface ConversationLifecycle {
  alive: boolean
  reqSeq: Record<ConversationResource, number>
  /** Per-message source request sequence so disjoint page source loads never cancel each other. */
  sourceSeqByMsgId: Map<string, number>
}

const streamBuffers = new Map<string, BufferedStreamEntry>()
const streamTpsTrackers = new Map<string, StreamTpsTracker>()
const stableMessageKeys = new Map<string, string>()
const conversationLifecycles = new Map<string, ConversationLifecycle>()
const inflightMessageLoads = new Map<string, Promise<void>>()
const conversationSourceMessageIds = new Map<string, Set<string>>()
const deletingConversations = new Set<string>()
let streamFlushScheduled = false
let streamFlushRafId: number | null = null

function safeStorageGet(key: string): string | null {
  if (typeof localStorage === 'undefined') return null
  try {
    return localStorage.getItem(key)
  } catch {
    return null
  }
}

function safeStorageSet(key: string, value: string): boolean {
  if (typeof localStorage === 'undefined') return false
  try {
    localStorage.setItem(key, value)
    return true
  } catch {
    return false
  }
}

function safeStorageRemove(key: string): boolean {
  if (typeof localStorage === 'undefined') return false
  try {
    localStorage.removeItem(key)
    return true
  } catch {
    return false
  }
}

function getOrCreateLifecycle(conversationId: string): ConversationLifecycle {
  let lifecycle = conversationLifecycles.get(conversationId)
  if (!lifecycle) {
    lifecycle = {
      alive: true,
      reqSeq: {
        messages: 0,
        olderMessages: 0,
        newerMessages: 0,
        sources: 0,
        proposals: 0,
        tasks: 0,
      },
      sourceSeqByMsgId: new Map(),
    }
    conversationLifecycles.set(conversationId, lifecycle)
  }
  return lifecycle
}

function beginResourceRequest(
  conversationId: string,
  resource: ConversationResource,
): { lifecycle: ConversationLifecycle; seq: number } {
  const lifecycle = getOrCreateLifecycle(conversationId)
  const seq = ++lifecycle.reqSeq[resource]
  return { lifecycle, seq }
}

function isLifecycleAlive(conversationId: string, lifecycle: ConversationLifecycle): boolean {
  return lifecycle.alive && conversationLifecycles.get(conversationId) === lifecycle
}

function isRequestCurrent(
  conversationId: string,
  resource: ConversationResource,
  lifecycle: ConversationLifecycle,
  seq: number,
): boolean {
  return isLifecycleAlive(conversationId, lifecycle) && lifecycle.reqSeq[resource] === seq
}

function invalidateConversationLifecycle(conversationId: string): Set<string> | undefined {
  const existing = conversationLifecycles.get(conversationId)
  if (existing) {
    existing.alive = false
    existing.sourceSeqByMsgId.clear()
    conversationLifecycles.delete(conversationId)
  }
  inflightMessageLoads.delete(conversationId)
  const trackedSources = conversationSourceMessageIds.get(conversationId)
  conversationSourceMessageIds.delete(conversationId)
  return trackedSources
}

function trackSourceMessageId(conversationId: string, messageId: string) {
  let ids = conversationSourceMessageIds.get(conversationId)
  if (!ids) {
    ids = new Set<string>()
    conversationSourceMessageIds.set(conversationId, ids)
  }
  ids.add(messageId)
}

function pruneLifecycles(liveConversationIds: ReadonlySet<string>) {
  for (const [cid, lifecycle] of conversationLifecycles) {
    if (!liveConversationIds.has(cid) && !isStreaming(state, cid)) {
      lifecycle.alive = false
      conversationLifecycles.delete(cid)
      inflightMessageLoads.delete(cid)
      conversationSourceMessageIds.delete(cid)
    }
  }
}

/** @internal Test helper verifying lifecycle tracking maps stay bounded after deletes. */
export function __getLifecycleMapSizeForTest(): number {
  return conversationLifecycles.size
}

/** Stable client render key that survives `adopt()` replacing a temp `local-*` id with the real id. */
export function getStableMessageKey(messageId: string): string {
  return stableMessageKeys.get(messageId) ?? messageId
}

function cancelScheduledStreamFlushIfEmpty() {
  if (streamBuffers.size > 0) return
  if (streamFlushRafId !== null && typeof globalThis.cancelAnimationFrame === 'function') {
    globalThis.cancelAnimationFrame(streamFlushRafId)
  }
  streamFlushRafId = null
  streamFlushScheduled = false
}

function flushBufferedEntries(entries: Array<[string, BufferedStreamEntry]>) {
  if (entries.length === 0) return
  const now = Date.now()
  let nextMessages: Record<string, Message[]> | null = null
  let nextInflight: Record<string, Inflight> | null = null

  for (const [mid, entry] of entries) {
    const currentMessages = nextMessages ?? state.messages
    const list = currentMessages[entry.conversationId]
    if (list) {
      let found = false
      const updatedList = list.map((m) => {
        if (m.id !== mid) return m
        found = true
        let content = m.content
        let reasoningContent = m.reasoningContent ?? null
        let blocks = m.blocks
        for (const chunk of entry.chunks) {
          if (chunk.kind === 'delta') {
            content += chunk.text
            blocks = appendTextBlock(blocks, chunk.text)
          } else {
            const { blocks: appended, startedNew } = appendThinkingBlock(blocks, chunk.text)
            const sep = startedNew && reasoningContent ? '\n\n' : ''
            reasoningContent = (reasoningContent ?? '') + sep + chunk.text
            blocks = appended
          }
        }
        return { ...m, content, reasoningContent, blocks, status: 'streaming' as const }
      })
      if (found) {
        if (!nextMessages) nextMessages = { ...state.messages }
        nextMessages[entry.conversationId] = updatedList
      }
    }

    const curInflight = (nextInflight ?? state.inflight)[mid]
    if (curInflight && entry.tokenEstimateDelta > 0) {
      const tracker = streamTpsTrackers.get(mid) ?? {
        firstTokenAt: curInflight.firstTokenAt,
        estimatedTokens: curInflight.estimatedTokens,
      }
      if (tracker.firstTokenAt === null) tracker.firstTokenAt = now
      tracker.estimatedTokens += entry.tokenEstimateDelta
      streamTpsTrackers.set(mid, tracker)
      const elapsedSec = (now - tracker.firstTokenAt) / 1000
      const liveTps =
        elapsedSec >= 0.25 && tracker.estimatedTokens >= 1
          ? Math.round((tracker.estimatedTokens / elapsedSec) * 10) / 10
          : curInflight.liveTps
      if (liveTps !== curInflight.liveTps) {
        if (!nextInflight) nextInflight = { ...state.inflight }
        nextInflight[mid] = {
          ...curInflight,
          firstTokenAt: tracker.firstTokenAt,
          estimatedTokens: tracker.estimatedTokens,
          liveTps,
        }
      }
    }
  }

  if (!nextMessages && !nextInflight) return
  const patch: Partial<State> = {}
  if (nextMessages) patch.messages = nextMessages
  if (nextInflight) patch.inflight = nextInflight
  set(patch)
}

function flushAllStreamBuffers() {
  if (streamBuffers.size === 0) return
  const entries = [...streamBuffers.entries()]
  streamBuffers.clear()
  flushBufferedEntries(entries)
}

function flushStreamBuffer(mid: string) {
  const entry = streamBuffers.get(mid)
  if (!entry) return
  streamBuffers.delete(mid)
  cancelScheduledStreamFlushIfEmpty()
  flushBufferedEntries([[mid, entry]])
}

function clearStreamBuffersForConversation(conversationId: string) {
  for (const [mid, entry] of streamBuffers) {
    if (entry.conversationId === conversationId) {
      streamBuffers.delete(mid)
    }
  }
  cancelScheduledStreamFlushIfEmpty()
}

function scheduleStreamFlush() {
  if (streamFlushScheduled) return
  streamFlushScheduled = true
  if (typeof globalThis.requestAnimationFrame === 'function') {
    streamFlushRafId = globalThis.requestAnimationFrame(() => {
      streamFlushRafId = null
      streamFlushScheduled = false
      flushAllStreamBuffers()
    })
  } else {
    queueMicrotask(() => {
      if (!streamFlushScheduled) return
      streamFlushScheduled = false
      flushAllStreamBuffers()
    })
  }
}

function enqueueStreamDelta(
  conversationId: string,
  mid: string,
  kind: 'delta' | 'reasoningDelta',
  text: string,
) {
  if (!text) return
  let entry = streamBuffers.get(mid)
  if (!entry) {
    entry = { conversationId, chunks: [], tokenEstimateDelta: 0 }
    streamBuffers.set(mid, entry)
  }
  const last = entry.chunks[entry.chunks.length - 1]
  if (last && last.kind === kind) {
    last.text += text
  } else {
    entry.chunks.push({ kind, text })
  }
  entry.tokenEstimateDelta += estimateChunkTokens(text)
  scheduleStreamFlush()
}

type ToolApprovalEvent = Extract<ChatEvent, { type: 'toolApprovalRequired' }>

export interface PendingToolApproval {
  conversationId: string
  assistantMessageId: string
  event: ToolApprovalEvent
  submitting: boolean
}

export interface ArtifactChangeEvent {
  seq: number
  conversationId: string
  artifactId: string
  versionId: string | null
  operation: 'create' | 'update' | 'revert'
}

export interface ConversationDraft {
  text: string
  textRev: number
  sources: AttachedSearchSource[]
  sourcesRev: number
  tempSearchProviderId: string | null
  tempRev: number
  webSearchEnabled: boolean
}

export const EMPTY_DRAFT: ConversationDraft = {
  text: '',
  textRev: 0,
  sources: [],
  sourcesRev: 0,
  tempSearchProviderId: null,
  tempRev: 0,
  webSearchEnabled: true,
}

export const NEW_DRAFT_KEY = '__new__'

export interface ResearchProgressState {
  runId: string
  batchId: string | null
  stage: ResearchStage
  budgetUsed: number
  budgetLimit: number
  reconfirmRequired: boolean
  message: string
}

export const SOURCES_BATCH_SIZE = 100
export const MESSAGE_PAGE_SIZE = 100

export interface ConversationPaginationState {
  hasOlder: boolean
  hasNewer: boolean
  oldestCursor: MessageCursor | null
  newestCursor: MessageCursor | null
  loadingOlder: boolean
  loadingNewer: boolean
  /** True when viewing a historical jump window that does not include the latest live tail. */
  detachedFromTail: boolean
}

export interface SourceLoadErrorState {
  error: AppError
  failedMessageIds: string[]
}

export interface State {
  settingsOpen: boolean
  conversationsLoaded: boolean
  conversations: Conversation[]
  activeId: string | null
  projects: ProjectSummary[]
  preferencesLoaded: boolean
  preferences: RuntimePreferences
  stylePacks: CustomStylePack[]
  searchProviders: SearchProviderInfo[]
  fetchOverview: FetchOverview | null
  availableTools: AgentToolInfo[]
  messages: Record<string, Message[]>
  messagePagination: Record<string, ConversationPaginationState>
  messageSources: Record<string, SourceBindingView[]>
  pendingMemoryProposals: Record<string, MemoryProposal[]>
  conversationTasks: Record<string, ConversationTask[]>
  researchProgress: Record<string, ResearchProgressState>
  pendingArtifactTarget: ArtifactEditTargetRef | null
  drafts: Record<string, ConversationDraft>
  artifactDrafts: Record<string, Extract<ChatEvent,{type:'artifactDraft'}> | undefined>
  lastArtifactEvent: ArtifactChangeEvent | null
  lastTimelineReset: { seq: number; conversationId: string } | null
  /** Keyed by assistant message id (the local temp id until the backend answers). */
  inflight: Record<string, Inflight>
  pendingToolApprovals: PendingToolApproval[]
  /** App-session-wide tool authorization policy; stays in memory and resets to 'ask' on launch. */
  toolApprovalPolicy: ToolApprovalPolicy
  /** Strict Offline mode: blocks all outbound network requests and cancels inflight tasks immediately. */
  strictOffline: boolean
  /** Imported frames stop on offline intent, even before acknowledgement or if enabling fails. */
  webappPreviewOfflineBlocked: boolean
  providersLoaded: boolean
  providers: Provider[]
  models: Record<string, Model[]>
  selectedModelId: string | null
  /** Monotonically incremented when model capabilities, probes, auth, or MCP connections change. */
  capabilitiesRevision: number
  loadError: AppError | null
  /** Per-conversation message/attachment load errors so background failures never pollute the active conversation. */
  messageLoadErrors: Record<string, AppError | null>
  /** Per-conversation citation source batch load errors with failed message IDs for targeted retry. */
  sourceLoadErrors: Record<string, SourceLoadErrorState | null>
  /** Requested Settings section when opened from a contextual hint (e.g. tool blocker). */
  settingsTarget: string | null
}

const MODEL_KEY = 'muse-model'
export const DEFAULT_TITLE = '新会话'
const isDefaultTitle = (title: string) => title === DEFAULT_TITLE || title === 'New chat'

const DEFAULT_STYLE_CONFIG: StyleConfig = {
  languageStyle: 'default',
  workStyle: 'default',
  responseLength: 'default',
  replyLanguage: 'auto',
  directConclusion: false,
  proactiveCritique: false,
  emojiPolicy: 'default',
  extraNote: '',
}

const DEFAULT_STYLE_PROFILE: StyleProfile = {
  activePackId: null,
  config: DEFAULT_STYLE_CONFIG,
}

const DEFAULT_PREFERENCES: RuntimePreferences = {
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
  styleProfile: DEFAULT_STYLE_PROFILE,
}

let state: State = {
  settingsOpen: false,
  conversationsLoaded: false,
  conversations: [],
  activeId: null,
  projects: [],
  preferencesLoaded: false,
  preferences: DEFAULT_PREFERENCES,
  stylePacks: [],
  searchProviders: [],
  fetchOverview: null,
  availableTools: [],
  messages: {},
  messagePagination: {},
  messageSources: {},
  pendingMemoryProposals: {},
  conversationTasks: {},
  researchProgress: {},
  pendingArtifactTarget: null,
  drafts: {},
  lastArtifactEvent: null,
  lastTimelineReset: null,
  artifactDrafts: {},
  inflight: {},
  pendingToolApprovals: [],
  toolApprovalPolicy: 'ask',
  strictOffline: false,
  webappPreviewOfflineBlocked: false,
  providersLoaded: false,
  providers: [],
  models: {},
  selectedModelId: safeStorageGet(MODEL_KEY),
  capabilitiesRevision: 0,
  loadError: null,
  messageLoadErrors: {},
  sourceLoadErrors: {},
  settingsTarget: null,
}

const listeners = new Set<() => void>()

function set(patch: Partial<State> | ((s: State) => Partial<State>)) {
  state = { ...state, ...(typeof patch === 'function' ? patch(state) : patch) }
  listeners.forEach((l) => l())
}

export const getState = () => state

export function subscribeStore(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useStore<T>(selector: (s: State) => T): T {
  return useSyncExternalStore(subscribeStore, () => selector(state))
}

export function toAppError(e: unknown): AppError {
  if (isAppError(e)) return e
  return { kind: 'internal', message: e instanceof Error ? e.message : String(e) }
}

// ---- helpers

function updateMessages(conversationId: string, fn: (list: Message[]) => Message[]) {
  set((s) => ({ messages: { ...s.messages, [conversationId]: fn(s.messages[conversationId] ?? []) } }))
}

function patchMessage(conversationId: string, id: string, fn: (m: Message) => Partial<Message>) {
  if (!state.messages[conversationId]) return // conversation was deleted meanwhile
  updateMessages(conversationId, (list) => list.map((m) => (m.id === id ? { ...m, ...fn(m) } : m)))
}

let tempSeq = 0
const tempId = (prefix: string) => `local-${prefix}-${Date.now()}-${tempSeq++}`
export const isLocalId = (id: string) => id.startsWith('local-')

/** Models of enabled providers, in provider order. */
export function availableModels(s: Pick<State, 'providers' | 'models'>): { provider: Provider; models: Model[] }[] {
  return s.providers
    .filter((p) => p.enabled)
    .map((provider) => ({ provider, models: s.models[provider.id] ?? [] }))
    .filter((g) => g.models.length > 0)
}

export function effectiveModelId(
  s: Pick<State, 'providers' | 'models' | 'selectedModelId' | 'conversations' | 'messages' | 'activeId'>,
  conversationId = s.activeId,
): string | null {
  let id = s.selectedModelId
  if (conversationId) {
    const saved = safeStorageGet(MODEL_KEY + ':' + conversationId)
    const conversation = s.conversations.find((c) => c.id === conversationId)
    const history = s.messages[conversationId]
    // Existing conversations restore only their own persisted choice (or last assistant reply for legacy rows).
    // Empty legacy conversations with no recorded choice never silently fall back to the global manual model.
    id = saved ?? conversation?.preferredModelId
      ?? history?.findLast((m) => m.role === 'assistant' && m.modelId)?.modelId
      ?? null
  }
  return id && availableModels(s).some(({ models }) => models.some((m) => m.id === id)) ? id : null
}

export function isStreaming(s: Pick<State, 'inflight'>, conversationId: string | null) {
  return !!conversationId && Object.values(s.inflight).some((f) => f.conversationId === conversationId)
}

/** Active conversation's live streaming message id (primitive selector for fine-grained subscriptions). */
export function selectActiveLiveId(s: Pick<State, 'activeId' | 'inflight'>): string | undefined {
  const activeId = s.activeId
  if (!activeId) return undefined
  for (const mid in s.inflight) {
    if (s.inflight[mid]?.conversationId === activeId) return mid
  }
  return undefined
}

/** Active conversation's live TPS readout (primitive selector immune to background streaming). */
export function selectActiveLiveTps(s: Pick<State, 'activeId' | 'inflight'>): number | null {
  const liveId = selectActiveLiveId(s)
  return liveId ? (s.inflight[liveId]?.liveTps ?? null) : null
}

// ---- navigation

export function openSettings(target?: string) {
  set({ settingsOpen: true, settingsTarget: target ?? null })
}

export function clearSettingsTarget() {
  set({ settingsTarget: null })
}

export function closeSettings() {
  set({ settingsOpen: false, settingsTarget: null })
}

export function toggleSettings() {
  set((s) => ({ settingsOpen: !s.settingsOpen }))
}

export function selectModel(id: string) {
  const activeId = state.activeId
  if (activeId) safeStorageSet(MODEL_KEY + ':' + activeId, id)
  safeStorageSet(MODEL_KEY, id)
  set((s) => ({
    selectedModelId: id,
    preferences: { ...s.preferences, manualModelId: id },
    conversations: activeId
      ? s.conversations.map((c) => (c.id === activeId ? { ...c, preferredModelId: id } : c))
      : s.conversations,
  }))
  if (activeId && typeof api.conversationSetPreferredModel === 'function') {
    void api.conversationSetPreferredModel(activeId, id).catch(() => {})
  }
  if (typeof api.runtimePreferencesUpdate === 'function') {
    void api.runtimePreferencesUpdate({ manualModelId: id }).catch(() => {})
  }
}

export function bumpCapabilitiesRevision() {
  set((s) => ({ capabilitiesRevision: s.capabilitiesRevision + 1 }))
}

export async function refreshProjects(): Promise<ProjectSummary[]> {
  try {
    // Include archived projects: the sidebar still needs their names to label conversations
    // that belong to an archived project (and to mark them 「已归档」 in the move menu).
    const projects = await api.projectList(true)
    set({ projects })
    return projects
  } catch {
    return state.projects
  }
}

export function setPendingArtifactTarget(target: ArtifactEditTargetRef | null) {
  set({ pendingArtifactTarget: target })
}

export async function moveConversationToProject(conversationId: string, projectId: string | null) {
  try {
    const updated = await api.projectMoveConversation(conversationId, projectId)
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === conversationId ? updated : c)),
    }))
    void refreshProjects()
  } catch (e) {
    set({ loadError: toAppError(e) })
  }
}

// ---- conversations & global runtime preferences

export async function loadRuntimePreferences() {
  try {
    const [preferences, availableTools, searchProviders, fetchOverview, stylePacks] = await Promise.all([
      api.runtimePreferencesGet(),
      api.agentToolList().catch(() => [] as AgentToolInfo[]),
      api.searchProviderList().catch(() => [] as SearchProviderInfo[]),
      api.fetchOverviewGet().catch(() => null),
      api.stylePackList().catch(() => [] as CustomStylePack[]),
    ])
    set((s) => {
      const hydratedManual = s.selectedModelId ?? preferences.manualModelId ?? null
      if (!s.selectedModelId && hydratedManual) safeStorageSet(MODEL_KEY, hydratedManual)
      return {
        preferences,
        strictOffline: Boolean(preferences.strictOffline),
        selectedModelId: hydratedManual,
        availableTools,
        searchProviders,
        fetchOverview,
        stylePacks,
        preferencesLoaded: true,
      }
    })
  } catch (e) {
    set({ preferencesLoaded: true, loadError: toAppError(e) })
  }
}

export async function loadStylePacks(): Promise<CustomStylePack[]> {
  try {
    const stylePacks = await api.stylePackList()
    set({ stylePacks })
    return stylePacks
  } catch {
    return state.stylePacks
  }
}

export async function createStylePack(input: CustomStylePackInput): Promise<CustomStylePack> {
  const created = await api.stylePackCreate(input)
  await loadStylePacks()
  return created
}

export async function updateStylePack(id: string, input: CustomStylePackInput): Promise<CustomStylePack> {
  const updated = await api.stylePackUpdate(id, input)
  await Promise.all([loadStylePacks(), loadRuntimePreferences(), refreshProjects()])
  return updated
}

export async function getStylePackDeleteImpact(id: string): Promise<StylePackDeleteImpact> {
  return api.stylePackDeleteImpact(id)
}

export async function deleteStylePack(id: string): Promise<StylePackDeleteResult> {
  const result = await api.stylePackDelete(id)
  await Promise.all([loadStylePacks(), loadRuntimePreferences(), refreshProjects()])
  return result
}

export async function refreshSearchProviders(): Promise<SearchProviderInfo[]> {
  try {
    const searchProviders = await api.searchProviderList()
    set({ searchProviders })
    return searchProviders
  } catch {
    return state.searchProviders
  }
}

export async function refreshFetchOverview(): Promise<FetchOverview | null> {
  try {
    const fetchOverview = await api.fetchOverviewGet()
    set({ fetchOverview })
    return fetchOverview
  } catch {
    return state.fetchOverview
  }
}

export function setFetchOverview(fetchOverview: FetchOverview) {
  set({ fetchOverview })
}

export function getDraft(key: string): ConversationDraft {
  return state.drafts[key] ?? EMPTY_DRAFT
}

export function updateDraftText(key: string, text: string) {
  set((s) => {
    const cur = s.drafts[key] ?? EMPTY_DRAFT
    return {
      drafts: {
        ...s.drafts,
        [key]: { ...cur, text, textRev: cur.textRev + 1 },
      },
    }
  })
}

export function updateDraftSources(key: string, sources: AttachedSearchSource[]) {
  set((s) => {
    const cur = s.drafts[key] ?? EMPTY_DRAFT
    return {
      drafts: {
        ...s.drafts,
        [key]: { ...cur, sources, sourcesRev: cur.sourcesRev + 1 },
      },
    }
  })
}

export function updateDraftTempSearchProvider(key: string, providerId: string | null) {
  set((s) => {
    const cur = s.drafts[key] ?? EMPTY_DRAFT
    return {
      drafts: {
        ...s.drafts,
        [key]: { ...cur, tempSearchProviderId: providerId, tempRev: cur.tempRev + 1 },
      },
    }
  })
}

export function setToolApprovalPolicy(policy: ToolApprovalPolicy) {
  if (state.toolApprovalPolicy === policy) return
  set({ toolApprovalPolicy: policy })
}

export function updateDraftWebSearchEnabled(key: string, enabled: boolean) {
  set((s) => {
    const cur = s.drafts[key] ?? EMPTY_DRAFT
    return {
      drafts: {
        ...s.drafts,
        [key]: { ...cur, webSearchEnabled: enabled },
      },
    }
  })
}

export async function setConversationWebSearchEnabled(
  conversationId: string,
  enabled: boolean,
): Promise<Conversation | null> {
  const previous = state.conversations.find((c) => c.id === conversationId)
  if (!previous) return null
  const lifecycle = getOrCreateLifecycle(conversationId)
  set((s) => ({
    conversations: s.conversations.map((c) => (c.id === conversationId ? { ...c, webSearchEnabled: enabled } : c)),
  }))
  try {
    const updated = await api.conversationSetWebSearchEnabled(conversationId, enabled)
    if (!isLifecycleAlive(conversationId, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === conversationId ? updated : c)),
    }))
    return updated
  } catch (e) {
    if (!isLifecycleAlive(conversationId, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === conversationId ? previous : c)),
      loadError: toAppError(e),
    }))
    return null
  }
}

function clearDraftSnapshot(
  key: string,
  snapshot: Pick<ConversationDraft, 'textRev' | 'sourcesRev' | 'tempRev'>,
) {
  set((s) => {
    const cur = s.drafts[key]
    if (!cur) return {}
    return {
      drafts: {
        ...s.drafts,
        [key]: {
          ...cur,
          text: cur.textRev === snapshot.textRev ? '' : cur.text,
          textRev: cur.textRev,
          sources: cur.sourcesRev === snapshot.sourcesRev ? [] : cur.sources,
          sourcesRev: cur.sourcesRev,
          tempSearchProviderId: cur.tempRev === snapshot.tempRev ? null : cur.tempSearchProviderId,
          tempRev: cur.tempRev,
        },
      },
    }
  })
}

export async function refreshAvailableTools() {
  try {
    const availableTools = await api.agentToolList()
    set({ availableTools })
  } catch {
    // Keep existing list on transient errors.
  }
}

export async function updateRuntimePreferences(patch: RuntimePreferencesPatch): Promise<RuntimePreferences | null> {
  try {
    const preferences = await api.runtimePreferencesUpdate(patch)
    set({
      preferences,
      strictOffline: Boolean(preferences.strictOffline),
      preferencesLoaded: true,
      loadError: null,
    })
    return preferences
  } catch (e) {
    set({ loadError: toAppError(e) })
    return null
  }
}

let strictOfflineRequestSeq = 0

export async function setStrictOffline(offline: boolean): Promise<RuntimePreferences | null> {
  const requestSeq = ++strictOfflineRequestSeq
  if (offline) {
    // Stop imported frames immediately without claiming native policy has already
    // succeeded. A failed acknowledgement must not silently resume those frames.
    set({ webappPreviewOfflineBlocked: true })
    const inflightIds = Object.keys(state.inflight)
    for (const mid of inflightIds) {
      void cancel(mid)
    }
  }
  try {
    const preferences = await api.strictOfflineSet(offline)
    if (requestSeq !== strictOfflineRequestSeq) return preferences
    set({
      strictOffline: Boolean(preferences.strictOffline),
      webappPreviewOfflineBlocked: offline || Boolean(preferences.strictOffline),
      preferences,
      preferencesLoaded: true,
      loadError: null,
    })
    return preferences
  } catch (e) {
    if (requestSeq === strictOfflineRequestSeq) set({ loadError: toAppError(e) })
    return null
  }
}

export async function configureConversation(
  conversationId: string,
  systemPromptMode: SystemPromptMode,
  systemPromptOverride: string | null,
): Promise<Conversation | null> {
  const previous = state.conversations.find((conversation) => conversation.id === conversationId)
  if (!previous) return null
  const lifecycle = getOrCreateLifecycle(conversationId)
  set((s) => ({
    conversations: s.conversations.map((conversation) => conversation.id === conversationId
      ? { ...conversation, systemPromptMode, systemPromptOverride }
      : conversation),
  }))
  try {
    const updated = await api.conversationConfigure(conversationId, systemPromptMode, systemPromptOverride)
    if (!isLifecycleAlive(conversationId, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((conversation) => conversation.id === conversationId ? updated : conversation),
    }))
    return updated
  } catch (e) {
    if (!isLifecycleAlive(conversationId, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((conversation) => conversation.id === conversationId ? previous : conversation),
      loadError: toAppError(e),
    }))
    return null
  }
}

function hydrateActivatedConversation(
  conversationId: string,
  options: { awaitMessages?: boolean; skipMessages?: boolean } = {},
): Promise<void> {
  const existingLoad = inflightMessageLoads.get(conversationId)
  const messagesPromise =
    !options.skipMessages && !state.messages[conversationId]
      ? (existingLoad ?? loadMessages(conversationId))
      : Promise.resolve()
  void loadMemoryProposals(conversationId)
  void loadConversationTasks(conversationId)
  return options.awaitMessages ? messagesPromise : Promise.resolve()
}

export async function loadConversations() {
  try {
    const conversations = await api.conversationList()
    const liveIds = new Set(conversations.map((c) => c.id))
    pruneLifecycles(liveIds)
    let activatedId: string | null = null
    set((s) => {
      const firstActive = conversations.find((c) => !c.archived)?.id ?? null
      const nextActive =
        s.activeId && conversations.some((c) => c.id === s.activeId)
          ? s.activeId
          : firstActive
      if (nextActive && (nextActive !== s.activeId || !s.conversationsLoaded || !s.messages[nextActive])) {
        activatedId = nextActive
      }
      return {
        conversations,
        conversationsLoaded: true,
        loadError: null,
        activeId: nextActive,
      }
    })
    if (activatedId && state.activeId === activatedId) {
      await hydrateActivatedConversation(activatedId, { awaitMessages: true })
    }
  } catch (e) {
    set({ conversationsLoaded: true, loadError: toAppError(e) })
  }
}

async function refreshConversations() {
  try {
    const conversations = await api.conversationList()
    set({ conversations })
  } catch {
    /* keep the current list */
  }
}

export function migratePendingApprovals(
  approvals: PendingToolApproval[],
  oldAssistantId: string,
  newAssistantId: string,
): PendingToolApproval[] {
  return approvals.map((approval) =>
    approval.assistantMessageId === oldAssistantId
      ? { ...approval, assistantMessageId: newAssistantId }
      : approval,
  )
}

export function mergeLoadedMessages(
  loaded: Message[],
  existing: Message[],
  inflight: Record<string, Inflight>,
): Message[] {
  const existingById = new Map(existing.map((m) => [m.id, m]))
  const live = existing.filter((m) => inflight[m.id])
  const merged: Message[] = loaded.map((remote): Message => {
    if (inflight[remote.id]) {
      return existingById.get(remote.id) ?? remote
    }
    const local = existingById.get(remote.id)
    if (!local || local.role !== 'assistant') return remote
    if (local.status === 'error') {
      const localBlocks = local.blocks ?? []
      const remoteBlocks = remote.blocks ?? []
      const localReasoning = local.reasoningContent ?? ''
      const remoteReasoning = remote.reasoningContent ?? ''
      const remoteStale =
        remote.status === 'streaming' ||
        remote.status === 'pending' ||
        (remoteBlocks.length === 0 && localBlocks.length > 0) ||
        remoteReasoning.length < localReasoning.length ||
        remote.content.length < local.content.length ||
        (!remote.error && Boolean(local.error))
      if (remoteStale) {
        return {
          ...remote,
          status: 'error',
          error: remote.error ?? local.error,
          content: remote.content.length >= local.content.length ? remote.content : local.content,
          reasoningContent:
            remoteReasoning.length >= localReasoning.length
              ? remote.reasoningContent
              : local.reasoningContent,
          blocks: remoteBlocks.length >= localBlocks.length ? remote.blocks : local.blocks,
          toolCalls:
            remote.toolCalls.length >= local.toolCalls.length ? remote.toolCalls : local.toolCalls,
        }
      }
    }
    return remote
  })
  for (const l of live) {
    if (!merged.some((m) => m.id === l.id)) merged.push(l)
  }
  return merged
}

function extractCiteCandidateIds(messages: readonly Message[]): string[] {
  const seen = new Set<string>()
  const ids: string[] = []
  for (const m of messages) {
    if (m.role !== 'assistant' || !m.id || seen.has(m.id)) continue
    const hasCitation =
      /\[\^?[ABF][1-9]\d*/.test(m.content) ||
      m.toolCalls.some(
        (tc) =>
          tc.toolName === 'web.fetch' ||
          tc.toolName === 'web.browse' ||
          tc.toolName === 'web.search',
      )
    if (hasCitation) {
      seen.add(m.id)
      ids.push(m.id)
    }
  }
  return ids
}

export async function loadSourcesForMessages(
  conversationId: string,
  messageIds: readonly string[],
  expectedLifecycle?: ConversationLifecycle,
): Promise<void> {
  const uniqueIds: string[] = []
  const seen = new Set<string>()
  for (const id of messageIds) {
    if (!id || seen.has(id)) continue
    seen.add(id)
    uniqueIds.push(id)
  }
  if (uniqueIds.length === 0) return
  if (expectedLifecycle && !isLifecycleAlive(conversationId, expectedLifecycle)) return

  const { lifecycle, seq: srcSeq } = beginResourceRequest(conversationId, 'sources')
  if (expectedLifecycle && lifecycle !== expectedLifecycle) return
  for (const mid of uniqueIds) {
    lifecycle.sourceSeqByMsgId.set(mid, srcSeq)
  }

  let firstError: AppError | null = null
  const failedMessageIds: string[] = []
  const succeededMessageIds = new Set<string>()

  for (let offset = 0; offset < uniqueIds.length; offset += SOURCES_BATCH_SIZE) {
    if (!isLifecycleAlive(conversationId, lifecycle)) return
    const batch = uniqueIds
      .slice(offset, offset + SOURCES_BATCH_SIZE)
      .filter((mid) => lifecycle.sourceSeqByMsgId.get(mid) === srcSeq)
    if (batch.length === 0) continue
    try {
      const batchResult = await api.sourcesForMessages(conversationId, batch)
      if (!isLifecycleAlive(conversationId, lifecycle)) return
      const currentIds = new Set((state.messages[conversationId] ?? []).map((m) => m.id))
      set((s) => {
        let changed = false
        let nextSources: Record<string, SourceBindingView[]> | null = null
        for (const mid of batch) {
          if (lifecycle.sourceSeqByMsgId.get(mid) !== srcSeq) continue
          if (!currentIds.has(mid)) continue
          succeededMessageIds.add(mid)
          const entries = batchResult[mid]
          if (entries && entries.length > 0) {
            if (!nextSources) nextSources = { ...s.messageSources }
            nextSources[mid] = entries
            trackSourceMessageId(conversationId, mid)
            changed = true
          } else if (mid in s.messageSources) {
            if (!nextSources) nextSources = { ...s.messageSources }
            delete nextSources[mid]
            changed = true
          }
        }
        return changed && nextSources ? { messageSources: nextSources } : {}
      })
    } catch (e) {
      if (!isLifecycleAlive(conversationId, lifecycle)) return
      const stillOwned = batch.filter((mid) => lifecycle.sourceSeqByMsgId.get(mid) === srcSeq)
      if (stillOwned.length > 0) {
        if (!firstError) firstError = toAppError(e)
        failedMessageIds.push(...stillOwned)
      }
    }
  }

  if (!isLifecycleAlive(conversationId, lifecycle)) return
  set((s) => {
    const prev = s.sourceLoadErrors[conversationId]
    const remainingPrev = (prev?.failedMessageIds ?? []).filter(
      (id) => !succeededMessageIds.has(id) && !failedMessageIds.includes(id),
    )
    const mergedFailed = [...remainingPrev, ...failedMessageIds]
    const nextErr: SourceLoadErrorState | null =
      mergedFailed.length > 0
        ? { error: firstError ?? prev!.error, failedMessageIds: mergedFailed }
        : null
    if (!prev && !nextErr) return {}
    return {
      sourceLoadErrors: {
        ...s.sourceLoadErrors,
        [conversationId]: nextErr,
      },
    }
  })
}

export async function retryLoadMessageSources(conversationId: string): Promise<void> {
  const failed = state.sourceLoadErrors[conversationId]?.failedMessageIds
  const targetIds =
    failed && failed.length > 0
      ? failed
      : extractCiteCandidateIds(state.messages[conversationId] ?? [])
  await loadSourcesForMessages(conversationId, targetIds)
}

export function dismissMessageLoadError(conversationId: string) {
  set((s) => ({
    messageLoadErrors: { ...s.messageLoadErrors, [conversationId]: null },
  }))
}

export function dismissSourceLoadError(conversationId: string) {
  set((s) => ({
    sourceLoadErrors: { ...s.sourceLoadErrors, [conversationId]: null },
  }))
}

function compareMessageOrder(a: Pick<Message, 'createdAt' | 'id'>, b: Pick<Message, 'createdAt' | 'id'>): number {
  if (a.createdAt !== b.createdAt) return a.createdAt - b.createdAt
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0
}

function cursorOf(m: Pick<Message, 'createdAt' | 'id'>): MessageCursor {
  return { createdAt: m.createdAt, id: m.id }
}

function persistedBounds(messages: readonly Message[]): {
  oldestCursor: MessageCursor | null
  newestCursor: MessageCursor | null
} {
  let oldest: Message | null = null
  let newest: Message | null = null
  for (const m of messages) {
    if (isLocalId(m.id)) continue
    if (!oldest) oldest = m
    newest = m
  }
  return {
    oldestCursor: oldest ? cursorOf(oldest) : null,
    newestCursor: newest ? cursorOf(newest) : null,
  }
}

const MAX_LOADED_MESSAGES = 240
const MAX_LOADED_MESSAGE_CHARS = 2_000_000

function boundedMessageWindow(messages: Message[], inflight: Record<string, Inflight>, keep: 'older' | 'newer') {
  const next = [...messages]
  let chars = next.reduce((sum, m) => sum + m.content.length + (m.reasoningContent?.length ?? 0) + JSON.stringify(m.blocks ?? []).length, 0)
  let removedOlder = false
  let removedNewer = false
  const removedIds: string[] = []
  while ((next.length > MAX_LOADED_MESSAGES || chars > MAX_LOADED_MESSAGE_CHARS) && next.length > 1) {
    const canEvict = (m: Message) => !inflight[m.id] && !isLocalId(m.id)
    const index = keep === 'older' ? next.length - 1 : 0
    // Keep a contiguous cursor window. A live boundary temporarily softens
    // the budget rather than creating an unrecoverable gap around that turn.
    if (!canEvict(next[index])) break
    const [removed] = next.splice(index, 1)
    removedIds.push(removed.id)
    stableMessageKeys.delete(removed.id)
    conversationSourceMessageIds.get(removed.conversationId)?.delete(removed.id)
    conversationLifecycles.get(removed.conversationId)?.sourceSeqByMsgId.delete(removed.id)
    chars -= removed.content.length + (removed.reasoningContent?.length ?? 0) + JSON.stringify(removed.blocks ?? []).length
    if (keep === 'older') removedNewer = true
    else removedOlder = true
  }
  return { messages: next, removedOlder, removedNewer, removedIds }
}

function withoutEvictedSources(sources: Record<string, SourceBindingView[]>, removedIds: string[]) {
  if (removedIds.length === 0) return sources
  const next = { ...sources }
  for (const id of removedIds) delete next[id]
  return next
}

/** Merges an incoming paginated slice (older or newer) with existing messages without duplicates or ordering drift. */
export function mergeMessagePage(
  existing: Message[],
  incoming: Message[],
  inflight: Record<string, Inflight>,
): Message[] {
  const byId = new Map<string, Message>()
  for (const m of existing) {
    byId.set(m.id, m)
  }
  for (const remote of incoming) {
    if (inflight[remote.id] && byId.has(remote.id)) continue
    const local = byId.get(remote.id)
    if (local) {
      byId.set(remote.id, mergeLoadedMessages([remote], [local], inflight)[0] ?? remote)
    } else {
      byId.set(remote.id, remote)
    }
  }
  const persisted: Message[] = []
  const localLive: Message[] = []
  for (const m of byId.values()) {
    if (isLocalId(m.id)) localLive.push(m)
    else persisted.push(m)
  }
  persisted.sort(compareMessageOrder)
  localLive.sort(compareMessageOrder)
  return [...persisted, ...localLive]
}

export async function loadMessages(
  conversationId: string,
  options: { resetWindow?: boolean; limit?: number } = {},
) {
  const { lifecycle, seq } = beginResourceRequest(conversationId, 'messages')
  if (options.resetWindow) {
    beginResourceRequest(conversationId, 'olderMessages')
    beginResourceRequest(conversationId, 'newerMessages')
  }
  const limit = options.limit ?? MESSAGE_PAGE_SIZE
  const run = (async () => {
    try {
      const page = await api.messageListPage(conversationId, null, null, limit)
      if (!isRequestCurrent(conversationId, 'messages', lifecycle, seq)) return
      set((s) => {
        const existing = s.messages[conversationId] ?? []
        const prevPag = s.messagePagination[conversationId]
        const preserveOlder =
          !options.resetWindow &&
          !prevPag?.detachedFromTail &&
          existing.length > 0 &&
          page.messages.length > 0

        let nextList: Message[]
        let hasOlder = page.hasOlder
        if (preserveOlder) {
          const oldestIncoming = page.messages[0]
          const olderExisting = existing.filter(
            (m) => !isLocalId(m.id) && !s.inflight[m.id] && compareMessageOrder(m, oldestIncoming) < 0,
          )
          const mergedTail = mergeLoadedMessages(page.messages, existing, s.inflight)
          const tailIds = new Set(mergedTail.map((m) => m.id))
          const dedupedOlder = olderExisting.filter((m) => !tailIds.has(m.id))
          nextList = [...dedupedOlder, ...mergedTail]
          if (dedupedOlder.length > 0 && prevPag) {
            hasOlder = prevPag.hasOlder && page.hasOlder
          }
        } else {
          nextList = mergeLoadedMessages(page.messages, existing, s.inflight)
        }

        const window = boundedMessageWindow(nextList, s.inflight, 'newer')
        nextList = window.messages
        hasOlder ||= window.removedOlder
        const bounds = persistedBounds(nextList)
        const messageLoadErrors = s.messageLoadErrors[conversationId]
          ? { ...s.messageLoadErrors, [conversationId]: null }
          : s.messageLoadErrors
        return {
          messages: {
            ...s.messages,
            [conversationId]: nextList,
          },
          messageSources: withoutEvictedSources(s.messageSources, window.removedIds),
          messagePagination: {
            ...s.messagePagination,
            [conversationId]: {
              hasOlder,
              hasNewer: false,
              oldestCursor: bounds.oldestCursor ?? page.oldestCursor,
              newestCursor: bounds.newestCursor ?? page.newestCursor,
              loadingOlder: false,
              loadingNewer: false,
              detachedFromTail: false,
            },
          },
          messageLoadErrors,
        }
      })
      const loadedIds = new Set((state.messages[conversationId] ?? []).map((message) => message.id))
      const citeIds = extractCiteCandidateIds(page.messages.filter((message) => loadedIds.has(message.id)))
      if (citeIds.length > 0) {
        await loadSourcesForMessages(conversationId, citeIds, lifecycle)
      }
    } catch (e) {
      if (!isRequestCurrent(conversationId, 'messages', lifecycle, seq)) return
      const err = toAppError(e)
      set((s) => ({
        messageLoadErrors: { ...s.messageLoadErrors, [conversationId]: err },
        ...(s.activeId === conversationId ? { loadError: err } : {}),
      }))
    }
  })()
  inflightMessageLoads.set(conversationId, run)
  try {
    await run
  } finally {
    if (inflightMessageLoads.get(conversationId) === run) {
      inflightMessageLoads.delete(conversationId)
    }
  }
}

export async function loadOlderMessages(
  conversationId: string,
  limit: number = MESSAGE_PAGE_SIZE,
): Promise<number> {
  const curPag = state.messagePagination[conversationId]
  if (!curPag || curPag.loadingOlder || !curPag.hasOlder || !curPag.oldestCursor) return 0
  const cursor = curPag.oldestCursor
  const { lifecycle, seq } = beginResourceRequest(conversationId, 'olderMessages')
  set((s) => {
    const p = s.messagePagination[conversationId]
    if (!p) return {}
    return {
      messagePagination: {
        ...s.messagePagination,
        [conversationId]: { ...p, loadingOlder: true },
      },
    }
  })
  try {
    const page = await api.messageListPage(conversationId, cursor, null, limit)
    if (!isRequestCurrent(conversationId, 'olderMessages', lifecycle, seq)) return 0
    let addedCount = 0
    set((s) => {
      const existing = s.messages[conversationId] ?? []
      const existingIds = new Set(existing.map((m) => m.id))
      addedCount = page.messages.filter((m) => !existingIds.has(m.id)).length
      const window = boundedMessageWindow(mergeMessagePage(existing, page.messages, s.inflight), s.inflight, 'older')
      const merged = window.messages
      const bounds = persistedBounds(merged)
      const prev = s.messagePagination[conversationId]
      return {
        messages: { ...s.messages, [conversationId]: merged },
        messageSources: withoutEvictedSources(s.messageSources, window.removedIds),
        messagePagination: {
          ...s.messagePagination,
          [conversationId]: {
            hasOlder: page.hasOlder,
            hasNewer: window.removedNewer || (prev?.hasNewer ?? false),
            oldestCursor: bounds.oldestCursor ?? page.oldestCursor ?? prev?.oldestCursor ?? null,
            newestCursor: bounds.newestCursor ?? prev?.newestCursor ?? null,
            loadingOlder: false,
            loadingNewer: prev?.loadingNewer ?? false,
            detachedFromTail: window.removedNewer || (prev?.detachedFromTail ?? false),
          },
        },
        messageLoadErrors: s.messageLoadErrors[conversationId]
          ? { ...s.messageLoadErrors, [conversationId]: null }
          : s.messageLoadErrors,
      }
    })
    const loadedIds = new Set((state.messages[conversationId] ?? []).map((message) => message.id))
    const citeIds = extractCiteCandidateIds(page.messages.filter((message) => loadedIds.has(message.id)))
    if (citeIds.length > 0) {
      void loadSourcesForMessages(conversationId, citeIds, lifecycle)
    }
    return addedCount
  } catch (e) {
    if (!isRequestCurrent(conversationId, 'olderMessages', lifecycle, seq)) return 0
    const err = toAppError(e)
    set((s) => {
      const prev = s.messagePagination[conversationId]
      return {
        messagePagination: prev
          ? { ...s.messagePagination, [conversationId]: { ...prev, loadingOlder: false } }
          : s.messagePagination,
        messageLoadErrors: { ...s.messageLoadErrors, [conversationId]: err },
      }
    })
    return 0
  }
}

export async function loadNewerMessages(
  conversationId: string,
  limit: number = MESSAGE_PAGE_SIZE,
): Promise<number> {
  const curPag = state.messagePagination[conversationId]
  if (!curPag || curPag.loadingNewer || !curPag.hasNewer || !curPag.newestCursor) return 0
  const cursor = curPag.newestCursor
  const { lifecycle, seq } = beginResourceRequest(conversationId, 'newerMessages')
  set((s) => {
    const p = s.messagePagination[conversationId]
    if (!p) return {}
    return {
      messagePagination: {
        ...s.messagePagination,
        [conversationId]: { ...p, loadingNewer: true },
      },
    }
  })
  try {
    const page = await api.messageListPage(conversationId, null, cursor, limit)
    if (!isRequestCurrent(conversationId, 'newerMessages', lifecycle, seq)) return 0
    let addedCount = 0
    set((s) => {
      const existing = s.messages[conversationId] ?? []
      const existingIds = new Set(existing.map((m) => m.id))
      addedCount = page.messages.filter((m) => !existingIds.has(m.id)).length
      const window = boundedMessageWindow(mergeMessagePage(existing, page.messages, s.inflight), s.inflight, 'newer')
      const merged = window.messages
      const bounds = persistedBounds(merged)
      const prev = s.messagePagination[conversationId]
      return {
        messages: { ...s.messages, [conversationId]: merged },
        messageSources: withoutEvictedSources(s.messageSources, window.removedIds),
        messagePagination: {
          ...s.messagePagination,
          [conversationId]: {
            hasOlder: window.removedOlder || (prev?.hasOlder ?? false),
            hasNewer: page.hasNewer,
            oldestCursor: bounds.oldestCursor ?? prev?.oldestCursor ?? null,
            newestCursor: bounds.newestCursor ?? page.newestCursor ?? prev?.newestCursor ?? null,
            loadingOlder: prev?.loadingOlder ?? false,
            loadingNewer: false,
            detachedFromTail: page.hasNewer,
          },
        },
        messageLoadErrors: s.messageLoadErrors[conversationId]
          ? { ...s.messageLoadErrors, [conversationId]: null }
          : s.messageLoadErrors,
      }
    })
    const loadedIds = new Set((state.messages[conversationId] ?? []).map((message) => message.id))
    const citeIds = extractCiteCandidateIds(page.messages.filter((message) => loadedIds.has(message.id)))
    if (citeIds.length > 0) {
      void loadSourcesForMessages(conversationId, citeIds, lifecycle)
    }
    return addedCount
  } catch (e) {
    if (!isRequestCurrent(conversationId, 'newerMessages', lifecycle, seq)) return 0
    const err = toAppError(e)
    set((s) => {
      const prev = s.messagePagination[conversationId]
      return {
        messagePagination: prev
          ? { ...s.messagePagination, [conversationId]: { ...prev, loadingNewer: false } }
          : s.messagePagination,
        messageLoadErrors: { ...s.messageLoadErrors, [conversationId]: err },
      }
    })
    return 0
  }
}

export async function jumpToMessage(
  conversationId: string,
  messageId: string,
  beforeLimit = 50,
  afterLimit = 50,
): Promise<{ found: boolean; loadedFromServer: boolean; error?: AppError }> {
  const existing = state.messages[conversationId]
  if (existing && existing.some((m) => m.id === messageId)) {
    return { found: true, loadedFromServer: false }
  }
  const { lifecycle, seq } = beginResourceRequest(conversationId, 'messages')
  // Invalidate any in-flight older/newer page loads from a prior window.
  beginResourceRequest(conversationId, 'olderMessages')
  beginResourceRequest(conversationId, 'newerMessages')
  try {
    const page: MessagePage = await api.messageListAround(
      conversationId,
      messageId,
      beforeLimit,
      afterLimit,
    )
    if (!isRequestCurrent(conversationId, 'messages', lifecycle, seq)) {
      return { found: false, loadedFromServer: true }
    }
    set((s) => {
      const nextList = page.hasNewer
        ? page.messages
        : mergeLoadedMessages(page.messages, s.messages[conversationId] ?? [], s.inflight)
      const bounds = persistedBounds(nextList)
      return {
        messages: { ...s.messages, [conversationId]: nextList },
        messagePagination: {
          ...s.messagePagination,
          [conversationId]: {
            hasOlder: page.hasOlder,
            hasNewer: page.hasNewer,
            oldestCursor: bounds.oldestCursor ?? page.oldestCursor,
            newestCursor: bounds.newestCursor ?? page.newestCursor,
            loadingOlder: false,
            loadingNewer: false,
            detachedFromTail: page.hasNewer,
          },
        },
        messageLoadErrors: s.messageLoadErrors[conversationId]
          ? { ...s.messageLoadErrors, [conversationId]: null }
          : s.messageLoadErrors,
      }
    })
    const citeIds = extractCiteCandidateIds(page.messages)
    if (citeIds.length > 0) {
      await loadSourcesForMessages(conversationId, citeIds, lifecycle)
    }
    return { found: true, loadedFromServer: true }
  } catch (e) {
    if (!isRequestCurrent(conversationId, 'messages', lifecycle, seq)) {
      return { found: false, loadedFromServer: true }
    }
    const err = toAppError(e)
    set((s) => ({
      messageLoadErrors: { ...s.messageLoadErrors, [conversationId]: err },
    }))
    return { found: false, loadedFromServer: true, error: err }
  }
}

export async function loadLatestMessages(conversationId: string): Promise<void> {
  await loadMessages(conversationId, { resetWindow: true })
}

export function selectConversation(id: string, options?: { skipMessages?: boolean }) {
  const activate = () => {
    set({ activeId: id, settingsOpen: false })
    void hydrateActivatedConversation(id, { skipMessages: options?.skipMessages })
  }
  if (state.activeId === id) {
    activate()
    return
  }
  void requestEditorLeave(activate)
}

export async function loadMemoryProposals(conversationId: string) {
  const { lifecycle, seq } = beginResourceRequest(conversationId, 'proposals')
  try {
    const list = await api.memoryProposalList(conversationId)
    if (!isRequestCurrent(conversationId, 'proposals', lifecycle, seq)) return
    set((s) => ({
      pendingMemoryProposals: { ...s.pendingMemoryProposals, [conversationId]: list },
    }))
  } catch {
    // Non-fatal background refresh.
  }
}

export async function confirmMemoryProposal(
  conversationId: string,
  proposalId: string,
  editedContent?: string | null,
  editedCategory?: MemoryCategory | null,
) {
  const lifecycle = getOrCreateLifecycle(conversationId)
  await api.memoryProposalConfirm(proposalId, editedContent, editedCategory)
  if (!isLifecycleAlive(conversationId, lifecycle)) return
  set((s) => ({
    pendingMemoryProposals: {
      ...s.pendingMemoryProposals,
      [conversationId]: (s.pendingMemoryProposals[conversationId] ?? []).filter(
        (p) => p.id !== proposalId,
      ),
    },
  }))
}

export async function rejectMemoryProposal(conversationId: string, proposalId: string) {
  const lifecycle = getOrCreateLifecycle(conversationId)
  await api.memoryProposalReject(proposalId)
  if (!isLifecycleAlive(conversationId, lifecycle)) return
  set((s) => ({
    pendingMemoryProposals: {
      ...s.pendingMemoryProposals,
      [conversationId]: (s.pendingMemoryProposals[conversationId] ?? []).filter(
        (p) => p.id !== proposalId,
      ),
    },
  }))
}

export async function loadConversationTasks(conversationId: string) {
  const { lifecycle, seq } = beginResourceRequest(conversationId, 'tasks')
  try {
    const list = await api.taskProgressList(conversationId)
    if (!isRequestCurrent(conversationId, 'tasks', lifecycle, seq)) return
    set((s) => ({
      conversationTasks: { ...s.conversationTasks, [conversationId]: list },
    }))
  } catch {
    // Non-fatal background refresh.
  }
}

export async function cancelConversationTask(conversationId: string, taskId: string) {
  const lifecycle = getOrCreateLifecycle(conversationId)
  const updated = await api.taskProgressCancel(conversationId, taskId)
  if (!isLifecycleAlive(conversationId, lifecycle)) return
  set((s) => ({
    conversationTasks: {
      ...s.conversationTasks,
      [conversationId]: (s.conversationTasks[conversationId] ?? []).map((t) =>
        t.id === updated.id ? updated : t,
      ),
    },
  }))
}

export async function resumeConversationTask(conversationId: string, taskId: string) {
  const lifecycle = getOrCreateLifecycle(conversationId)
  const ctx = await api.taskProgressPrepareResume(conversationId, taskId)
  if (!isLifecycleAlive(conversationId, lifecycle)) return
  set((s) => ({
    conversationTasks: {
      ...s.conversationTasks,
      [conversationId]: (s.conversationTasks[conversationId] ?? []).map((t) =>
        t.id === ctx.task.id ? ctx.task : t,
      ),
    },
  }))
  if (state.activeId !== conversationId) {
    selectConversation(conversationId)
  }
  await send(ctx.resumePrompt)
}

export async function dismissConversationTask(conversationId: string, taskId: string) {
  const lifecycle = getOrCreateLifecycle(conversationId)
  await api.taskProgressDismiss(conversationId, taskId)
  if (!isLifecycleAlive(conversationId, lifecycle)) return
  set((s) => ({
    conversationTasks: {
      ...s.conversationTasks,
      [conversationId]: (s.conversationTasks[conversationId] ?? []).filter((t) => t.id !== taskId),
    },
  }))
}

async function createConversationNow(
  title: string = DEFAULT_TITLE,
  projectId: string | null = null,
): Promise<Conversation | null> {
  const inherited = effectiveModelId(state, null)
  let c: Conversation
  try {
    c = await api.conversationCreate(title, projectId)
  } catch (e) {
    set({ loadError: toAppError(e) })
    return null
  }
  const existed = state.conversations.some((x) => x.id === c.id)
  if (!existed && inherited) {
    safeStorageSet(MODEL_KEY + ':' + c.id, inherited)
    if (!c.preferredModelId) {
      c = { ...c, preferredModelId: inherited }
      if (typeof api.conversationSetPreferredModel === 'function') {
        void api.conversationSetPreferredModel(c.id, inherited).catch(() => {})
      }
    }
  }
  getOrCreateLifecycle(c.id)
  set((s) => ({
    conversations: [c, ...s.conversations.filter((x) => x.id !== c.id)],
    messages: { ...s.messages, [c.id]: s.messages[c.id] ?? [] },
    activeId: c.id,
    settingsOpen: false,
    loadError: null,
  }))
  return c
}

export async function createConversation(title: string = DEFAULT_TITLE, projectId: string | null = null): Promise<Conversation | null> {
  return (await requestEditorLeave(() => createConversationNow(title, projectId))) ?? null
}

/** "New conversation": reuse the existing blank default conversation via backend guard. */
export async function newConversation() {
  const s = state
  const active = s.conversations.find((c) => c.id === s.activeId)
  const isFirstActive = s.conversations.find((c) => !c.archived)?.id === active?.id
  if (
    active &&
    !active.archived &&
    !active.projectId &&
    active.systemPromptMode === 'inherit' &&
    isFirstActive &&
    !isStreaming(s, active.id) &&
    (s.messages[active.id]?.length ?? 0) === 0 &&
    isDefaultTitle(active.title)
  ) {
    set({ settingsOpen: false })
    return
  }
  await createConversation()
}

export async function archiveConversation(id: string): Promise<Conversation | null> {
  if (state.activeId !== id) return archiveConversationNow(id)
  return (await requestEditorLeave(() => archiveConversationNow(id))) ?? null
}

async function archiveConversationNow(id: string): Promise<Conversation | null> {
  const target = state.conversations.find((c) => c.id === id)
  if (!target) return null
  if (isStreaming(state, id)) {
    set({
      loadError: { kind: 'invalid', message: '当前会话正在生成回复，请先停止后再归档' },
    })
    return null
  }
  const previous = target
  const lifecycle = getOrCreateLifecycle(id)
  const now = Date.now()
  let switchedTo: string | null = null

  set((s) => {
    const activeListBefore = s.conversations.filter((c) => !c.archived)
    const idxInActive = activeListBefore.findIndex((c) => c.id === id)
    const updatedList = s.conversations.map((c) =>
      c.id === id ? { ...c, archived: true, archivedAt: now } : c,
    )
    const remainingActive = updatedList.filter((c) => !c.archived)
    const wasActive = s.activeId === id
    const nextActive = wasActive
      ? (remainingActive[Math.min(Math.max(idxInActive, 0), remainingActive.length - 1)]?.id ?? null)
      : s.activeId
    switchedTo = wasActive && nextActive !== null ? nextActive : null
    return {
      conversations: updatedList,
      activeId: nextActive,
      loadError: null,
    }
  })
  if (switchedTo && state.activeId === switchedTo) {
    void hydrateActivatedConversation(switchedTo)
  }

  try {
    const updated = await api.conversationSetArchived(id, true)
    if (!isLifecycleAlive(id, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === id ? updated : c)),
    }))
    return updated
  } catch (e) {
    if (!isLifecycleAlive(id, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === id ? previous : c)),
      loadError: toAppError(e),
    }))
    return null
  }
}

export async function unarchiveConversation(id: string): Promise<Conversation | null> {
  const previous = state.conversations.find((c) => c.id === id)
  if (!previous) return null
  const lifecycle = getOrCreateLifecycle(id)
  set((s) => ({
    conversations: s.conversations.map((c) =>
      c.id === id ? { ...c, archived: false, archivedAt: null } : c,
    ),
    loadError: null,
  }))
  try {
    const updated = await api.conversationSetArchived(id, false)
    if (!isLifecycleAlive(id, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === id ? updated : c)),
    }))
    return updated
  } catch (e) {
    if (!isLifecycleAlive(id, lifecycle)) return null
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === id ? previous : c)),
      loadError: toAppError(e),
    }))
    return null
  }
}

function markConversationActiveLocally(conversationId: string) {
  const target = state.conversations.find((c) => c.id === conversationId)
  if (!target || !target.archived) return
  const restored: Conversation = {
    ...target,
    archived: false,
    archivedAt: null,
    updatedAt: Date.now(),
  }
  set((s) => ({
    conversations: [restored, ...s.conversations.filter((c) => c.id !== conversationId)],
  }))
}

const renameOperations = new Map<string, symbol>()

export async function renameConversation(id: string, title: string) {
  const trimmed = title.trim()
  const previous = state.conversations.find((c) => c.id === id)
  if (!trimmed || !previous) return
  const operation = Symbol(id)
  const lifecycle = getOrCreateLifecycle(id)
  renameOperations.set(id, operation)
  const ownsRename = () => renameOperations.get(id) === operation && isLifecycleAlive(id, lifecycle)
  set((s) => ({ conversations: s.conversations.map((c) => (c.id === id ? { ...c, title: trimmed } : c)) }))
  try {
    const updated = await api.conversationRename(id, trimmed)
    if (!ownsRename()) return
    set((s) => ({ conversations: s.conversations.map((c) => c.id === id ? { ...c, title: updated.title, updatedAt: updated.updatedAt } : c) }))
  } catch (e) {
    if (!ownsRename()) return
    set((s) => ({
      conversations: s.conversations.map((c) => c.id === id && c.title === trimmed ? { ...c, title: previous.title } : c),
      loadError: toAppError(e),
    }))
  } finally {
    if (renameOperations.get(id) === operation) renameOperations.delete(id)
  }
}

export async function deleteConversation(id: string) {
  if (state.activeId !== id) return deleteConversationNow(id)
  return requestEditorLeave(() => deleteConversationNow(id))
}

async function deleteConversationNow(id: string) {
  if (deletingConversations.has(id)) return
  deletingConversations.add(id)
  try {
    clearStreamBuffersForConversation(id)
    for (const [mid, f] of Object.entries(state.inflight)) {
      if (f.conversationId === id) {
        streamTpsTrackers.delete(mid)
        void cancel(mid)
      }
    }
    try {
      await api.conversationDelete(id)
    } catch (e) {
      set({ loadError: toAppError(e) })
      return
    }
    // Backend deletion succeeded: invalidate all in-flight/late requests for `id` immediately.
    const trackedSourceIds = invalidateConversationLifecycle(id)
    clearStreamBuffersForConversation(id)
    // Preference cleanup is best-effort and isolated from database deletion state.
    safeStorageRemove(MODEL_KEY + ':' + id)

    let switchedTo: string | null = null
    set((s) => {
      const conversations = s.conversations.filter((c) => c.id !== id)
      const messages = { ...s.messages }
      const removedMessages = messages[id] ?? []
      delete messages[id]
      const messagePagination = { ...s.messagePagination }
      delete messagePagination[id]
      const messageSources = { ...s.messageSources }
      for (const m of removedMessages) {
        delete messageSources[m.id]
        stableMessageKeys.delete(m.id)
        streamTpsTrackers.delete(m.id)
      }
      if (trackedSourceIds) {
        for (const mid of trackedSourceIds) {
          delete messageSources[mid]
          stableMessageKeys.delete(mid)
        }
      }
      let inflightChanged = false
      const inflight = { ...s.inflight }
      for (const [mid, entry] of Object.entries(inflight)) {
        if (entry.conversationId === id) {
          delete inflight[mid]
          streamTpsTrackers.delete(mid)
          inflightChanged = true
        }
      }
      const pendingMemoryProposals = { ...s.pendingMemoryProposals }
      delete pendingMemoryProposals[id]
      const conversationTasks = { ...s.conversationTasks }
      delete conversationTasks[id]
      const drafts = { ...s.drafts }
      delete drafts[id]
      const artifactDrafts = { ...s.artifactDrafts }
      delete artifactDrafts[id]
      const researchProgress = { ...s.researchProgress }
      delete researchProgress[id]
      const messageLoadErrors = { ...s.messageLoadErrors }
      delete messageLoadErrors[id]
      const sourceLoadErrors = { ...s.sourceLoadErrors }
      delete sourceLoadErrors[id]
      const pendingArtifactTarget =
        s.pendingArtifactTarget?.conversationId === id ? null : s.pendingArtifactTarget
      const pendingToolApprovals = s.pendingToolApprovals.filter((a) => a.conversationId !== id)
      const idx = s.conversations.findIndex((c) => c.id === id)
      const wasActive = s.activeId === id
      const activeRemaining = conversations.filter((c) => !c.archived)
      const activeIdx = s.conversations.filter((c) => !c.archived).findIndex((c) => c.id === id)
      const next = wasActive
        ? (activeRemaining[Math.min(Math.max(activeIdx >= 0 ? activeIdx : idx, 0), activeRemaining.length - 1)]?.id ?? null)
        : s.activeId
      switchedTo = wasActive && next !== null ? next : null
      return {
        conversations,
        messages,
        messagePagination,
        messageSources,
        pendingMemoryProposals,
        conversationTasks,
        drafts,
        artifactDrafts,
        researchProgress,
        messageLoadErrors,
        sourceLoadErrors,
        pendingArtifactTarget,
        pendingToolApprovals,
        ...(inflightChanged ? { inflight } : {}),
        activeId: next,
        loadError: null,
      }
    })
    if (switchedTo && state.activeId === switchedTo) {
      void hydrateActivatedConversation(switchedTo)
    }
  } finally {
    deletingConversations.delete(id)
  }
}

// ---- providers & models

export async function loadProviders() {
  try {
    const providers = await api.providerList()
    const lists = await Promise.allSettled(providers.map((p) => api.modelList(p.id)))
    const failed = lists.find((result) => result.status === 'rejected')
    set((s) => ({
      providers,
      models: Object.fromEntries(providers.map((p, i) => {
        const result = lists[i]
        return [p.id, result.status === 'fulfilled' ? result.value : s.models[p.id] ?? []]
      })),
      providersLoaded: true,
      loadError: failed?.status === 'rejected' ? toAppError(failed.reason) : null,
    }))
  } catch (e) {
    set({ providersLoaded: true, loadError: toAppError(e) })
  }
}

export function upsertProvider(p: Provider) {
  set((s) => ({
    providers: s.providers.some((x) => x.id === p.id) ? s.providers.map((x) => (x.id === p.id ? p : x)) : [...s.providers, p],
    models: s.models[p.id] ? s.models : { ...s.models, [p.id]: [] },
  }))
}

export function removeProvider(id: string) {
  set((s) => {
    const models = { ...s.models }
    delete models[id]
    return { providers: s.providers.filter((p) => p.id !== id), models }
  })
}

export function setProviderModels(providerId: string, fn: (list: Model[]) => Model[]) {
  set((s) => ({ models: { ...s.models, [providerId]: fn(s.models[providerId] ?? []) } }))
}

export async function refreshProviderModels(providerId: string) {
  try {
    const list = await api.modelList(providerId)
    set((s) => ({ models: { ...s.models, [providerId]: list } }))
  } catch (e) {
    set({ loadError: toAppError(e) })
  }
}

// ---- chat

function appendThinkingBlock(blocks: MessageBlock[] | undefined, delta: string): { blocks: MessageBlock[]; startedNew: boolean } {
  const list = blocks ? [...blocks] : []
  const last = list[list.length - 1]
  if (last && last.type === 'thinking') {
    list[list.length - 1] = { type: 'thinking', text: last.text + delta }
    return { blocks: list, startedNew: false }
  }
  list.push({ type: 'thinking', text: delta })
  return { blocks: list, startedNew: true }
}

function appendTextBlock(blocks: MessageBlock[] | undefined, delta: string): MessageBlock[] {
  const list = blocks ? [...blocks] : []
  const last = list[list.length - 1]
  if (last && last.type === 'text') {
    list[list.length - 1] = { type: 'text', text: last.text + delta }
    return list
  }
  list.push({ type: 'text', text: delta })
  return list
}

function appendToolCallBlock(blocks: MessageBlock[] | undefined, callId: string): MessageBlock[] {
  const list = blocks ? [...blocks] : []
  if (list.some((b) => b.type === 'toolCall' && b.callId === callId)) {
    return list
  }
  list.push({ type: 'toolCall', callId })
  return list
}

function upsertToolCall(message: Message, summary: ToolCallSummary): Message {
  const currentCalls = Array.isArray(message.toolCalls) ? message.toolCalls : []
  const previous = currentCalls.find((call) => call.callId === summary.callId)
  const merged: ToolCallSummary = {
    ...summary,
    toolDisplayName: summary.toolDisplayName ?? previous?.toolDisplayName ?? null,
  }
  return {
    ...message,
    toolCalls: previous
      ? currentCalls.map((call) => call.callId === summary.callId ? merged : call)
      : [...currentCalls, merged],
    blocks: appendToolCallBlock(message.blocks, summary.callId),
  }
}

function finalizePreparingToolCalls(
  toolCalls: readonly ToolCallSummary[] | undefined,
  terminalStatus: 'failed' | 'cancelled',
  fallbackSummary: string,
): ToolCallSummary[] | undefined {
  if (!Array.isArray(toolCalls) || !toolCalls.some((call) => call.status === 'preparing')) {
    return undefined
  }
  return toolCalls.map((call) =>
    call.status === 'preparing'
      ? {
          ...call,
          status: terminalStatus,
          summary: fallbackSummary,
          sideEffectCommitted: false,
          outcomeUncertain: false,
        }
      : call,
  )
}

function eventHandler(conversationId: string, ref: { id: string }, lifecycle: ConversationLifecycle) {
  return (e: ChatEvent) => {
    if (!isLifecycleAlive(conversationId, lifecycle)) return
    const mid = ref.id
    if (e.type === 'delta' || e.type === 'reasoningDelta') {
      enqueueStreamDelta(conversationId, mid, e.type, e.text)
      return
    }
    // Always flush buffered streaming text before any non-delta event to preserve strict ordering.
    flushStreamBuffer(mid)
    switch (e.type) {
      case 'usage':
        patchMessage(conversationId, mid, () => ({
          usage: {
            inputTokens: e.inputTokens,
            outputTokens: e.outputTokens,
            reasoningTokens: e.reasoningTokens ?? null,
            durationMs: e.durationMs ?? null,
            tps: e.tps ?? null,
          },
        }))
        break
      case 'toolApprovalRequired': {
        const summary: ToolCallSummary = {
          callId: e.callId,
          toolName: e.toolName,
          toolDisplayName: e.toolName.startsWith('mcp.') && e.target.trim().length > 0 ? e.target.trim() : null,
          status: 'awaitingApproval',
          summary: '等待授权',
          sideEffectCommitted: false,
          outcomeUncertain: false,
          artifactId: null,
          artifactVersionId: null,
          artifactTitle: null,
          artifactType: null,
          artifactOperation: null,
        }
        set((s) => {
          const list = s.messages[conversationId]
          const nextMessages = list
            ? {
                ...s.messages,
                [conversationId]: list.map((m) => (m.id === mid ? upsertToolCall(m, summary) : m)),
              }
            : s.messages
          return {
            messages: nextMessages,
            pendingToolApprovals: [
              ...s.pendingToolApprovals.filter((approval) => approval.event.callId !== e.callId),
              { conversationId, assistantMessageId: mid, event: e, submitting: false },
            ],
          }
        })
        break
      }
      case 'toolStatus': {
        const summary: ToolCallSummary = {
          callId: e.callId,
          toolName: e.toolName,
          toolDisplayName: e.toolDisplayName ?? null,
          status: e.status,
          summary: e.summary,
          sideEffectCommitted: e.sideEffectCommitted,
          outcomeUncertain: e.outcomeUncertain,
          artifactId: e.artifactId,
          artifactVersionId: e.artifactVersionId,
          artifactTitle: e.artifactTitle,
          artifactType: e.artifactType,
          artifactOperation: e.artifactOperation,
          computeResult: e.computeResult ?? null,
        }
        const isArtifactWrite =
          e.status === 'completed' &&
          e.sideEffectCommitted &&
          Boolean(e.artifactId) &&
          (e.artifactOperation === 'create' || e.artifactOperation === 'update')
        set((s) => {
          const list = s.messages[conversationId]
          const nextMessages = list
            ? {
                ...s.messages,
                [conversationId]: list.map((m) => (m.id === mid ? upsertToolCall(m, summary) : m)),
              }
            : s.messages
          return {
            messages: nextMessages,
            pendingToolApprovals: s.pendingToolApprovals.filter((approval) => approval.event.callId !== e.callId),
            lastArtifactEvent: isArtifactWrite && e.artifactId
              ? {
                  seq: (s.lastArtifactEvent?.seq ?? 0) + 1,
                  conversationId,
                  artifactId: e.artifactId,
                  versionId: e.artifactVersionId,
                  operation: e.artifactOperation === 'create' ? 'create' : 'update',
                }
              : s.lastArtifactEvent,
          }
        })
        break
      }
      case 'researchProgress':
        set((s) => ({
          researchProgress: {
            ...s.researchProgress,
            [conversationId]: {
              runId: e.runId,
              batchId: e.batchId,
              stage: e.stage,
              budgetUsed: e.budgetUsed,
              budgetLimit: e.budgetLimit,
              reconfirmRequired: e.reconfirmRequired,
              message: e.message,
            },
          },
        }))
        break
      case 'sourcesUpdated':
        trackSourceMessageId(conversationId, e.messageId)
        set((s) => ({
          messageSources: { ...s.messageSources, [e.messageId]: e.sources },
        }))
        break
      case 'memoryProposalCreated':
        if (e.proposal.conversationId !== conversationId) break
        set((s) => {
          const cid = e.proposal.conversationId
          const cur = s.pendingMemoryProposals[cid] ?? []
          if (cur.some((p) => p.id === e.proposal.id)) return {}
          return {
            pendingMemoryProposals: {
              ...s.pendingMemoryProposals,
              [cid]: [...cur, e.proposal],
            },
          }
        })
        break
      case 'taskProgressUpdated':
        if (e.task.conversationId !== conversationId) break
        set((s) => {
          const cid = e.task.conversationId
          const cur = s.conversationTasks[cid] ?? []
          const exists = cur.some((t) => t.id === e.task.id)
          const next = exists
            ? cur.map((t) => (t.id === e.task.id ? e.task : t))
            : [e.task, ...cur]
          return {
            conversationTasks: {
              ...s.conversationTasks,
              [cid]: next,
            },
          }
        })
        break
      case 'artifactDraft': {
        const previous=state.artifactDrafts[conversationId]
        if (previous?.requestId===e.requestId && previous.artifactId===e.artifactId && previous.seq>=e.seq) break
        if (state.inflight[mid]?.cancelRequested) break
        set(s=>({artifactDrafts:{...s.artifactDrafts,[conversationId]:e}}))
        break
      }
      case 'artifactProposalCreated':
        set((s) => ({
          lastArtifactEvent: {
            seq: (s.lastArtifactEvent?.seq ?? 0) + 1,
            conversationId: e.conversationId,
            artifactId: e.artifactId,
            versionId: e.baseVersionId,
            operation: 'update',
          },
        }))
        break
      case 'error':
        patchMessage(conversationId, mid, (m) => {
          const toolCalls = finalizePreparingToolCalls(m.toolCalls, 'failed', '工具调用生成中断')
          return toolCalls
            ? { status: 'error', error: e.error, toolCalls }
            : { status: 'error', error: e.error }
        })
        finish(conversationId, mid, lifecycle)
        break
      case 'done': {
        const cancelled = state.inflight[mid]?.cancelRequested
        patchMessage(conversationId, mid, (m) => {
          const toolCalls = finalizePreparingToolCalls(
            m.toolCalls,
            'cancelled',
            cancelled ? '已取消工具调用' : '未继续执行该工具',
          )
          const nextStatus = cancelled || m.status === 'cancelled' ? 'cancelled' : 'done'
          return toolCalls ? { status: nextStatus, toolCalls } : { status: nextStatus }
        })
        finish(conversationId, mid, lifecycle)
        break
      }
    }
  }
}

export function artifactChanged(
  conversationId: string,
  artifactId: string,
  versionId: string | null = null,
  operation: 'create' | 'update' | 'revert' = 'create',
) {
  set((s) => ({
    lastArtifactEvent: {
      seq: (s.lastArtifactEvent?.seq ?? 0) + 1,
      conversationId,
      artifactId,
      versionId,
      operation,
    },
  }))
}

function finish(conversationId: string, mid: string, lifecycle?: ConversationLifecycle) {
  flushStreamBuffer(mid)
  streamTpsTrackers.delete(mid)
  const alive = !lifecycle || isLifecycleAlive(conversationId, lifecycle)
  if (!state.inflight[mid]) return
  set((s) => {
    const inflight = { ...s.inflight }
    delete inflight[mid]
    const artifactDrafts = { ...s.artifactDrafts }
    delete artifactDrafts[conversationId]
    return {
      artifactDrafts,
      inflight,
      pendingToolApprovals: s.pendingToolApprovals.filter(
        (approval) => approval.conversationId !== conversationId || approval.assistantMessageId !== mid,
      ),
    }
  })
  if (!alive) return
  void refreshConversations()
  // Sync with the stored truth only once nothing is streaming in this conversation,
  // the message already has its real id, and the user is not viewing an older detached window.
  if (
    !isLocalId(mid) &&
    !isStreaming(state, conversationId) &&
    !state.messagePagination[conversationId]?.detachedFromTail
  ) {
    void loadMessages(conversationId)
  }
}

/** Swap a temp id for the backend's ids once `chatSend`/`chatRetry` resolves. */
function adopt(
  conversationId: string,
  ref: { id: string },
  userTemp: string | null,
  r: ChatSendResult,
  lifecycle: ConversationLifecycle,
) {
  const old = ref.id
  const real = r.assistantMessageId
  if (!isLifecycleAlive(conversationId, lifecycle)) {
    clearStreamBuffersForConversation(conversationId)
    streamTpsTrackers.delete(old)
    stableMessageKeys.delete(old)
    if (userTemp) stableMessageKeys.delete(userTemp)
    void api.chatCancel(r.requestId).catch(() => {})
    return
  }
  flushStreamBuffer(old)
  if (old !== real) {
    const assistantKey = stableMessageKeys.get(old) ?? old
    stableMessageKeys.set(real, assistantKey)
    stableMessageKeys.delete(old)
    const tracker = streamTpsTrackers.get(old)
    if (tracker) {
      streamTpsTrackers.set(real, tracker)
      streamTpsTrackers.delete(old)
    }
  }
  if (userTemp && userTemp !== r.userMessageId) {
    const userKey = stableMessageKeys.get(userTemp) ?? userTemp
    stableMessageKeys.set(r.userMessageId, userKey)
    stableMessageKeys.delete(userTemp)
  }
  ref.id = real
  set((s) => {
    const list = s.messages[conversationId]
    const messages = list
      ? {
          ...s.messages,
          [conversationId]: list.map((m) =>
            m.id === old
              ? { ...m, id: real }
              : userTemp && m.id === userTemp
                ? { ...m, id: r.userMessageId }
                : m,
          ),
        }
      : s.messages
    const inflight = { ...s.inflight }
    const f = inflight[old]
    delete inflight[old]
    if (f) inflight[real] = { ...f, requestId: r.requestId }
    const pendingToolApprovals = migratePendingApprovals(s.pendingToolApprovals, old, real)
    return { messages, inflight, pendingToolApprovals }
  })
  const f = state.inflight[real]
  if (f?.cancelRequested) void api.chatCancel(r.requestId).catch(() => {})
  // The stream may already have finished before the ids arrived.
  if (!f) {
    void refreshConversations()
    if (!isStreaming(state, conversationId)) void loadMessages(conversationId)
  }
}

function failStart(conversationId: string, ref: { id: string }, e: unknown, lifecycle: ConversationLifecycle) {
  flushStreamBuffer(ref.id)
  if (isLifecycleAlive(conversationId, lifecycle)) {
    patchMessage(conversationId, ref.id, () => ({ status: 'error', error: toAppError(e) }))
  }
  finish(conversationId, ref.id, lifecycle)
}

export function setResearchProgress(
  conversationId: string,
  progress: ResearchProgressState | null,
) {
  set((s) => {
    const next = { ...s.researchProgress }
    if (progress) {
      next[conversationId] = progress
    } else {
      delete next[conversationId]
    }
    return { researchProgress: next }
  })
}

export function setMessageSources(messageId: string, sources: SourceBindingView[]) {
  set((s) => ({ messageSources: { ...s.messageSources, [messageId]: sources } }))
}

export function clearResearchProgress(conversationId: string) {
  setResearchProgress(conversationId, null)
}

/** Guards the brief window while a brand-new conversation is being created for the first send. */
let sendStarting = false

export async function send(
  content: string,
  thinking: ThinkingSetting | null = null,
  activeArtifact: ActiveArtifactContext | null = null,
  sources: AttachedSearchSource[] = [],
  searchProviderId: string | null = null,
  draftSnapshot?: { key: string; textRev: number; sourcesRev: number; tempRev: number },
  attachments: SendPreviewSliceInput[] = [],
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
  webSearchEnabled: boolean | null = null,
  editTarget: ArtifactEditTargetRef | null = null,
): Promise<boolean> {
  const text = content.trim()
  if (state.strictOffline) {
    set({ loadError: { kind: 'network', message: '严格离线模式已开启，已阻止外部模型请求' } })
    return false
  }
  const modelId = effectiveModelId(state)
  if ((!text && attachments.length === 0) || !modelId) return false
  if (sendStarting) return false
  let conversationId = state.activeId
  let conv = state.conversations.find((c) => c.id === conversationId)
  const titleHint = text || '附件分析'
  if (!conv) {
    sendStarting = true
    try {
      conv = (await createConversation(snippet(titleHint))) ?? undefined
    } finally {
      sendStarting = false
    }
    if (!conv) return false
    conversationId = conv.id
    if (webSearchEnabled === false) {
      await setConversationWebSearchEnabled(conv.id, false)
    }
  } else if ((state.messages[conv.id]?.length ?? 0) === 0 && isDefaultTitle(conv.title)) {
    void renameConversation(conv.id, snippet(titleHint))
  }
  const cid = conversationId!
  if (isStreaming(state, cid)) return false
  const lifecycle = getOrCreateLifecycle(cid)
  // If user jumped to an older historical window, snap back to the live tail before appending a new turn.
  if (state.messagePagination[cid]?.detachedFromTail) {
    await loadMessages(cid, { resetWindow: true })
    if (!isLifecycleAlive(cid, lifecycle)) return false
  }

  safeStorageSet(MODEL_KEY + ':' + cid, modelId)
  const effectivePolicy = toolApprovalPolicy ?? state.toolApprovalPolicy
  const effectiveWebSearch = webSearchEnabled ?? conv.webSearchEnabled ?? true

  const now = Date.now()
  const userTemp = tempId('user')
  const ref = { id: tempId('assistant') }
  updateMessages(cid, (list) => [
    ...list,
    { id: userTemp, conversationId: cid, role: 'user', content: text, reasoningContent: null, status: 'done', modelId: null, usage: null, error: null, toolCalls: [], blocks: [], sources, createdAt: now },
    { id: ref.id, conversationId: cid, role: 'assistant', content: '', reasoningContent: null, status: 'pending', modelId, usage: null, error: null, toolCalls: [], blocks: [], sources: [], createdAt: now + 1 },
  ])
  set((s) => ({
    inflight: {
      ...s.inflight,
      [ref.id]: {
        conversationId: cid,
        requestId: null,
        cancelRequested: false,
        startedAt: now,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    },
  }))
  try {
    const r = await api.chatSend(
      cid,
      modelId,
      text,
      thinking,
      eventHandler(cid, ref, lifecycle),
      activeArtifact,
      sources,
      searchProviderId,
      attachments,
      effectivePolicy,
      effectiveWebSearch,
      editTarget,
      classifyChatTaskKind(text, { hasArtifactOrEdit: Boolean(activeArtifact || editTarget) }),
    )
    adopt(cid, ref, userTemp, r, lifecycle)
    markConversationActiveLocally(cid)
    if (draftSnapshot) clearDraftSnapshot(draftSnapshot.key, draftSnapshot)
    return true
  } catch (e) {
    failStart(cid, ref, e, lifecycle)
    return false
  }
}

export async function retry(
  conversationId: string,
  assistantId: string,
  thinking: ThinkingSetting | null = null,
  activeArtifact: ActiveArtifactContext | null = null,
  searchProviderId: string | null = null,
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
  webSearchEnabled: boolean | null = null,
) {
  if (state.strictOffline) {
    set({ loadError: { kind: 'network', message: '严格离线模式已开启，已阻止外部模型请求' } })
    return
  }
  const modelId = effectiveModelId(state, conversationId)
  if (!modelId || isStreaming(state, conversationId)) return
  const conv = state.conversations.find((c) => c.id === conversationId)
  const effectivePolicy = toolApprovalPolicy ?? state.toolApprovalPolicy
  const effectiveWebSearch = webSearchEnabled ?? conv?.webSearchEnabled ?? true
  if (isLocalId(assistantId)) {
    // The send never reached the backend: drop the local pair and send again with original sources.
    const list = state.messages[conversationId] ?? []
    const idx = list.findIndex((m) => m.id === assistantId)
    const user = list[idx - 1]
    updateMessages(conversationId, (l) => l.filter((m) => m.id !== assistantId && m.id !== user?.id))
    if (user?.role === 'user') {
      await send(user.content, thinking, activeArtifact, user.sources ?? [], searchProviderId, undefined, [], effectivePolicy, effectiveWebSearch)
    }
    return
  }
  const conversationMessages = state.messages[conversationId] ?? []
  const assistantIndex = conversationMessages.findIndex((m) => m.id === assistantId)
  const precedingUser =
    assistantIndex > 0
      ? conversationMessages
          .slice(0, assistantIndex)
          .reverse()
          .find((m) => m.role === 'user')
      : undefined
  const retryTaskKind = classifyChatTaskKind(precedingUser?.content ?? '')
  const lifecycle = getOrCreateLifecycle(conversationId)
  const previous = conversationMessages.find((m) => m.id === assistantId) ?? null
  const ref = { id: assistantId }
  patchMessage(conversationId, assistantId, () => ({ content: '', reasoningContent: null, blocks: [], toolCalls: [], status: 'pending', error: null, usage: null, modelId }))
  set((s) => ({
    inflight: {
      ...s.inflight,
      [assistantId]: {
        conversationId,
        requestId: null,
        cancelRequested: false,
        startedAt: Date.now(),
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    },
  }))
  try {
    const r = await api.chatRetry(
      assistantId,
      modelId,
      thinking,
      eventHandler(conversationId, ref, lifecycle),
      activeArtifact,
      searchProviderId,
      effectivePolicy,
      effectiveWebSearch,
      retryTaskKind,
    )
    adopt(conversationId, ref, null, r, lifecycle)
    markConversationActiveLocally(conversationId)
  } catch (e) {
    streamBuffers.delete(ref.id)
    streamTpsTrackers.delete(ref.id)
    cancelScheduledStreamFlushIfEmpty()
    if (previous && isLifecycleAlive(conversationId, lifecycle)) {
      patchMessage(conversationId, assistantId, () => ({
        content: previous.content,
        reasoningContent: previous.reasoningContent ?? null,
        blocks: previous.blocks ?? [],
        toolCalls: previous.toolCalls,
        usage: previous.usage,
      }))
    }
    failStart(cidOrFallback(conversationId), ref, e, lifecycle)
  }
}

function cidOrFallback(id: string) {
  return id
}

export async function rollbackUserMessage(
  conversationId: string,
  userMessageId: string,
): Promise<ChatRollbackResult> {
  if (isStreaming(state, conversationId)) {
    throw { kind: 'invalid', message: '当前会话正在生成回复，请先停止生成后再回退' } satisfies AppError
  }
  if (isLocalId(userMessageId)) {
    const list = state.messages[conversationId] ?? []
    const pos = list.findIndex((m) => m.id === userMessageId)
    if (pos === -1 || list[pos].role !== 'user') {
      throw { kind: 'notFound', message: '未找到要回退的用户消息' } satisfies AppError
    }
    const target = list[pos]
    const removedIds = list.slice(pos).map((m) => m.id)
    set((s) => {
      const nextSources = { ...s.messageSources }
      for (const id of removedIds) {
        delete nextSources[id]
        stableMessageKeys.delete(id)
      }
      return {
        messages: { ...s.messages, [conversationId]: list.slice(0, pos) },
        messageSources: nextSources,
      }
    })
    return {
      conversationId,
      removedMessageIds: removedIds,
      restoredContent: target.content,
      restoredSources: target.sources ?? [],
      restoredAttachments: [],
      restoredEditTarget: null,
      cancelledProposalCount: 0,
    }
  }
  const lifecycle = getOrCreateLifecycle(conversationId)
  const result = await api.chatRollback(conversationId, userMessageId)
  if (!isLifecycleAlive(conversationId, lifecycle)) return result
  beginResourceRequest(conversationId, 'olderMessages')
  beginResourceRequest(conversationId, 'newerMessages')
  const removedSet = new Set(result.removedMessageIds)
  set((s) => {
    const nextSources = { ...s.messageSources }
    for (const id of result.removedMessageIds) {
      delete nextSources[id]
      stableMessageKeys.delete(id)
    }
    const nextPag = s.messagePagination[conversationId]
      ? {
          ...s.messagePagination,
          [conversationId]: {
            ...s.messagePagination[conversationId],
            hasNewer: false,
            detachedFromTail: false,
          },
        }
      : s.messagePagination
    return {
      messages: {
        ...s.messages,
        [conversationId]: (s.messages[conversationId] ?? []).filter((m) => !removedSet.has(m.id)),
      },
      messagePagination: nextPag,
      messageSources: nextSources,
      lastTimelineReset: {
        seq: (s.lastTimelineReset?.seq ?? 0) + 1,
        conversationId,
      },
    }
  })
  void refreshConversations()
  void loadMessages(conversationId, { resetWindow: true })
  void loadMemoryProposals(conversationId)
  void loadConversationTasks(conversationId)
  return result
}

export async function editAndResendUserMessage(
  conversationId: string,
  userMessageId: string,
  content: string,
  thinking: ThinkingSetting | null = null,
  activeArtifact: ActiveArtifactContext | null = null,
  searchProviderId: string | null = null,
  toolApprovalPolicy: ToolApprovalPolicy | null = null,
  webSearchEnabled: boolean | null = null,
): Promise<void> {
  if (state.strictOffline) {
    throw { kind: 'network', message: '严格离线模式已开启，已阻止外部模型请求' } satisfies AppError
  }
  const modelId = effectiveModelId(state, conversationId)
  if (!modelId) {
    throw { kind: 'invalid', message: '请先选择可用模型后再重新发送' } satisfies AppError
  }
  if (isStreaming(state, conversationId)) {
    throw { kind: 'invalid', message: '当前会话正在生成回复，请先停止生成后再编辑重发' } satisfies AppError
  }
  const list = state.messages[conversationId] ?? []
  const pos = list.findIndex((m) => m.id === userMessageId)
  if (pos === -1 || list[pos].role !== 'user') {
    throw { kind: 'notFound', message: '未找到要编辑的用户消息' } satisfies AppError
  }
  const target = list[pos]
  const text = content.trim()
  const hasAttachments = (target.attachments?.length ?? 0) > 0
  if (!text && !hasAttachments) {
    throw { kind: 'invalid', message: '消息内容不能为空' } satisfies AppError
  }
  const conv = state.conversations.find((c) => c.id === conversationId)
  const effectivePolicy = toolApprovalPolicy ?? state.toolApprovalPolicy
  const effectiveWebSearch = webSearchEnabled ?? conv?.webSearchEnabled ?? true

  if (isLocalId(userMessageId)) {
    updateMessages(conversationId, (cur) => cur.slice(0, pos))
    const ok = await send(
      text,
      thinking,
      activeArtifact,
      target.sources ?? [],
      searchProviderId,
      undefined,
      [],
      effectivePolicy,
      effectiveWebSearch,
    )
    if (!ok) {
      updateMessages(conversationId, () => list)
      throw { kind: 'internal', message: '重新发送失败，请重试' } satisfies AppError
    }
    return
  }

  const lifecycle = getOrCreateLifecycle(conversationId)
  safeStorageSet(MODEL_KEY + ':' + conversationId, modelId)
  const previousMessages = list
  const removedIds = previousMessages.slice(pos + 1).map((m) => m.id)
  const now = Date.now()
  const ref = { id: tempId('assistant') }
  updateMessages(conversationId, () => [
    ...previousMessages.slice(0, pos),
    { ...target, content: text },
    {
      id: ref.id,
      conversationId,
      role: 'assistant',
      content: '',
      reasoningContent: null,
      status: 'pending',
      modelId,
      usage: null,
      error: null,
      toolCalls: [],
      blocks: [],
      sources: [],
      createdAt: Math.max(now, target.createdAt + 1),
    },
  ])
  set((s) => ({
    inflight: {
      ...s.inflight,
      [ref.id]: {
        conversationId,
        requestId: null,
        cancelRequested: false,
        startedAt: now,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    },
  }))
  try {
    const r = await api.chatEditResend(
      conversationId,
      userMessageId,
      text,
      modelId,
      thinking,
      eventHandler(conversationId, ref, lifecycle),
      activeArtifact,
      searchProviderId,
      effectivePolicy,
      effectiveWebSearch,
      classifyChatTaskKind(text, { hasArtifactOrEdit: true }),
    )
    adopt(conversationId, ref, null, r, lifecycle)
    markConversationActiveLocally(conversationId)
    if (!isLifecycleAlive(conversationId, lifecycle)) return
    beginResourceRequest(conversationId, 'olderMessages')
    beginResourceRequest(conversationId, 'newerMessages')
    set((s) => {
      const nextSources = { ...s.messageSources }
      for (const id of removedIds) {
        delete nextSources[id]
        stableMessageKeys.delete(id)
      }
      const nextPag = s.messagePagination[conversationId]
        ? {
            ...s.messagePagination,
            [conversationId]: {
              ...s.messagePagination[conversationId],
              hasNewer: false,
              detachedFromTail: false,
            },
          }
        : s.messagePagination
      return {
        messageSources: nextSources,
        messagePagination: nextPag,
        lastTimelineReset: {
          seq: (s.lastTimelineReset?.seq ?? 0) + 1,
          conversationId,
        },
      }
    })
    void loadMemoryProposals(conversationId)
    void loadConversationTasks(conversationId)
  } catch (e) {
    streamBuffers.delete(ref.id)
    streamTpsTrackers.delete(ref.id)
    cancelScheduledStreamFlushIfEmpty()
    set((s) => {
      const inflight = { ...s.inflight }
      delete inflight[ref.id]
      const messages = isLifecycleAlive(conversationId, lifecycle)
        ? { ...s.messages, [conversationId]: previousMessages }
        : s.messages
      return {
        messages,
        inflight,
        pendingToolApprovals: s.pendingToolApprovals.filter(
          (approval) => approval.conversationId !== conversationId || approval.assistantMessageId !== ref.id,
        ),
      }
    })
    throw toAppError(e)
  }
}

export async function cancel(assistantId: string) {
  flushStreamBuffer(assistantId)
  const f = state.inflight[assistantId]
  if (!f) return
  set((s) => ({ inflight: { ...s.inflight, [assistantId]: { ...f, cancelRequested: true } } }))
  if (f.requestId) await api.chatCancel(f.requestId).catch(() => {})
}

export async function approveTool(approvalId: string, decision: ToolApprovalDecision) {
  const pending = state.pendingToolApprovals.find((approval) => approval.event.approvalId === approvalId)
  if (!pending || pending.submitting) return
  set((s) => ({
    pendingToolApprovals: s.pendingToolApprovals.map((approval) => approval.event.approvalId === approvalId
      ? { ...approval, submitting: true }
      : approval),
  }))
  try {
    await api.chatApproveTool(
      pending.event.requestId,
      pending.event.callId,
      pending.event.approvalId,
      decision,
    )
    set((s) => {
      // Re-read the latest pending entry in case `adopt()` migrated `assistantMessageId` while awaiting IPC.
      const latestPending = s.pendingToolApprovals.find(
        (approval) => approval.event.approvalId === approvalId,
      )
      const targetConversationId = latestPending?.conversationId ?? pending.conversationId
      const targetMessageId = latestPending?.assistantMessageId ?? pending.assistantMessageId
      const targetCallId = latestPending?.event.callId ?? pending.event.callId
      const nextApprovals = s.pendingToolApprovals.filter(
        (approval) => approval.event.approvalId !== approvalId,
      )
      const convMessages = s.messages[targetConversationId]
      if (!convMessages) {
        return { pendingToolApprovals: nextApprovals }
      }
      let messageChanged = false
      const nextConvMessages = convMessages.map((m) => {
        if (m.id !== targetMessageId) return m
        const calls = Array.isArray(m.toolCalls) ? m.toolCalls : []
        let callChanged = false
        const nextCalls = calls.map((call) => {
          // Only advance from awaitingApproval so a backend toolStatus that arrived first is never regressed.
          if (call.callId !== targetCallId || call.status !== 'awaitingApproval') return call
          callChanged = true
          return decision === 'allowOnce'
            ? { ...call, status: 'running' as const, summary: '已批准，正在执行' }
            : { ...call, status: 'rejected' as const, summary: '已拒绝' }
        })
        if (!callChanged) return m
        messageChanged = true
        return { ...m, toolCalls: nextCalls }
      })
      return messageChanged
        ? {
            pendingToolApprovals: nextApprovals,
            messages: { ...s.messages, [targetConversationId]: nextConvMessages },
          }
        : { pendingToolApprovals: nextApprovals }
    })
  } catch (error) {
    set((s) => ({
      pendingToolApprovals: s.pendingToolApprovals.map((approval) => approval.event.approvalId === approvalId
        ? { ...approval, submitting: false }
        : approval),
      loadError: toAppError(error),
    }))
  }
}

function snippet(text: string) {
  const line = text.split('\n').find((l) => l.trim()) ?? text
  const t = line.trim()
  return t.length > 24 ? `${t.slice(0, 24)}…` : t
}
