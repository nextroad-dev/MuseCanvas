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

export interface Conversation {
  id: string
  title: string
  agentId: string | null
  createdAt: number
  updatedAt: number
}

export type MessageRole = 'system' | 'user' | 'assistant' | 'tool'

export type MessageStatus = 'pending' | 'streaming' | 'done' | 'error' | 'cancelled'

export interface Usage {
  inputTokens: number
  outputTokens: number
}

export interface Message {
  id: string
  conversationId: string
  role: MessageRole
  content: string
  status: MessageStatus
  /** Local `Model.id` that produced an assistant message. */
  modelId: string | null
  usage: Usage | null
  error: AppError | null
  createdAt: number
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
}

export interface ChatSendResult {
  requestId: string
  userMessageId: string
  assistantMessageId: string
}

/** Streamed over the per-request channel. `done` also follows a cancellation. */
export type ChatEvent =
  | { type: 'delta'; text: string }
  | { type: 'usage'; inputTokens: number; outputTokens: number }
  | { type: 'done' }
  | { type: 'error'; error: AppError }

export function isAppError(e: unknown): e is AppError {
  return typeof e === 'object' && e !== null && 'kind' in e && 'message' in e
}
