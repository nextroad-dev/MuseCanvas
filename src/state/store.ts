// App-wide state over the typed api. A tiny external store read through
// `useSyncExternalStore`; no state library needed at this size.

import { useSyncExternalStore } from 'react'
import { api as defaultApi, type Api } from '@/lib/backend'

let api: Api = defaultApi

/** @internal Test hook to override backend API methods without global module mocks. */
export function __setStoreApiForTest(override: Partial<Api> | null) {
  api = override ? ({ ...defaultApi, ...override } as Api) : defaultApi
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

const streamBuffers = new Map<string, BufferedStreamEntry>()
const streamTpsTrackers = new Map<string, StreamTpsTracker>()
const stableMessageKeys = new Map<string, string>()
let streamFlushScheduled = false
let streamFlushRafId: number | null = null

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
  toolApprovalPolicy: ToolApprovalPolicy
  webSearchEnabled: boolean
}

export const EMPTY_DRAFT: ConversationDraft = {
  text: '',
  textRev: 0,
  sources: [],
  sourcesRev: 0,
  tempSearchProviderId: null,
  tempRev: 0,
  toolApprovalPolicy: 'ask',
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
  providersLoaded: boolean
  providers: Provider[]
  models: Record<string, Model[]>
  selectedModelId: string | null
  /** Monotonically incremented when model capabilities, probes, auth, or MCP connections change. */
  capabilitiesRevision: number
  loadError: AppError | null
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
  providersLoaded: false,
  providers: [],
  models: {},
  selectedModelId: typeof localStorage !== 'undefined' ? localStorage.getItem(MODEL_KEY) : null,
  capabilitiesRevision: 0,
  loadError: null,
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
    const saved = typeof localStorage !== 'undefined' ? localStorage.getItem(MODEL_KEY + ':' + conversationId) : null
    const conversation = s.conversations.find((c) => c.id === conversationId)
    const history = s.messages[conversationId]
    // Legacy conversations may only have a model recorded on the last reply.
    id = saved ?? conversation?.preferredModelId
      ?? history?.findLast((m) => m.role === 'assistant' && m.modelId)?.modelId
      ?? (history?.length === 0 ? s.selectedModelId : null)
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
  if (state.activeId) localStorage.setItem(MODEL_KEY + ':' + state.activeId, id)
  localStorage.setItem(MODEL_KEY, id)
  set({ selectedModelId: id })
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
    set({ preferences, availableTools, searchProviders, fetchOverview, stylePacks, preferencesLoaded: true })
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

export function updateDraftToolApprovalPolicy(key: string, policy: ToolApprovalPolicy) {
  set((s) => {
    const cur = s.drafts[key] ?? EMPTY_DRAFT
    return {
      drafts: {
        ...s.drafts,
        [key]: { ...cur, toolApprovalPolicy: policy },
      },
    }
  })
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

export async function setConversationToolApprovalPolicy(
  conversationId: string,
  policy: ToolApprovalPolicy,
): Promise<Conversation | null> {
  const previous = state.conversations.find((c) => c.id === conversationId)
  if (!previous) return null
  set((s) => ({
    conversations: s.conversations.map((c) => (c.id === conversationId ? { ...c, toolApprovalPolicy: policy } : c)),
  }))
  try {
    const updated = await api.conversationSetToolApprovalPolicy(conversationId, policy)
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === conversationId ? updated : c)),
    }))
    return updated
  } catch (e) {
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === conversationId ? previous : c)),
      loadError: toAppError(e),
    }))
    return null
  }
}

export async function setConversationWebSearchEnabled(
  conversationId: string,
  enabled: boolean,
): Promise<Conversation | null> {
  const previous = state.conversations.find((c) => c.id === conversationId)
  if (!previous) return null
  set((s) => ({
    conversations: s.conversations.map((c) => (c.id === conversationId ? { ...c, webSearchEnabled: enabled } : c)),
  }))
  try {
    const updated = await api.conversationSetWebSearchEnabled(conversationId, enabled)
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === conversationId ? updated : c)),
    }))
    return updated
  } catch (e) {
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
    set({ preferences, preferencesLoaded: true, loadError: null })
    return preferences
  } catch (e) {
    set({ loadError: toAppError(e) })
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
  set((s) => ({
    conversations: s.conversations.map((conversation) => conversation.id === conversationId
      ? { ...conversation, systemPromptMode, systemPromptOverride }
      : conversation),
  }))
  try {
    const updated = await api.conversationConfigure(conversationId, systemPromptMode, systemPromptOverride)
    set((s) => ({
      conversations: s.conversations.map((conversation) => conversation.id === conversationId ? updated : conversation),
    }))
    return updated
  } catch (e) {
    set((s) => ({
      conversations: s.conversations.map((conversation) => conversation.id === conversationId ? previous : conversation),
      loadError: toAppError(e),
    }))
    return null
  }
}

export async function loadConversations() {
  try {
    const conversations = await api.conversationList()
    set((s) => ({
      conversations,
      conversationsLoaded: true,
      loadError: null,
      activeId: s.activeId && conversations.some((c) => c.id === s.activeId) ? s.activeId : (conversations[0]?.id ?? null),
    }))
    const active = state.activeId
    if (active && !state.messages[active]) await loadMessages(active)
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

export async function loadMessages(conversationId: string) {
  try {
    const list = await api.messageList(conversationId)
    // Keep live (inflight) messages and guard against stale snapshots when final persistence failed.
    set((s) => ({
      messages: {
        ...s.messages,
        [conversationId]: mergeLoadedMessages(list, s.messages[conversationId] ?? [], s.inflight),
      },
    }))
    const citeCandidates = list.filter(
      (m) =>
        m.role === 'assistant' &&
        (/\[\^?[ABF][1-9]\d*/.test(m.content) ||
          m.toolCalls.some(
            (tc) =>
              tc.toolName === 'web.fetch' ||
              tc.toolName === 'web.browse' ||
              tc.toolName === 'web.search',
          )),
    )
    if (citeCandidates.length > 0) {
      const fetched = await Promise.all(
        citeCandidates.map(async (m) => ({
          id: m.id,
          sources: await api.sourcesForMessage(m.id).catch(() => [] as SourceBindingView[]),
        })),
      )
      const loaded: Record<string, SourceBindingView[]> = {}
      for (const entry of fetched) {
        if (entry.sources.length > 0) loaded[entry.id] = entry.sources
      }
      if (Object.keys(loaded).length > 0) {
        set((s) => ({ messageSources: { ...s.messageSources, ...loaded } }))
      }
    }
  } catch (e) {
    set({ loadError: toAppError(e) })
  }
}

export function selectConversation(id: string) {
  set({ activeId: id, settingsOpen: false })
  if (!state.messages[id]) void loadMessages(id)
  void loadMemoryProposals(id)
  void loadConversationTasks(id)
}

export async function loadMemoryProposals(conversationId: string) {
  try {
    const list = await api.memoryProposalList(conversationId)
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
  await api.memoryProposalConfirm(proposalId, editedContent, editedCategory)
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
  await api.memoryProposalReject(proposalId)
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
  try {
    const list = await api.taskProgressList(conversationId)
    set((s) => ({
      conversationTasks: { ...s.conversationTasks, [conversationId]: list },
    }))
  } catch {
    // Non-fatal background refresh.
  }
}

export async function cancelConversationTask(conversationId: string, taskId: string) {
  const updated = await api.taskProgressCancel(conversationId, taskId)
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
  const ctx = await api.taskProgressPrepareResume(conversationId, taskId)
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
  await api.taskProgressDismiss(conversationId, taskId)
  set((s) => ({
    conversationTasks: {
      ...s.conversationTasks,
      [conversationId]: (s.conversationTasks[conversationId] ?? []).filter((t) => t.id !== taskId),
    },
  }))
}

export async function createConversation(title: string = DEFAULT_TITLE): Promise<Conversation | null> {
  try {
    const inherited = effectiveModelId(state, null)
    const c = await api.conversationCreate(title)
    if (inherited) localStorage.setItem(MODEL_KEY + ':' + c.id, inherited)
    set((s) => ({
      conversations: [c, ...s.conversations.filter((x) => x.id !== c.id)],
      messages: { ...s.messages, [c.id]: [] },
      activeId: c.id,
      settingsOpen: false,
    }))
    return c
  } catch (e) {
    set({ loadError: toAppError(e) })
    return null
  }
}

/** "New conversation": reuse the active one if it is still empty. */
export async function newConversation() {
  const s = state
  const active = s.conversations.find((c) => c.id === s.activeId)
  if (active && (s.messages[active.id]?.length ?? 0) === 0 && isDefaultTitle(active.title)) {
    set({ settingsOpen: false })
    return
  }
  await createConversation()
}

export async function renameConversation(id: string, title: string) {
  const trimmed = title.trim()
  if (!trimmed) return
  const prev = state.conversations
  set((s) => ({ conversations: s.conversations.map((c) => (c.id === id ? { ...c, title: trimmed } : c)) }))
  try {
    const c = await api.conversationRename(id, trimmed)
    set((s) => ({ conversations: s.conversations.map((x) => (x.id === id ? c : x)) }))
  } catch (e) {
    set({ conversations: prev, loadError: toAppError(e) })
  }
}

export async function deleteConversation(id: string) {
  clearStreamBuffersForConversation(id)
  for (const [mid, f] of Object.entries(state.inflight)) {
    if (f.conversationId === id) {
      streamTpsTrackers.delete(mid)
      void cancel(mid)
    }
  }
  try {
    await api.conversationDelete(id)
    localStorage.removeItem(MODEL_KEY + ':' + id)
    clearStreamBuffersForConversation(id)
    set((s) => {
      const conversations = s.conversations.filter((c) => c.id !== id)
      const messages = { ...s.messages }
      const removedMessages = messages[id] ?? []
      delete messages[id]
      const messageSources = { ...s.messageSources }
      for (const m of removedMessages) {
        delete messageSources[m.id]
        stableMessageKeys.delete(m.id)
        streamTpsTrackers.delete(m.id)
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
      const drafts = { ...s.drafts }
      delete drafts[id]
      const artifactDrafts = { ...s.artifactDrafts }
      delete artifactDrafts[id]
      const researchProgress = { ...s.researchProgress }
      delete researchProgress[id]
      const pendingArtifactTarget =
        s.pendingArtifactTarget?.conversationId === id ? null : s.pendingArtifactTarget
      const pendingToolApprovals = s.pendingToolApprovals.filter((a) => a.conversationId !== id)
      const idx = s.conversations.findIndex((c) => c.id === id)
      const next = s.activeId === id ? (conversations[Math.min(idx, conversations.length - 1)]?.id ?? null) : s.activeId
      return {
        conversations,
        messages,
        messageSources,
        drafts,
        artifactDrafts,
        researchProgress,
        pendingArtifactTarget,
        pendingToolApprovals,
        ...(inflightChanged ? { inflight } : {}),
        activeId: next,
      }
    })
    const active = state.activeId
    if (active && !state.messages[active]) void loadMessages(active)
  } catch (e) {
    set({ loadError: toAppError(e) })
  }
}

// ---- providers & models

export async function loadProviders() {
  try {
    const providers = await api.providerList()
    const lists = await Promise.all(providers.map((p) => api.modelList(p.id).catch(() => [] as Model[])))
    set({
      providers,
      models: Object.fromEntries(providers.map((p, i) => [p.id, lists[i]])),
      providersLoaded: true,
    })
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
  return {
    ...message,
    toolCalls: previous
      ? currentCalls.map((call) => call.callId === summary.callId ? summary : call)
      : [...currentCalls, summary],
    blocks: appendToolCallBlock(message.blocks, summary.callId),
  }
}

function eventHandler(conversationId: string, ref: { id: string }) {
  return (e: ChatEvent) => {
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
        set((s) => ({
          messageSources: { ...s.messageSources, [e.messageId]: e.sources },
        }))
        break
      case 'memoryProposalCreated':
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
        patchMessage(conversationId, mid, () => ({ status: 'error', error: e.error }))
        finish(conversationId, mid)
        break
      case 'done': {
        const cancelled = state.inflight[mid]?.cancelRequested
        patchMessage(conversationId, mid, (m) =>
          m.status === 'error' || m.status === 'cancelled' ? {} : { status: cancelled ? 'cancelled' : 'done' },
        )
        finish(conversationId, mid)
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

function finish(conversationId: string, mid: string) {
  flushStreamBuffer(mid)
  streamTpsTrackers.delete(mid)
  if (!state.inflight[mid]) return
  set((s) => {
    const inflight = { ...s.inflight }
    delete inflight[mid]
    return {
      artifactDrafts: {...s.artifactDrafts,[conversationId]:undefined},
      inflight,
      pendingToolApprovals: s.pendingToolApprovals.filter(
        (approval) => approval.conversationId !== conversationId || approval.assistantMessageId !== mid,
      ),
    }
  })
  void refreshConversations()
  // Sync with the stored truth only once nothing is streaming in this conversation
  // and the message already has its real id.
  if (!isLocalId(mid) && !isStreaming(state, conversationId)) void loadMessages(conversationId)
}

/** Swap a temp id for the backend's ids once `chatSend`/`chatRetry` resolves. */
function adopt(conversationId: string, ref: { id: string }, userTemp: string | null, r: ChatSendResult) {
  const old = ref.id
  const real = r.assistantMessageId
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

function failStart(conversationId: string, ref: { id: string }, e: unknown) {
  flushStreamBuffer(ref.id)
  patchMessage(conversationId, ref.id, () => ({ status: 'error', error: toAppError(e) }))
  finish(conversationId, ref.id)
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
    if (toolApprovalPolicy && toolApprovalPolicy !== 'ask') {
      await setConversationToolApprovalPolicy(conv.id, toolApprovalPolicy)
    }
    if (webSearchEnabled === false) {
      await setConversationWebSearchEnabled(conv.id, false)
    }
  } else if ((state.messages[conv.id]?.length ?? 0) === 0 && isDefaultTitle(conv.title)) {
    void renameConversation(conv.id, snippet(titleHint))
  }
  const cid = conversationId!
  if (isStreaming(state, cid)) return false

  localStorage.setItem(MODEL_KEY + ':' + cid, modelId)
  const effectivePolicy = toolApprovalPolicy ?? conv.toolApprovalPolicy ?? 'ask'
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
      eventHandler(cid, ref),
      activeArtifact,
      sources,
      searchProviderId,
      attachments,
      effectivePolicy,
      effectiveWebSearch,
      editTarget,
    )
    adopt(cid, ref, userTemp, r)
    if (draftSnapshot) clearDraftSnapshot(draftSnapshot.key, draftSnapshot)
    return true
  } catch (e) {
    failStart(cid, ref, e)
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
  const modelId = effectiveModelId(state, conversationId)
  if (!modelId || isStreaming(state, conversationId)) return
  const conv = state.conversations.find((c) => c.id === conversationId)
  const effectivePolicy = toolApprovalPolicy ?? conv?.toolApprovalPolicy ?? 'ask'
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
  const previous = (state.messages[conversationId] ?? []).find((m) => m.id === assistantId) ?? null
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
      eventHandler(conversationId, ref),
      activeArtifact,
      searchProviderId,
      effectivePolicy,
      effectiveWebSearch,
    )
    adopt(conversationId, ref, null, r)
  } catch (e) {
    streamBuffers.delete(ref.id)
    streamTpsTrackers.delete(ref.id)
    cancelScheduledStreamFlushIfEmpty()
    if (previous) {
      patchMessage(conversationId, assistantId, () => ({
        content: previous.content,
        reasoningContent: previous.reasoningContent ?? null,
        blocks: previous.blocks ?? [],
        toolCalls: previous.toolCalls,
        usage: previous.usage,
      }))
    }
    failStart(cidOrFallback(conversationId), ref, e)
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
  const result = await api.chatRollback(conversationId, userMessageId)
  const removedSet = new Set(result.removedMessageIds)
  set((s) => {
    const nextSources = { ...s.messageSources }
    for (const id of result.removedMessageIds) {
      delete nextSources[id]
      stableMessageKeys.delete(id)
    }
    return {
      messages: {
        ...s.messages,
        [conversationId]: (s.messages[conversationId] ?? []).filter((m) => !removedSet.has(m.id)),
      },
      messageSources: nextSources,
      lastTimelineReset: {
        seq: (s.lastTimelineReset?.seq ?? 0) + 1,
        conversationId,
      },
    }
  })
  void refreshConversations()
  void loadMessages(conversationId)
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
  const effectivePolicy = toolApprovalPolicy ?? conv?.toolApprovalPolicy ?? 'ask'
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

  localStorage.setItem(MODEL_KEY + ':' + conversationId, modelId)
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
      eventHandler(conversationId, ref),
      activeArtifact,
      searchProviderId,
      effectivePolicy,
      effectiveWebSearch,
    )
    adopt(conversationId, ref, null, r)
    set((s) => {
      const nextSources = { ...s.messageSources }
      for (const id of removedIds) {
        delete nextSources[id]
        stableMessageKeys.delete(id)
      }
      return {
        messageSources: nextSources,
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
      return {
        messages: { ...s.messages, [conversationId]: previousMessages },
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
