// App-wide state over the typed api. A tiny external store read through
// `useSyncExternalStore`; no state library needed at this size.

import { useSyncExternalStore } from 'react'
import { api } from '@/lib/backend'
import type { AppError, ChatEvent, ChatSendResult, Conversation, Message, Model, Provider } from '@/lib/contract'
import { isAppError } from '@/lib/contract'

interface Inflight {
  conversationId: string
  requestId: string | null
  cancelRequested: boolean
}

export interface State {
  settingsOpen: boolean
  conversationsLoaded: boolean
  conversations: Conversation[]
  activeId: string | null
  messages: Record<string, Message[]>
  /** Keyed by assistant message id (the local temp id until the backend answers). */
  inflight: Record<string, Inflight>
  providersLoaded: boolean
  providers: Provider[]
  models: Record<string, Model[]>
  selectedModelId: string | null
  loadError: AppError | null
}

const MODEL_KEY = 'muse-model'
export const DEFAULT_TITLE = '新会话'
const isDefaultTitle = (title: string) => title === DEFAULT_TITLE || title === 'New chat'

let state: State = {
  settingsOpen: false,
  conversationsLoaded: false,
  conversations: [],
  activeId: null,
  messages: {},
  inflight: {},
  providersLoaded: false,
  providers: [],
  models: {},
  selectedModelId: localStorage.getItem(MODEL_KEY),
  loadError: null,
}

const listeners = new Set<() => void>()

function set(patch: Partial<State> | ((s: State) => Partial<State>)) {
  state = { ...state, ...(typeof patch === 'function' ? patch(state) : patch) }
  listeners.forEach((l) => l())
}

export const getState = () => state

export function useStore<T>(selector: (s: State) => T): T {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l)
      return () => listeners.delete(l)
    },
    () => selector(state),
  )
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

export function effectiveModelId(s: Pick<State, 'providers' | 'models' | 'selectedModelId'>): string | null {
  const groups = availableModels(s)
  const all = groups.flatMap((g) => g.models)
  if (s.selectedModelId && all.some((m) => m.id === s.selectedModelId)) return s.selectedModelId
  return all[0]?.id ?? null
}

export function isStreaming(s: Pick<State, 'inflight'>, conversationId: string | null) {
  return !!conversationId && Object.values(s.inflight).some((f) => f.conversationId === conversationId)
}

// ---- navigation

export function openSettings() {
  set({ settingsOpen: true })
}

export function closeSettings() {
  set({ settingsOpen: false })
}

export function toggleSettings() {
  set((s) => ({ settingsOpen: !s.settingsOpen }))
}

export function selectModel(id: string) {
  localStorage.setItem(MODEL_KEY, id)
  set({ selectedModelId: id })
}

// ---- conversations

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

export async function loadMessages(conversationId: string) {
  try {
    const list = await api.messageList(conversationId)
    // Keep live (inflight) messages: the backend copy may lag behind the stream.
    set((s) => {
      const live = (s.messages[conversationId] ?? []).filter((m) => s.inflight[m.id])
      const merged = list.map((m) => live.find((l) => l.id === m.id) ?? m)
      for (const l of live) if (!merged.some((m) => m.id === l.id)) merged.push(l)
      return { messages: { ...s.messages, [conversationId]: merged } }
    })
  } catch (e) {
    set({ loadError: toAppError(e) })
  }
}

export function selectConversation(id: string) {
  set({ activeId: id, settingsOpen: false })
  if (!state.messages[id]) void loadMessages(id)
}

export async function createConversation(title: string = DEFAULT_TITLE): Promise<Conversation | null> {
  try {
    const c = await api.conversationCreate(title)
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
  for (const [mid, f] of Object.entries(state.inflight)) if (f.conversationId === id) void cancel(mid)
  try {
    await api.conversationDelete(id)
    set((s) => {
      const conversations = s.conversations.filter((c) => c.id !== id)
      const messages = { ...s.messages }
      delete messages[id]
      const idx = s.conversations.findIndex((c) => c.id === id)
      const next = s.activeId === id ? (conversations[Math.min(idx, conversations.length - 1)]?.id ?? null) : s.activeId
      return { conversations, messages, activeId: next }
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

function eventHandler(conversationId: string, ref: { id: string }) {
  return (e: ChatEvent) => {
    const mid = ref.id
    switch (e.type) {
      case 'delta':
        patchMessage(conversationId, mid, (m) => ({ content: m.content + e.text, status: 'streaming' }))
        break
      case 'usage':
        patchMessage(conversationId, mid, () => ({ usage: { inputTokens: e.inputTokens, outputTokens: e.outputTokens } }))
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

function finish(conversationId: string, mid: string) {
  if (!state.inflight[mid]) return
  set((s) => {
    const inflight = { ...s.inflight }
    delete inflight[mid]
    return { inflight }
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
  ref.id = real
  updateMessages(conversationId, (list) =>
    list.map((m) => (m.id === old ? { ...m, id: real } : userTemp && m.id === userTemp ? { ...m, id: r.userMessageId } : m)),
  )
  set((s) => {
    const inflight = { ...s.inflight }
    const f = inflight[old]
    delete inflight[old]
    if (f) inflight[real] = { ...f, requestId: r.requestId }
    return { inflight }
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
  patchMessage(conversationId, ref.id, () => ({ status: 'error', error: toAppError(e) }))
  finish(conversationId, ref.id)
}

export async function send(content: string) {
  const text = content.trim()
  const modelId = effectiveModelId(state)
  if (!text || !modelId) return
  let conversationId = state.activeId
  let conv = state.conversations.find((c) => c.id === conversationId)
  if (!conv) {
    conv = (await createConversation(snippet(text))) ?? undefined
    if (!conv) return
    conversationId = conv.id
  } else if ((state.messages[conv.id]?.length ?? 0) === 0 && isDefaultTitle(conv.title)) {
    void renameConversation(conv.id, snippet(text))
  }
  const cid = conversationId!
  if (isStreaming(state, cid)) return

  const now = Date.now()
  const userTemp = tempId('user')
  const ref = { id: tempId('assistant') }
  updateMessages(cid, (list) => [
    ...list,
    { id: userTemp, conversationId: cid, role: 'user', content: text, status: 'done', modelId: null, usage: null, error: null, createdAt: now },
    { id: ref.id, conversationId: cid, role: 'assistant', content: '', status: 'pending', modelId, usage: null, error: null, createdAt: now + 1 },
  ])
  set((s) => ({ inflight: { ...s.inflight, [ref.id]: { conversationId: cid, requestId: null, cancelRequested: false } } }))
  try {
    const r = await api.chatSend(cid, modelId, text, eventHandler(cid, ref))
    adopt(cid, ref, userTemp, r)
  } catch (e) {
    failStart(cid, ref, e)
  }
}

export async function retry(conversationId: string, assistantId: string) {
  const modelId = effectiveModelId(state)
  if (!modelId || isStreaming(state, conversationId)) return
  if (isLocalId(assistantId)) {
    // The send never reached the backend: drop the local pair and send again.
    const list = state.messages[conversationId] ?? []
    const idx = list.findIndex((m) => m.id === assistantId)
    const user = list[idx - 1]
    updateMessages(conversationId, (l) => l.filter((m) => m.id !== assistantId && m.id !== user?.id))
    if (user?.role === 'user') await send(user.content)
    return
  }
  const ref = { id: assistantId }
  patchMessage(conversationId, assistantId, () => ({ content: '', status: 'pending', error: null, usage: null, modelId }))
  set((s) => ({ inflight: { ...s.inflight, [assistantId]: { conversationId, requestId: null, cancelRequested: false } } }))
  try {
    const r = await api.chatRetry(assistantId, modelId, eventHandler(conversationId, ref))
    adopt(conversationId, ref, null, r)
  } catch (e) {
    failStart(conversationId, ref, e)
  }
}

export async function cancel(assistantId: string) {
  const f = state.inflight[assistantId]
  if (!f) return
  set((s) => ({ inflight: { ...s.inflight, [assistantId]: { ...f, cancelRequested: true } } }))
  if (f.requestId) await api.chatCancel(f.requestId).catch(() => {})
}

function snippet(text: string) {
  const line = text.split('\n').find((l) => l.trim()) ?? text
  const t = line.trim()
  return t.length > 24 ? `${t.slice(0, 24)}…` : t
}
