// Typed wrappers around the Tauri commands in `src-tauri/src/commands`.
// Every function rejects with an `AppError` (see ./contract).

import { Channel, invoke } from '@tauri-apps/api/core'
import type {
  ChatEvent,
  ChatSendResult,
  Conversation,
  Message,
  Model,
  NewProvider,
  Provider,
  ProviderPatch,
  RemoteModel,
} from './contract'

// ---- conversations

export const conversationList = () => invoke<Conversation[]>('conversation_list')

export const conversationCreate = (title?: string) =>
  invoke<Conversation>('conversation_create', { title: title ?? null })

export const conversationRename = (id: string, title: string) =>
  invoke<Conversation>('conversation_rename', { id, title })

export const conversationDelete = (id: string) => invoke<void>('conversation_delete', { id })

export const messageList = (conversationId: string) =>
  invoke<Message[]>('message_list', { conversationId })

// ---- providers & models

export const providerList = () => invoke<Provider[]>('provider_list')

export const providerCreate = (input: NewProvider) => invoke<Provider>('provider_create', { input })

export const providerUpdate = (id: string, patch: ProviderPatch) =>
  invoke<Provider>('provider_update', { id, patch })

export const providerDelete = (id: string) => invoke<void>('provider_delete', { id })

export const providerSetKey = (id: string, key: string) =>
  invoke<Provider>('provider_set_key', { id, key })

export const providerClearKey = (id: string) => invoke<Provider>('provider_clear_key', { id })

export const providerFetchModels = (id: string) =>
  invoke<RemoteModel[]>('provider_fetch_models', { id })

export const modelList = (providerId: string) => invoke<Model[]>('model_list', { providerId })

export const modelAdd = (providerId: string, remoteId: string, name?: string) =>
  invoke<Model>('model_add', { providerId, remoteId, name: name ?? null })

export const modelDelete = (id: string) => invoke<void>('model_delete', { id })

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
  onEvent: (event: ChatEvent) => void,
) =>
  invoke<ChatSendResult>('chat_send', {
    conversationId,
    modelId,
    content,
    onEvent: channel(onEvent),
  })

/** Regenerates a failed/cancelled assistant message. */
export const chatRetry = (
  assistantMessageId: string,
  modelId: string,
  onEvent: (event: ChatEvent) => void,
) =>
  invoke<ChatSendResult>('chat_retry', {
    assistantMessageId,
    modelId,
    onEvent: channel(onEvent),
  })

export const chatCancel = (requestId: string) => invoke<void>('chat_cancel', { requestId })
