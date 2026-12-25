import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import {
  AssistantMessageItem,
  ChatPane,
  Composer,
  ComposerToolMenu,
  ManualSearchPopover,
  MessageItem,
  NoModelState,
  ThinkingBlock,
  ThinkingPicker,
  ToolApprovalCard,
  ToolGlyph,
  ToolPermissionPicker,
  UserMessageItem,
  WebSearchToggleButton,
  artifactTypeShortLabel,
  errorText,
  formatDuration,
  formatTps,
  type ComposerProps,
  type MessageItemProps,
} from '@/features/chat/chat-pane'
import {
  bumpCapabilitiesRevision,
  closeSettings,
  configureConversation,
  getState,
  jumpToMessage,
  loadConversationTasks,
  loadConversations,
  loadMessages,
  loadNewerMessages,
  loadProviders,
  loadRuntimePreferences,
  refreshProjects,
  selectConversation,
  selectModel,
  setToolApprovalPolicy,
  updateDraftSources,
  updateDraftTempSearchProvider,
  updateDraftText,
  updateDraftWebSearchEnabled,
  setPendingArtifactTarget,
  setResearchProgress,
} from '@/state/store'
import type {
  AppError,
  AssetRecord,
  AttachedSearchSource,
  CapabilityState,
  ChatEvent,
  Conversation,
  ConversationTask,
  MemoryCategory,
  Model,
  ModelCapabilities,
  ParallelCompareRun,
  Provider,
  ResearchRun,
  RuntimePreferences,
  SearchProviderInfo,
  SourceBindingView,
  SourceSnapshot,
  ThinkingOption,
  ToolApprovalPolicy,
  ToolAvailability,
  WebSearchResult,
} from '@/lib/contract'
import type { ChatPaneProps } from '@/features/chat/chat-pane'
import type { StagedAttachment } from '@/features/attachments'

type InvokeHandler = (args: Record<string, unknown>) => unknown

const realLocalStorage = globalThis.localStorage
const originalDateNow = Date.now
const originalMatchMedia = window.matchMedia
const originalWindowSetTimeout = window.setTimeout
const originalRaf = globalThis.requestAnimationFrame
const originalCancelRaf = globalThis.cancelAnimationFrame
const originalResizeObserver = globalThis.ResizeObserver

let seq = 0
let fx = { convId: '', providerId: '', modelId: '', searchId: '' }

interface IpcState {
  providers: Provider[]
  modelsByProvider: Record<string, Model[]>
  conversations: Conversation[]
  preferences: RuntimePreferences
  searchProviders: SearchProviderInfo[]
  projects: import('@/lib/contract').ProjectSummary[]
  messagesByConv: Record<string, import('@/lib/contract').Message[]>
  sourcesByMessage: Record<string, SourceBindingView[]>
  proposalsByConv: Record<string, import('@/lib/contract').MemoryProposal[]>
  tasksByConv: Record<string, ConversationTask[]>
  capabilitiesByModel: Record<string, ModelCapabilities>
  capabilitiesError: AppError | null
  toolAvailability: ToolAvailability
  toolAvailabilityError: AppError | null
  handlers: Record<string, InvokeHandler>
  calls: Array<{ cmd: string; args: Record<string, unknown> }>
  pageSize: number
  aroundPage: Record<string, unknown> | null
  createdConversation: Conversation | null
}

let ipc: IpcState

function makePrefs(overrides: Partial<RuntimePreferences> = {}): RuntimePreferences {
  return {
    globalInstructions: '',
    contextBudgetTokens: null,
    defaultModelId: fx.modelId,
    toolsEnabled: true,
    allowedTools: ['web.search', 'artifact.create'],
    artifactEnabled: true,
    artifactPartialMigrationNotice: false,
    webSearchEnabled: true,
    webSearchMode: 'model',
    defaultSearchProviderId: fx.searchId,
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
    ...overrides,
  }
}

function makeProvider(overrides: Partial<Provider> = {}): Provider {
  return {
    id: fx.providerId,
    presetId: null,
    name: 'OpenAI',
    protocol: 'openai-chat',
    baseUrl: 'https://api.example.invalid/v1',
    authMode: 'api-key',
    accountMeta: null,
    enabled: true,
    hasKey: true,
    createdAt: 1,
    ...overrides,
  }
}

function makeModel(overrides: Partial<Model> = {}): Model {
  return {
    id: fx.modelId,
    providerId: fx.providerId,
    remoteId: 'gpt-4o',
    name: 'GPT-4o',
    ...overrides,
  }
}

function makeConversation(overrides: Partial<Conversation> = {}): Conversation {
  return {
    id: fx.convId,
    title: 'Test conversation',
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: fx.modelId,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeSearchProvider(overrides: Partial<SearchProviderInfo> = {}): SearchProviderInfo {
  return {
    id: fx.searchId,
    kind: 'exa',
    name: 'Exa',
    revision: 2,
    hasKey: true,
    isDefault: true,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeCapabilities(overrides: Partial<ModelCapabilities> = {}): ModelCapabilities {
  const detail = (state: CapabilityState) => ({
    state,
    source: 'officialRule' as const,
    reason: 'test',
  })
  return {
    streaming: 'supported',
    systemInstruction: 'supported',
    toolCalling: 'supported',
    temperature: 'unknown',
    vision: 'supported',
    thinkingOptions: [
      { id: 'think-low', label: '低', setting: { kind: 'budget', tokens: 1024 } },
      { id: 'think-high', label: '高', setting: { kind: 'budget', tokens: 8192 } },
    ],
    contextTokens: 128000,
    maxInputTokens: null,
    maxOutputTokens: null,
    evidence: 'test',
    checkedAt: '2026-01-01T00:00:00Z',
    ruleVersion: 'v1',
    normalizedModelId: 'gpt-4o',
    isChatModel: 'supported',
    details: {
      streaming: detail('supported'),
      systemInstruction: detail('supported'),
      toolCalling: detail('supported'),
      temperature: detail('unknown'),
      thinking: detail('supported'),
      vision: detail('supported'),
    },
    ...overrides,
  }
}

function makeToolAvailability(overrides: Partial<ToolAvailability> = {}): ToolAvailability {
  return {
    available: true,
    effectiveTools: ['web.search', 'artifact.create'],
    blockers: [],
    artifactAvailable: true,
    webSearchAvailable: true,
    webSearchProviderName: 'Exa',
    ...overrides,
  }
}

function emptyPage() {
  return { messages: [], hasOlder: false, hasNewer: false, oldestCursor: null, newestCursor: null }
}

function compareMsg(a: { createdAt: number; id: string }, b: { createdAt: number; id: string }): number {
  if (a.createdAt !== b.createdAt) return a.createdAt - b.createdAt
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0
}

function servePage(
  all: import('@/lib/contract').Message[],
  before: { createdAt: number; id: string } | null | undefined,
  after: { createdAt: number; id: string } | null | undefined,
  limit: number,
) {
  const sorted = [...all].sort(compareMsg)
  const pageSize = Math.min(Math.max(limit || 100, 1), 500)
  if (after) {
    const filtered = sorted.filter(
      (m) => m.createdAt > after.createdAt || (m.createdAt === after.createdAt && m.id > after.id),
    )
    const hasNewer = filtered.length > pageSize
    const slice = filtered.slice(0, pageSize)
    return {
      messages: slice,
      hasOlder: true,
      hasNewer,
      oldestCursor: slice.length ? { createdAt: slice[0]!.createdAt, id: slice[0]!.id } : null,
      newestCursor: slice.length ? { createdAt: slice[slice.length - 1]!.createdAt, id: slice[slice.length - 1]!.id } : null,
    }
  }
  const filtered = before
    ? sorted.filter(
        (m) => m.createdAt < before.createdAt || (m.createdAt === before.createdAt && m.id < before.id),
      )
    : sorted
  const hasOlder = filtered.length > pageSize
  const slice = hasOlder ? filtered.slice(filtered.length - pageSize) : filtered
  return {
    messages: slice,
    hasOlder,
    hasNewer: Boolean(before),
    oldestCursor: slice.length ? { createdAt: slice[0]!.createdAt, id: slice[0]!.id } : null,
    newestCursor: slice.length ? { createdAt: slice[slice.length - 1]!.createdAt, id: slice[slice.length - 1]!.id } : null,
  }
}

function defaultFixture() {
  const n = ++seq
  fx = {
    convId: `conv-${n}`,
    providerId: `prov-${n}`,
    modelId: `model-${n}`,
    searchId: `search-${n}`,
  }
  const provider = makeProvider()
  const model = makeModel()
  const conversation = makeConversation()
  ipc = {
    providers: [provider],
    modelsByProvider: { [provider.id]: [model] },
    conversations: [conversation],
    preferences: makePrefs(),
    searchProviders: [makeSearchProvider()],
    projects: [],
    messagesByConv: { [conversation.id]: [] },
    sourcesByMessage: {},
    proposalsByConv: {},
    tasksByConv: {},
    capabilitiesByModel: { [model.id]: makeCapabilities() },
    capabilitiesError: null,
    toolAvailability: makeToolAvailability(),
    toolAvailabilityError: null,
    handlers: {},
    calls: [],
    pageSize: 100,
    aroundPage: null,
    createdConversation: null,
  }
}

function installIpc() {
  const w = window as unknown as {
    __TAURI_INTERNALS__?: unknown
    __TAURI_EVENT_PLUGIN_INTERNALS__?: unknown
  }
  let callbackSeq = 0
  w.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
      ipc.calls.push({ cmd, args })
      const custom = ipc.handlers[cmd]
      if (custom) return custom(args)
      switch (cmd) {
        case 'provider_list':
          return structuredClone(ipc.providers)
        case 'model_list':
          return structuredClone(ipc.modelsByProvider[String(args.providerId)] ?? [])
        case 'conversation_list':
          return structuredClone(ipc.conversations)
        case 'conversation_create': {
          if (ipc.createdConversation) return structuredClone(ipc.createdConversation)
          return structuredClone(
            makeConversation({
              id: `created-${seq}`,
              title: String(args.title ?? '新会话'),
              projectId: (args.projectId as string | null) ?? null,
            }),
          )
        }
        case 'conversation_configure': {
          const conv = ipc.conversations.find((c) => c.id === args.conversationId)
          const updated = conv
            ? {
                ...conv,
                systemPromptMode: args.systemPromptMode as Conversation['systemPromptMode'],
                systemPromptOverride: (args.systemPromptOverride as string | null) ?? null,
              }
            : makeConversation({ id: String(args.conversationId) })
          return structuredClone(updated)
        }
        case 'conversation_rename': {
          const conv = ipc.conversations.find((c) => c.id === args.id)
          return structuredClone(conv ? { ...conv, title: String(args.title) } : makeConversation({ id: String(args.id) }))
        }
        case 'conversation_set_web_search_enabled': {
          const conv = ipc.conversations.find((c) => c.id === args.conversationId)
          return structuredClone(
            conv
              ? { ...conv, webSearchEnabled: Boolean(args.enabled) }
              : makeConversation({ id: String(args.conversationId), webSearchEnabled: Boolean(args.enabled) }),
          )
        }
        case 'conversation_set_archived': {
          const conv = ipc.conversations.find((c) => c.id === args.conversationId)
          return structuredClone(
            conv
              ? { ...conv, archived: Boolean(args.archived), archivedAt: args.archived ? 123 : null }
              : makeConversation({ id: String(args.conversationId), archived: Boolean(args.archived) }),
          )
        }
        case 'runtime_preferences_get':
          return structuredClone(ipc.preferences)
        case 'runtime_preferences_update':
          return structuredClone({ ...ipc.preferences, ...(args.patch as object) })
        case 'agent_tool_list':
          return []
        case 'search_provider_list':
          return structuredClone(ipc.searchProviders)
        case 'fetch_overview_get':
          return null
        case 'style_pack_list':
          return []
        case 'project_list':
          return structuredClone(ipc.projects)
        case 'message_list_page': {
          const cid = String(args.conversationId)
          return structuredClone(
            servePage(
              ipc.messagesByConv[cid] ?? [],
              args.before as { createdAt: number; id: string } | null,
              args.after as { createdAt: number; id: string } | null,
              Number(args.limit ?? ipc.pageSize),
            ),
          )
        }
        case 'message_list_around':
          if (ipc.aroundPage) return structuredClone(ipc.aroundPage)
          return emptyPage()
        case 'sources_for_messages': {
          const out: Record<string, SourceBindingView[]> = {}
          for (const id of (args.messageIds as string[]) ?? []) {
            if (ipc.sourcesByMessage[id]) out[id] = ipc.sourcesByMessage[id]!
          }
          return structuredClone(out)
        }
        case 'sources_for_message':
          return structuredClone(ipc.sourcesByMessage[String(args.messageId)] ?? [])
        case 'memory_proposal_list':
          return structuredClone(ipc.proposalsByConv[String(args.conversationId)] ?? [])
        case 'memory_proposal_confirm':
        case 'memory_proposal_reject':
          return null
        case 'task_progress_list':
          return structuredClone(ipc.tasksByConv[String(args.conversationId)] ?? [])
        case 'task_progress_cancel': {
          const list = ipc.tasksByConv[String(args.conversationId)] ?? []
          const task = list.find((t) => t.id === args.taskId)
          if (!task) throw { kind: 'notFound', message: 'task not found' }
          return structuredClone({ ...task, status: 'cancelled' })
        }
        case 'task_progress_prepare_resume': {
          const list = ipc.tasksByConv[String(args.conversationId)] ?? []
          const task = list.find((t) => t.id === args.taskId)
          if (!task) throw { kind: 'notFound', message: 'task not found' }
          return structuredClone({ task, resumePrompt: '请继续任务' })
        }
        case 'task_progress_dismiss':
          return null
        case 'model_capabilities': {
          if (ipc.capabilitiesError) throw ipc.capabilitiesError
          const caps = ipc.capabilitiesByModel[String(args.modelId)] ?? makeCapabilities()
          return structuredClone(caps)
        }
        case 'chat_tool_availability': {
          if (ipc.toolAvailabilityError) throw ipc.toolAvailabilityError
          return structuredClone(ipc.toolAvailability)
        }
        case 'chat_send': {
          const result = {
            requestId: `req-${seq}`,
            userMessageId: `real-user-${seq}`,
            assistantMessageId: `real-assistant-${seq}`,
          }
          const channel = args.onEvent as { onmessage?: (event: ChatEvent) => void } | undefined
          setTimeout(() => {
            channel?.onmessage?.({ type: 'delta', text: 'streamed reply' })
            channel?.onmessage?.({ type: 'done' })
          }, 0)
          return result
        }
        case 'chat_cancel':
        case 'chat_approve_tool':
          return null
        case 'plugin:event|listen':
          return 1
        case 'plugin:event|unlisten':
          return null
        case 'attachment_cancel_parse':
          return true
        default:
          throw { kind: 'internal', message: `unhandled command ${cmd}` }
      }
    },
    transformCallback: () => {
      callbackSeq += 1
      return callbackSeq
    },
    unregisterCallback: () => {},
  }
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: () => {},
  }
}

function uninstallIpc() {
  const w = window as unknown as {
    __TAURI_INTERNALS__?: unknown
    __TAURI_EVENT_PLUGIN_INTERNALS__?: unknown
  }
  delete w.__TAURI_INTERNALS__
  delete w.__TAURI_EVENT_PLUGIN_INTERNALS__
}

async function seedStore() {
  await loadProviders()
  await loadRuntimePreferences()
  await refreshProjects()
  await loadConversations()
}

beforeEach(() => {
  defaultFixture()
  installIpc()
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve, 0))
  uninstallIpc()
  Date.now = originalDateNow
  globalThis.localStorage = realLocalStorage
  window.matchMedia = originalMatchMedia
  window.setTimeout = originalWindowSetTimeout
  globalThis.requestAnimationFrame = originalRaf
  globalThis.cancelAnimationFrame = originalCancelRaf
  globalThis.ResizeObserver = originalResizeObserver
  closeSettings()
  setPendingArtifactTarget(null)
  setToolApprovalPolicy('ask')
})

function makeSourceSnapshot(overrides: Partial<SourceSnapshot> = {}): SourceSnapshot {
  return {
    id: 'snap-1',
    kind: 'web',
    title: 'Example Source',
    safeUrl: 'https://example.com',
    canonicalUrl: null,
    domain: 'example.com',
    retrievedAt: 1,
    publishedAt: null,
    providerId: null,
    providerDisplayName: null,
    providerKind: null,
    batchId: null,
    runId: null,
    queryText: null,
    snippet: 'source snippet',
    snippetBasis: 'searchSnippet',
    supportsFacts: true,
    assetId: null,
    assetSha256: null,
    assetName: null,
    locator: null,
    warnings: [],
    duplicateOfSourceId: null,
    republicationOfSourceId: null,
    createdAt: 1,
    ...overrides,
  }
}

function makeSource(overrides: Partial<SourceBindingView> = {}): SourceBindingView {
  return {
    bindingId: `bind-${seq}`,
    localLabel: 'A1',
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: makeSourceSnapshot(),
    ...overrides,
  }
}

function makeMessage(overrides: Partial<import('@/lib/contract').Message> = {}): import('@/lib/contract').Message {
  return {
    id: `msg-${++seq}`,
    conversationId: fx.convId,
    role: 'assistant',
    content: '',
    reasoningContent: null,
    status: 'done',
    modelId: fx.modelId,
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    attachments: [],
    createdAt: seq,
    ...overrides,
  }
}

function makeTask(overrides: Partial<ConversationTask> = {}): ConversationTask {
  return {
    id: `task-${seq}`,
    conversationId: fx.convId,
    title: '计划任务',
    status: 'running',
    requestId: null,
    assistantMessageId: null,
    completedCount: 1,
    totalCount: 2,
    steps: [
      {
        id: 'step-1',
        seq: 1,
        title: '收集信息',
        status: 'completed',
        detail: null,
        toolCallId: null,
        sideEffectCommitted: false,
        updatedAt: 1,
      },
      {
        id: 'step-2',
        seq: 2,
        title: '整理输出',
        status: 'running',
        detail: '进行中',
        toolCallId: null,
        sideEffectCommitted: false,
        updatedAt: 1,
      },
    ],
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeRun(overrides: Partial<ResearchRun> = {}): ResearchRun {
  return {
    id: 'run-1',
    conversationId: fx.convId,
    requestId: null,
    goal: '研究目标',
    subquestions: ['子问题 1'],
    expectedOutput: null,
    mode: 'research',
    allowedProviderId: null,
    allowedProviderName: null,
    allowedProviderKind: null,
    allowedProviderRevision: null,
    stage: 'awaitingConfirm',
    budgetLimit: 4,
    budgetUsed: 1,
    turnCap: 2,
    currentTurn: 1,
    reconfirmRequired: false,
    errorKind: null,
    errorMessage: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function throwingStorage(options: { failGet?: boolean; failSet?: boolean; failRemove?: boolean } = {}) {
  const map = new Map<string, string>()
  return {
    map,
    storage: {
      get length() {
        return map.size
      },
      clear: () => map.clear(),
      getItem: (key: string) => {
        if (options.failGet) throw new Error('getItem failed')
        return map.get(key) ?? null
      },
      setItem: (key: string, value: string) => {
        if (options.failSet) throw new Error('setItem failed')
        map.set(key, value)
      },
      removeItem: (key: string) => {
        if (options.failRemove) throw new Error('removeItem failed')
        map.delete(key)
      },
      key: (index: number) => [...map.keys()][index] ?? null,
    } as Storage,
  }
}

describe('ChatPane main rendering', () => {
  it('renders empty conversation, persists thinking selection and handles stale option fallback', async () => {
    const user = userEvent.setup()
    await seedStore()
    const view = render(<ChatPane />)
    expect(screen.getByText('有什么可以帮你？')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '制作一周学习计划' }))
    expect((screen.getByLabelText('消息输入框') as HTMLTextAreaElement).value).toBe('请帮我制作一份一周学习计划，生成可编辑的 Markdown 作品。')
    expect(getState().drafts[fx.convId]?.text).toBe('请帮我制作一份一周学习计划，生成可编辑的 Markdown 作品。')
    const modelTrigger = screen.getByRole('combobox', { name: '选择模型' })
    expect(modelTrigger.textContent).toContain('GPT-4o')
    await waitFor(() =>
      expect(screen.getByRole('combobox', { name: '思考等级' })).toBeTruthy(),
    )
    const thinkingTrigger = screen.getByRole('combobox', { name: '思考等级' })
    await user.click(thinkingTrigger)
    await user.click(screen.getByRole('option', { name: '高' }))
    expect(localStorage.getItem(`muse-thinking:${fx.convId}:${fx.modelId}`)).toBe('think-high')
    await user.click(screen.getByRole('combobox', { name: '思考等级' }))
    await user.click(screen.getByRole('option', { name: '默认' }))
    expect(localStorage.getItem(`muse-thinking:${fx.convId}:${fx.modelId}`)).toBeNull()
    view.unmount()

    localStorage.setItem(`muse-thinking:${fx.convId}:${fx.modelId}`, 'ghost-option')
    const fallbackView = render(<ChatPane />)
    await waitFor(() =>
      expect(screen.getByText('上次选择的思考档位当前不可用，已切回默认。')).toBeTruthy(),
    )
    expect(localStorage.getItem(`muse-thinking:${fx.convId}:${fx.modelId}`)).toBeNull()
    await user.click(screen.getByRole('button', { name: '关闭' }))
    await waitFor(() => expect(screen.queryByText('上次选择的思考档位当前不可用，已切回默认。')).toBeNull())
    fallbackView.unmount()

    // Storage failures are swallowed: getItem throw, setItem throw, removeItem throw on fallback.
    const store = throwingStorage({ failGet: true, failSet: true })
    store.storage.getItem = () => {
      throw new Error('getItem failed')
    }
    store.storage.setItem = () => {
      throw new Error('setItem failed')
    }
    globalThis.localStorage = store.storage
    const failingGet = render(<ChatPane />)
    await waitFor(() => expect(screen.getByRole('combobox', { name: '思考等级' })).toBeTruthy())
    await user.click(screen.getByRole('combobox', { name: '思考等级' }))
    await user.click(screen.getByRole('option', { name: '高' }))
    await waitFor(() => expect(screen.getByRole('combobox', { name: '思考等级' }).textContent).toContain('高'))
    failingGet.unmount()

    const store2 = throwingStorage({ failRemove: true })
    store2.storage.setItem = () => {}
    store2.storage.getItem = (key: string) =>
      key === `muse-thinking:${fx.convId}:${fx.modelId}` ? 'ghost-option' : null
    store2.storage.removeItem = () => {
      throw new Error('removeItem failed')
    }
    globalThis.localStorage = store2.storage
    const failingRemove = render(<ChatPane />)
    await waitFor(() =>
      expect(screen.getByText('上次选择的思考档位当前不可用，已切回默认。')).toBeTruthy(),
    )
    failingRemove.unmount()
    globalThis.localStorage = realLocalStorage
  })

  it('handles capability and tool availability failures without crashing', async () => {
    ipc.capabilitiesError = { kind: 'internal', message: 'caps down' }
    ipc.toolAvailabilityError = { kind: 'internal', message: 'availability down' }
    await seedStore()
    render(<ChatPane />)
    await waitFor(() => {
      expect(ipc.calls.some((c) => c.cmd === 'model_capabilities')).toBe(true)
      expect(ipc.calls.some((c) => c.cmd === 'chat_tool_availability')).toBe(true)
    })
    expect(screen.getByRole('combobox', { name: '选择模型' })).toBeTruthy()
    expect(screen.queryByRole('combobox', { name: '思考等级' })).toBeNull()
  })

  it('renders messages with sources, attachments, task card and workspace actions', async () => {
    const user = userEvent.setup()
    const onOpenSources = mock((_: SourceBindingView[], __?: string | null) => {})
    const onOpenWorkspace = mock(() => {})
    const source = makeSource()
    const userMsg = makeMessage({
      id: 'user-1',
      role: 'user',
      content: 'User prompt',
      attachments: [
        {
          assetId: 'asset-1',
          originalName: 'doc.pdf',
          kind: 'pdf',
          mime: 'application/pdf',
          sizeBytes: 10,
          localLabel: 'F1',
          slice: null,
          selectedForSend: true,
        },
      ],
      sources: [
        {
          id: 'S1',
          title: 'Attached source',
          url: 'https://example.com',
          snippet: 'attached snippet',
          publishedAt: null,
          retrievedAt: 1,
          providerId: fx.searchId,
          providerName: 'Exa',
          query: 'q',
        } satisfies AttachedSearchSource,
      ],
    })
    const assistantMsg = makeMessage({
      id: 'assistant-1',
      content: 'Answer with [A1] citation',
      blocks: [
        { type: 'thinking', text: 'thinking text' },
        { type: 'toolCall', callId: 'call-1' },
        { type: 'text', text: 'Answer with [A1] citation' },
      ],
      toolCalls: [
        {
          callId: 'call-1',
          toolName: 'artifact.create',
          status: 'completed',
          summary: '已创建报告',
          sideEffectCommitted: true,
          outcomeUncertain: false,
          artifactId: 'art-1',
          artifactVersionId: 'v1',
          artifactTitle: '分析报告',
          artifactType: 'markdown',
          artifactOperation: 'create',
        },
      ],
      usage: { inputTokens: 100, outputTokens: 40, reasoningTokens: 5, durationMs: 1200, tps: 30 },
    })
    ipc.messagesByConv[fx.convId] = [userMsg, assistantMsg]
    ipc.sourcesByMessage[assistantMsg.id] = [source]
    const task = makeTask()
    ipc.tasksByConv[fx.convId] = [task]
    ipc.handlers.task_progress_cancel = (args) => ({
      ...task,
      status: 'cancelled',
    })
    await seedStore()
    const view = render(
      <ChatPane
        onOpenSources={onOpenSources}
        onOpenWorkspace={onOpenWorkspace}
        highlightMessageId={assistantMsg.id}
        focusRequestSeq={2}
      />,
    )
    await waitFor(() => expect(screen.getByText('User prompt')).toBeTruthy())
    expect(view.container.textContent).toContain('Answer with')
    expect(view.container.textContent).toContain('分析报告')
    expect(view.container.textContent).toContain('已创建报告')
    await user.click(screen.getByRole('button', { name: '分析报告 Markdown 文档 · 查看作品' }))
    expect(onOpenWorkspace).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('button', { name: 'A1 · Example Source (example.com)' }))
    expect(onOpenSources).toHaveBeenCalledWith([source], 'A1')
    await user.click(screen.getByRole('button', { name: '1 条来源' }))
    expect(onOpenSources).toHaveBeenCalledWith([source], null)

    // User message sources toggle + attached source expansion.
    await user.click(screen.getByRole('button', { name: /已附带 1 条检索来源/ }))
    expect(screen.getByText(/\[S1\] Attached source/)).toBeTruthy()
    expect(screen.getByText(/\[F1\] doc\.pdf/)).toBeTruthy()

    // Task progress card actions.
    const taskRegion = screen.getByRole('region', { name: '任务进度：计划任务' })
    await user.click(within(taskRegion).getByRole('button', { name: '取消' }))
    expect(ipc.calls.some((c) => c.cmd === 'task_progress_cancel' && c.args.taskId === task.id)).toBe(true)
  })

  it('renders memory proposals, research progress widget and handles their actions', async () => {
    const user = userEvent.setup()
    const proposal = {
      id: 'prop-1',
      conversationId: fx.convId,
      messageId: 'assistant-1',
      category: 'preference' as MemoryCategory,
      proposedContent: '记住我偏好简洁',
      existingMemoryId: null,
      existingContent: null,
      status: 'pending' as const,
      createdAt: 1,
      resolvedAt: null,
    }
    ipc.proposalsByConv[fx.convId] = [proposal]
    ipc.proposalsByConv[fx.convId]!.push({
      ...proposal,
      id: 'prop-2',
      proposedContent: '另一条建议',
    })
    await seedStore()
    setResearchProgress(fx.convId, {
      runId: 'run-1',
      batchId: null,
      stage: 'awaitingConfirm',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '研究目标',
    })
    ipc.handlers.research_run_confirm = () => makeRun({ stage: 'searching' })
    ipc.handlers.research_run_execute = (args) => {
      const ch = args.onEvent as { onmessage?: (event: ChatEvent) => void } | undefined
      ch?.onmessage?.({
        type: 'researchProgress',
        runId: 'run-1',
        batchId: null,
        stage: 'searching',
        budgetUsed: 2,
        budgetLimit: 4,
        reconfirmRequired: false,
        message: '检索中',
      })
      ch?.onmessage?.({
        type: 'sourcesUpdated',
        messageId: 'assistant-1',
        sources: [makeSource()],
      })
      return { run: makeRun({ stage: 'completed', budgetUsed: 2 }), batches: [], sources: [] }
    }
    ipc.handlers.research_run_get = () => ({
      run: makeRun({ stage: 'completed', budgetUsed: 2 }),
      batches: [],
      sources: [],
    })
    ipc.handlers.research_run_update_budget = (args) => makeRun({ budgetLimit: Number(args.budgetLimit) })
    ipc.handlers.research_run_cancel = () => makeRun({ stage: 'cancelled' })
    ipc.handlers.research_run_reject = () => makeRun({ stage: 'rejected' })

    const view = render(<ChatPane />)
    await waitFor(() => expect(screen.getAllByRole('region', { name: '记忆保存提议' })).toHaveLength(2))
    const proposals = screen.getAllByRole('region', { name: '记忆保存提议' })
    await user.click(within(proposals[0]!).getByRole('button', { name: /确认保存/ }))
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'memory_proposal_confirm')).toBe(true))
    await waitFor(() => expect(screen.getAllByRole('region', { name: '记忆保存提议' })).toHaveLength(1))
    const remaining = screen.getByRole('region', { name: '记忆保存提议' })
    await user.click(within(remaining).getByRole('button', { name: '拒绝' }))
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'memory_proposal_reject')).toBe(true))

    const widget = screen.getByRole('region', { name: '研究进度与预算' })
    expect(widget).toBeTruthy()
    await user.click(within(widget).getByRole('button', { name: '上调预算至 6 次' }))
    expect(ipc.calls.some((c) => c.cmd === 'research_run_update_budget')).toBe(true)
    await user.click(within(widget).getByRole('button', { name: '开始本阶段' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'research_run_execute')).toBe(true),
    )
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'research_run_get')).toBe(true))
    view.unmount()
  })

  it('shows archived banner and instruction gate with recovery actions', async () => {
    const user = userEvent.setup()
    ipc.conversations = [
      makeConversation({
        archived: true,
        archivedAt: 5,
        projectId: 'proj-1',
        systemPromptMode: 'append',
        systemPromptOverride: '会话指令内容',
      }),
    ]
    ipc.projects = [
      {
        project: {
          id: 'proj-1',
          name: '项目甲',
          description: '',
          icon: 'folder',
          archived: false,
          currentInstructionRevisionId: 'rev-1',
          currentInstructionRevision: 1,
          styleOverride: null,
          createdAt: 1,
          updatedAt: 1,
        },
        conversationCount: 1,
        artifactCount: 0,
        assetCount: 0,
      },
    ]
    ipc.preferences = makePrefs({ globalInstructions: '全局指令内容' })
    ipc.capabilitiesByModel[fx.modelId] = makeCapabilities({ systemInstruction: 'unknown' })
    ipc.handlers.conversation_set_archived = (args) => ({
      ...ipc.conversations[0]!,
      archived: Boolean(args.archived),
      archivedAt: null,
    })
    await loadProviders()
    await loadRuntimePreferences()
    await refreshProjects()
    await loadConversations()
    selectConversation(fx.convId)
    await act(async () => {
      await Promise.resolve()
    })
    const view = render(<ChatPane />)
    await waitFor(() =>
      expect(screen.getByText(/当前为已归档会话，直接发送消息将自动取消归档/)).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '取消归档' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'conversation_set_archived' && c.args.archived === false)).toBe(true),
    )

    await waitFor(() =>
      expect(screen.getByText(/当前模型未验证系统指令能力/)).toBeTruthy(),
    )
    const gate = screen.getByText(/当前模型未验证系统指令能力/).closest('[role="alert"]') as HTMLElement
    expect(gate.textContent).toContain('全局指令、项目「项目甲」指令、会话指令')
    await user.click(within(gate).getByRole('button', { name: '打开模型设置' }))
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('models')
    await waitFor(() =>
      expect(screen.getByText(/当前模型未验证系统指令能力/)).toBeTruthy(),
    )
    const freshGate = screen.getByText(/当前模型未验证系统指令能力/).closest('[role="alert"]') as HTMLElement
    await user.click(within(freshGate).getByRole('button', { name: '清空本会话指令' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'conversation_configure' && c.args.systemPromptMode === 'empty')).toBe(
        true,
      ),
    )
    view.unmount()
  })

  it('shows message and source load error banners with retry and dismiss actions', async () => {
    const user = userEvent.setup()
    ipc.handlers.message_list_page = () => Promise.reject({ kind: 'internal', message: 'history down' })
    await seedStore()
    const view = render(<ChatPane />)
    await waitFor(() =>
      expect(screen.getByText(/加载历史消息或附件失败：history down/)).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '关闭' }))
    await waitFor(() =>
      expect(screen.queryByText(/加载历史消息或附件失败/)).toBeNull(),
    )
    view.unmount()

    // Retry path succeeds and clears the error.
    const conv2 = makeConversation({ id: 'conv-retry' })
    ipc.conversations = [conv2]
    fx.convId = conv2.id
    let failOnce = true
    ipc.handlers.message_list_page = (args) => {
      if (failOnce) {
        failOnce = false
        return Promise.reject({ kind: 'internal', message: 'history down' })
      }
      return {
        messages: [makeMessage({ id: 'retry-msg', conversationId: conv2.id, content: 'Loaded after retry' })],
        hasOlder: false,
        hasNewer: false,
        oldestCursor: null,
        newestCursor: null,
      }
    }
    await seedStore()
    const retryView = render(<ChatPane />)
    await waitFor(() =>
      expect(screen.getByText(/加载历史消息或附件失败：history down/)).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '重试' }))
    await waitFor(() => expect(screen.getByText('Loaded after retry')).toBeTruthy())
    expect(screen.queryByText(/加载历史消息或附件失败/)).toBeNull()
    retryView.unmount()

    // Source load error path.
    const conv3 = makeConversation({ id: 'conv-sources' })
    fx.convId = conv3.id
    ipc.conversations = [conv3]
    ipc.messagesByConv = {
      [conv3.id]: [makeMessage({ id: 'cite-msg', conversationId: conv3.id, content: 'Cited [A1]' })],
    }
    ipc.handlers.message_list_page = () =>
      servePage(ipc.messagesByConv[conv3.id] ?? [], null, null, 100)
    ipc.handlers.sources_for_messages = () =>
      Promise.reject({ kind: 'internal', message: 'sources down' })
    await seedStore()
    const sourceView = render(<ChatPane />)
    await waitFor(() =>
      expect(screen.getByText(/部分引用来源加载失败：sources down/)).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '重试加载来源' }))
    expect(ipc.calls.filter((c) => c.cmd === 'sources_for_messages').length).toBeGreaterThan(1)
    await user.click(screen.getByRole('button', { name: '关闭' }))
    await waitFor(() =>
      expect(screen.queryByText(/部分引用来源加载失败/)).toBeNull(),
    )
    sourceView.unmount()
  })

  it('handles web search toggle notices for missing provider, missing key and draft sessions', async () => {
    const user = userEvent.setup()
    ipc.searchProviders = []
    ipc.preferences = makePrefs({ defaultSearchProviderId: null })
    await seedStore()
    const view = render(<ChatPane />)
    const toggle = await screen.findByRole('button', { name: /联网搜索已开启/ })
    await user.click(toggle)
    await waitFor(() => expect(screen.getByRole('button', { name: /联网搜索已关闭/ })).toBeTruthy())
    expect(ipc.calls.some((c) => c.cmd === 'conversation_set_web_search_enabled')).toBe(true)
    await user.click(screen.getByRole('button', { name: /联网搜索已关闭/ }))
    await waitFor(() =>
      expect(screen.getByText('尚未选择默认联网搜索服务商，配置后即可生效。')).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '前往配置' }))
    expect(getState().settingsTarget).toBe('tools:web-search')
    await waitFor(() =>
      expect(screen.queryByText('尚未选择默认联网搜索服务商，配置后即可生效。')).toBeNull(),
    )
    await user.click(screen.getByRole('button', { name: /联网搜索已开启/ }))
    await waitFor(() => expect(screen.getByRole('button', { name: /联网搜索已关闭/ })).toBeTruthy())
    await user.click(screen.getByRole('button', { name: /联网搜索已关闭/ }))
    await waitFor(() =>
      expect(screen.getByText('尚未选择默认联网搜索服务商，配置后即可生效。')).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '知道了' }))
    await waitFor(() =>
      expect(screen.queryByText('尚未选择默认联网搜索服务商，配置后即可生效。')).toBeNull(),
    )
    view.unmount()

    // Missing API key notice.
    ipc.searchProviders = [makeSearchProvider({ hasKey: false })]
    ipc.preferences = makePrefs({ defaultSearchProviderId: fx.searchId })
    ipc.conversations = [makeConversation({ id: 'conv-key', webSearchEnabled: false })]
    fx.convId = 'conv-key'
    ipc.proposalsByConv = {}
    await seedStore()
    const keyView = render(<ChatPane />)
    const offButton = await screen.findByRole('button', { name: /联网搜索已关闭/ })
    await user.click(offButton)
    await waitFor(() =>
      expect(screen.getByText('「Exa」缺少 API Key，配置密钥后即可生效。')).toBeTruthy(),
    )
    keyView.unmount()

    // Draft mode without an active conversation updates the draft flag instead.
    ipc.conversations = []
    ipc.preferences = makePrefs({ defaultSearchProviderId: fx.searchId })
    ipc.searchProviders = [makeSearchProvider({ hasKey: true })]
    await seedStore()
    selectModel(fx.modelId)
    const draftView = render(<ChatPane />)
    const draftOn = await screen.findByRole('button', { name: /联网搜索已开启/ })
    await user.click(draftOn)
    await waitFor(() => expect(getState().drafts['__new__']?.webSearchEnabled).toBe(false))
    draftView.unmount()
  })

  it('renders no-model states for empty and non-empty conversations', async () => {
    const user = userEvent.setup()
    ipc.providers = []
    ipc.modelsByProvider = {}
    ipc.preferences = makePrefs({ defaultModelId: null })
    ipc.conversations = [makeConversation({ preferredModelId: null })]
    ipc.messagesByConv = { [fx.convId]: [] }
    await seedStore()
    const emptyView = render(<ChatPane />)
    expect(await screen.findByText('还没有可用模型')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /添加模型/ }))
    expect(getState().settingsTarget).toBe('models:add')
    emptyView.unmount()

    ipc.conversations = [makeConversation({ id: 'conv-nomodel', preferredModelId: null })]
    ipc.messagesByConv = {
      'conv-nomodel': [makeMessage({ id: 'nomodel-msg', conversationId: 'conv-nomodel', role: 'user', content: 'Existing message' })],
    }
    await seedStore()
    expect(getState().activeId).toBe('conv-nomodel')
    const msgView = render(<ChatPane />)
    expect(await screen.findByText('Existing message')).toBeTruthy()
    const addBtn = screen.getByRole('button', { name: '添加模型' })
    await user.click(addBtn)
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('models:add')
    msgView.unmount()
  })

  it('surfaces task action errors and supports successful resume', async () => {
    const user = userEvent.setup()
    const task = makeTask({ id: 'task-actions', status: 'running' })
    ipc.tasksByConv[fx.convId] = [task]
    await seedStore()
    const view = render(<ChatPane />)
    const region = await screen.findByRole('region', { name: '任务进度：计划任务' })

    ipc.handlers.task_progress_cancel = () =>
      Promise.reject({ kind: 'internal', message: 'cancel failed' })
    await user.click(within(region).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.getByText('cancel failed')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Resume failure path.
    ipc.tasksByConv[fx.convId] = [makeTask({ id: 'task-int', status: 'interrupted', title: '中断任务' })]
    await act(async () => {
      await loadConversationTasks(fx.convId)
    })
    ipc.handlers.task_progress_prepare_resume = () =>
      Promise.reject({ kind: 'internal', message: 'resume failed' })
    const interruptedRegion = screen.getByRole('region', { name: '任务进度：中断任务' })
    await user.click(within(interruptedRegion).getByRole('button', { name: '继续任务' }))
    await waitFor(() => expect(screen.getByText('resume failed')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Resume success path triggers chat send.
    ipc.handlers.task_progress_prepare_resume = (args) => ({
      task: makeTask({ id: String(args.taskId), status: 'running', title: '恢复任务' }),
      resumePrompt: '请继续任务',
    })
    let resumedSendArgs: Record<string, unknown> | null = null
    ipc.handlers.chat_send = (args) => {
      resumedSendArgs = args
      return Promise.reject({ kind: 'internal', message: 'stop send' })
    }
    await act(async () => {
      await loadConversationTasks(fx.convId)
    })
    const resumeRegion = screen.getByRole('region', { name: '任务进度：中断任务' })
    await user.click(within(resumeRegion).getByRole('button', { name: '继续任务' }))
    await waitFor(() => expect(resumedSendArgs).toBeTruthy())
    expect(resumedSendArgs).toMatchObject({ content: '请继续任务' })

    // Dismiss failure path.
    ipc.tasksByConv[fx.convId] = [makeTask({ id: 'task-fail', status: 'failed', title: '失败任务' })]
    await act(async () => {
      await loadConversationTasks(fx.convId)
    })
    ipc.handlers.task_progress_dismiss = () =>
      Promise.reject({ kind: 'internal', message: 'dismiss failed' })
    const failRegion = screen.getByRole('region', { name: '任务进度：失败任务' })
    await user.click(within(failRegion).getByRole('button', { name: '关闭' }))
    await waitFor(() => expect(screen.getByText('dismiss failed')).toBeTruthy())
    view.unmount()
  })

  it('surfaces memory proposal action failures', async () => {
    const user = userEvent.setup()
    const proposal = {
      id: 'prop-fail',
      conversationId: fx.convId,
      messageId: 'assistant-1',
      category: 'preference' as MemoryCategory,
      proposedContent: '记住偏好',
      existingMemoryId: null,
      existingContent: null,
      status: 'pending' as const,
      createdAt: 1,
      resolvedAt: null,
    }
    ipc.proposalsByConv[fx.convId] = [proposal]
    ipc.handlers.memory_proposal_confirm = () =>
      Promise.reject({ kind: 'internal', message: 'save proposal failed' })
    ipc.handlers.memory_proposal_reject = () =>
      Promise.reject({ kind: 'internal', message: 'reject proposal failed' })
    await seedStore()
    const view = render(<ChatPane />)
    const region = await screen.findByRole('region', { name: '记忆保存提议' })
    await user.click(within(region).getByRole('button', { name: /确认保存/ }))
    await waitFor(() => expect(screen.getByText('save proposal failed')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))
    await user.click(within(region).getByRole('button', { name: '拒绝' }))
    await waitFor(() => expect(screen.getByText('reject proposal failed')).toBeTruthy())
    view.unmount()
  })

  it('sends messages, tracks live streaming state, cancels generation and handles send failure', async () => {
    const user = userEvent.setup()
    await seedStore()
    const target = {
      conversationId: fx.convId,
      artifactId: 'art-9',
      versionId: 'v9',
      artifactTitle: '报告',
      artifactType: 'markdown' as const,
      target: { kind: 'wholeDocument' as const },
      originalHash: 'h',
      originalFragment: 'frag',
    }
    setPendingArtifactTarget(target)
    const view = render(<ChatPane />)
    const textarea = screen.getByRole('textbox', { name: '消息输入框' })
    await user.type(textarea, 'Hello streaming world')
    expect(screen.getByText('修改目标：报告')).toBeTruthy()

    let sendArgs: Record<string, unknown> | null = null
    let channel: { onmessage?: (event: ChatEvent) => void } | null = null
    let resolveSend: ((value: unknown) => void) | null = null
    ipc.handlers.chat_send = (args) => {
      sendArgs = args
      channel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return new Promise((resolve) => {
        resolveSend = resolve
      })
    }
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(sendArgs).toBeTruthy())
    expect(sendArgs).toMatchObject({
      conversationId: fx.convId,
      modelId: fx.modelId,
      content: 'Hello streaming world',
      editTarget: target,
    })
    // Resolve the backend call so the store adopts the real ids and shows streaming UI.
    await act(async () => {
      resolveSend?.({
        requestId: 'req-live',
        userMessageId: 'real-user-live',
        assistantMessageId: 'real-assistant-live',
      })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '停止生成' })).toBeTruthy())
    await waitFor(() => expect(getState().pendingArtifactTarget).toBeNull())

    // Emit deltas to produce streaming content, then a fake time jump yields a live TPS readout.
    const baseNow = Date.now()
    await act(async () => {
      channel?.onmessage?.({ type: 'delta', text: 'stream reply' })
    })
    await waitFor(() => expect(view.container.textContent).toContain('stream reply'))

    // Emit a running search tool + reasoning delta for active indicators.
    await act(async () => {
      channel?.onmessage?.({
        type: 'toolStatus',
        callId: 'search-call',
        toolName: 'web.search',
        toolDisplayName: null,
        status: 'running',
        summary: '搜索中',
        sideEffectCommitted: false,
        outcomeUncertain: false,
        artifactId: null,
        artifactVersionId: null,
        artifactTitle: null,
        artifactType: null,
        artifactOperation: null,
        computeResult: null,
      } as never)
    })
    Date.now = () => baseNow + 2000
    try {
      await act(async () => {
        channel?.onmessage?.({ type: 'delta', text: ' more' })
      })
      await waitFor(() => expect(view.container.querySelector('.muse-searching')).toBeTruthy())
      await waitFor(() => expect(screen.getByLabelText(/当前生成速率/)).toBeTruthy())
      expect(screen.getByLabelText(/当前生成速率/).textContent).toContain('~')
      await act(async () => {
        channel?.onmessage?.({ type: 'reasoningDelta', text: 'thinking while live' })
      })
      await waitFor(() => expect(view.container.textContent).toContain('thinking while live'))
      expect(screen.getByText('正在思考')).toBeTruthy()
    } finally {
      Date.now = () => baseNow
    }

    // Stop generation invokes chat_cancel with the adopted request id.
    await user.click(screen.getByRole('button', { name: '停止生成' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_cancel' && c.args.requestId === 'req-live')).toBe(true),
    )
    await act(async () => {
      channel?.onmessage?.({ type: 'done' })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByRole('button', { name: '停止生成' })).toBeNull())
    view.unmount()

    // Send failure preserves draft and shows an error banner with dismiss.
    const failure = render(<ChatPane />)
    ipc.handlers.chat_send = () => Promise.reject({ kind: 'internal', message: 'send failed' })
    const failureTextarea = screen.getByRole('textbox', { name: '消息输入框' })
    await user.type(failureTextarea, 'Will fail')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByText('消息未能提交，草稿、已选来源与附件已保留。')).toBeTruthy())
    expect(getState().drafts[fx.convId]?.text).toBe('Will fail')
    await user.click(screen.getByRole('button', { name: '知道了' }))
    await waitFor(() => expect(screen.queryByText('消息未能提交，草稿、已选来源与附件已保留。')).toBeNull())
    failure.unmount()
  })


  it('retries errored and cancelled assistant messages from timeline controls', async () => {
    const user = userEvent.setup()
    const userMsg = makeMessage({ id: 'retry-user', role: 'user', content: 'Ask', createdAt: 10 })
    const errorMsg = makeMessage({
      id: 'retry-asst',
      status: 'error',
      error: { kind: 'provider', message: 'provider failed' },
      content: '',
      createdAt: 11,
    })
    ipc.messagesByConv[fx.convId] = [userMsg, errorMsg]
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText(/模型服务出错：provider failed/)).toBeTruthy()
    let retryArgs: Record<string, unknown> | null = null
    let retryChannel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.chat_retry = (args) => {
      retryArgs = args
      retryChannel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return { requestId: 'req-retry', userMessageId: 'retry-user', assistantMessageId: 'retry-asst' }
    }
    await user.click(screen.getByRole('button', { name: '重试' }))
    await waitFor(() => expect(retryArgs).toBeTruthy())
    expect(retryArgs).toMatchObject({
      assistantMessageId: 'retry-asst',
      modelId: fx.modelId,
      toolApprovalPolicy: 'ask',
      webSearchEnabled: true,
    })
    await act(async () => {
      retryChannel?.onmessage?.({ type: 'delta', text: 'retried reply' })
      retryChannel?.onmessage?.({ type: 'done' })
      await Promise.resolve()
    })
    view.unmount()

    ipc.messagesByConv[fx.convId] = [
      userMsg,
      makeMessage({ id: 'cancel-asst', status: 'cancelled', content: 'partial answer', createdAt: 12 }),
    ]
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    let regenChannel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.chat_retry = (args) => {
      retryArgs = args
      regenChannel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return { requestId: 'req-regen', userMessageId: 'retry-user', assistantMessageId: 'cancel-asst' }
    }
    const cancelledView = render(<ChatPane />)
    expect(await screen.findByText('已停止生成')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /重新生成/ }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_retry' && c.args.assistantMessageId === 'cancel-asst')).toBe(true),
    )
    await act(async () => {
      regenChannel?.onmessage?.({ type: 'delta', text: 'regenerated' })
      regenChannel?.onmessage?.({ type: 'done' })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByRole('button', { name: '停止生成' })).toBeNull())
    cancelledView.unmount()
  })

  it('edits and resends with confirmation, direct submit, escape/cancel and errors', async () => {
    const user = userEvent.setup()
    const committedCall = {
      callId: 'edit-art-call',
      toolName: 'artifact.create',
      status: 'completed' as const,
      summary: '已创建',
      sideEffectCommitted: true,
      outcomeUncertain: false,
      artifactId: 'art-old',
      artifactVersionId: 'v-old',
      artifactTitle: '旧报告',
      artifactType: 'markdown' as const,
      artifactOperation: 'create',
    }
    const u1 = makeMessage({ id: 'edit-u1', role: 'user', content: 'Original prompt', createdAt: 100 })
    const a1 = makeMessage({
      id: 'edit-a1',
      content: 'Old reply',
      createdAt: 101,
      toolCalls: [committedCall],
      usage: { inputTokens: 10, outputTokens: 5 },
    })
    const u2 = makeMessage({ id: 'edit-u2', role: 'user', content: 'Later prompt', createdAt: 102 })
    const a2 = makeMessage({ id: 'edit-a2', content: 'Later reply', createdAt: 103 })
    ipc.messagesByConv[fx.convId] = [u1, a1, u2, a2]
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('Original prompt')).toBeTruthy()

    await user.click(screen.getAllByRole('button', { name: '编辑并重新发送' })[0]!)
    const textarea = screen.getByRole('textbox', { name: '编辑用户消息' }) as HTMLTextAreaElement
    expect(textarea.value).toBe('Original prompt')
    await user.clear(textarea)
    await user.type(textarea, 'Edited prompt')
    expect(screen.getByText(/重新发送将清除其后的 3 条记录/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '重新发送' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('编辑并重新发送此消息？')).toBeTruthy()
    expect(within(dialog).getByText(/将更新本条消息内容，清除其后的 3 条对话记录/)).toBeTruthy()
    expect(within(dialog).getByText(/右侧工作区中已生成的作品/).textContent).toContain('《旧报告》')
    // Cancel first.
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
    expect(screen.getByRole('textbox', { name: '编辑用户消息' })).toBeTruthy()

    let editArgs: Record<string, unknown> | null = null
    let editChannel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.chat_edit_resend = (args) => {
      editArgs = args
      editChannel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return { requestId: 'req-edit', userMessageId: 'edit-u1', assistantMessageId: 'edit-a1-new' }
    }
    await user.click(screen.getByRole('button', { name: '重新发送' }))
    const dialog2 = await screen.findByRole('alertdialog')
    await user.click(within(dialog2).getByRole('button', { name: '确认重新发送' }))
    await waitFor(() => expect(editArgs).toBeTruthy())
    expect(editArgs).toMatchObject({
      conversationId: fx.convId,
      userMessageId: 'edit-u1',
      content: 'Edited prompt',
      modelId: fx.modelId,
      toolApprovalPolicy: 'ask',
      webSearchEnabled: true,
    })
    await act(async () => {
      editChannel?.onmessage?.({ type: 'delta', text: 'edited reply' })
      editChannel?.onmessage?.({ type: 'done' })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByRole('textbox', { name: '编辑用户消息' })).toBeNull())
    view.unmount()

    // Direct edit flow (single following reply) submits without confirmation dialog, with deferred pending state.
    ipc.messagesByConv[fx.convId] = [
      makeMessage({ id: 'direct-u1', role: 'user', content: 'Direct prompt', createdAt: 200 }),
      makeMessage({ id: 'direct-a1', content: 'Direct reply', createdAt: 201 }),
    ]
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    let resolveEdit: ((value: unknown) => void) | null = null
    let directChannel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.chat_edit_resend = (args) => {
      editArgs = args
      directChannel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return new Promise((resolve) => {
        resolveEdit = resolve
      })
    }
    const directView = render(<ChatPane />)
    expect(await screen.findByText('Direct prompt')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '编辑并重新发送' }))
    const directTextarea = screen.getByRole('textbox', { name: '编辑用户消息' })
    fireEvent.change(directTextarea, { target: { value: 'Direct edited' } })
    fireEvent.keyDown(directTextarea, { key: 'Enter', ctrlKey: true })
    await waitFor(() => expect(editArgs).toMatchObject({ content: 'Direct edited' }))
    expect(screen.queryByRole('alertdialog')).toBeNull()
    expect(screen.getByRole('button', { name: '发送中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      resolveEdit?.({ requestId: 'req-d', userMessageId: 'direct-u1', assistantMessageId: 'direct-a1' })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByRole('textbox', { name: '编辑用户消息' })).toBeNull())
    await act(async () => {
      directChannel?.onmessage?.({ type: 'delta', text: 'direct reply streamed' })
      directChannel?.onmessage?.({ type: 'done' })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByRole('button', { name: '停止生成' })).toBeNull())
    directView.unmount()

    // Edit error path and escape/cancel controls.
    ipc.messagesByConv[fx.convId] = [
      makeMessage({ id: 'err-u1', role: 'user', content: 'Err prompt', createdAt: 300 }),
      makeMessage({ id: 'err-a1', content: 'Err reply', createdAt: 301 }),
    ]
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    ipc.handlers.chat_edit_resend = () => Promise.reject({ kind: 'internal', message: 'edit failed' })
    const errView = render(<ChatPane />)
    expect(await screen.findByText('Err prompt')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '编辑并重新发送' }))
    const errTextarea = screen.getByRole('textbox', { name: '编辑用户消息' })
    fireEvent.change(errTextarea, { target: { value: 'Err edited' } })
    await user.click(screen.getByRole('button', { name: '重新发送' }))
    expect(await screen.findByRole('alert')).toBeTruthy()
    expect(screen.getByRole('alert').textContent).toBe('edit failed')
    fireEvent.keyDown(screen.getByRole('textbox', { name: '编辑用户消息' }), { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('textbox', { name: '编辑用户消息' })).toBeNull())
    await user.click(screen.getByRole('button', { name: '编辑并重新发送' }))
    await user.click(screen.getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('textbox', { name: '编辑用户消息' })).toBeNull())
    errView.unmount()
  })

  it('rolls back messages with confirmation, restores draft/sources/attachments/target and clears editing', async () => {
    const user = userEvent.setup()
    const committedCall = {
      callId: 'rb-art-call',
      toolName: 'artifact.create',
      status: 'completed' as const,
      summary: '已创建',
      sideEffectCommitted: true,
      outcomeUncertain: false,
      artifactId: 'art-rb',
      artifactVersionId: 'v-rb',
      artifactTitle: '回退报告',
      artifactType: 'markdown' as const,
      artifactOperation: 'create',
    }
    const u0 = makeMessage({ id: 'rb-u0', role: 'user', content: 'First prompt', createdAt: 400 })
    const a0 = makeMessage({ id: 'rb-a0', content: 'First reply', createdAt: 401, toolCalls: [committedCall] })
    const u1 = makeMessage({ id: 'rb-u1', role: 'user', content: 'Second prompt', createdAt: 402 })
    const a1 = makeMessage({ id: 'rb-a1', content: 'Second reply', createdAt: 403 })
    ipc.messagesByConv[fx.convId] = [u0, a0, u1, a1]
    await seedStore()
    const asset = (id: string, originalName: string, kind: AssetRecord['kind'], parseStatus: AssetRecord['parseStatus'], parseError: string | null = null): AssetRecord => ({
      id,
      sha256: 'b'.repeat(64),
      originalName,
      kind,
      mime: kind === 'image' ? 'image/png' : 'application/pdf',
      sizeBytes: 100,
      parseStatus,
      parseError,
      meta: null,
      refCount: 1,
      confirmed: true,
      createdAt: 1,
      updatedAt: 1,
    })
    const restoredSource = makeSource({ localLabel: 'F9' })
    const restoredTarget = {
      conversationId: fx.convId,
      artifactId: 'art-restored',
      versionId: 'v-restored',
      artifactTitle: '恢复目标',
      artifactType: 'markdown' as const,
      target: { kind: 'wholeDocument' as const },
      originalHash: 'h',
      originalFragment: 'frag',
    }
    ipc.handlers.chat_rollback = () => ({
      conversationId: fx.convId,
      removedMessageIds: ['rb-u0', 'rb-a0', 'rb-u1', 'rb-a1'],
      restoredContent: 'Restored prompt text',
      restoredSources: [restoredSource],
      restoredAttachments: [
        { asset: asset('rest-img', 'rest.png', 'image', 'parsed'), slice: { includeAsImage: true }, selectedForSend: true },
        { asset: asset('rest-img2', 'rest2.png', 'image', 'parsed'), slice: null, selectedForSend: false },
        { asset: asset('rest-unsup', 'rest.docm', 'docx', 'unsupported', 'unsupported format'), slice: { lineStart: 1 }, selectedForSend: true },
        { asset: asset('rest-fail', 'rest.pdf', 'pdf', 'failed', 'parse failed'), slice: null, selectedForSend: false },
      ],
      restoredEditTarget: restoredTarget,
      cancelledProposalCount: 0,
    })
    ipc.handlers.attachment_preview = (args) => {
      if (args.assetId === 'rest-img2') return Promise.reject({ kind: 'internal', message: 'preview failed' })
      return {
        asset: asset('rest-img', 'rest.png', 'image', 'parsed'),
        textPreview: null,
        pageCount: null,
        sheetNames: [],
        rowCount: null,
        colCount: null,
        width: 10,
        height: 20,
        imageDataUrl: 'data:image/png;base64,QQ==',
        warnings: ['preview warning'],
      }
    }
    const view = render(<ChatPane />)
    expect(await screen.findByText('First prompt')).toBeTruthy()
    // Start editing a later user so rollback removes it and clears edit state.
    await user.click(screen.getAllByRole('button', { name: '编辑并重新发送' })[1]!)
    expect(screen.getByRole('textbox', { name: '编辑用户消息' })).toBeTruthy()
    // Type unsent draft so rollback confirmation notes draft replacement.
    const composer = screen.getByRole('textbox', { name: '消息输入框' })
    await user.type(composer, 'unsent draft')
    await user.click(screen.getAllByRole('button', { name: '回退到此消息前' })[0]!)
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('回退到此消息前？')).toBeTruthy()
    expect(within(dialog).getByText(/将移除本条消息及之后的 3 条记录/)).toBeTruthy()
    expect(within(dialog).getByText(/右侧工作区中已生成的作品/).textContent).toContain('《回退报告》')
    expect(within(dialog).getByText('当前输入框中未发送的草稿内容将被替换。')).toBeTruthy()
    await user.click(within(dialog).getByRole('button', { name: '确认回退' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_rollback' && c.args.userMessageId === 'rb-u0')).toBe(true),
    )
    await waitFor(() => expect(getState().drafts[fx.convId]?.text).toBe('Restored prompt text'))
    expect(getState().drafts[fx.convId]?.sources).toEqual([restoredSource])
    expect(getState().pendingArtifactTarget).toEqual(restoredTarget)
    await waitFor(() => expect(screen.queryByRole('textbox', { name: '编辑用户消息' })).toBeNull())
    await waitFor(() => expect(screen.getByText('修改目标：恢复目标')).toBeTruthy())
    await waitFor(() => expect(screen.getByText('rest.png')).toBeTruthy())
    expect(screen.getByText('rest2.png')).toBeTruthy()
    expect(screen.getByText('需转图片或解密')).toBeTruthy()
    expect(screen.getByText('parse failed')).toBeTruthy()
    await waitFor(() => expect(view.container.querySelector('img[alt="rest.png"]')).toBeTruthy())
    view.unmount()

    // Direct rollback with no following messages and scoped target cleanup.
    ipc.messagesByConv[fx.convId] = [makeMessage({ id: 'solo-u', role: 'user', content: 'Solo', createdAt: 500 })]
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    const scopedTarget = {
      conversationId: fx.convId,
      artifactId: 'art-scope',
      versionId: 'v-scope',
      artifactTitle: '作用域目标',
      artifactType: 'markdown' as const,
      target: { kind: 'wholeDocument' as const },
      originalHash: 'h',
      originalFragment: 'frag',
    }
    setPendingArtifactTarget(scopedTarget)
    ipc.handlers.chat_rollback = () => ({
      conversationId: fx.convId,
      removedMessageIds: ['solo-u'],
      restoredContent: 'Solo restored',
      restoredSources: [],
      restoredAttachments: [],
      restoredEditTarget: null,
      cancelledProposalCount: 0,
    })
    const soloView = render(<ChatPane />)
    expect(await screen.findByText('Solo')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '回退到此消息前' }))
    const soloDialog = await screen.findByRole('alertdialog')
    await user.click(within(soloDialog).getByRole('button', { name: '确认回退' }))
    await waitFor(() => expect(getState().pendingArtifactTarget).toBeNull())
    expect(getState().drafts[fx.convId]?.text).toBe('Solo restored')
    soloView.unmount()

    // Generic rollback description when there is nothing after the message but a draft exists -> confirm dialog.
    ipc.messagesByConv[fx.convId] = [makeMessage({ id: 'solo-u2', role: 'user', content: 'Solo 2', createdAt: 600 })]
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    ipc.handlers.chat_rollback = () => Promise.reject({ kind: 'internal', message: 'rollback failed' })
    const genericView = render(<ChatPane />)
    expect(await screen.findByText('Solo 2')).toBeTruthy()
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), 'draft replace')
    await user.click(screen.getByRole('button', { name: '回退到此消息前' }))
    const genericDialog = await screen.findByRole('alertdialog')
    expect(within(genericDialog).getByText('将把本条消息内容放回下方输入框（不会自动发送）。')).toBeTruthy()
    expect(within(genericDialog).queryByText(/右侧工作区中已生成的作品/)).toBeNull()
    await user.click(within(genericDialog).getByRole('button', { name: '确认回退' }))
    await waitFor(() => expect(screen.getByText('rollback failed')).toBeTruthy())
    expect(screen.getByText('回退')).toBeTruthy()
    genericView.unmount()
  })

  it('starts and executes research runs from the tool menu and progress card, including failures', async () => {
    const user = userEvent.setup()
    await seedStore()
    const view = render(<ChatPane />)
    const trigger = await screen.findByRole('button', { name: '创作工具与专题研究' })
    // Empty draft -> validation error.
    await user.click(trigger)
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    await waitFor(() =>
      expect(screen.getByText('请先在输入框填写研究主题或问题，再点击「专题研究」。')).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '知道了' }))

    const createRun = makeRun({ id: 'run-create', stage: 'awaitingConfirm' })
    ipc.handlers.research_run_create = (args) => {
      return { ...createRun, goal: String(args.goal) }
    }
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '研究主题')
    await user.click(trigger)
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'research_run_create' && c.args.goal === '研究主题')).toBe(true),
    )
    await waitFor(() => expect(screen.getByRole('region', { name: '研究进度与预算' })).toBeTruthy())

    // Execute on confirm with progress/source events and draft clearing when goal matches.
    let execArgs: Record<string, unknown> | null = null
    let execChannel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.research_run_execute = (args) => {
      execArgs = args
      execChannel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return new Promise((resolve) => {
        setTimeout(() => {
          execChannel?.onmessage?.({
            type: 'researchProgress',
            runId: 'run-create',
            batchId: null,
            stage: 'searching',
            budgetUsed: 2,
            budgetLimit: 4,
            reconfirmRequired: false,
            message: '研究主题',
          })
          execChannel?.onmessage?.({
            type: 'sourcesUpdated',
            messageId: 'research-msg',
            sources: [makeSource({ localLabel: 'R1' })],
          })
          resolve({ run: { ...createRun, stage: 'completed', budgetUsed: 2 }, batches: [], sources: [] })
        }, 5)
      })
    }
    ipc.handlers.research_run_confirm = () => ({ ...createRun, stage: 'searching' })
    ipc.handlers.research_run_get = () => ({
      run: { ...createRun, goal: '研究主题', stage: 'completed', budgetUsed: 2 },
      batches: [],
      sources: [],
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '开始本阶段' })).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '开始本阶段' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'research_run_execute' && c.args.runId === 'run-create')).toBe(true),
    )
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'research_run_get')).toBe(true))
    expect(getState().messageSources['research-msg']?.[0]?.localLabel).toBe('R1')
    expect(getState().drafts[fx.convId]?.text).toBe('')
    await waitFor(() =>
      expect(screen.getByRole('region', { name: '研究进度与预算' }).textContent).toContain('已完成'),
    )

    // Reject / cancel / resume / update budget and error callbacks.
    setResearchProgress(fx.convId, {
      runId: 'run-2',
      batchId: null,
      stage: 'awaitingConfirm',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '另一个目标',
    })
    ipc.handlers.research_run_reject = () => ({ ...createRun, id: 'run-2', stage: 'rejected' })
    ipc.handlers.research_run_cancel = () => ({ ...createRun, id: 'run-2b', stage: 'cancelled' })
    await user.click(await screen.findByRole('button', { name: '拒绝' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'research_run_reject' && c.args.runId === 'run-2')).toBe(true),
    )
    setResearchProgress(fx.convId, {
      runId: 'run-2b',
      batchId: null,
      stage: 'awaitingConfirm',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '取消目标',
    })
    await user.click(await screen.findByRole('button', { name: '取消任务' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'research_run_cancel' && c.args.runId === 'run-2b')).toBe(true),
    )

    setResearchProgress(fx.convId, {
      runId: 'run-3',
      batchId: null,
      stage: 'searching',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: true,
      message: '恢复目标',
    })
    ipc.handlers.research_run_resume_confirm = () => ({ ...createRun, id: 'run-3', stage: 'draft' })
    ipc.handlers.research_run_update_budget = () => ({ ...createRun, id: 'run-3', budgetLimit: 6 })
    await user.click(await screen.findByRole('button', { name: '重新确认继续' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'research_run_resume_confirm' && c.args.runId === 'run-3')).toBe(true),
    )
    await user.click(await screen.findByRole('button', { name: '上调预算至 6 次' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'research_run_update_budget' && c.args.runId === 'run-3')).toBe(true),
    )

    // Error callbacks for each widget action.
    setResearchProgress(fx.convId, {
      runId: 'run-err',
      batchId: null,
      stage: 'awaitingConfirm',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: true,
      message: '错误目标',
    })
    ipc.handlers.research_run_confirm = () => Promise.reject({ kind: 'internal', message: 'confirm failed' })
    ipc.handlers.research_run_resume_confirm = () => Promise.reject({ kind: 'internal', message: 'resume failed' })
    ipc.handlers.research_run_update_budget = () => Promise.reject({ kind: 'internal', message: 'budget failed' })
    ipc.handlers.research_run_cancel = () => Promise.reject({ kind: 'internal', message: 'cancel failed' })
    ipc.handlers.research_run_reject = () => Promise.reject({ kind: 'internal', message: 'reject failed' })
    await user.click(await screen.findByRole('button', { name: '重新确认继续' }))
    await waitFor(() => expect(screen.getByText('resume failed')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))
    await user.click(await screen.findByRole('button', { name: '上调预算至 6 次' }))
    await waitFor(() => expect(screen.getByText('budget failed')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))
    await user.click(await screen.findByRole('button', { name: '取消任务' }))
    await waitFor(() => expect(screen.getByText('cancel failed')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))
    await user.click(await screen.findByRole('button', { name: '拒绝' }))
    await waitFor(() => expect(screen.getByText('reject failed')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))
    // Confirm failure path (non-reconfirm).
    setResearchProgress(fx.convId, {
      runId: 'run-err2',
      batchId: null,
      stage: 'awaitingConfirm',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '错误目标2',
    })
    await user.click(await screen.findByRole('button', { name: '开始本阶段' }))
    await waitFor(() => expect(screen.getByText('confirm failed')).toBeTruthy())
    view.unmount()

    // Start research with no active conversation errors.
    ipc.conversations = []
    await seedStore()
    selectModel(fx.modelId)
    const draftView = render(<ChatPane />)
    await user.click(await screen.findByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    await waitFor(() =>
      expect(screen.getByText('请先打开或创建一个会话后再发起专题研究。')).toBeTruthy(),
    )
    draftView.unmount()

    // Create failure + execute failure refresh catch.
    ipc.conversations = [makeConversation({ id: 'conv-research-err', title: 'Research err' })]
    fx.convId = 'conv-research-err'
    await seedStore()
    ipc.handlers.research_run_create = () => Promise.reject({ kind: 'internal', message: 'create failed' })
    const createErrView = render(<ChatPane />)
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '主题')
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    await waitFor(() => expect(screen.getByText('create failed')).toBeTruthy())
    createErrView.unmount()

    const runFixture = makeRun({ id: 'run-exec-err', stage: 'searching' })
    ipc.handlers.research_run_create = () => runFixture
    const runErrView = render(<ChatPane />)
    await waitFor(() => expect(screen.getByRole('button', { name: '创作工具与专题研究' })).toBeTruthy())
    ipc.handlers.research_run_confirm = () => ({ ...runFixture, stage: 'searching' })
    ipc.handlers.research_run_execute = () => Promise.reject({ kind: 'internal', message: 'exec failed' })
    ipc.handlers.research_run_get = () => Promise.reject({ kind: 'internal', message: 'detail failed' })
    setResearchProgress(fx.convId, {
      runId: 'run-exec-err',
      batchId: null,
      stage: 'draft',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '执行错误',
    })
    await user.click(await screen.findByRole('button', { name: '提交确认' }))
    await waitFor(() => expect(screen.getByText('exec failed')).toBeTruthy())
    runErrView.unmount()
  })


  it('handles attachment drop imports, notices, previews, send previews, selection and removal', async () => {
    const user = userEvent.setup()
    await seedStore()
    const view = render(<ChatPane />)
    const dropzone = view.container.firstElementChild as HTMLElement

    // Batch error (too many files).
    const tooMany = Array.from({ length: 11 }, (_, i) => fakeUpload(`many${i}.txt`, 5, 'text/plain'))
    fireDrop(dropzone, tooMany)
    await waitFor(() => expect(screen.getByText(/单次最多添加 10 个附件/)).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))
    await waitFor(() => expect(screen.queryByText(/单次最多添加 10 个附件/)).toBeNull())

    // Client-side rejected files only.
    fireDrop(dropzone, [fakeUpload('bad.exe', 5, 'application/octet-stream')])
    await waitFor(() => expect(screen.getByText(/bad\.exe：不支持的文件格式/)).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '知道了' }))

    const assetRecord = (
      id: string,
      originalName: string,
      kind: AssetRecord['kind'],
      parseStatus: AssetRecord['parseStatus'],
      parseError: string | null = null,
      mime = 'application/octet-stream',
    ): AssetRecord => ({
      id,
      sha256: 'c'.repeat(64),
      originalName,
      kind,
      mime,
      sizeBytes: 5,
      parseStatus,
      parseError,
      meta: null,
      refCount: 1,
      confirmed: true,
      createdAt: 1,
      updatedAt: 1,
    })
    const img1 = assetRecord('asset-img', 'pic.png', 'image', 'parsed', null, 'image/png')
    const img2 = assetRecord('asset-img2', 'second.webp', 'image', 'parsed', null, 'image/webp')
    const pdf = assetRecord('asset-pdf', 'doc.pdf', 'pdf', 'parsed', null, 'application/pdf')
    const unsupported = assetRecord('asset-unsup', 'book.xlsx', 'xlsx', 'unsupported', '需转换', 'application/vnd.ms-excel')
    const failed = assetRecord('asset-fail', 'bad.pdf', 'pdf', 'failed', '解析失败', 'application/pdf')

    let importArgs: Record<string, unknown> | null = null
    ipc.handlers.attachment_import_bytes = (args) => {
      importArgs = args
      return {
        assets: [img1, img2, pdf, unsupported, failed],
        rejected: [{ name: 'missing.txt', reason: '后端拒绝' }],
      }
    }
    const previewFor = (asset: AssetRecord, dataUrl: string | null, extra: Record<string, unknown> = {}) => ({
      asset,
      textPreview: asset.kind === 'pdf' ? 'pdf preview text' : null,
      pageCount: asset.kind === 'pdf' ? 3 : null,
      sheetNames: [],
      rowCount: null,
      colCount: null,
      width: dataUrl ? 10 : null,
      height: dataUrl ? 20 : null,
      imageDataUrl: dataUrl,
      warnings: ['preview notice'],
      ...extra,
    })
    ipc.handlers.attachment_preview = (args) => {
      if (args.assetId === 'asset-img') return previewFor(img1, 'data:image/png;base64,QQ==')
      if (args.assetId === 'asset-img2') return Promise.reject({ kind: 'internal', message: 'preview fail' })
      if (args.assetId === 'asset-pdf') return previewFor(pdf, null)
      throw { kind: 'notFound', message: 'missing preview' }
    }
    const upload = [
      fakeUpload('pic.png', 5, 'image/png'),
      fakeUpload('second.webp', 5, 'image/webp'),
      fakeUpload('doc.pdf', 5, 'application/pdf'),
      fakeUpload('book.xlsx', 5, 'application/vnd.ms-excel'),
      fakeUpload('bad.pdf', 5, 'application/pdf'),
    ]
    fireDrop(dropzone, upload)
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'attachment_import_bytes')).toBe(true),
    )
    expect(importArgs).toMatchObject({ jobId: null })
    const encodedItems = (importArgs as { items?: Array<{ originalName: string; base64Data: string; confirmed: boolean }> }).items
    expect(encodedItems?.length).toBe(5)
    expect(encodedItems?.[0]).toMatchObject({ originalName: 'pic.png', confirmed: true })
    expect(encodedItems?.[0]?.base64Data.length).toBeGreaterThan(0)
    await waitFor(() => expect(screen.getByText('missing.txt：后端拒绝')).toBeTruthy())
    await waitFor(() => expect(view.container.querySelector('img[alt="pic.png"]')).toBeTruthy())
    expect(screen.getByText('second.webp')).toBeTruthy()
    expect(screen.getByText('doc.pdf')).toBeTruthy()
    expect(screen.getByText('book.xlsx')).toBeTruthy()
    expect(screen.getByText('bad.pdf')).toBeTruthy()
    // Error-status items show their parse error; unsupported items show the convert badge.
    expect(screen.getByText('解析失败')).toBeTruthy()
    expect(screen.getByText('需转图片或解密')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Dropping the same asset again does not duplicate the staged chip.
    ipc.handlers.attachment_import_bytes = () => ({ assets: [img1], rejected: [] })
    fireDrop(dropzone, [fakeUpload('pic.png', 5, 'image/png')])
    await waitFor(() =>
      expect(ipc.calls.filter((c) => c.cmd === 'attachment_import_bytes').length).toBe(2),
    )
    expect(screen.getAllByTitle('pic.png')).toHaveLength(1)

    // Toggling send on an item without a chosen slice opens its preview instead.
    const picChip = () => screen.getByTitle('pic.png').parentElement as HTMLElement
    const pdfChip = () => screen.getByTitle('doc.pdf').parentElement as HTMLElement
    await user.click(within(pdfChip()).getByRole('button', { name: '仅预览' }))
    const firstDialog = await screen.findByRole('dialog', { name: '附件预览：doc.pdf' })
    await user.click(within(firstDialog).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '附件预览：doc.pdf' })).toBeNull())

    // Opening preview for an item whose preview failed surfaces a notice.
    const secondChip = screen.getByTitle('second.webp').parentElement as HTMLElement
    await user.click(within(secondChip).getByRole('button', { name: '预览 second.webp（图片）' }))
    await waitFor(() => expect(screen.getByText('preview fail')).toBeTruthy())
    const failureDialog = await screen.findByRole('dialog', { name: '附件预览：second.webp' })
    await user.click(within(failureDialog).getByRole('button', { name: '关闭预览' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '附件预览：second.webp' })).toBeNull())
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Open pic.png preview (already cached), request send preview with failure then success, then apply.
    await user.click(within(picChip()).getByRole('button', { name: '预览 pic.png（图片）' }))
    const picDialog = await screen.findByRole('dialog', { name: '附件预览：pic.png' })
    expect(within(picDialog).getByText('10 × 20 px')).toBeTruthy()
    let buildArgs: Record<string, unknown> | null = null
    ipc.handlers.attachment_build_send_preview = (args) => {
      buildArgs = args
      return Promise.reject({ kind: 'internal', message: 'send preview failed' })
    }
    await user.click(within(picDialog).getByRole('button', { name: '查看发送内容' }))
    await waitFor(() => expect(screen.getByText('send preview failed')).toBeTruthy())
    expect(buildArgs).toMatchObject({
      target: {
        protocol: 'openai-chat',
        authMode: 'api-key',
        remoteModelId: 'gpt-4o',
        capabilityVision: 'supported',
      },
      budgetChars: null,
    })
    await user.click(screen.getByRole('button', { name: '知道了' }))
    ipc.handlers.attachment_build_send_preview = () => ({
      estimatedTokens: 50,
      budgetLimitTokens: 1000,
      totalBytes: 100,
      overBudget: false,
      blockedReason: null,
      slices: [{ text: 'slice content' }],
    })
    await user.click(within(picDialog).getByRole('button', { name: '查看发送内容' }))
    await waitFor(() => expect(within(picDialog).getByText('在预算内')).toBeTruthy())
    expect(within(picDialog).getByText('slice content')).toBeTruthy()
    await user.click(within(picDialog).getByRole('button', { name: '确定' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '附件预览：pic.png' })).toBeNull())
    await waitFor(() => expect(within(picChip()).getByRole('button', { name: '发送' })).toBeTruthy())
    expect(within(picChip()).getByText('完整图像')).toBeTruthy()
    await user.click(within(picChip()).getByRole('button', { name: '发送' }))
    expect(within(picChip()).getByRole('button', { name: '仅预览' })).toBeTruthy()
    await user.click(within(picChip()).getByRole('button', { name: '仅预览' }))
    expect(within(picChip()).getByRole('button', { name: '发送' })).toBeTruthy()

    // Open pdf preview, enable send, and apply default slice.
    await user.click(within(pdfChip()).getByRole('button', { name: '预览 doc.pdf（PDF 文档）' }))
    const pdfDialog = await screen.findByRole('dialog', { name: '附件预览：doc.pdf' })
    expect(within(pdfDialog).getByText('pdf preview text')).toBeTruthy()
    await user.click(within(pdfDialog).getByRole('switch'))
    await user.click(within(pdfDialog).getByRole('button', { name: '确定' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '附件预览：doc.pdf' })).toBeNull())
    await waitFor(() => expect(within(pdfChip()).getByRole('button', { name: '发送' })).toBeTruthy())
    expect(within(pdfChip()).getByText('第 1-3 页')).toBeTruthy()

    // Remove a staged item.
    await user.click(screen.getByRole('button', { name: '移除 bad.pdf' }))
    await waitFor(() => expect(screen.queryByText('bad.pdf')).toBeNull())

    // Sending includes explicitly selected slices and removes sent attachments after success.
    let sendArgs: Record<string, unknown> | null = null
    let sendChannel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.chat_send = (args) => {
      sendArgs = args
      sendChannel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return { requestId: 'req-att', userMessageId: 'att-user', assistantMessageId: 'att-assistant' }
    }
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), 'Attach this pdf')
    const composerSend = screen
      .getAllByRole('button', { name: '发送' })
      .find((button) => button.getAttribute('type') === 'submit')!
    await user.click(composerSend)
    await waitFor(() => expect(sendArgs).toBeTruthy())
    expect(sendArgs?.attachments).toEqual([
      { assetId: 'asset-img', slice: { includeAsImage: true } },
      { assetId: 'asset-pdf', slice: { pageStart: 1, pageEnd: 3 } },
    ])
    await waitFor(() => expect(screen.queryByTitle('pic.png')).toBeNull())
    await waitFor(() => expect(screen.queryByTitle('doc.pdf')).toBeNull())
    expect(screen.getByTitle('second.webp')).toBeTruthy()
    await act(async () => {
      sendChannel?.onmessage?.({ type: 'delta', text: 'att reply' })
      sendChannel?.onmessage?.({ type: 'done' })
      await Promise.resolve()
    })
    view.unmount()
  })

  it('surfaces attachment import errors', async () => {
    await seedStore()
    const view = render(<ChatPane />)
    const dropzone = view.container.firstElementChild as HTMLElement
    ipc.handlers.attachment_import_bytes = () =>
      Promise.reject({ kind: 'internal', message: 'import failed' })
    fireDrop(dropzone, [fakeUpload('note.txt', 5, 'text/plain')])
    await waitFor(() => expect(screen.getByText('import failed')).toBeTruthy())
    view.unmount()
  })

  it('rolls back a solo message directly, renders title-less artifact notices and handles missing model research', async () => {
    const user = userEvent.setup()
    ipc.messagesByConv[fx.convId] = [
      makeMessage({ id: 'solo-direct', role: 'user', content: 'Direct solo', createdAt: 700 }),
    ]
    const target = {
      conversationId: fx.convId,
      artifactId: 'art-scope',
      versionId: 'v-scope',
      artifactTitle: '作用域目标',
      artifactType: 'markdown' as const,
      target: { kind: 'wholeDocument' as const },
      originalHash: 'h',
      originalFragment: 'frag',
    }
    setPendingArtifactTarget(target)
    ipc.handlers.chat_rollback = () => ({
      conversationId: fx.convId,
      removedMessageIds: ['solo-direct'],
      restoredContent: 'Solo direct restored',
      restoredSources: [],
      restoredAttachments: [],
      restoredEditTarget: null,
      cancelledProposalCount: 0,
    })
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('Direct solo')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '回退到此消息前' }))
    expect(screen.queryByRole('alertdialog')).toBeNull()
    await waitFor(() => expect(getState().pendingArtifactTarget).toBeNull())
    expect(getState().drafts[fx.convId]?.text).toBe('Solo direct restored')
    view.unmount()

    // Title-less committed artifact write branch in rollback confirmation.
    ipc.messagesByConv[fx.convId] = [
      makeMessage({ id: 'tl-u', role: 'user', content: 'Titleless', createdAt: 710 }),
      makeMessage({
        id: 'tl-a',
        content: 'Reply',
        createdAt: 711,
        toolCalls: [
          {
            callId: 'tl-call',
            toolName: 'artifact.create',
            status: 'completed',
            summary: '已写入',
            sideEffectCommitted: true,
            outcomeUncertain: false,
            artifactId: 'art-tl',
            artifactVersionId: 'v-tl',
            artifactTitle: null,
            artifactType: 'markdown',
            artifactOperation: 'create',
          },
        ],
      }),
    ]
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    ipc.handlers.chat_rollback = () => Promise.reject({ kind: 'internal', message: 'rollback failed' })
    const tlView = render(<ChatPane />)
    expect(await screen.findByText('Titleless')).toBeTruthy()
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), 'draft')
    await user.click(screen.getByRole('button', { name: '回退到此消息前' }))
    const tlDialog = await screen.findByRole('alertdialog')
    expect(tlDialog.textContent).toContain('右侧工作区中已生成的作品与历史版本会保留')
    await user.click(within(tlDialog).getByRole('button', { name: '取消' }))
    tlView.unmount()

    // Research confirmation without a model reports an error.
    ipc.messagesByConv[fx.convId] = []
    ipc.conversations = [makeConversation({ preferredModelId: 'missing-model' })]
    ipc.providers = []
    ipc.modelsByProvider = {}
    await act(async () => {
      await loadConversations()
    })
    setResearchProgress(fx.convId, {
      runId: 'run-no-model',
      batchId: null,
      stage: 'awaitingConfirm',
      budgetUsed: 0,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '无模型研究',
    })
    ipc.handlers.research_run_confirm = () => makeRun({ id: 'run-no-model', stage: 'searching' })
    const noModelView = render(<ChatPane />)
    await user.click(await screen.findByRole('button', { name: '开始本阶段' }))
    await waitFor(() =>
      expect(screen.getByText('请先选择可用模型后再发起专题研究。')).toBeTruthy(),
    )
    noModelView.unmount()
  })

  it('updates temp search providers, removes attached sources and changes tool policy in the composer', async () => {
    const user = userEvent.setup()
    await seedStore()
    updateDraftTempSearchProvider(fx.convId, fx.searchId)
    const attached = makeAttachedSource('S1', 'https://example.com/s1', 'Attached')
    updateDraftSources(fx.convId, [attached])
    const view = render(<ChatPane />)
    expect(await screen.findByText('本次：Exa')).toBeTruthy()
    expect(screen.getByText('[S1] Attached')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '移除来源 Attached' }))
    await waitFor(() => expect(getState().drafts[fx.convId]?.sources).toEqual([]))
    updateDraftSources(fx.convId, [attached])
    const refreshed = await screen.findByText('[S1] Attached')
    expect(refreshed).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '恢复默认搜索服务' }))
    await waitFor(() => expect(getState().drafts[fx.convId]?.tempSearchProviderId).toBeNull())

    const policyTrigger = screen.getByRole('combobox', { name: '工具授权策略' })
    await user.click(policyTrigger)
    await user.click(screen.getByRole('option', { name: /自动允许/ }))
    await waitFor(() => expect(getState().toolApprovalPolicy).toBe('allow'))
    view.unmount()
  })

  it('groups multiple pending approvals on the same assistant message and clears them on done', async () => {
    const user = userEvent.setup()
    await seedStore()
    const view = render(<ChatPane />)
    let channel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.chat_send = (args) => {
      channel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return { requestId: 'req-appr', userMessageId: 'appr-user', assistantMessageId: 'appr-asst' }
    }
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), 'Need approvals')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '停止生成' })).toBeTruthy())
    await act(async () => {
      channel?.onmessage?.({
        type: 'toolApprovalRequired',
        requestId: 'req-appr',
        callId: 'call-a',
        approvalId: 'appr-a',
        toolName: 'web.fetch',
        permission: 'network',
        summary: 'fetch a',
        target: 'https://a.example',
        outboundFields: ['url'],
        parameterNames: ['url'],
        resultDestination: 'chat',
        headline: '审批一',
      })
      channel?.onmessage?.({
        type: 'toolApprovalRequired',
        requestId: 'req-appr',
        callId: 'call-b',
        approvalId: 'appr-b',
        toolName: 'web.fetch',
        permission: 'network',
        summary: 'fetch b',
        target: 'https://b.example',
        outboundFields: ['url'],
        parameterNames: ['url'],
        resultDestination: 'chat',
        headline: '审批二',
      })
    })
    await waitFor(() => expect(screen.getByRole('heading', { name: '审批一' })).toBeTruthy())
    expect(screen.getByRole('heading', { name: '审批二' })).toBeTruthy()
    await act(async () => {
      channel?.onmessage?.({ type: 'done' })
      await Promise.resolve()
    })
    view.unmount()
  })


  it('drives outer auto-scroll, resize recovery, wheel/scroll handling and older-page prepend anchoring', async () => {
    const user = userEvent.setup()
    let rafSeq = 0
    const rafMap = new Map<number, FrameRequestCallback>()
    const cancelledRaf: number[] = []
    let roCb: ResizeObserverCallback | null = null
    let roDisconnects = 0
    class FakeRO {
      constructor(cb: ResizeObserverCallback) {
        roCb = cb
      }
      observe() {}
      unobserve() {}
      disconnect() {
        roDisconnects += 1
      }
    }
    globalThis.ResizeObserver = FakeRO as unknown as typeof ResizeObserver
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafSeq += 1
      rafMap.set(rafSeq, cb)
      return rafSeq
    }) as typeof requestAnimationFrame
    window.requestAnimationFrame = globalThis.requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      cancelledRaf.push(id)
      rafMap.delete(id)
    }) as typeof cancelAnimationFrame
    window.cancelAnimationFrame = globalThis.cancelAnimationFrame
    window.matchMedia = ((query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList) as typeof window.matchMedia

    const baseUser = makeMessage({ id: 'l-u', role: 'user', content: 'Older base prompt', createdAt: 1 })
    const baseAsst = makeMessage({ id: 'l-a', content: 'Older base reply', createdAt: 2 })
    ipc.messagesByConv[fx.convId] = [baseUser, baseAsst]
    let pendingOlderResolve: ((page: unknown) => void) | null = null
    let olderRequests = 0
    ipc.handlers.message_list_page = (args) => {
      if (args.before) {
        olderRequests += 1
        return new Promise((resolve) => {
          pendingOlderResolve = resolve
        })
      }
      return {
        messages: structuredClone(ipc.messagesByConv[fx.convId]),
        hasOlder: true,
        hasNewer: false,
        oldestCursor: { createdAt: 1, id: 'l-u' },
        newestCursor: { createdAt: 2, id: 'l-a' },
      }
    }
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('Older base prompt')).toBeTruthy()
    const viewport = view.container.querySelector('.scroll-fade-top') as HTMLElement
    expect(screen.getByRole('button', { name: '加载更早消息' })).toBeTruthy()

    let clientHeight = 100
    let scrollHeight = 500
    let scrollTop = 0
    Object.defineProperty(viewport, 'clientHeight', { get: () => clientHeight, configurable: true })
    Object.defineProperty(viewport, 'scrollHeight', { get: () => scrollHeight, configurable: true })
    Object.defineProperty(viewport, 'scrollTop', {
      get: () => scrollTop,
      set: (v: number) => {
        scrollTop = v
      },
      configurable: true,
    })
    viewport.getBoundingClientRect = () =>
      ({ top: 0, bottom: clientHeight, left: 0, right: 200, width: 200, height: clientHeight, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect

    const runNextFrame = (ts = 1000) => {
      const entries = [...rafMap.entries()]
      expect(entries.length).toBeGreaterThan(0)
      const [id, cb] = entries[0]!
      rafMap.delete(id)
      act(() => {
        cb(ts)
      })
    }

    // Reload messages to run the layout effects with visible metrics (pins to bottom).
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    expect(scrollTop).toBe(400)
    expect(roCb).toBeTruthy()

    // Wheel detach shows the scroll button; zero-height click is ignored.
    scrollTop = 150
    fireEvent.wheel(viewport, { deltaY: -1 })
    const scrollBtn = await screen.findByRole('button', { name: '滚动到底部' })
    clientHeight = 0
    await user.click(scrollBtn)
    expect(rafMap.size).toBe(0)
    clientHeight = 100
    await user.click(scrollBtn)
    expect(rafMap.size).toBe(1)
    // Layout rerun while a scroll frame is pending hits the non-pin branch.
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    expect(rafMap.size).toBe(1)
    // Abort path: scroll jumps upward before the frame writes.
    scrollTop = 50
    runNextFrame(1000)
    expect(rafMap.size).toBe(0)
    expect(screen.queryByRole('button', { name: '滚动到底部' })).toBeTruthy()

    // Already-at-goal path.
    scrollTop = 400
    await user.click(screen.getByRole('button', { name: '滚动到底部' }))
    expect(rafMap.size).toBe(1)
    runNextFrame(1016)
    expect(rafMap.size).toBe(0)

    // Pending frame returns early if the viewport collapses to zero height.
    scrollTop = 150
    fireEvent.wheel(viewport, { deltaY: -1 })
    await user.click(await screen.findByRole('button', { name: '滚动到底部' }))
    expect(rafMap.size).toBe(1)
    clientHeight = 0
    runNextFrame(1024)
    expect(rafMap.size).toBe(0)
    clientHeight = 100

    // Normal smooth animation to the bottom covers easing frames.
    scrollTop = 150
    fireEvent.wheel(viewport, { deltaY: -1 })
    await user.click(await screen.findByRole('button', { name: '滚动到底部' }))
    expect(rafMap.size).toBe(1)
    let guard = 0
    while (rafMap.size > 0 && guard < 30) {
      runNextFrame(1032 + guard * 16)
      guard += 1
    }
    expect(rafMap.size).toBe(0)
    expect(scrollTop).toBe(400)

    // Programmatic scroll notification matches our last write.
    fireEvent.scroll(viewport)
    expect(scrollTop).toBe(400)

    // Downward wheel near the bottom re-attaches auto-follow.
    scrollTop = 400
    fireEvent.wheel(viewport, { deltaY: 1 })
    expect(screen.queryByRole('button', { name: '滚动到底部' })).toBeNull()

    // Scrollable descendant wheel is ignored by the outer handler.
    const nested = document.createElement('div')
    nested.style.overflowY = 'auto'
    Object.defineProperty(nested, 'scrollHeight', { value: 200, configurable: true })
    Object.defineProperty(nested, 'clientHeight', { value: 100, configurable: true })
    Object.defineProperty(nested, 'scrollTop', { value: 30, configurable: true })
    viewport.appendChild(nested)
    fireEvent.wheel(nested, { deltaY: -1 })
    nested.remove()

    // ResizeObserver: recovery from hidden state pins when sticking.
    clientHeight = 100
    const ro = roCb!
    act(() => {
      ro([] as never, {} as never)
    })
    expect(scrollTop).toBe(400)

    // Normal resize schedules one rAF; duplicate callback is ignored.
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    runNextFrame(1100)
    expect(rafMap.size).toBe(0)
    expect(scrollTop).toBe(400)

    // Non-stick resize rAF updates visibility indicator only.
    scrollTop = 150
    fireEvent.wheel(viewport, { deltaY: -1 })
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    runNextFrame(1116)
    expect(rafMap.size).toBe(0)

    // Hidden resize marks hidden and cancels a pending resize rAF.
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    clientHeight = 0
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(0)
    // Recovery with non-stick clamps to max scroll.
    clientHeight = 100
    scrollHeight = 300
    act(() => {
      ro([] as never, {} as never)
    })
    expect(scrollTop).toBe(200)
    scrollHeight = 500

    // Pending resize rAF + hidden layout marks hidden; next visible resize cancels the rAF.
    scrollTop = 150
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    clientHeight = 0
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    clientHeight = 100
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(0)
    // Resize rAF callback with zero client height returns early.
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    clientHeight = 0
    runNextFrame(1200)
    clientHeight = 100

    // Scroll upward from top triggers loadOlderMessages with pending state and prepend fallback.
    scrollTop = 50
    await act(async () => {
      fireEvent.scroll(viewport)
    })
    expect(olderRequests).toBe(1)
    expect(await screen.findByText('正在加载更早消息…')).toBeTruthy()
    await act(async () => {
      pendingOlderResolve?.({
        messages: [makeMessage({ id: 'older-1', role: 'user', content: 'Older one', createdAt: 0 })],
        hasOlder: false,
        hasNewer: false,
        oldestCursor: { createdAt: 0, id: 'older-1' },
        newestCursor: { createdAt: 2, id: 'l-a' },
      })
      await Promise.resolve()
    })
    expect(await screen.findByText('Older one')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /加载更早消息/ })).toBeNull()
    // Prepend fallback adjusted scrollTop back to saved previous position.
    expect(scrollTop).toBe(50)

    // Anchor-node adjustment branch when the first visible message is preserved across prepend.
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    scrollTop = 80
    const firstMessageNode = view.container.querySelector('[data-message-id="l-u"]') as HTMLElement
    firstMessageNode.getBoundingClientRect = () =>
      ({ top: 20, bottom: 30, left: 0, right: 100, width: 100, height: 10, x: 0, y: 20, toJSON: () => ({}) }) as DOMRect
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '加载更早消息' }))
    })
    expect(olderRequests).toBe(2)
    firstMessageNode.getBoundingClientRect = () =>
      ({ top: 50, bottom: 60, left: 0, right: 100, width: 100, height: 10, x: 0, y: 50, toJSON: () => ({}) }) as DOMRect
    await act(async () => {
      pendingOlderResolve?.({
        messages: [makeMessage({ id: 'older-2', role: 'user', content: 'Older two', createdAt: 0 })],
        hasOlder: false,
        hasNewer: false,
        oldestCursor: { createdAt: 0, id: 'older-2' },
        newestCursor: { createdAt: 2, id: 'l-a' },
      })
      await Promise.resolve()
    })
    expect(await screen.findByText('Older two')).toBeTruthy()
    expect(scrollTop).toBe(110)

    // Unmount while a resize rAF is pending cancels it and disconnects the observer.
    scrollTop = 150
    clientHeight = 100
    fireEvent.wheel(viewport, { deltaY: 1 })
    fireEvent.wheel(viewport, { deltaY: -1 })
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    const savedRo = ro
    view.unmount()
    expect(rafMap.size).toBe(0)
    expect(roDisconnects).toBeGreaterThan(0)
    // Calling the stale observer callback after unmount hits the null-element early return.
    savedRo([] as never, {} as never)
  })
})

  it('shows pagination controls for newer pages, handles loading state and scroll-to-latest', async () => {
    const user = userEvent.setup()
    const base = [
      makeMessage({ id: 'np-u', role: 'user', content: 'Base user', createdAt: 10 }),
      makeMessage({ id: 'np-a', content: 'Base reply', createdAt: 11 }),
    ]
    ipc.messagesByConv[fx.convId] = base
    let afterCalls = 0
    let pendingAfter: ((page: unknown) => void) | null = null
    let mode: 'immediate' | 'pending' | 'hasNewer' = 'hasNewer'
    let basePageCalls = 0
    ipc.handlers.message_list_page = (args) => {
      if (args.after) {
        afterCalls += 1
        if (mode === 'pending') {
          return new Promise((resolve) => {
            pendingAfter = resolve
          })
        }
        const hasNewer = mode === 'hasNewer'
        return {
          messages: [
            makeMessage({
              id: `np-new-${afterCalls}`,
              role: 'user',
              content: `Newer page ${afterCalls}`,
              createdAt: 20 + afterCalls,
            }),
          ],
          hasOlder: true,
          hasNewer,
          oldestCursor: { createdAt: 20 + afterCalls, id: `np-new-${afterCalls}` },
          newestCursor: { createdAt: 20 + afterCalls, id: `np-new-${afterCalls}` },
        }
      }
      basePageCalls += 1
      return {
        messages: structuredClone(base),
        hasOlder: false,
        hasNewer: false,
        oldestCursor: { createdAt: 10, id: 'np-u' },
        newestCursor: { createdAt: 11, id: 'np-a' },
      }
    }
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('Base user')).toBeTruthy()
    ipc.handlers.message_list_around = () => ({
      messages: structuredClone(base),
      hasOlder: false,
      hasNewer: true,
      oldestCursor: { createdAt: 10, id: 'np-u' },
      newestCursor: { createdAt: 11, id: 'np-a' },
    })
    await act(async () => {
      await jumpToMessage(fx.convId, 'missing-window')
    })
    await act(async () => {
      await loadNewerMessages(fx.convId)
    })
    // hasNewer row + floating scroll button render.
    expect(await screen.findByText('Newer page 1')).toBeTruthy()
    expect(screen.getByRole('button', { name: '加载更新消息' })).toBeTruthy()
    expect(screen.getAllByRole('button', { name: '回到最新消息' })).toHaveLength(2)

    // Scrolling near the bottom with hasNewer triggers handleLoadNewer and shows loading label.
    const viewport = document.querySelector('.scroll-fade-top') as HTMLElement
    Object.defineProperty(viewport, 'clientHeight', { value: 100, writable: true, configurable: true })
    Object.defineProperty(viewport, 'scrollHeight', { value: 300, writable: true, configurable: true })
    Object.defineProperty(viewport, 'scrollTop', { value: 100, writable: true, configurable: true })
    mode = 'pending'
    fireEvent.scroll(viewport)
    expect(await screen.findByText('正在加载更新消息…')).toBeTruthy()
    expect((screen.getByText('正在加载更新消息…').closest('button') as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      pendingAfter?.({
        messages: [makeMessage({ id: 'np-new-2', role: 'user', content: 'Newer page 2', createdAt: 25 })],
        hasOlder: true,
        hasNewer: false,
        oldestCursor: { createdAt: 25, id: 'np-new-2' },
        newestCursor: { createdAt: 25, id: 'np-new-2' },
      })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByText('正在加载更新消息…')).toBeNull())
    expect(screen.getByText('Newer page 2')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '加载更新消息' })).toBeNull()

    // Re-enter hasNewer state then use "回到最新消息" to reload latest tail.
    mode = 'hasNewer'
    ipc.handlers.message_list_around = () => ({
      messages: structuredClone(base),
      hasOlder: false,
      hasNewer: true,
      oldestCursor: { createdAt: 10, id: 'np-u' },
      newestCursor: { createdAt: 11, id: 'np-a' },
    })
    await act(async () => {
      await jumpToMessage(fx.convId, 'missing-window-2')
    })
    await waitFor(() =>
      expect(screen.getAllByRole('button', { name: '回到最新消息' }).length).toBe(2),
    )
    const beforeBase = basePageCalls
    const buttons = screen.getAllByRole('button', { name: '回到最新消息' })
    await user.click(buttons[buttons.length - 1]!)
    await waitFor(() => expect(basePageCalls).toBeGreaterThan(beforeBase))
    await waitFor(() => expect(screen.queryByRole('button', { name: '加载更新消息' })).toBeNull())
    expect(screen.getByText('Base user')).toBeTruthy()
  })

  it('scrolls highlighted messages into view, clears highlight timer and cancels pending highlight frames', async () => {
    const user = userEvent.setup()
    let rafSeq = 0
    const rafMap = new Map<number, FrameRequestCallback>()
    const cancelled: number[] = []
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafSeq += 1
      rafMap.set(rafSeq, cb)
      return rafSeq
    }) as typeof requestAnimationFrame
    window.requestAnimationFrame = globalThis.requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      cancelled.push(id)
      rafMap.delete(id)
    }) as typeof cancelAnimationFrame
    window.cancelAnimationFrame = globalThis.cancelAnimationFrame
    const timeouts = new Map<number, TimerHandler>()
    let timeoutSeq = 100
    const cleared: number[] = []
    const origWindowSetTimeout = window.setTimeout
    window.setTimeout = ((fn: TimerHandler, ms?: number, ...args: unknown[]) => {
      if (ms === 2400) {
        timeoutSeq += 1
        timeouts.set(timeoutSeq, () => (fn as (...a: unknown[]) => void)(...args))
        return timeoutSeq
      }
      return origWindowSetTimeout(fn, ms, ...args)
    }) as typeof window.setTimeout
    const origClear = window.clearTimeout
    window.clearTimeout = ((id?: number) => {
      cleared.push(Number(id))
      return origClear(id)
    }) as typeof window.clearTimeout
    const runWindowRaf = () => {
      const entries = [...rafMap.entries()]
      expect(entries.length).toBeGreaterThan(0)
      const [id, cb] = entries[0]!
      rafMap.delete(id)
      act(() => {
        cb(1000)
      })
    }

    ipc.messagesByConv[fx.convId] = [
      makeMessage({ id: 'hl-u', role: 'user', content: 'Highlight user', createdAt: 1 }),
      makeMessage({ id: 'hl-a', content: 'Highlight reply', createdAt: 2 }),
    ]
    await seedStore()
    const clearSpy = mock(() => {})
    const view = render(<ChatPane />)
    expect(await screen.findByText('Highlight user')).toBeTruthy()
    const viewport = view.container.querySelector('.scroll-fade-top') as HTMLElement
    let h = 100
    let sh = 500
    let st = 50
    Object.defineProperty(viewport, 'clientHeight', { get: () => h, configurable: true })
    Object.defineProperty(viewport, 'scrollHeight', { get: () => sh, configurable: true })
    Object.defineProperty(viewport, 'scrollTop', {
      get: () => st,
      set: (v: number) => {
        st = v
      },
      configurable: true,
    })
    viewport.getBoundingClientRect = () =>
      ({ top: 0, bottom: h, left: 0, right: 200, width: 200, height: h, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect
    // Detach then reload messages while scrolled up -> layout branch shows button.
    fireEvent.wheel(viewport, { deltaY: -1 })
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    expect(await screen.findByRole('button', { name: '滚动到底部' })).toBeTruthy()

    // Highlight visible message, run its rAF, verify scrollIntoView and clear timer.
    view.rerender(<ChatPane highlightMessageId="hl-a" onClearHighlightMessage={clearSpy} />)
    const target = view.container.querySelector('[data-message-id="hl-a"]') as HTMLElement
    const scrollSpy = mock((_: ScrollIntoViewOptions) => {})
    target.scrollIntoView = scrollSpy as unknown as HTMLElement['scrollIntoView']
    runWindowRaf()
    expect(scrollSpy).toHaveBeenCalledWith({ behavior: 'smooth', block: 'center' })
    expect(timeouts.size).toBe(1)
    const timer = [...timeouts.entries()][0]!
    act(() => {
      ;(timer[1] as () => void)()
    })
    expect(clearSpy).toHaveBeenCalledTimes(1)

    // Missing highlight target still runs rAF without scheduling a timer.
    view.rerender(<ChatPane highlightMessageId="missing-id" onClearHighlightMessage={clearSpy} />)
    const timeoutCount = timeouts.size
    runWindowRaf()
    expect(timeouts.size).toBe(timeoutCount)

    // Unmount while a highlight rAF is pending cancels it; clearTimeout runs for prior timer.
    view.rerender(<ChatPane highlightMessageId="hl-u" onClearHighlightMessage={clearSpy} />)
    expect(rafMap.size).toBe(1)
    view.unmount()
    expect(rafMap.size).toBe(0)
    expect(cancelled.length).toBeGreaterThan(0)
    expect(cleared).toContain(timer[0])
    void user
  })

  it('supports reduced-motion pinning and quantized scroll stalls', async () => {
    const user = userEvent.setup()
    let rafSeq = 0
    const rafMap = new Map<number, FrameRequestCallback>()
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafSeq += 1
      rafMap.set(rafSeq, cb)
      return rafSeq
    }) as typeof requestAnimationFrame
    window.requestAnimationFrame = globalThis.requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      rafMap.delete(id)
    }) as typeof cancelAnimationFrame
    window.cancelAnimationFrame = globalThis.cancelAnimationFrame
    const media = (matches: boolean) =>
      ((query: string) =>
        ({
          matches,
          media: query,
          onchange: null,
          addListener: () => {},
          removeListener: () => {},
          addEventListener: () => {},
          removeEventListener: () => {},
          dispatchEvent: () => false,
        }) as unknown as MediaQueryList) as typeof window.matchMedia
    window.matchMedia = media(true)
    ipc.messagesByConv[fx.convId] = [
      makeMessage({ id: 'rm-u', role: 'user', content: 'Reduced user', createdAt: 1 }),
      makeMessage({ id: 'rm-a', content: 'Reduced reply', createdAt: 2 }),
    ]
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('Reduced user')).toBeTruthy()
    const viewport = view.container.querySelector('.scroll-fade-top') as HTMLElement
    let clientHeight = 100
    const scrollHeight = 500
    let scrollTop = 150
    let dropIncreases = false
    Object.defineProperty(viewport, 'clientHeight', { get: () => clientHeight, configurable: true })
    Object.defineProperty(viewport, 'scrollHeight', { get: () => scrollHeight, configurable: true })
    Object.defineProperty(viewport, 'scrollTop', {
      get: () => scrollTop,
      set: (v: number) => {
        if (dropIncreases && v > scrollTop) return
        scrollTop = v
      },
      configurable: true,
    })
    viewport.getBoundingClientRect = () =>
      ({ top: 0, bottom: clientHeight, left: 0, right: 200, width: 200, height: clientHeight, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect
    scrollTop = 150
    fireEvent.wheel(viewport, { deltaY: -1 })
    await user.click(await screen.findByRole('button', { name: '滚动到底部' }))
    expect(scrollTop).toBe(400)
    expect(rafMap.size).toBe(0)

    // Normal motion with a quantized scrollTop that refuses forward writes.
    window.matchMedia = media(false)
    dropIncreases = true
    scrollTop = 150
    fireEvent.wheel(viewport, { deltaY: -1 })
    await user.click(await screen.findByRole('button', { name: '滚动到底部' }))
    expect(rafMap.size).toBe(1)
    const [id, cb] = [...rafMap.entries()][0]!
    rafMap.delete(id)
    act(() => {
      cb(2000)
    })
    expect(rafMap.size).toBe(0)
    expect(scrollTop).toBe(150)
    // Fallback branch where the bumped write is accepted.
    dropIncreases = false
    scrollTop = 150
    fireEvent.wheel(viewport, { deltaY: -1 })
    await user.click(await screen.findByRole('button', { name: '滚动到底部' }))
    const [id2, cb2] = [...rafMap.entries()][0]!
    rafMap.delete(id2)
    // Refuse only the very first write, accept the quantized fallback.
    let firstWrite = true
    let realTop = 150
    Object.defineProperty(viewport, 'scrollTop', {
      get: () => realTop,
      set: (v: number) => {
        if (firstWrite) {
          firstWrite = false
          return
        }
        realTop = v
      },
      configurable: true,
    })
    act(() => {
      cb2(2016)
    })
    expect(rafMap.size).toBe(1)
    expect(realTop).toBeGreaterThan(150)
    view.unmount()
  })


  it('defaults props when invoked directly and shows executing hint on message actions', async () => {
    const user = userEvent.setup()
    function DefaultHost() {
      return ChatPane()
    }
    const defaultView = render(<DefaultHost />)
    expect(defaultView.container.querySelector('section[aria-label="对话"]')).toBeTruthy()
    defaultView.unmount()

    // Executing research locks message actions with the executing hint.
    const baseMsg = makeMessage({ id: 'exec-u', role: 'user', content: 'Executing prompt', createdAt: 1 })
    ipc.messagesByConv[fx.convId] = [baseMsg]
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('Executing prompt')).toBeTruthy()
    let resolveExec: ((value: unknown) => void) | null = null
    ipc.handlers.research_run_create = (args) =>
      makeRun({ id: 'run-exec-ui', stage: 'awaitingConfirm', goal: String(args.goal) })
    ipc.handlers.research_run_confirm = () =>
      makeRun({ id: 'run-exec-ui', stage: 'searching', goal: '执行中主题' })
    ipc.handlers.research_run_execute = () =>
      new Promise((resolve) => {
        resolveExec = resolve
      })
    ipc.handlers.research_run_get = () => ({
      run: makeRun({ id: 'run-exec-ui', stage: 'completed', goal: '执行中主题' }),
      batches: [],
      sources: [],
    })
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '执行中主题')
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    await waitFor(() => expect(screen.getByRole('region', { name: '研究进度与预算' })).toBeTruthy())
    await user.click(await screen.findByRole('button', { name: '开始本阶段' }))
    await waitFor(() =>
      expect(screen.getAllByTitle('专题研究进行中，请稍候或先停止').length).toBeGreaterThan(0),
    )
    await act(async () => {
      resolveExec?.({ run: makeRun({ id: 'run-exec-ui', stage: 'completed', goal: '执行中主题' }), batches: [], sources: [] })
      await Promise.resolve()
    })
    view.unmount()
  })


function fakeUpload(name: string, size = 5, type = 'text/plain'): File {
  return {
    name,
    size,
    type,
    lastModified: 1,
    arrayBuffer: async () => new Uint8Array([1, 2, 3]).buffer,
  } as unknown as File
}

function fireDrop(el: Element, files: File[]) {
  const event = new Event('drop', { bubbles: true, cancelable: true })
  Object.defineProperty(event, 'dataTransfer', {
    value: { types: ['Files'], files, dropEffect: '' },
    configurable: true,
  

})
  fireEvent(el, event)
}

function makeAttachedSource(id: string, url: string, title: string): AttachedSearchSource {
  return {
    id,
    title,
    url,
    snippet: 'snippet',
    publishedAt: null,
    retrievedAt: 1,
    providerId: fx.searchId,
    providerName: 'Exa',
    query: 'q',
  }
}

describe('ChatPane exported helpers and subcomponents', () => {
  it('formats errors, tps, durations and artifact type labels', () => {
    const kinds: Array<AppError['kind']> = ['auth', 'network', 'rateLimit', 'provider', 'invalid', 'notFound', 'internal']
    for (const kind of kinds) {
      expect(errorText({ kind, message: 'boom' })).toBe(
        `${
          kind === 'auth'
            ? '认证失败'
            : kind === 'network'
              ? '网络错误'
              : kind === 'rateLimit'
                ? '请求过于频繁'
                : kind === 'provider'
                  ? '模型服务出错'
                  : kind === 'invalid'
                    ? '请求无效'
                    : kind === 'notFound'
                      ? '未找到'
                      : '内部错误'
        }：boom`,
      )
    }
    expect(errorText({ kind: 'other' as AppError['kind'], message: '' })).toBe('错误：发生未知错误')
    expect(errorText({} as AppError)).toBe('错误：发生未知错误')
    expect(formatTps(12.34)).toBe('12.3 tok/s')
    expect(formatTps(12.34, true)).toBe('~12.3 tok/s')
    expect(formatDuration(500)).toBe('500ms')
    expect(formatDuration(2500)).toBe('2.5s')
    expect(artifactTypeShortLabel('markdown')).toBe('Markdown 文档')
    expect(artifactTypeShortLabel('code')).toBe('代码')
    expect(artifactTypeShortLabel('html')).toBe('HTML 页面')
    expect(artifactTypeShortLabel('svg')).toBe('SVG 图形')
    expect(artifactTypeShortLabel('chart')).toBe('数据图表')
    expect(artifactTypeShortLabel('composition')).toBe('组合页面')
    expect(artifactTypeShortLabel('image')).toBe('图片作品')
    expect(artifactTypeShortLabel('sheet')).toBe('表格工作簿')
    expect(artifactTypeShortLabel('slides')).toBe('演示文稿')
    expect(artifactTypeShortLabel(null)).toBe('作品')
  })

  it('renders every tool glyph branch', () => {
    const names: Array<string | null | undefined> = [
      'web.search',
      'web.fetch',
      'web.browse',
      'python.exec',
      'artifact.create',
      'artifact.patch',
      'artifact.update',
      'artifact.commit',
      'artifact.guide',
      'artifact.read',
      'artifact.list',
      'memory.propose',
      'task.plan',
      'task.update',
      'attachment.read_authorized',
      'conversation.search',
      'conversation.read',
      'mcp.some_tool',
      'unknown.tool',
      null,
      undefined,
    ]
    for (const name of names) {
      const view = render(<ToolGlyph toolName={name} active={name === 'web.search'} className="extra" />)
      expect(view.container.querySelector('svg')).toBeTruthy()
      if (name === 'web.search') {
        expect(view.container.querySelector('.muse-searching')).toBeTruthy()
      }
      view.unmount()
    }
  })

  function MenuHost({
    availability,
    onStartResearch = () => {},
  }: {
    availability: ToolAvailability | null
    onStartResearch?: () => void
  }) {
    const [open, setOpen] = useState(false)
    return (
      <ComposerToolMenu
        open={open}
        onOpenChange={setOpen}
        toolAvailability={availability}
        onStartResearch={onStartResearch}
      />
    )
  }

  it('ComposerToolMenu toggles, closes on escape/outside click, handles blockers and starts research', async () => {
    const user = userEvent.setup()
    const onOpenChange = mock((_: boolean) => {})
    const onStartResearch = mock(() => {})
    const blocked: ToolAvailability = {
      available: false,
      effectiveTools: [],
      blockers: [{ code: 'web', message: '需要配置搜索服务', settingsTarget: 'tools:web-search' }],
    }
    const closedView = render(
      <ComposerToolMenu open={false} onOpenChange={onOpenChange} toolAvailability={blocked} onStartResearch={onStartResearch} />,
    )
    const closedTrigger = screen.getByRole('button', { name: '创作工具与专题研究' })
    expect(closedTrigger.getAttribute('aria-expanded')).toBe('false')
    await user.click(closedTrigger)
    expect(onOpenChange).toHaveBeenCalledWith(true)
    closedView.unmount()

    render(<ComposerToolMenu open onOpenChange={onOpenChange} toolAvailability={blocked} onStartResearch={onStartResearch} />)
    const trigger = screen.getByRole('button', { name: '创作工具与专题研究' })
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByRole('dialog', { name: '更多创作工具' })).toBeTruthy()
    expect(screen.getByText('需要配置搜索服务')).toBeTruthy()

    const beforeInside = onOpenChange.mock.calls.length
    fireEvent.mouseDown(trigger)
    const fakeListbox = document.createElement('div')
    fakeListbox.setAttribute('role', 'listbox')
    const fakeOption = document.createElement('button')
    fakeListbox.appendChild(fakeOption)
    document.body.appendChild(fakeListbox)
    fireEvent.mouseDown(fakeOption)
    fakeListbox.remove()
    expect(onOpenChange.mock.calls.length).toBe(beforeInside)
    fireEvent.mouseDown(document.body)
    expect(onOpenChange).toHaveBeenLastCalledWith(false)
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onOpenChange).toHaveBeenLastCalledWith(false)
    expect(document.activeElement).toBe(trigger)
    await user.click(screen.getByRole('button', { name: '前往设置' }))
    expect(onOpenChange).toHaveBeenLastCalledWith(false)
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('tools:web-search')
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    expect(onStartResearch).toHaveBeenCalledTimes(1)
    cleanup()

    const noLink = render(
      <ComposerToolMenu
        open
        onOpenChange={onOpenChange}
        toolAvailability={{
          available: false,
          effectiveTools: [],
          blockers: [{ code: 'x', message: '无设置入口', settingsTarget: null }],
        }}
        onStartResearch={() => {}}
      />,
    )
    expect(screen.getByText('无设置入口')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '前往设置' })).toBeNull()
    noLink.unmount()
    const nullView = render(
      <ComposerToolMenu open onOpenChange={onOpenChange} toolAvailability={null} onStartResearch={() => {}} />,
    )
    expect(nullView.queryByText('无设置入口')).toBeNull()
    nullView.unmount()
    const availableView = render(
      <ComposerToolMenu
        open
        onOpenChange={onOpenChange}
        toolAvailability={{ available: true, effectiveTools: ['web.search'], blockers: [] }}
        onStartResearch={() => {}}
      />,
    )
    expect(availableView.getByRole('dialog')).toBeTruthy()
    availableView.unmount()

    render(<MenuHost availability={null} />)
    const hostTrigger = screen.getByRole('button', { name: '创作工具与专题研究' })
    await user.click(hostTrigger)
    expect(hostTrigger.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByRole('dialog')).toBeTruthy()
  })

  it('WebSearchToggleButton communicates all states and toggles', async () => {
    const user = userEvent.setup()
    const onToggle = mock(() => {})
    const provider = makeSearchProvider()
    const { rerender, container } = render(
      <WebSearchToggleButton enabled={false} disabled={false} policyDenied={false} provider={null} onToggle={onToggle} />,
    )
    const btn = screen.getByRole('button', { name: '联网搜索已关闭（点击开启）' })
    expect(btn.getAttribute('aria-pressed')).toBe('false')
    await user.click(btn)
    expect(onToggle).toHaveBeenCalledTimes(1)
    expect(container.querySelector('.muse-search-toggle')).toBeTruthy()

    rerender(
      <WebSearchToggleButton enabled disabled policyDenied={false} searching provider={provider} onToggle={onToggle} />,
    )
    expect(screen.getByRole('button', { name: /联网搜索已开启（Exa · 点击关闭）/ }).hasAttribute('disabled')).toBe(true)
    expect(container.querySelector('.muse-searching')).toBeTruthy()
    expect(container.querySelector('.composer-websearch-active')).toBeTruthy()

    rerender(<WebSearchToggleButton enabled disabled={false} policyDenied={false} provider={null} onToggle={onToggle} />)
    expect(screen.getByRole('button', { name: /尚未配置搜索服务商或密钥/ })).toBeTruthy()
    expect(container.querySelector('.bg-warning-soft')).toBeTruthy()

    rerender(
      <WebSearchToggleButton
        enabled
        disabled={false}
        policyDenied={false}
        provider={{ ...provider, hasKey: false }}
        onToggle={onToggle}
      />,
    )
    expect(screen.getByRole('button', { name: /尚未配置搜索服务商或密钥/ })).toBeTruthy()

    rerender(<WebSearchToggleButton enabled disabled={false} policyDenied provider={provider} onToggle={onToggle} />)
    expect(screen.getByRole('button', { name: /当前权限策略为拒绝工具/ })).toBeTruthy()
    expect(container.querySelector('.text-muted-foreground')).toBeTruthy()
  })

  it('ToolPermissionPicker renders all policies and changes policy', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: ToolApprovalPolicy) => {})
    const { rerender, container } = render(<ToolPermissionPicker value="ask" disabled={false} onChange={onChange} />)
    const trigger = screen.getByRole('combobox', { name: '工具授权策略' })
    expect(trigger.textContent).toContain('询问')
    await user.click(trigger)
    expect(screen.getAllByRole('option').length).toBe(3)
    await user.click(screen.getByRole('option', { name: /自动允许/ }))
    expect(onChange).toHaveBeenCalledWith('allow')
    rerender(<ToolPermissionPicker value="allow" disabled={false} onChange={onChange} />)
    rerender(<ToolPermissionPicker value="deny" disabled={false} onChange={onChange} />)
    expect(container.querySelector('.bg-warning-soft\\/80')).toBeTruthy()
    expect(screen.getByRole('combobox', { name: '工具授权策略' }).textContent).toContain('拒绝')
    rerender(<ToolPermissionPicker value="deny" disabled onChange={onChange} />)
    await user.click(screen.getByRole('combobox', { name: '工具授权策略' }))
    expect(screen.queryByRole('listbox')).toBeNull()
  })

  it('NoModelState opens model settings', async () => {
    const user = userEvent.setup()
    render(<NoModelState />)
    expect(screen.getByText('还没有可用模型')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /添加模型/ }))
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('models:add')
  })

  function approvalEvent(overrides: Record<string, unknown> = {}) {
    return {
      type: 'toolApprovalRequired' as const,
      requestId: 'req-1',
      callId: 'call-1',
      approvalId: 'approval-1',
      toolName: 'web.fetch',
      permission: 'network.read',
      summary: '读取网页',
      target: 'https://example.com',
      outboundFields: ['url'],
      parameterNames: ['url', 'mode'],
      resultDestination: '聊天回复',
      ...overrides,
    }
  }

  it('ToolApprovalCard renders full and minimal cards with disabled submitting state', async () => {
    const user = userEvent.setup()
    const full = approvalEvent({
      toolName: 'mcp.server',
      target: 'My MCP',
      recipient: 'example.com',
      outboundPreview: '发送 URL 与查询',
      costHint: '可能产生费用',
      riskNote: '注意隐私',
      headline: null,
    })
    const { rerender } = render(<ToolApprovalCard event={full as never} submitting={false} />)
    expect(screen.getByRole('heading', { name: '需要授权：My MCP' })).toBeTruthy()
    expect(screen.getByText('接收方：example.com')).toBeTruthy()
    expect(screen.getByText('发送 URL 与查询')).toBeTruthy()
    expect(screen.getByText('可能产生费用')).toBeTruthy()
    expect(screen.getByText('注意隐私')).toBeTruthy()
    expect(screen.getByText('url、mode')).toBeTruthy()
    expect(screen.getByText('url')).toBeTruthy()
    expect(screen.getByText('聊天回复')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '拒绝' }))
    await user.click(screen.getByRole('button', { name: '仅本次允许' }))
    rerender(<ToolApprovalCard event={full as never} submitting />)
    expect((screen.getByRole('button', { name: '拒绝' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '处理中…' }) as HTMLButtonElement).disabled).toBe(true)

    const minimal = approvalEvent({
      headline: '自定义标题',
      outboundPreview: '不向外发送任何内容',
      parameterNames: null,
      outboundFields: undefined,
      toolName: 'artifact.read',
    })
    rerender(<ToolApprovalCard event={minimal as never} submitting={false} />)
    expect(screen.getByRole('heading', { name: '自定义标题' })).toBeTruthy()
    expect(screen.getByText('不向外发送任何内容')).toBeTruthy()
    expect(screen.getAllByText('无').length).toBe(2)

    const mcpNoTarget = approvalEvent({ headline: null, toolName: 'mcp.other', target: '' })
    rerender(<ToolApprovalCard event={mcpNoTarget as never} submitting={false} />)
    expect(screen.getByRole('heading', { name: '需要授权：外部工具' })).toBeTruthy()
  })

  it('ThinkingPicker renders nothing without options and changes thinking option', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string | null) => {})
    const options: ThinkingOption[] = [
      { id: 'low', label: '低', setting: { kind: 'level', value: 'low' } },
      { id: 'high', label: '高', setting: { kind: 'level', value: 'high' } },
    ]
    const empty = render(
      <ThinkingPicker options={[]} value={null} intensity={0} disabled={false} onChange={onChange} />,
    )
    expect(empty.container.innerHTML).toBe('')
    empty.unmount()
    const { rerender, container } = render(
      <ThinkingPicker options={options} value={null} intensity={0} disabled={false} onChange={onChange} />,
    )
    const trigger = screen.getByRole('combobox', { name: '思考等级' })
    await user.click(trigger)
    await user.click(screen.getByRole('option', { name: '高' }))
    expect(onChange).toHaveBeenCalledWith('high')
    await user.click(trigger)
    await user.click(screen.getByRole('option', { name: '默认' }))
    expect(onChange).toHaveBeenLastCalledWith(null)
    rerender(<ThinkingPicker options={options} value="low" intensity={2} active disabled={false} onChange={onChange} />)
    expect(container.querySelector('.bg-warning-soft\\/80')).toBeTruthy()
    rerender(<ThinkingPicker options={options} value="low" intensity={2} disabled onChange={onChange} />)
    expect(container.querySelector('.bg-warning-soft\\/80')).toBeTruthy()
    await user.click(screen.getByRole('combobox', { name: '思考等级' }))
    expect(screen.queryByRole('listbox')).toBeNull()
  })
})

describe('ManualSearchPopover coverage', () => {
  function searchSource(id: string, url: string, title: string): AttachedSearchSource {
    return {
      id,
      title,
      url,
      snippet: `snippet ${id}`,
      publishedAt: null,
      retrievedAt: 1,
      providerId: 'p1',
      providerName: 'Exa',
      query: 'q',
    }
  }

  function basePopoverProps(overrides: Partial<Parameters<typeof ManualSearchPopover>[0]> = {}) {
    return {
      streaming: false,
      searchMode: 'manual' as const,
      providers: [makeSearchProvider({ id: 'p1', name: 'Exa' })],
      defaultProviderId: 'p1',
      tempProviderId: null,
      attachedSources: [],
      onChangeTempProvider: mock((_: string | null) => {}),
      onAttachSources: mock((_: AttachedSearchSource[]) => {}),
      onClose: mock(() => {}),
      ...overrides,
    }
  }

  it('renders off, missing provider and missing key states with settings links', async () => {
    const user = userEvent.setup()
    const props = basePopoverProps({ searchMode: 'off' })
    const { unmount } = render(<ManualSearchPopover {...props} />)
    expect(screen.getByText('联网检索当前已关闭。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '前往设置' }))
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('tools:web-search')
    await user.click(screen.getByRole('button', { name: '收起手动检索' }))
    expect(props.onClose).toHaveBeenCalled()
    unmount()

    const emptyProviderProps = basePopoverProps({ providers: [] })
    const emptyView = render(<ManualSearchPopover {...emptyProviderProps} />)
    expect(screen.getByText('尚未添加或选择默认搜索服务商。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '添加服务' }))
    expect(getState().settingsTarget).toBe('tools:web-search')
    emptyView.unmount()

    const noDefault = render(<ManualSearchPopover {...basePopoverProps({ defaultProviderId: null })} />)
    expect(screen.getByText('尚未添加或选择默认搜索服务商。')).toBeTruthy()
    noDefault.unmount()

    const missingKey = render(
      <ManualSearchPopover {...basePopoverProps({ providers: [makeSearchProvider({ id: 'p1', name: 'Brave', hasKey: false })] })} />,
    )
    expect(screen.getByText('「Brave」缺少 API Key。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '配置密钥' }))
    expect(getState().settingsTarget).toBe('tools:web-search')
    missingKey.unmount()
  })

  it('searches, displays results/errors, toggles attachment checkboxes and switches providers', async () => {
    const user = userEvent.setup()
    const providers = [
      makeSearchProvider({ id: 'p1', name: 'Exa', revision: 2 }),
      makeSearchProvider({ id: 'p2', name: 'Tavily', kind: 'tavily', hasKey: true, isDefault: false }),
      makeSearchProvider({ id: 'p3', name: 'Brave', kind: 'brave', hasKey: false, isDefault: false }),
    ]
    const onChangeTempProvider = mock((_: string | null) => {})
    const onAttachSources = mock((_: AttachedSearchSource[]) => {})
    const attached = [searchSource('S1', 'https://example.com/1', 'One')]
    let resolveSearch: ((value: WebSearchResult) => void) | null = null
    ipc.handlers.web_search_execute = () =>
      new Promise<WebSearchResult>((resolve) => {
        resolveSearch = resolve
      })
    const props = basePopoverProps({ providers, attachedSources: attached, onChangeTempProvider, onAttachSources })
    render(<ManualSearchPopover {...props} />)
    const providerSelect = screen.getByRole('combobox', { name: '选择本次搜索服务' })
    expect(providerSelect.textContent).toContain('Exa（默认）')
    await user.click(providerSelect)
    expect(screen.getByRole('option', { name: 'Exa（默认）' })).toBeTruthy()
    expect(screen.getByRole('option', { name: 'Brave（缺少密钥）' })).toBeTruthy()
    await user.click(screen.getByRole('option', { name: 'Tavily' }))
    expect(onChangeTempProvider).toHaveBeenCalledWith('p2')
    await user.click(providerSelect)
    await user.click(screen.getByRole('option', { name: 'Exa（默认）' }))
    expect(onChangeTempProvider).toHaveBeenLastCalledWith(null)

    const input = screen.getByLabelText('联网检索关键词') as HTMLInputElement
    expect(input.placeholder).toBe('输入要发送给 Exa 的关键词…')
    const submit = screen.getByRole('button', { name: '检索' }) as HTMLButtonElement
    expect(submit.disabled).toBe(true)
    fireEvent.change(input, { target: { value: '   ' } })
    expect(submit.disabled).toBe(true)
    fireEvent.submit(input.closest('form')!)
    expect(ipc.calls.filter((c) => c.cmd === 'web_search_execute')).toHaveLength(0)

    fireEvent.change(input, { target: { value: '  hello  ' } })
    expect(submit.disabled).toBe(false)
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'web_search_execute')).toBe(true))
    const callArgs = ipc.calls.find((c) => c.cmd === 'web_search_execute')!.args
    expect(callArgs).toMatchObject({ providerId: 'p1', expectedRevision: 2, query: 'hello', maxResults: 5 })
    expect(screen.getByRole('button', { name: '检索中…' })).toBeTruthy()

    await act(async () => {
      resolveSearch?.({
        provider: 'exa',
        providerName: 'Exa',
        searchDepth: 'basic',
        retrievedAt: 1,
        query: null,
        unsupportedFilters: ['language'],
        sources: [
          {
            id: 's1',
            title: 'Result One',
            url: 'https://example.com/1',
            snippet: 'Snippet one',
            publishedAt: null,
            retrievedAt: 1,
            domain: 'example.com',
            supportsFacts: true,
          },
          {
            id: 's2',
            title: 'Result Two',
            url: 'https://example.com/2',
            snippet: 'Snippet two',
            publishedAt: null,
            retrievedAt: 1,
            domain: 'example.com',
            supportsFacts: false,
          },
        ],
      })
    })
    await waitFor(() => expect(screen.getByText(/来自 Exa 的 2 条摘要/)).toBeTruthy())
    expect(screen.getByText(/未支持的过滤项：language/)).toBeTruthy()
    expect(screen.getByText('仅含搜索摘要，未读取网页全文。')).toBeTruthy()

    const checkboxes = screen.getAllByRole('checkbox')
    expect((checkboxes[0] as HTMLInputElement).checked).toBe(true)
    expect((checkboxes[1] as HTMLInputElement).checked).toBe(false)
    fireEvent.click(checkboxes[1]!)
    expect(onAttachSources).toHaveBeenCalledTimes(1)
    expect(onAttachSources.mock.calls[0]?.[0]).toHaveLength(2)
    expect(onAttachSources.mock.calls[0]?.[0]?.[1]).toMatchObject({
      id: 'S2',
      title: 'Result Two',
      url: 'https://example.com/2',
      providerId: 'p1',
      providerName: 'Exa',
      query: 'hello',
    })
    fireEvent.click(checkboxes[0]!)
    expect(onAttachSources).toHaveBeenCalledTimes(2)
    expect(onAttachSources.mock.calls[1]?.[0]).toEqual([])

    ipc.handlers.web_search_execute = () => ({
      provider: 'fallback-provider',
      providerName: null,
      searchDepth: 'basic',
      retrievedAt: 1,
      sources: [],
    })
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(screen.getByText('未找到可附加的来源。')).toBeTruthy())

    ipc.handlers.web_search_execute = () => ({
      provider: 'fallback-provider',
      providerName: null,
      searchDepth: 'basic',
      retrievedAt: 1,
      sources: [
        {
          id: 's9',
          title: 'Fallback result',
          url: 'https://fallback.example/1',
          snippet: 'fallback snippet',
          publishedAt: null,
          retrievedAt: 1,
          domain: 'fallback.example',
          supportsFacts: true,
        },
      ],
    })
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(screen.getByText(/来自 fallback-provider 的 1 条摘要/)).toBeTruthy())

    ipc.handlers.web_search_execute = () => Promise.reject({ kind: 'provider', message: 'provider down' })
    fireEvent.submit(input.closest('form')!)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('检索失败：provider down'))
    await user.click(screen.getByRole('combobox', { name: '选择本次搜索服务' }))
    await user.click(screen.getByRole('option', { name: 'Tavily' }))
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull())

    cleanup()
    const streaming = render(<ManualSearchPopover {...basePopoverProps({ streaming: true, providers })} />)
    const streamingInput = streaming.getByLabelText('联网检索关键词') as HTMLInputElement
    expect(streamingInput.disabled).toBe(true)
    fireEvent.change(streamingInput, { target: { value: 'blocked' } })
    fireEvent.submit(streamingInput.closest('form')!)
    expect(ipc.calls.filter((c) => c.cmd === 'web_search_execute')).toHaveLength(4)
  })
})

describe('Composer coverage', () => {
  function makeStaged(overrides: Partial<StagedAttachment> = {}): StagedAttachment {
    return {
      localId: 'local-1',
      asset: {
        id: 'asset-1',
        sha256: 'a'.repeat(64),
        originalName: 'file.pdf',
        kind: 'pdf',
        mime: 'application/pdf',
        sizeBytes: 2048,
        parseStatus: 'parsed',
        parseError: null,
        meta: null,
        refCount: 1,
        confirmed: true,
        createdAt: 1,
        updatedAt: 1,
      },
      fileName: 'file.pdf',
      sizeBytes: 2048,
      kindHint: 'pdf',
      status: 'ready',
      error: null,
      preview: null,
      warnings: [],
      selectedSlice: { pageStart: 1, pageEnd: 2 },
      selectedForSend: true,
      ...overrides,
    }
  }

  function baseComposerProps(overrides: Partial<ComposerProps> = {}): ComposerProps {
    return {
      draft: 'Hello',
      onDraftChange: mock((_: string) => {}),
      disabled: false,
      streaming: false,
      sending: false,
      attachedSources: [],
      onRemoveSource: mock((_: string) => {}),
      pendingTarget: null,
      onRemovePendingTarget: mock(() => {}),
      stagedAssets: [],
      onPreviewStagedAsset: mock((_: string) => {}),
      onToggleStagedAssetSend: mock((_: string, __: boolean) => {}),
      onCancelStagedAsset: mock((_: string) => {}),
      onRemoveStagedAsset: mock((_: string) => {}),
      tempSearchProvider: null,
      onResetTempSearchProvider: mock(() => {}),
      onSend: mock(() => {}),
      onStop: mock(() => {}),
      tpsMetric: null,
      picker: <span data-testid="picker">picker-content</span>,
      focusKey: 'k1',
      ...overrides,
    }
  }

  it('allows an attachment-only turn only after a parsed slice is selected', () => {
    const onSend = mock(() => {})
    const props = baseComposerProps({ draft: '', stagedAssets: [makeStaged()], onSend })
    const view = render(<Composer {...props} />)
    fireEvent.click(view.container.querySelector<HTMLButtonElement>('button[type=submit]')!)
    expect(onSend).toHaveBeenCalledTimes(1)
    view.rerender(<Composer {...props} stagedAssets={[makeStaged({ selectedForSend: false })]} />)
    expect((view.container.querySelector<HTMLButtonElement>('button[type=submit]')! as HTMLButtonElement).disabled).toBe(true)
    view.rerender(<Composer {...props} stagedAssets={[makeStaged({ selectedSlice: null })]} />)
    expect((view.container.querySelector<HTMLButtonElement>('button[type=submit]')! as HTMLButtonElement).disabled).toBe(true)
  })

  it('handles typing, Enter/submit guards, IME guards, send/stop, tps metrics and focus', async () => {
    const user = userEvent.setup()
    const onSend = mock(() => {})
    const onStop = mock(() => {})
    const onDraftChange = mock((_: string) => {})
    const props = baseComposerProps({ onSend, onStop, onDraftChange, focusKey: 'k1' })
    const { rerender, container } = render(<Composer {...props} />)
    const textarea = screen.getByRole('textbox', { name: '消息输入框' }) as HTMLTextAreaElement
    expect(textarea.value).toBe('Hello')
    expect(document.activeElement).toBe(textarea)
    expect(screen.getByTestId('picker')).toBeTruthy()
    fireEvent.change(textarea, { target: { value: 'Changed' } })
    expect(onDraftChange).toHaveBeenCalledWith('Changed')

    fireEvent.keyDown(textarea, { key: 'Enter', shiftKey: true })
    expect(onSend).not.toHaveBeenCalled()
    fireEvent.keyDown(textarea, { key: 'Enter', isComposing: true })
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 229 })
    expect(onSend).not.toHaveBeenCalled()
    fireEvent.keyDown(textarea, { key: 'Enter' })
    expect(onSend).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: '发送' }))
    expect(onSend).toHaveBeenCalledTimes(2)
    fireEvent.submit(textarea.closest('form')!)
    expect(onSend).toHaveBeenCalledTimes(3)

    textarea.blur()
    rerender(<Composer {...props} focusKey="k2" />)
    expect(document.activeElement).toBe(textarea)

    rerender(<Composer {...props} draft="" focusKey="k2" />)
    const disabledSend = screen.getByRole('button', { name: '发送' }) as HTMLButtonElement
    expect(disabledSend.disabled).toBe(true)
    fireEvent.keyDown(textarea, { key: 'Enter' })
    fireEvent.submit(textarea.closest('form')!)
    expect(onSend).toHaveBeenCalledTimes(3)

    rerender(<Composer {...props} draft="Hello" disabled />)
    expect(screen.getByRole('textbox', { name: '消息输入框' }).getAttribute('placeholder')).toBe('发送前请选择模型')

    rerender(<Composer {...props} sending />)
    expect(container.querySelector('[data-streaming="true"]')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '停止生成' })).toBeNull()
    expect((screen.getByRole('button', { name: '发送' }) as HTMLButtonElement).disabled).toBe(true)

    rerender(<Composer {...props} draft="Hello" streaming tpsMetric={{ value: 12.34, estimated: true }} />)
    expect(screen.getByText('正在生成回复')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '停止生成' }))
    expect(onStop).toHaveBeenCalledTimes(1)
    const tps = screen.getByLabelText('当前生成速率 ~12.3 tok/s')
    expect(tps.getAttribute('title')).toBe('当前流式生成速率（估算）')
    expect(tps.textContent).toContain('~12.3')
    expect(tps.textContent).toContain('tok/s')
    expect(tps.textContent).toContain('t/s')

    rerender(<Composer {...props} draft="Hello" streaming tpsMetric={{ value: 7, estimated: false }} />)
    const exactTps = screen.getByLabelText('当前生成速率 7.0 tok/s')
    expect(exactTps.getAttribute('title')).toBe('实时生成速率')
    expect(exactTps.textContent).not.toContain('~')

    cleanup()
    const noTps = render(<Composer {...props} draft="Hello" streaming tpsMetric={null} />)
    expect(noTps.queryByLabelText(/当前生成速率/)).toBeNull()
    noTps.unmount()
  })

  it('renders pending target, temp provider, attached sources, expanded disclosure and staged assets', async () => {
    const user = userEvent.setup()
    const onRemovePendingTarget = mock(() => {})
    const onResetTempSearchProvider = mock(() => {})
    const onRemoveSource = mock((_: string) => {})
    const onPreviewStagedAsset = mock((_: string) => {})
    const onToggleStagedAssetSend = mock((_: string, __: boolean) => {})
    const onCancelStagedAsset = mock((_: string) => {})
    const onRemoveStagedAsset = mock((_: string) => {})
    const attached = [
      {
        id: 'S1',
        title: 'First',
        url: 'https://example.com/1',
        snippet: 'snippet S1',
        publishedAt: null,
        retrievedAt: 1,
        providerId: 'p1',
        providerName: 'Exa',
        query: 'q',
      },
      {
        id: 'S2',
        title: 'Second',
        url: 'https://example.com/2',
        snippet: 'snippet S2',
        publishedAt: null,
        retrievedAt: 1,
        providerId: 'p1',
        providerName: 'Exa',
        query: 'q',
      },
    ]
    const staged = [
      makeStaged({ localId: 'a1', fileName: 'file.pdf', kindHint: 'pdf', status: 'ready' }),
      makeStaged({
        localId: 'a2',
        fileName: 'parse.csv',
        kindHint: 'csv',
        status: 'parsing',
        selectedSlice: null,
        selectedForSend: false,
      }),
    ]
    const props = baseComposerProps({
      pendingTarget: {
        conversationId: 'conv-1',
        artifactId: 'art-1',
        versionId: 'v1',
        artifactTitle: '报告',
        artifactType: 'markdown',
        target: { kind: 'selection', startLine: 1, endLine: 2 },
        originalHash: 'h',
        originalFragment: 'frag',
      } as never,
      tempSearchProvider: makeSearchProvider({ id: 'p9', name: 'Tavily', kind: 'tavily' }),
      attachedSources: attached,
      stagedAssets: staged,
      onRemovePendingTarget,
      onResetTempSearchProvider,
      onRemoveSource,
      onPreviewStagedAsset,
      onToggleStagedAssetSend,
      onCancelStagedAsset,
      onRemoveStagedAsset,
    })
    const { rerender } = render(<Composer {...props} />)
    expect(screen.getByText('修改目标：报告')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '移除修改目标' }))
    expect(onRemovePendingTarget).toHaveBeenCalled()
    expect(screen.getByText(/本次：Tavily/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '恢复默认搜索服务' }))
    expect(onResetTempSearchProvider).toHaveBeenCalled()

    expect(screen.getByText('[S1] First')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '[S1] First' }))
    expect(screen.getByText('https://example.com/1')).toBeTruthy()
    expect(screen.getByText('snippet S1')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '[S1] First' }))
    await user.click(screen.getByRole('button', { name: '移除来源 Second' }))
    expect(onRemoveSource).toHaveBeenCalledWith('S2')

    await user.click(screen.getByRole('button', { name: '[S1] First' }))
    rerender(<Composer {...props} attachedSources={[attached[1]!]} />)
    expect(screen.getByText('[S2] Second')).toBeTruthy()

    expect(screen.getByText('file.pdf')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '预览 file.pdf（PDF 文档）' }))
    expect(onPreviewStagedAsset).toHaveBeenCalledWith('a1')
    const stripSend = screen.getAllByRole('button', { name: '发送' }).find((button) => button.textContent?.trim() === '发送')!
    await user.click(stripSend)
    expect(onToggleStagedAssetSend).toHaveBeenCalledWith('a1', false)
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancelStagedAsset).toHaveBeenCalledWith('a2')
    await user.click(screen.getByRole('button', { name: '移除 file.pdf' }))
    expect(onRemoveStagedAsset).toHaveBeenCalledWith('a1')
  })
})

describe('ThinkingBlock scroll coverage', () => {
  let roCallbacks: ResizeObserverCallback[] = []
  let roDisconnectCount = 0
  let rafMap = new Map<number, FrameRequestCallback>()
  let rafSeq = 0
  const cancelledFrames: number[] = []

  class FakeResizeObserver {
    private cb: ResizeObserverCallback
    constructor(cb: ResizeObserverCallback) {
      this.cb = cb
      roCallbacks.push(cb)
    }
    observe() {}
    unobserve() {}
    disconnect() {
      roDisconnectCount += 1
    }
  }

  function mockReducedMotion(matches: boolean) {
    window.matchMedia = ((query: string) =>
      ({
        matches,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList) as typeof window.matchMedia
  }

  function setupScrollDom() {
    const rafCallbacks = new Map<number, FrameRequestCallback>()
    rafSeq = 0
    cancelledFrames.length = 0
    rafCallbacks.clear()
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafSeq += 1
      rafCallbacks.set(rafSeq, cb)
      return rafSeq
    }) as typeof requestAnimationFrame
    window.requestAnimationFrame = globalThis.requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      cancelledFrames.push(id)
      rafCallbacks.delete(id)
    }) as typeof cancelAnimationFrame
    window.cancelAnimationFrame = globalThis.cancelAnimationFrame
    rafMap = rafCallbacks
    roCallbacks = []
    roDisconnectCount = 0
    globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver
    window.matchMedia = ((query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList) as typeof window.matchMedia
  }

  function installMetrics(
    el: HTMLElement,
    initial: { clientHeight: number; scrollHeight: number; scrollTop: number; quantized?: boolean },
  ) {
    let clientHeight = initial.clientHeight
    let scrollHeight = initial.scrollHeight
    let scrollTop = initial.scrollTop
    let ignoreIncrease = false
    const setScrollTop = (value: number) => {
      if (initial.quantized) {
        if (value > scrollTop) ignoreIncrease = true
        else ignoreIncrease = false
        if (value > scrollTop && ignoreIncrease) {
          scrollTop = Math.floor(scrollTop)
          ignoreIncrease = false
          return
        }
      }
      scrollTop = value
    }
    Object.defineProperty(el, 'clientHeight', { get: () => clientHeight, configurable: true })
    Object.defineProperty(el, 'scrollHeight', { get: () => scrollHeight, configurable: true })
    Object.defineProperty(el, 'scrollTop', { get: () => scrollTop, set: setScrollTop, configurable: true })
    return {
      setClientHeight(v: number) {
        clientHeight = v
      },
      setScrollHeight(v: number) {
        scrollHeight = v
      },
      setScrollTop(v: number) {
        scrollTop = v
      },
      getScrollTop() {
        return scrollTop
      },
    }
  }

  function runFrame(timestamp: number) {
    const entries = [...rafMap.entries()]
    expect(entries.length).toBeGreaterThan(0)
    const [id, cb] = entries[0]!
    rafMap.delete(id)
    act(() => {
      cb(timestamp)
    })
  }

  async function clickButton(el: HTMLButtonElement) {
    await act(async () => {
      fireEvent.click(el)
    })
  }

  it('opens, pins, auto-scrolls, reacts to resize and scroll/wheel events, and cleans up', async () => {
    const user = userEvent.setup()
    setupScrollDom()
    const { container, rerender, unmount } = render(
      <ThinkingBlock reasoning="hello world" isThinking={false} mode="concise" intensity={2} />,
    )
    const toggleButton = () => container.querySelector('button') as HTMLButtonElement
    expect(toggleButton().getAttribute('aria-expanded')).toBe('false')
    await user.click(toggleButton())
    expect(toggleButton().getAttribute('aria-expanded')).toBe('true')
    const scrollEl = container.querySelector('.overflow-y-auto') as HTMLElement
    const metrics = installMetrics(scrollEl, { clientHeight: 100, scrollHeight: 400, scrollTop: 0 })

    rerender(<ThinkingBlock reasoning="hello world" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    rerender(<ThinkingBlock reasoning="hello worlds" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    runFrame(1000)
    expect(metrics.getScrollTop()).toBeGreaterThan(0)
    let guard = 0
    while (rafMap.size > 0 && guard < 20) {
      runFrame(1016 + guard)
      guard += 1
    }
    expect(rafMap.size).toBe(0)
    expect(metrics.getScrollTop()).toBe(300)

    metrics.setScrollTop(100)
    act(() => {
      fireEvent.scroll(scrollEl)
    })
    metrics.setScrollTop(295)
    act(() => {
      fireEvent.scroll(scrollEl)
    })
    expect(rafMap.size).toBe(1)
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: -10 })
    })
    expect(rafMap.size).toBe(0)
    metrics.setScrollTop(290)
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: 10 })
    })
    expect(rafMap.size).toBe(1)
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: 0 })
    })
    expect(rafMap.size).toBe(1)

    expect(roCallbacks.length).toBeGreaterThan(0)
    const ro = roCallbacks[roCallbacks.length - 1]!
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(0)
    expect(metrics.getScrollTop()).toBe(300)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(1)
    metrics.setClientHeight(0)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(rafMap.size).toBe(0)
    metrics.setClientHeight(100)
    metrics.setScrollTop(0)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(metrics.getScrollTop()).toBe(300)

    metrics.setScrollTop(120)
    act(() => {
      fireEvent.wheel(scrollEl, { deltaY: -5 })
    })
    metrics.setClientHeight(0)
    act(() => {
      ro([] as never, {} as never)
    })
    metrics.setClientHeight(100)
    metrics.setScrollHeight(200)
    act(() => {
      ro([] as never, {} as never)
    })
    expect(metrics.getScrollTop()).toBe(100)

    metrics.setClientHeight(0)
    act(() => {
      fireEvent.scroll(scrollEl)
      fireEvent.wheel(scrollEl, { deltaY: 5 })
    })
    metrics.setClientHeight(100)

    await clickButton(toggleButton())
    expect(roDisconnectCount).toBeGreaterThan(0)
    await clickButton(toggleButton())
    rerender(<ThinkingBlock reasoning="hello worlds" isThinking={false} mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(0)
    expect(metrics.getScrollTop()).toBeGreaterThanOrEqual(0)
    unmount()
  })

  it('handles reduced motion, aborted frames, stuck quantization and hidden-node callbacks', async () => {
    setupScrollDom()
    mockReducedMotion(true)
    const reduced = render(
      <ThinkingBlock reasoning="reduced motion thinking" isThinking mode="concise" intensity={2} />,
    )
    const reducedScroll = reduced.container.querySelector('.overflow-y-auto') as HTMLElement
    installMetrics(reducedScroll, { clientHeight: 100, scrollHeight: 500, scrollTop: 0 })
    reduced.rerender(<ThinkingBlock reasoning="reduced motion thinking" isThinking={false} mode="concise" intensity={2} />)
    reduced.rerender(<ThinkingBlock reasoning="reduced motion thinking" isThinking mode="concise" intensity={2} />)
    expect(reducedScroll.scrollTop).toBe(400)
    reduced.unmount()

    mockReducedMotion(false)
    const view = render(<ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />)
    const el = view.container.querySelector('.overflow-y-auto') as HTMLElement
    const metrics = installMetrics(el, { clientHeight: 100, scrollHeight: 400, scrollTop: 50 })
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking={false} mode="concise" intensity={2} />)
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    act(() => {
      fireEvent.scroll(el)
    })
    metrics.setScrollTop(0)
    expect(rafMap.size).toBe(1)
    runFrame(2000)
    expect(rafMap.size).toBe(0)

    metrics.setScrollTop(300)
    act(() => {
      fireEvent.wheel(el, { deltaY: 10 })
    })
    expect(rafMap.size).toBe(1)
    runFrame(2016)
    expect(rafMap.size).toBe(0)

    act(() => {
      fireEvent.wheel(el, { deltaY: -10 })
    })
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking={false} mode="concise" intensity={2} />)
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    metrics.setScrollTop(10)
    metrics.setClientHeight(0)
    runFrame(2032)
    expect(rafMap.size).toBe(0)
    metrics.setClientHeight(100)

    view.rerender(<ThinkingBlock reasoning="abort test" isThinking={false} mode="concise" intensity={2} />)
    view.rerender(<ThinkingBlock reasoning="abort test" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    const stale = [...rafMap.entries()][0]!
    rafMap.delete(stale[0])
    await clickButton(view.container.querySelector('button') as HTMLButtonElement)
    act(() => {
      stale[1](2050)
    })
    expect(rafMap.size).toBe(0)
    view.unmount()

    const stuck = render(<ThinkingBlock reasoning="quantized" isThinking mode="concise" intensity={2} />)
    const stuckEl = stuck.container.querySelector('.overflow-y-auto') as HTMLElement
    installMetrics(stuckEl, { clientHeight: 100, scrollHeight: 400, scrollTop: 0, quantized: true })
    stuck.rerender(<ThinkingBlock reasoning="quantized" isThinking={false} mode="concise" intensity={2} />)
    stuck.rerender(<ThinkingBlock reasoning="quantized" isThinking mode="concise" intensity={2} />)
    expect(rafMap.size).toBe(1)
    runFrame(3000)
    expect(rafMap.size).toBe(0)
    stuck.unmount()
  })
})

describe('Message item components coverage', () => {
  const originalSetTimeout = window.setTimeout
  const originalClearTimeout = window.clearTimeout
  const originalClipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
  const originalSetSelectionRange = HTMLTextAreaElement.prototype.setSelectionRange
  afterEach(() => {
    cleanup()
    window.setTimeout = originalSetTimeout
    window.clearTimeout = originalClearTimeout
    if (originalClipboardDescriptor) {
      Object.defineProperty(navigator, 'clipboard', originalClipboardDescriptor)
    } else {
      try { delete (navigator as unknown as { clipboard?: unknown }).clipboard } catch {}
    }
    HTMLTextAreaElement.prototype.setSelectionRange = originalSetSelectionRange
  })
function setClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, 'clipboard', {
    value: { writeText },
    configurable: true,
  })
}

function makeToolCall(overrides: Partial<ToolCallSummary> = {}): ToolCallSummary {
  return {
    callId: 'call-1',
    toolName: 'web.search',
    status: 'completed',
    summary: '搜索完成',
    sideEffectCommitted: false,
    outcomeUncertain: false,
    artifactId: null,
    artifactVersionId: null,
    artifactTitle: null,
    artifactType: null,
    artifactOperation: null,
    ...overrides,
  }
}

function makeMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: 'msg-1',
    conversationId: 'conv-1',
    role: 'assistant',
    content: '',
    reasoningContent: null,
    status: 'done',
    modelId: null,
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    attachments: [],
    createdAt: 1,
    ...overrides,
  }
}

function makeApproval(
  callId: string,
  overrides: Partial<PendingToolApproval['event']> = {},
  submitting = false,
): PendingToolApproval {
  return {
    conversationId: 'conv-1',
    assistantMessageId: 'msg-1',
    submitting,
    event: {
      type: 'toolApprovalRequired',
      requestId: 'req-1',
      callId,
      approvalId: `approval-${callId}`,
      toolName: 'web.fetch',
      permission: 'network.read',
      summary: '读取网页',
      target: 'https://example.com',
      outboundFields: ['url'],
      parameterNames: ['url'],
      resultDestination: '聊天回复',
      ...overrides,
    },
  }
}

function makeSource(label = 'A1'): SourceBindingView {
  return {
    bindingId: `bind-${label}`,
    localLabel: label,
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: `snap-${label}`,
      kind: 'web',
      title: 'Example',
      safeUrl: 'https://example.com',
      canonicalUrl: null,
      domain: 'example.com',
      retrievedAt: 1,
      publishedAt: null,
      providerId: null,
      providerDisplayName: null,
      providerKind: null,
      batchId: null,
      runId: null,
      queryText: null,
      snippet: 'snippet',
      snippetBasis: 'searchSnippet',
      supportsFacts: true,
      assetId: null,
      assetSha256: null,
      assetName: null,
      locator: null,
      warnings: [],
      duplicateOfSourceId: null,
      republicationOfSourceId: null,
      createdAt: 1,
    },
  }
}

function makeComputeResult(): ComputeResultDetail {
  return {
    code: 'print(1)',
    inputLabel: null,
    inputSha256: null,
    status: 'ok',
    stdout: '1',
    stderr: '',
    structuredResult: null,
    durationMs: 5,
    runtimeVersion: 'py 3',
    truncated: false,
    verified: true,
  }
}

function assistantProps(overrides: Partial<MessageItemProps> = {}): MessageItemProps {
  return {
    message: makeMessage({ content: 'hello' }),
    modelName: null,
    live: false,
    reasoningSummaryMode: 'concise',
    thinkingIntensity: 0,
    approvals: [],
    boundSources: [],
    highlighted: false,
    canRetry: false,
    userActionsDisabled: false,
    userActionsDisabledHint: '处理中',
    isEditing: false,
    editingDraft: '',
    editingError: null,
    editingSubmitting: false,
    editingAfterCount: 0,
    canSubmitEdit: false,
    isRollingBack: false,
    onStartEdit: () => {},
    onChangeEditDraft: () => {},
    onCancelEdit: () => {},
    onSubmitEdit: () => {},
    onRollback: () => {},
    onRetry: () => {},
    ...overrides,
  }
}

describe('UserMessageItem', () => {
  function userProps(overrides: Record<string, unknown> = {}) {
    const message = makeMessage({
      role: 'user',
      content: 'My prompt',
      attachments: [
        {
          assetId: 'a1',
          originalName: 'doc.pdf',
          kind: 'pdf',
          mime: 'application/pdf',
          sizeBytes: 10,
          localLabel: 'F1',
          slice: null,
          selectedForSend: true,
        },
        {
          assetId: 'a2',
          originalName: 'other.txt',
          kind: 'text',
          mime: 'text/plain',
          sizeBytes: 5,
          localLabel: null,
          slice: null,
          selectedForSend: true,
        },
      ],
      sources: [
        {
          id: 'S1',
          title: 'Search result',
          url: 'https://example.com/r',
          snippet: 'result snippet',
          publishedAt: null,
          retrievedAt: 1,
          providerId: 'exa',
          providerName: 'Exa',
          query: 'q',
        },
      ] satisfies AttachedSearchSource[],
    })
    return {
      message,
      highlighted: true,
      actionsDisabled: false,
      actionsDisabledHint: '处理中',
      isEditing: false,
      editingDraft: '',
      editingError: null,
      editingSubmitting: false,
      editingAfterCount: 0,
      canSubmitEdit: true,
      isRollingBack: false,
      onStartEdit: () => {},
      onChangeEditDraft: () => {},
      onCancelEdit: () => {},
      onSubmitEdit: () => {},
      onRollback: () => {},
      ...overrides,
    }
  }

  it('renders message content, attachments, collapsible sources and action buttons', async () => {
    const user = userEvent.setup()
    const onStartEdit = mock((_: Message) => {})
    const onRollback = mock((_: Message) => {})
    const props = userProps({ onStartEdit, onRollback })
    const { container, rerender } = render(<UserMessageItem {...(props as never)} />)
    expect(screen.getByText('My prompt')).toBeTruthy()
    expect(container.textContent).toContain('[F1] doc.pdf')
    expect(container.textContent).toContain('other.txt')

    const sourceToggle = screen.getByRole('button', { name: /已附带 1 条检索来源/ })
    expect(sourceToggle.getAttribute('aria-expanded')).toBe('false')
    await user.click(sourceToggle)
    expect(sourceToggle.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText(/\[S1\] Search result/)).toBeTruthy()
    expect(screen.getByText('https://example.com/r')).toBeTruthy()
    expect(screen.getByText('Exa')).toBeTruthy()
    expect(screen.getByText('result snippet')).toBeTruthy()
    await user.click(sourceToggle)
    expect(sourceToggle.getAttribute('aria-expanded')).toBe('false')

    await user.click(screen.getByRole('button', { name: '编辑并重新发送' }))
    expect(onStartEdit).toHaveBeenCalledWith(props.message)
    await user.click(screen.getByRole('button', { name: '回退到此消息前' }))
    expect(onRollback).toHaveBeenCalledWith(props.message)

    rerender(
      <UserMessageItem
        {...({
          ...props,
          highlighted: false,
          actionsDisabled: true,
          actionsDisabledHint: '请先停止生成',
          isRollingBack: true,
        } as never)}
      />,
    )
    const editBtn = screen.getByRole('button', { name: '编辑并重新发送' }) as HTMLButtonElement
    expect(editBtn.disabled).toBe(true)
    expect(editBtn.getAttribute('title')).toBe('请先停止生成')
    expect(screen.getByRole('button', { name: '回退到此消息前' }).textContent).toContain('回退中…')
    expect(container.querySelector('.opacity-100')).toBeTruthy()
  })

  it('renders inline editing controls with keyboard and helper branches', async () => {
    const user = userEvent.setup()
    const onChangeEditDraft = mock((_: string) => {})
    const onCancelEdit = mock(() => {})
    const onSubmitEdit = mock((_: Message) => {})
    const props = userProps({
      isEditing: true,
      editingDraft: 'Edited text',
      editingError: 'edit failed',
      editingAfterCount: 1,
      canSubmitEdit: true,
      onChangeEditDraft,
      onCancelEdit,
      onSubmitEdit,
    })
    const { rerender } = render(<UserMessageItem {...(props as never)} />)
    const textarea = screen.getByRole('textbox', { name: '编辑用户消息' }) as HTMLTextAreaElement
    expect(textarea.value).toBe('Edited text')
    expect(screen.getByRole('alert').textContent).toBe('edit failed')
    expect(screen.getByText(/覆盖紧随的 1 条回复/)).toBeTruthy()

    fireEvent.change(textarea, { target: { value: 'New text' } })
    expect(onChangeEditDraft).toHaveBeenCalledWith('New text')

    fireEvent.keyDown(textarea, { key: 'Escape' })
    expect(onCancelEdit).toHaveBeenCalledTimes(1)

    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true })
    expect(onSubmitEdit).toHaveBeenCalledWith(props.message)
    fireEvent.keyDown(textarea, { key: 'Enter', metaKey: true })
    expect(onSubmitEdit).toHaveBeenCalledTimes(2)
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true, keyCode: 229 })
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true, isComposing: true })
    expect(onSubmitEdit).toHaveBeenCalledTimes(2)

    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancelEdit).toHaveBeenCalledTimes(2)
    await user.click(screen.getByRole('button', { name: '重新发送' }))
    expect(onSubmitEdit).toHaveBeenCalledTimes(3)

    rerender(
      <UserMessageItem
        {...({
          ...props,
          editingAfterCount: 3,
          canSubmitEdit: false,
          editingSubmitting: true,
          editingError: null,
        } as never)}
      />,
    )
    expect(screen.getByText(/重新发送将清除其后的 3 条记录/)).toBeTruthy()
    expect((screen.getByRole('textbox', { name: '编辑用户消息' }) as HTMLTextAreaElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '取消' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '发送中…' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.keyDown(screen.getByRole('textbox', { name: '编辑用户消息' }), { key: 'Enter', ctrlKey: true })
    expect(onSubmitEdit).toHaveBeenCalledTimes(3)

    rerender(
      <UserMessageItem
        {...({
          ...props,
          editingAfterCount: 0,
          canSubmitEdit: true,
          editingError: null,
        } as never)}
      />,
    )
    expect(screen.getByText(/Ctrl\/Cmd \+ Enter 发送/)).toBeTruthy()
  })

  it('renders without sources or attachments and hides actions while editing', () => {
    const message = makeMessage({ role: 'user', content: 'Only text' })
    const view = render(
      <UserMessageItem
        {...({
          message,
          highlighted: false,
          actionsDisabled: false,
          actionsDisabledHint: 'hint',
          isEditing: true,
          editingDraft: '',
          editingError: null,
          editingSubmitting: false,
          editingAfterCount: 0,
          canSubmitEdit: false,
          isRollingBack: false,
          onStartEdit: () => {},
          onChangeEditDraft: () => {},
          onCancelEdit: () => {},
          onSubmitEdit: () => {},
          onRollback: () => {},
        } as never)}
      />,
    )
    expect(view.queryByText(/已附带/)).toBeNull()
    expect(view.queryByRole('button', { name: '编辑并重新发送' })).toBeNull()
    expect(view.queryByRole('button', { name: '回退到此消息前' })).toBeNull()
  })
})

describe('AssistantMessageItem', () => {
  it('shows waiting state, blocks, active tools, post-tool continuation and approvals', async () => {
    const user = userEvent.setup()
    const waiting = render(
      <AssistantMessageItem {...assistantProps({ live: true, message: makeMessage({ status: 'streaming', blocks: [] }) })} />,
    )
    expect(screen.getByRole('status', { name: '正在生成' })).toBeTruthy()
    waiting.unmount()

    // Active running tool + thinking selector disabled due to live.
    const runningCall = makeToolCall({
      callId: 'run-1',
      toolName: 'artifact.patch',
      status: 'running',
      summary: '正在修改章节',
    })
    const activeView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [
              { type: 'thinking', text: '思考内容' },
              { type: 'toolCall', callId: 'run-1' },
            ],
            toolCalls: [runningCall],
          }),
          thinkingIntensity: 3,
        })}
      />,
    )
    expect(activeView.getByText('思考过程')).toBeTruthy()
    expect(activeView.getByText('正在使用 编排作品')).toBeTruthy()
    expect(activeView.getByText(/正在修改章节/)).toBeTruthy()
    expect(activeView.queryByRole('status', { name: '正在整理回复' })).toBeNull()
    activeView.unmount()

    // Live reasoning as the final block auto-opens while thinking and obeys summary mode.
    const streamingThinking = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'thinking', text: 'stream thinking text' }],
          }),
        })}
      />,
    )
    expect(streamingThinking.getByText('正在思考')).toBeTruthy()
    expect(streamingThinking.getByText('stream thinking text')).toBeTruthy()
    streamingThinking.rerender(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          reasoningSummaryMode: 'off',
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'thinking', text: 'stream thinking text' }],
          }),
        })}
      />,
    )
    expect(streamingThinking.getByRole('button', { name: /正在思考/ }).getAttribute('aria-expanded')).toBe('false')
    streamingThinking.unmount()

    // Active artifact draft (completed draft operation while live).
    const draftCall = makeToolCall({
      callId: 'draft-1',
      toolName: 'artifact.create',
      status: 'completed',
      artifactOperation: 'draft',
      summary: '草稿',
    })
    const draftView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'toolCall', callId: 'draft-1' }],
            toolCalls: [draftCall],
          }),
        })}
      />,
    )
    expect(draftView.getByText('正在编排作品')).toBeTruthy()
    expect(draftView.getByText(/正在整理作品，尚未保存/)).toBeTruthy()
    draftView.unmount()

    // Completed last tool triggers post-tool continuation indicator.
    const continuationView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'toolCall', callId: 'done-1' }],
            toolCalls: [makeToolCall({ callId: 'done-1', summary: '已完成搜索' })],
          }),
        })}
      />,
    )
    expect(continuationView.getByRole('status', { name: '正在整理回复' })).toBeTruthy()
    expect(continuationView.getByText('已完成搜索')).toBeTruthy()
    continuationView.unmount()

    // Inline approval card for a block call, and trailing approval for unrendered call.
    const inlineApproval = makeApproval('ap-1')
    const approvalView = render(
      <AssistantMessageItem
        {...assistantProps({
          approvals: [inlineApproval],
          message: makeMessage({
            blocks: [
              { type: 'text', text: 'Before approval' },
              { type: 'toolCall', callId: 'ap-1' },
            ],
            toolCalls: [makeToolCall({ callId: 'ap-1', status: 'awaitingApproval' })],
          }),
        })}
      />,
    )
    expect(approvalView.getByText('Before approval')).toBeTruthy()
    expect(approvalView.getAllByRole('region', { name: '工具授权请求' })).toHaveLength(1)
    approvalView.unmount()

    const trailingView = render(
      <AssistantMessageItem
        {...assistantProps({
          approvals: [makeApproval('trailing-call', { headline: '尾部审批' })],
          message: makeMessage({ blocks: [{ type: 'text', text: 'Main text' }], toolCalls: [] }),
        })}
      />,
    )
    expect(trailingView.getByRole('heading', { name: '尾部审批' })).toBeTruthy()
    trailingView.unmount()

    // Missing call and non-rendered tool blocks produce nothing.
    const missingView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            blocks: [
              { type: 'toolCall', callId: 'missing' },
              { type: 'toolCall', callId: 'weird-call' },
              { type: 'thinking', text: '   ' },
              { type: 'text', text: '   ' },
            ],
            toolCalls: [makeToolCall({ callId: 'weird-call', status: 'weird' as ToolCallSummary['status'] })],
          }),
        })}
      />,
    )
    expect(missingView.queryByText('missing')).toBeNull()
    missingView.unmount()
    void user
  })

  it('renders timeline tools, artifact action, compute result and text citations', async () => {
    const user = userEvent.setup()
    const onOpenWorkspace = mock(() => {})
    const onOpenSources = mock((_: SourceBindingView[], __?: string | null) => {})
    const source = makeSource('A1')
    const callA = makeToolCall({ callId: 'c1', toolName: 'web.search', summary: '查询 A' })
    const callB = makeToolCall({
      callId: 'c2',
      toolName: 'artifact.create',
      summary: '已生成作品',
      sideEffectCommitted: true,
      artifactId: 'art-1',
      artifactTitle: '季度报告',
      artifactType: 'markdown',
      artifactOperation: 'create',
      computeResult: makeComputeResult(),
    })
    const view = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            content: 'Full answer copy',
            blocks: [
              { type: 'toolCall', callId: 'c1' },
              { type: 'toolCall', callId: 'c2' },
              { type: 'text', text: 'Answer with [A1] citation' },
            ],
            toolCalls: [callA, callB],
          }),
          boundSources: [source],
          onOpenWorkspace,
          onOpenSources,
        })}
      />,
    )
    expect(view.getByText('查询 A')).toBeTruthy()
    expect(view.getByText('已生成作品')).toBeTruthy()
    expect(view.getByText('Python 隔离计算')).toBeTruthy()
    expect(view.getByText(/季度报告/)).toBeTruthy()
    await user.click(view.getByRole('button', { name: /季度报告/ }))
    expect(onOpenWorkspace).toHaveBeenCalledTimes(1)

    const badge = view.getByRole('button', { name: 'A1 · Example (example.com)' })
    fireEvent.click(badge)
    expect(onOpenSources).toHaveBeenCalledWith([source], 'A1')
    await user.click(view.getByRole('button', { name: '1 条来源' }))
    expect(onOpenSources).toHaveBeenLastCalledWith([source], null)

    // Artifact action without title falls back to 查看作品; no onOpenWorkspace hides the card.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            blocks: [{ type: 'toolCall', callId: 'c2' }],
            toolCalls: [{ ...callB, artifactTitle: '   ', artifactType: 'html' }],
          }),
          onOpenWorkspace,
        })}
      />,
    )
    expect(view.getByText('查看作品')).toBeTruthy()
    expect(view.getByText(/HTML 页面 · 查看作品/)).toBeTruthy()
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            blocks: [{ type: 'toolCall', callId: 'c2' }],
            toolCalls: [callB],
          }),
        })}
      />,
    )
    expect(view.queryByText(/季度报告/)).toBeNull()
  })

  it('renders tool errors and retry visibility rules', async () => {
    const user = userEvent.setup()
    const onRetry = mock((_: string, __: string) => {})
    const base = assistantProps({
      canRetry: true,
      onRetry,
      message: makeMessage({ status: 'error', error: null, content: '' }),
    })
    const view = render(<AssistantMessageItem {...base} />)
    expect(screen.getByRole('alert').textContent).toContain('这次没能完成回复，请重试。')
    await user.click(screen.getByRole('button', { name: /重试/ }))
    expect(onRetry).toHaveBeenCalledWith('conv-1', 'msg-1')

    // Generic non-invalid error text.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'internal', message: 'db locked' },
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('内部错误：db locked')

    // Artifact issue with invalid error variants.
    const failedArtifact = makeToolCall({ callId: 'f-art', toolName: 'artifact.patch', status: 'failed' })
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'invalid', message: '这次没能保存' },
            toolCalls: [failedArtifact],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('这次没能保存')
    expect(screen.getByRole('alert').textContent).not.toContain('这次没能完成修改')

    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'invalid', message: '有些内容无法写入' },
            toolCalls: [failedArtifact],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('有些内容无法写入')

    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'invalid', message: 'ambiguous failure' },
            toolCalls: [failedArtifact],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('这次没能完成修改，请查看作品后再试。')
    expect(screen.getByRole('button', { name: /重试/ })).toBeTruthy()

    // Committed artifact write prefixes failure and blocks retry through side-effect tool.
    const committed = makeToolCall({
      callId: 'c-art',
      toolName: 'artifact.create',
      status: 'completed',
      sideEffectCommitted: true,
      artifactOperation: 'create',
      artifactId: 'art-1',
      artifactTitle: '报告',
    })
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'internal', message: 'stream broke' },
            toolCalls: [committed],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('作品已写入，但后续回复失败。')
    expect(screen.queryByRole('button', { name: /重试/ })).toBeNull()

    // canRetry false also hides retry.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: false,
          message: makeMessage({ status: 'error', error: null }),
        })}
      />,
    )
    expect(screen.queryByRole('button', { name: /重试/ })).toBeNull()
  })

  it('covers timeline warning, active, preparing and non-prominent tool row styles', () => {
    const failed = makeToolCall({ callId: 'f-art', toolName: 'artifact.create', status: 'failed' })
    const ok = makeToolCall({ callId: 'ok-1', toolName: 'web.search', status: 'completed', summary: '' })
    const warnView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'error',
            toolCalls: [failed, ok],
            blocks: [
              { type: 'toolCall', callId: 'f-art' },
              { type: 'toolCall', callId: 'ok-1' },
            ],
          }),
        })}
      />,
    )
    expect(warnView.container.querySelector('.bg-warning')).toBeTruthy()
    warnView.unmount()

    const running = makeToolCall({ callId: 'run-1', toolName: 'artifact.patch', status: 'running', summary: '' })
    const done = makeToolCall({ callId: 'done-2', toolName: 'web.search', status: 'completed', summary: 'Done search' })
    const activeView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            toolCalls: [running, done],
            blocks: [
              { type: 'toolCall', callId: 'run-1' },
              { type: 'toolCall', callId: 'done-2' },
            ],
          }),
        })}
      />,
    )
    expect(activeView.container.querySelector('.bg-accent')).toBeTruthy()
    activeView.unmount()

    const preparing = makeToolCall({ callId: 'prep-1', toolName: 'web.fetch', status: 'preparing', summary: '' })
    const prepView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'streaming',
            toolCalls: [preparing, ok],
            blocks: [
              { type: 'toolCall', callId: 'prep-1' },
              { type: 'toolCall', callId: 'ok-1' },
            ],
          }),
        })}
      />,
    )
    expect(prepView.container.querySelector('.bg-border-control')).toBeTruthy()
    prepView.unmount()

    // Completed row with empty summary is not concise, not active and not prominent -> muted text.
    const emptyDone = makeToolCall({ callId: 'empty-1', toolName: 'web.search', status: 'completed', summary: '' })
    const mutedView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            toolCalls: [emptyDone],
            blocks: [{ type: 'toolCall', callId: 'empty-1' }],
          }),
        })}
      />,
    )
    const mutedSpan = mutedView.container.querySelector('.text-muted-foreground')
    expect(mutedSpan).toBeTruthy()
    mutedView.unmount()
  })

  it('renders cancelled/interrupted footers, copy feedback and details', async () => {
    const user = userEvent.setup()
    const onRetry = mock(() => {})
    const writeText = mock(async (_: string) => {})
    setClipboard(writeText)
    const manualTimers: Array<() => void> = []
    window.setTimeout = ((fn: TimerHandler, ms?: number, ...args: unknown[]) => {
      if (ms === 1600 && typeof fn === 'function') {
        manualTimers.push(() => (fn as (...a: unknown[]) => void)(...args))
        return 555
      }
      return originalSetTimeout(fn, ms, ...args)
    }) as typeof window.setTimeout
    const cleared: number[] = []
    const origClear = window.clearTimeout
    window.clearTimeout = ((id?: number) => {
      if (id === 555) cleared.push(555)
      return origClear(id)
    }) as typeof window.clearTimeout

    const view = render(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({ status: 'cancelled', content: 'Partial answer' }),
        })}
      />,
    )
    expect(screen.getByText('已停止生成')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /重新生成/ }))
    expect(onRetry).toHaveBeenCalledWith('conv-1', 'msg-1')

    const copyBtn = screen.getByRole('button', { name: '复制回复' })
    await act(async () => {
      fireEvent.click(copyBtn)
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制回复' })).toBeTruthy())
    expect(writeText).toHaveBeenCalledWith('Partial answer')
    act(() => {
      manualTimers[0]?.()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '复制回复' })).toBeTruthy())

    // Interrupted streaming message with model name and detailed usage.
    const streamingMessage = makeMessage({
      status: 'streaming',
      content: 'Interrupted answer',
      modelId: 'm1',
      usage: {
        inputTokens: 1000,
        outputTokens: 500,
        reasoningTokens: 120,
        durationMs: 1500,
        tps: 42.5,
      },
    })
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          modelName: 'Test Model',
          message: streamingMessage,
        })}
      />,
    )
    expect(screen.getByText('上次生成被中断，未完成')).toBeTruthy()
    expect(screen.getByTitle('生成速率（Tokens / 秒）').textContent).toBe('42.5 tok/s')
    const detailsBtn = screen.getByRole('button', { name: /消息详情/ })
    expect(detailsBtn.getAttribute('aria-expanded')).toBe('false')
    await user.click(detailsBtn)
    expect(detailsBtn.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText(/模型：/).textContent).toContain('Test Model')
    expect(screen.getByText(/Token 用量：/).textContent).toContain('1,000')
    expect(screen.getByText(/Token 用量：/).textContent).toContain('120')
    expect(screen.getByText(/生成性能：/).textContent).toContain('1.5s')
    expect(screen.getByText(/生成性能：/).textContent).toContain('42.5 tok/s')

    // Usage without reasoning tokens, without tps, or without duration.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          modelName: 'Test Model',
          message: makeMessage({
            status: 'done',
            content: 'Answer',
            usage: { inputTokens: 1, outputTokens: 2, reasoningTokens: 0, durationMs: 800, tps: null },
          }),
        })}
      />,
    )
    expect(screen.getByText(/Token 用量：/).textContent).not.toContain('思考')
    expect(screen.getByText(/生成性能：/).textContent).toContain('800ms')
    expect(screen.getByText(/生成性能：/).textContent).not.toContain('·')

    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            content: 'Answer',
            usage: { inputTokens: 3, outputTokens: 4, tps: 9.7, durationMs: null },
          }),
        })}
      />,
    )
    expect(screen.getByText(/生成性能：/).textContent).toContain('9.7 tok/s')

    // Usage with neither tps nor duration hides performance line.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            content: 'Answer',
            usage: { inputTokens: 5, outputTokens: 6 },
          }),
        })}
      />,
    )
    expect(screen.queryByText(/生成性能：/)).toBeNull()

    // Unmount with pending copy timer clears it.
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '复制回复' }))
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制回复' })).toBeTruthy())
    view.unmount()
    expect(cleared).toContain(555)

    // Clipboard rejection is swallowed.
    setClipboard(mock(async () => Promise.reject(new Error('denied'))))
    const failView = render(
      <AssistantMessageItem
        {...assistantProps({ message: makeMessage({ status: 'done', content: 'Copy me' }) })}
      />,
    )
    await act(async () => {
      fireEvent.click(failView.getByRole('button', { name: '复制回复' }))
      await Promise.resolve()
    })
    expect(failView.getByRole('button', { name: '复制回复' })).toBeTruthy()
    failView.unmount()

    // Non-retryable interrupted message hides retry.
    const running = makeToolCall({ callId: 'r', status: 'running' })
    const blockedView = render(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'toolCall', callId: 'r' }],
            toolCalls: [running],
          }),
        })}
      />,
    )
    expect(blockedView.queryByRole('button', { name: /重新生成/ })).toBeNull()
    blockedView.unmount()
  })

  it('renders two thinking blocks and real reasoning tokens for a single block', () => {
    const single = render(
      <AssistantMessageItem
        {...assistantProps({
          modelName: 'M',
          message: makeMessage({
            status: 'done',
            content: 'Done',
            reasoningContent: 'step one',
            blocks: [{ type: 'thinking', text: 'step one' }, { type: 'text', text: 'Done' }],
            usage: { inputTokens: 1, outputTokens: 2, reasoningTokens: 55 },
          }),
        })}
      />,
    )
    expect(single.getByText('思考过程')).toBeTruthy()
    expect(single.container.textContent).toContain('55')
    single.unmount()

    const multi = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            content: 'Done',
            blocks: [
              { type: 'thinking', text: 'first' },
              { type: 'thinking', text: 'second' },
              { type: 'text', text: 'Done' },
            ],
            usage: { inputTokens: 1, outputTokens: 2, reasoningTokens: 55 },
          }),
        })}
      />,
    )
    expect(multi.getAllByText('思考过程')).toHaveLength(2)
    multi.unmount()
  })
})

describe('MessageItem wrapper', () => {
  it('renders user and assistant messages through the error boundary wrapper', () => {
    const userMsg = makeMessage({ id: 'u1', role: 'user', content: 'User text' })
    const assistantMsg = makeMessage({ id: 'a1', role: 'assistant', content: 'Assistant text' })
    const { container } = render(
      <ul>
        <MessageItem
          {...assistantProps({
            message: userMsg,
          })}
        />
        <MessageItem
          {...assistantProps({
            message: assistantMsg,
          })}
        />
      </ul>,
    )
    expect(container.textContent).toContain('User text')
    expect(container.textContent).toContain('Assistant text')
  })
})
})

describe('ChatPane workspace drawers: mentions, branch, favorites, variants, compare, context, task editor', () => {
  function assetRecord(
    id: string,
    originalName: string,
    kind: AssetRecord['kind'],
    parseStatus: AssetRecord['parseStatus'],
    parseError: string | null = null,
    mime = 'application/octet-stream',
  ): AssetRecord {
    return {
      id,
      sha256: 'd'.repeat(64),
      originalName,
      kind,
      mime,
      sizeBytes: 10,
      parseStatus,
      parseError,
      meta: null,
      refCount: 1,
      confirmed: true,
      createdAt: 1,
      updatedAt: 1,
    }
  }

  it('searches/verifies mentions, branches retries, toggles favorites and switches variants', async () => {
    const user = userEvent.setup()
    const secondModel = makeModel({ id: 'model-second', remoteId: 'gpt-4.1', name: 'GPT-4.1' })
    ipc.modelsByProvider[fx.providerId] = [makeModel(), secondModel]
    const u1 = makeMessage({ id: 'u-1', role: 'user', content: 'Ask something', createdAt: 10 })
    const a1 = makeMessage({
      id: 'a-1',
      content: 'Assistant answer',
      createdAt: 11,
      parentMessageId: 'u-1',
      variantId: 'variant-abcdef123',
      favorite: false,
    })
    ipc.messagesByConv[fx.convId] = [u1, a1]
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('Ask something')).toBeTruthy()

    // Mentions drawer: search, valid insert with version suffix, invalid and empty responses.
    const candidate = {
      kind: 'conversation' as const,
      id: 'conv-ref-12345678',
      versionId: 'ver-9',
      scope: 'conversation',
      excerptHash: 'h',
      label: '重名会话',
      valid: true,
    }
    ipc.handlers.mention_search_candidates = (args) => {
      expect(args.query).toBe('会话')
      return [candidate, { ...candidate, id: 'bad-12345678', valid: false, error: '无权限' }]
    }
    await user.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
    await user.click(screen.getByRole('menuitem', { name: '@ 引用上下文' }))
    fireEvent.change(screen.getByPlaceholderText(/输入关键词检索/), { target: { value: '会话' } })
    await user.click(screen.getByRole('button', { name: '检索 @ 引用' }))
    await waitFor(() => expect(screen.getAllByText(/\[conversation\] 重名会话/).length).toBe(2))
    expect(screen.getByRole('button', { name: '无权限' }).hasAttribute('disabled')).toBe(true)
    let verifyResult: unknown = [{ ...candidate, label: '重名会话', versionId: 'ver-9', valid: true }]
    ipc.handlers.mention_resolve_and_verify = () => verifyResult
    await user.click(screen.getByRole('button', { name: '校验并插入' }))
    await waitFor(() =>
      expect(getState().drafts[fx.convId]?.text).toContain('@[重名会话](conversation:conv-ref-12345678@ver-9)'),
    )
    expect(screen.getByText('已校验并插入 @ 引用：重名会话')).toBeTruthy()
    verifyResult = [{ ...candidate, valid: false, error: '已过期' }]
    await user.click(screen.getByRole('button', { name: '校验并插入' }))
    await waitFor(() => expect(screen.getByText('引用校验拦截：已过期')).toBeTruthy())
    verifyResult = []
    await user.click(screen.getByRole('button', { name: '校验并插入' }))
    await waitFor(() => expect(screen.getByText('引用校验拦截：无权限或已过期')).toBeTruthy())

    // Branch drawer: choose a model, start retry, cancel, success notice, error notice.
    await user.click(screen.getByRole('button', { name: '分支重答' }))
    const modelSelect = screen.getByRole('combobox', { name: '选择分支重答模型' })
    expect((modelSelect as HTMLSelectElement).value).toBe(fx.modelId)
    fireEvent.change(modelSelect, { target: { value: secondModel.id } })
    let resolveBranch: ((value: unknown) => void) | null = null
    let branchRequestId: string | null = null
    ipc.handlers.chat_branch_retry = (args) => {
      branchRequestId = String(args.requestId)
      return new Promise((resolve) => {
        resolveBranch = resolve
      })
    }
    await user.click(screen.getByRole('button', { name: '以此模型分支重答' }))
    await waitFor(() => expect(branchRequestId).toBeTruthy())
    expect(ipc.calls.some((c) => c.cmd === 'chat_branch_retry' && c.args.modelId === secondModel.id)).toBe(true)
    await user.click(screen.getByRole('button', { name: '取消分支重答' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_cancel' && c.args.requestId === branchRequestId)).toBe(true),
    )
    await act(async () => {
      resolveBranch?.(makeMessage({ id: 'branch-msg', content: 'branch', createdAt: 12 }))
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(screen.getByText(`已基于消息创建分支变体（模型：${secondModel.id}），未改动全局手选模型`)).toBeTruthy(),
    )
    ipc.handlers.chat_branch_retry = () => Promise.reject(new Error('branch boom'))
    await user.click(screen.getByRole('button', { name: '以此模型分支重答' }))
    await waitFor(() => expect(screen.getByText('branch boom')).toBeTruthy())

    // Fallback request id generation when crypto.randomUUID is unavailable.
    const cryptoObj = globalThis.crypto as Crypto & { randomUUID?: () => string }
    const hadOwnRandomUUID = Object.prototype.hasOwnProperty.call(cryptoObj, 'randomUUID')
    const randomUuidDescriptor = Object.getOwnPropertyDescriptor(cryptoObj, 'randomUUID')
    try {
      Object.defineProperty(cryptoObj, 'randomUUID', { value: undefined, configurable: true, writable: true })
      let fallbackRequestId = ''
      ipc.handlers.chat_branch_retry = (args) => {
        fallbackRequestId = String(args.requestId)
        return makeMessage({ id: 'branch-fallback', content: 'branch fallback', createdAt: 13 })
      }
      await user.click(screen.getByRole('button', { name: '以此模型分支重答' }))
      await waitFor(() => expect(fallbackRequestId.startsWith('branch-')).toBe(true))
    } finally {
      if (hadOwnRandomUUID && randomUuidDescriptor) {
        Object.defineProperty(cryptoObj, 'randomUUID', randomUuidDescriptor)
      } else {
        Reflect.deleteProperty(cryptoObj, 'randomUUID')
      }
    }

    // Cancelling a pending branch request swallows cancel failures.
    let rejectBranchResolve: ((value: unknown) => void) | null = null
    let rejectBranchReqId = ''
    ipc.handlers.chat_branch_retry = (args) => {
      rejectBranchReqId = String(args.requestId)
      return new Promise((resolve) => {
        rejectBranchResolve = resolve
      })
    }
    ipc.handlers.chat_cancel = () => Promise.reject({ kind: 'internal', message: 'cancel down' })
    await user.click(screen.getByRole('button', { name: '以此模型分支重答' }))
    await waitFor(() => expect(rejectBranchReqId).toBeTruthy())
    const cancelCallsBefore = ipc.calls.filter((c) => c.cmd === 'chat_cancel').length
    await user.click(screen.getByRole('button', { name: '取消分支重答' }))
    await waitFor(() =>
      expect(ipc.calls.filter((c) => c.cmd === 'chat_cancel').length).toBeGreaterThan(cancelCallsBefore),
    )
    await act(async () => {
      rejectBranchResolve?.(makeMessage({ id: 'branch-after-cancel', content: 'after cancel', createdAt: 14 }))
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByRole('button', { name: '取消分支重答' })).toBeNull())
    ipc.handlers.chat_cancel = () => null

    // Favorites toggle both directions (user and assistant messages).
    ipc.handlers.message_set_favorite = () => null
    const favButtons = () => screen.getAllByRole('button', { name: '收藏' })
    const unfavButtons = () => screen.queryAllByRole('button', { name: '取消收藏' })
    expect(favButtons().length).toBeGreaterThan(1)
    await user.click(favButtons()[1]!)
    await waitFor(() => expect(screen.getByText('已收藏该消息')).toBeTruthy())
    await user.click(unfavButtons()[0]!)
    await waitFor(() => expect(screen.getByText('已取消消息收藏')).toBeTruthy())
    await user.click(favButtons()[0]!)
    await waitFor(() => expect(screen.getByText('已收藏该消息')).toBeTruthy())
    await user.click(unfavButtons()[0]!)
    await waitFor(() => expect(screen.getByText('已取消消息收藏')).toBeTruthy())

    // Variant switches (original and variant).
    ipc.handlers.message_select_variant = () => null
    await user.click(screen.getByRole('button', { name: /切回原回复/ }))
    await waitFor(() => expect(screen.getByText('已切换回原回复分支')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: /切分支 varian/ }))
    await waitFor(() => expect(screen.getByText(/已切换至对话分支变体/)).toBeTruthy())
    view.unmount()
  })

  it('renders context panel and parallel compare flows including failures and restored runs', async () => {
    const user = userEvent.setup()
    const secondModel = makeModel({ id: 'model-compare-2', remoteId: 'm2', name: 'Second Model' })
    ipc.modelsByProvider[fx.providerId] = [makeModel(), secondModel]
    await seedStore()

    const run = {
      id: 'cmp-1',
      conversationId: fx.convId,
      runIds: ['r1', 'r2'],
      budget: 5000,
      reserved: 3000,
      usage: 0,
      status: 'awaiting_synthesis' as const,
      branches: [
        { runId: 'r1', modelId: fx.modelId, status: 'done' as const, content: 'Branch A', usageTokens: 20, error: null },
        { runId: 'r2', modelId: secondModel.id, status: 'done' as const, content: 'Branch B', usageTokens: 30, error: null },
      ],
      createdAt: 1,
      updatedAt: 1,
    }
    ipc.handlers.compare_run_list = () => [run]
    ipc.handlers.compare_run_start = () => ({ ...run, status: 'running' as const, branches: [] })
    ipc.handlers.compare_run_get = () => run
    ipc.handlers.context_plan_inspect = () => ({
      conversationId: fx.convId,
      budgetTokens: 4000,
      tokenEstimate: 120,
      pinned: [],
      excluded: [],
      summaryRevision: 1,
      summaryText: '摘要',
      items: [],
    })

    const view = render(<ChatPane />)
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'compare_run_list')).toBe(true))

    // Context drawer renders ContextControlPanel.
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    expect(await screen.findByText('上下文用量与控制')).toBeTruthy()
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'context_plan_inspect')).toBe(true))
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))

    // Compare sheet: budget input, model toggles, restored run panel, start compare success.
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '多模型并行比较' }))
    expect(await screen.findByText('多模型并行比较')).toBeTruthy()
    expect(await screen.findByRole('region', { name: '多模型并行比较' })).toBeTruthy()
    const budgetInput = screen.getByRole('spinbutton')
    fireEvent.change(budgetInput, { target: { value: '6000' } })
    expect((budgetInput as HTMLInputElement).value).toBe('6000')
    fireEvent.change(budgetInput, { target: { value: '0' } })
    expect((budgetInput as HTMLInputElement).value).toBe('4000')
    await user.click(screen.getByRole('button', { name: 'Second Model' }))
    await user.click(screen.getByRole('button', { name: 'Second Model' }))
    await user.click(screen.getByRole('button', { name: 'GPT-4o' }))
    await user.click(screen.getByRole('button', { name: 'Second Model' }))
    let startArgs: Record<string, unknown> | null = null
    ipc.handlers.compare_run_start = (args) => {
      startArgs = args
      return { ...run, status: 'awaiting_synthesis' }
    }
    await user.click(screen.getByRole('button', { name: '发起并行比较' }))
    await waitFor(() => expect(startArgs).toBeTruthy())
    expect(startArgs).toMatchObject({ conversationId: fx.convId, budgetTokens: 4000 })
    await waitFor(() => expect(screen.queryByText('多模型并行比较')).toBeTruthy())

    // Start compare failure notice.
    ipc.handlers.compare_run_start = () => Promise.reject({ kind: 'internal', message: 'compare failed' })
    await user.click(screen.getByRole('button', { name: '发起并行比较' }))
    await waitFor(() => expect(screen.getByText('compare failed')).toBeTruthy())

    // Restored run is cleared when the returned run belongs to another conversation.
    ipc.handlers.compare_run_list = () => [{ ...run, id: 'other-run', conversationId: 'other-conv' }]
    const otherView = render(<ChatPane />)
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === 'compare_run_list').length).toBeGreaterThan(1))
    await act(async () => {
      await Promise.resolve()
    })
    otherView.unmount()
    view.unmount()

    // Too few models error.
    ipc.modelsByProvider[fx.providerId] = [makeModel()]
    await seedStore()
    const singleView = render(<ChatPane />)
    await waitFor(() => expect(screen.getByRole('button', { name: '创作工具与专题研究' })).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '多模型并行比较' }))
    await user.click(screen.getByRole('button', { name: '发起并行比较' }))
    await waitFor(() => expect(screen.getByText('并行比较至少需要 2 个可用模型')).toBeTruthy())
    singleView.unmount()
  })

  it('renders task editor controls and wires update, resume, open-version and error callbacks', async () => {
    const user = userEvent.setup()
    const onOpenWorkspace = mock(() => {})
    const task: ConversationTask = {
      ...makeTask({ id: 'task-editor', status: 'interrupted', title: '可编辑任务' }),
      steps: [
        {
          id: 'step-1',
          seq: 1,
          title: '已完成步骤',
          status: 'completed',
          detail: null,
          toolCallId: null,
          sideEffectCommitted: false,
          outputVersionId: 'version-12345678',
          updatedAt: 1,
        },
        {
          id: 'step-2',
          seq: 2,
          title: '待处理步骤',
          status: 'pending',
          detail: null,
          toolCallId: null,
          sideEffectCommitted: false,
          updatedAt: 1,
        },
      ],
    }
    ipc.tasksByConv[fx.convId] = [task]
    await seedStore()
    const view = render(<ChatPane onOpenWorkspace={onOpenWorkspace} />)
    await waitFor(() => expect(screen.getByRole('region', { name: '任务进度：可编辑任务' })).toBeTruthy())

    await user.click(screen.getByRole('button', { name: '任务步骤控制' }))
    expect(await screen.findByRole('region', { name: '任务步骤控制' })).toBeTruthy()
    expect(screen.getByRole('button', { name: '收起步骤控制' })).toBeTruthy()

    // Open intermediate artifact version callback (notice shows directly above composer).
    await user.click(screen.getByRole('button', { name: /打开中间产物 version-/ }))
    expect(onOpenWorkspace).toHaveBeenCalledTimes(1)
    expect(screen.getByText('已定位保存的中间产物版本 version-')).toBeTruthy()

    // Update task step triggers onUpdated callback.
    ipc.handlers.task_progress_skip_step = () => ({
      ...task,
      steps: task.steps.map((s) => (s.id === 'step-2' ? { ...s, status: 'skipped' as never } : s)),
    })
    const beforeTaskCalls = ipc.calls.filter((c) => c.cmd === 'task_progress_list').length
    await user.click(screen.getByRole('button', { name: '跳过' }))
    await waitFor(() => expect(screen.getByText('已更新任务步骤状态并同步运行上下文')).toBeTruthy())
    expect(ipc.calls.filter((c) => c.cmd === 'task_progress_list').length).toBeGreaterThan(beforeTaskCalls)

    // Resume execute failure surfaces sendError.
    ipc.handlers.task_progress_prepare_resume = () => Promise.reject(new Error('resume boom'))
    await user.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(screen.getByText('resume boom')).toBeTruthy())

    // Resume execute success reloads tasks and sends the resume prompt.
    let sendArgs: Record<string, unknown> | null = null
    ipc.handlers.task_progress_prepare_resume = (args) => ({
      task: { ...task, id: String(args.taskId), status: 'running' },
      resumePrompt: '继续执行任务',
    })
    ipc.handlers.chat_send = (args) => {
      sendArgs = args
      return { requestId: 'req-resume', userMessageId: 'ru-1', assistantMessageId: 'ra-1' }
    }
    await user.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(sendArgs).toMatchObject({ content: '继续执行任务' }))
    view.unmount()
  })
})

describe('ChatPane redacted preview, evidence, capture and ephemeral behaviors', () => {
  function assetRecord(
    id: string,
    originalName: string,
    kind: AssetRecord['kind'],
    parseStatus: AssetRecord['parseStatus'],
    parseError: string | null = null,
    mime = 'application/octet-stream',
  ): AssetRecord {
    return {
      id,
      sha256: 'e'.repeat(64),
      originalName,
      kind,
      mime,
      sizeBytes: 10,
      parseStatus,
      parseError,
      meta: null,
      refCount: 1,
      confirmed: true,
      createdAt: 1,
      updatedAt: 1,
    }
  }

  it('inspects redacted request previews with slices, notices, error shapes and stale responses', async () => {
    const user = userEvent.setup()
    await seedStore()
    const view = render(<ChatPane />)
    const dropzone = view.container.firstElementChild as HTMLElement

    const img = assetRecord('asset-redact', 'redact.png', 'image', 'parsed', null, 'image/png')
    ipc.handlers.attachment_import_bytes = () => ({ assets: [img], rejected: [] })
    ipc.handlers.attachment_preview = () => ({
      asset: img,
      textPreview: null,
      pageCount: null,
      sheetNames: [],
      rowCount: null,
      colCount: null,
      width: 10,
      height: 20,
      imageDataUrl: 'data:image/png;base64,QQ==',
      warnings: [],
    })
    fireDrop(dropzone, [fakeUpload('redact.png', 10, 'image/png')])
    await waitFor(() => expect(screen.getByText('redact.png')).toBeTruthy())
    await waitFor(() => expect(view.container.querySelector('img[alt="redact.png"]')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '预览 redact.png（图片）' }))
    const dialog = await screen.findByRole('dialog', { name: '附件预览：redact.png' })
    await user.click(within(dialog).getByRole('button', { name: '确定' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

    const attached = makeAttachedSource('S1', 'https://example.com/redact', 'Redact source')
    updateDraftSources(fx.convId, [attached])
    updateDraftTempSearchProvider(fx.convId, fx.searchId)
    updateDraftText(fx.convId, '请查看脱敏请求')
    const target = {
      conversationId: fx.convId,
      artifactId: 'art-redact',
      versionId: 'v1',
      artifactTitle: '目标',
      artifactType: 'markdown' as const,
      target: { kind: 'wholeDocument' as const },
      originalHash: 'h',
      originalFragment: 'frag',
    }
    setPendingArtifactTarget(target)

    const calls: Array<Record<string, unknown>> = []
    let mode: 'blocked' | 'trimmed' | 'plain' | 'error' | 'object' | 'objectNull' | 'string' | 'deferred' = 'blocked'
    let deferredResolvers: Array<(value: unknown) => void> = []
    const previewFor = (overrides: Record<string, unknown>) => ({
      requestId: 'rp-1',
      conversationId: fx.convId,
      ephemeral: false,
      modelId: fx.modelId,
      redactedPreview: { messages: [{ role: 'user', content: '***' }] },
      redactedSegments: 1,
      estimatedBytes: 20,
      blockedReason: null,
      budgetTokens: null,
      trimmed: false,
      ...overrides,
    })
    ipc.handlers.chat_preview_redacted_request = (args) => {
      calls.push(args)
      if (mode === 'blocked') return previewFor({ blockedReason: '预算不足' })
      if (mode === 'trimmed') return previewFor({ trimmed: true, budgetTokens: 100 })
      if (mode === 'plain') return previewFor({})
      if (mode === 'error') return Promise.reject(new Error('redact boom'))
      if (mode === 'object') return Promise.reject({ message: '对象错误' })
      if (mode === 'objectNull') return Promise.reject({ message: null })
      if (mode === 'string') return Promise.reject('字符串错误')
      return new Promise((resolve) => deferredResolvers.push(resolve))
    }

    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(screen.getByText('上下文预算已阻断发送：预算不足')).toBeTruthy())
    expect(screen.getByRole('alert').textContent).toContain('上下文预算阻断：预算不足')
    expect(calls[0]).toMatchObject({
      conversationId: fx.convId,
      modelId: fx.modelId,
      draftContent: '请查看脱敏请求',
      ephemeral: false,
      editTarget: target,
      searchProviderId: fx.searchId,
      webSearchEnabled: true,
      toolApprovalPolicy: 'ask',
    })
    expect(calls[0]?.attachments).toEqual([{ assetId: 'asset-redact', slice: { includeAsImage: true } }])
    expect(calls[0]?.sources).toHaveLength(1)
    expect(screen.getByText(/"role": "user"/)).toBeTruthy()

    mode = 'trimmed'
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(screen.getByText('上下文已按预算裁剪后生成请求预览')).toBeTruthy())
    expect(screen.getByText(/上下文已按预算裁剪（预算 100 tokens）/)).toBeTruthy()

    mode = 'plain'
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(screen.queryByText('上下文已按预算裁剪后生成请求预览')).toBeNull())

    mode = 'error'
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(screen.getByText('redact boom')).toBeTruthy())
    mode = 'object'
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(screen.getByText('对象错误')).toBeTruthy())
    mode = 'objectNull'
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(screen.getByText('脱敏预览失败')).toBeTruthy())
    mode = 'string'
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(screen.getByText('脱敏预览失败')).toBeTruthy())

    // Stale first response is ignored once a newer request starts.
    mode = 'deferred'
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(deferredResolvers.length).toBe(2))
    await act(async () => {
      deferredResolvers[1]?.(previewFor({ redactedPreview: { newer: true } }))
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByText(/"newer": true/)).toBeTruthy())
    await act(async () => {
      deferredResolvers[0]?.(previewFor({ redactedPreview: { older: true } }))
      await Promise.resolve()
    })
    expect(screen.queryByText(/"older": true/)).toBeNull()

    // Removing the pending edit target invokes the composer callback.
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
    await user.click(screen.getByRole('button', { name: '移除修改目标' }))
    await waitFor(() => expect(getState().pendingArtifactTarget).toBeNull())
    view.unmount()
  })

  it('verifies evidence claims, jumps to snapshots, refreshes snapshots and handles empty sources', async () => {
    const user = userEvent.setup()
    const onOpenSources = mock((_: SourceBindingView[], __?: string | null) => {})
    const source = makeSource({ localLabel: 'A1' })
    const assistant = makeMessage({
      id: 'ev-a',
      content: '这是一个需要核查的主张',
      createdAt: 20,
      sources: [],
    })
    const userMsg = makeMessage({ id: 'ev-u', role: 'user', content: 'Question', createdAt: 19 })
    ipc.messagesByConv[fx.convId] = [userMsg, assistant]
    ipc.sourcesByMessage[assistant.id] = [source]
    let verifyArgs: Record<string, unknown> | null = null
    ipc.handlers.evidence_verify_claims = (args) => {
      verifyArgs = args
      return [
        {
          claimId: 'claim-1',
          snapshotId: 'snap-1',
          bindingId: 'bind-1',
          verdict: 'verified',
          detail: '证据一致',
          snapshotRefs: [
            {
              snapshotId: 'snap-1',
              bindingId: 'bind-1',
              range: { start: 1, end: 2, quote: 'quote' },
              supportsClaim: true,
            },
            {
              snapshotId: 'snap-2',
              bindingId: 'bind-2',
              range: null,
              supportsClaim: false,
            },
          ],
        },
      ]
    }
    ipc.handlers.sources_for_message = () => [source]
    ipc.handlers.evidence_locate_quote = (args) => {
      if (args.snapshotId === 'snap-1') return { start: 1, end: 2, quote: '定位文本' }
      return { quote: '无范围' }
    }
    const preview = {
      id: 'preview-1',
      oldSnapshotId: 'snap-1',
      newHash: 'hash-new',
      diff: [{ kind: 'added' as const, text: 'new line' }],
      bindingId: 'bind-1',
      changed: true,
      offlineFallback: false,
      confirmed: false,
    }
    ipc.handlers.source_snapshot_refresh = () => preview
    ipc.handlers.source_binding_confirm_update = () => ({ ...preview, confirmed: true })
    await seedStore()
    const view = render(<ChatPane onOpenSources={onOpenSources} />)
    expect(await screen.findByText('这是一个需要核查的主张')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(
      within(screen.getByRole('dialog', { name: '更多创作工具' })).getByRole('button', { name: '证据核查' }),
    )
    await user.click(screen.getByRole('button', { name: '核查当前回答依据' }))
    await waitFor(() => expect(verifyArgs).toBeTruthy())
    expect(verifyArgs).toMatchObject({
      conversationId: fx.convId,
      claims: [{ snapshotIds: ['snap-1'] }],
    })
    await waitFor(() => expect(screen.getByText('证据一致')).toBeTruthy())

    const locateButtons = screen.getAllByRole('button', { name: '定位原文' })
    expect(locateButtons.length).toBe(2)
    await user.click(locateButtons[0]!)
    await waitFor(() => expect(onOpenSources).toHaveBeenCalledWith([source], 'A1'))
    await waitFor(() =>
      expect(screen.getByText('已定位来源快照 snap-1（字符 1-2）')).toBeTruthy(),
    )
    await user.click(screen.getAllByRole('button', { name: '定位原文' })[1]!)
    await waitFor(() => expect(screen.getByText('已定位来源快照 snap-2')).toBeTruthy())

    // Source lookup failure after locating a snapshot is swallowed.
    ipc.handlers.sources_for_message = () => Promise.reject({ kind: 'internal', message: 'locate sources down' })
    await user.click(screen.getAllByRole('button', { name: '定位原文' })[0]!)
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'sources_for_message')).toBe(true))
    ipc.handlers.sources_for_message = () => [source]

    const refreshButtons = screen.getAllByRole('button', { name: '重新抓取' })
    await user.click(refreshButtons[0]!)
    await waitFor(() => expect(screen.getByText('来源内容有更新，请确认是否替换引用绑定')).toBeTruthy())
    expect(screen.getByText(/new line/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /确认换绑/ }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'source_binding_confirm_update' && c.args.confirm === true)).toBe(true),
    )
    view.unmount()

    // sourcesForMessage failure falls back to message.sources, and zero snapshots shows notice.
    ipc.messagesByConv[fx.convId] = [
      userMsg,
      makeMessage({
        id: 'ev-b',
        content: 'Fallback claim',
        createdAt: 21,
        sources: [
          {
            id: 'snap-fallback',
            title: 'Source',
            url: 'https://example.com',
            snippet: 's',
            publishedAt: null,
            retrievedAt: 1,
            providerId: fx.searchId,
            providerName: 'Exa',
            query: 'q',
          },
        ],
      }),
    ]
    ipc.handlers.sources_for_message = () => Promise.reject({ kind: 'internal', message: 'sources down' })
    ipc.handlers.sources_for_messages = () => ({})
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    const fallbackView = render(<ChatPane />)
    expect(await screen.findByText('Fallback claim')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(
      within(screen.getByRole('dialog', { name: '更多创作工具' })).getByRole('button', { name: '证据核查' }),
    )
    await user.click(screen.getByRole('button', { name: '核查当前回答依据' }))
    await waitFor(() => {
      const call = ipc.calls.filter((c) => c.cmd === 'evidence_verify_claims').at(-1)
      expect(call?.args.claims).toMatchObject([{ snapshotIds: ['snap-fallback'] }])
    })
    fallbackView.unmount()

    // No assistant message and empty snapshots -> fallback claim text and unverified notice.
    ipc.messagesByConv[fx.convId] = [userMsg]
    await act(async () => {
      await loadMessages(fx.convId, { resetWindow: true })
    })
    ipc.handlers.evidence_verify_claims = () => []
    const noAssistantView = render(<ChatPane />)
    expect(await screen.findByText('Question')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(
      within(screen.getByRole('dialog', { name: '更多创作工具' })).getByRole('button', { name: '证据核查' }),
    )
    await user.click(screen.getByRole('button', { name: '核查当前回答依据' }))
    await waitFor(() =>
      expect(screen.getByText('当前回答没有可核查的来源快照，已标记为未核实')).toBeTruthy(),
    )
    const lastVerify = ipc.calls.filter((c) => c.cmd === 'evidence_verify_claims').at(-1)
    expect(lastVerify?.args.claims).toMatchObject([{ claimText: '当前回答主张', snapshotIds: [] }])
    noAssistantView.unmount()
  })

  it('drives screen capture staging, annotation canvas, commit/cancel/error flows', async () => {
    const user = userEvent.setup()
    await seedStore()
    const originalGetContext = HTMLCanvasElement.prototype.getContext
    const originalToDataURL = HTMLCanvasElement.prototype.toDataURL
    const originalImage = globalThis.Image
    const drawCalls: string[] = []
    const fakeCtx = {
      clearRect: () => drawCalls.push('clearRect'),
      drawImage: () => drawCalls.push('drawImage'),
      fillRect: () => drawCalls.push('fillRect'),
      fillStyle: '',
      save: () => {},
      restore: () => {},
      beginPath: () => {},
      moveTo: () => {},
      lineTo: () => {},
      stroke: () => {},
      strokeStyle: '',
      lineWidth: 1,
      lineCap: '',
      lineJoin: '',
    } as unknown as CanvasRenderingContext2D
    let ctxAvailable = true
    HTMLCanvasElement.prototype.getContext = (() =>
      ctxAvailable ? (fakeCtx as never) : null) as unknown as HTMLCanvasElement['getContext']
    HTMLCanvasElement.prototype.toDataURL = (() => 'data:image/png;base64,QUJD') as HTMLCanvasElement['toDataURL']
    const imageInstances: Array<{ onload: (() => void) | null; onerror: (() => void) | null; src: string }> = []
    class FakeImage {
      onload: (() => void) | null = null
      onerror: (() => void) | null = null
      private _src = ''
      set src(value: string) {
        this._src = value
      }
      get src() {
        return this._src
      }
      constructor() {
        imageInstances.push(this as unknown as { onload: (() => void) | null; onerror: (() => void) | null; src: string })
      }
    }
    globalThis.Image = FakeImage as unknown as typeof Image
    try {
      const view = render(<ChatPane />)
      await user.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
      await user.click(screen.getByRole('menuitem', { name: '屏幕截图标注' }))
      expect(screen.getByText('主动双屏区域截图标注与打码')).toBeTruthy()

      const monitorSelect = screen.getByRole('combobox', { name: '截屏显示器' }) as HTMLSelectElement
      fireEvent.change(monitorSelect, { target: { value: 'secondary' } })
      expect((screen.getByRole('spinbutton', { name: '截屏区域 X' }) as HTMLInputElement).value).toBe('1920')
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域 X' }), { target: { value: '20' } })
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域 Y' }), { target: { value: '30' } })
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域宽度' }), { target: { value: '1' } })
      expect((screen.getByRole('spinbutton', { name: '截屏区域宽度' }) as HTMLInputElement).value).toBe('16')
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域高度' }), { target: { value: '1' } })
      expect((screen.getByRole('spinbutton', { name: '截屏区域高度' }) as HTMLInputElement).value).toBe('16')
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域高度' }), { target: { value: '240' } })
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域宽度' }), { target: { value: '320' } })
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域 X' }), { target: { value: '40' } })
      fireEvent.change(screen.getByRole('spinbutton', { name: '截屏区域 Y' }), { target: { value: '50' } })

      let captureArgs: Record<string, unknown> | null = null
      ipc.handlers.capture_screen_region = (args) => {
        captureArgs = args
        return { tempId: 'tmp-1', previewBase64: '', width: 320, height: 240, sha256: 'cap-sha' }
      }
      await user.click(screen.getByRole('button', { name: '捕获选定区域' }))
      await waitFor(() => expect(captureArgs).toBeTruthy())
      expect(captureArgs).toMatchObject({
        request: { region: { displayId: 'secondary', x: 40, y: 50, width: 320, height: 240 }, includeCursor: false },
      })
      await waitFor(() => expect(screen.getByText(/暂存截图：320×240/)).toBeTruthy())
      expect(drawCalls).toContain('clearRect')

      // Capture error message (Error and non-Error fallback).
      ipc.handlers.capture_screen_region = () => Promise.reject(new Error('capture failed'))
      await user.click(screen.getByRole('button', { name: '捕获选定区域' }))
      await waitFor(() => expect(screen.getByText('capture failed')).toBeTruthy())
      ipc.handlers.capture_screen_region = () => Promise.reject('raw failure')
      await user.click(screen.getByRole('button', { name: '捕获选定区域' }))
      await waitFor(() => expect(screen.getByText('区域截屏失败')).toBeTruthy())

      // Stage with preview image and exercise onload/onerror draw callbacks.
      ctxAvailable = true
      ipc.handlers.capture_screen_region = () => ({
        tempId: 'tmp-2',
        previewBase64: 'YWJj',
        width: 400,
        height: 300,
        sha256: 'cap-sha-2',
      })
      await user.click(screen.getByRole('button', { name: '捕获选定区域' }))
      await waitFor(() => expect(imageInstances.length).toBeGreaterThan(0))
      await act(async () => {
        imageInstances[imageInstances.length - 1]?.onload?.()
      })
      expect(drawCalls).toContain('drawImage')
      await act(async () => {
        imageInstances[imageInstances.length - 1]?.onerror?.()
      })

      // Canvas annotation interactions: redact, draw stroke, undo.
      const canvas = screen.getByLabelText('截图标注与打码画布') as HTMLCanvasElement
      canvas.getBoundingClientRect = () =>
        ({ top: 0, left: 0, width: 400, height: 300, bottom: 300, right: 400, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect
      fireEvent.mouseUp(canvas, { clientX: 10, clientY: 10 })
      fireEvent.mouseMove(canvas, { clientX: 20, clientY: 20 })
      fireEvent.mouseDown(canvas, { clientX: 10, clientY: 10 })
      fireEvent.mouseMove(canvas, { clientX: 30, clientY: 30 })
      fireEvent.mouseUp(canvas, { clientX: 50, clientY: 60 })
      expect(screen.getByText(/打码 1 处/)).toBeTruthy()
      await user.click(screen.getByRole('button', { name: '画笔标注' }))
      fireEvent.mouseDown(canvas, { clientX: 10, clientY: 10 })
      fireEvent.mouseMove(canvas, { clientX: 40, clientY: 40 })
      fireEvent.mouseUp(canvas, { clientX: 60, clientY: 80 })
      expect(screen.getByText(/标注 1 笔/)).toBeTruthy()
      await user.click(screen.getByRole('button', { name: '撤销' }))
      expect(screen.getByText(/标注 0 笔/)).toBeTruthy()
      await user.click(screen.getByRole('button', { name: '矩形打码' }))

      // Commit success attaches flattened capture.
      ipc.handlers.capture_commit_annotated = () => ({
        attachmentId: 'cap-12345678',
        sha256: 'commit-sha',
        width: 100,
        height: 80,
      })
      await user.click(screen.getByRole('button', { name: '确认打码并附加' }))
      await waitFor(() =>
        expect(screen.getByText(/已打码扁平化并附加到发送队列/)).toBeTruthy(),
      )
      expect(screen.getByText('capture-100x80.png')).toBeTruthy()

      // Commit error and cancel cleanup.
      await user.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
      await user.click(screen.getByRole('menuitem', { name: '屏幕截图标注' }))
      ipc.handlers.capture_screen_region = () => ({
        tempId: 'tmp-3',
        previewBase64: '',
        width: 100,
        height: 80,
        sha256: 'cap-sha-3',
      })
      await user.click(screen.getByRole('button', { name: '捕获选定区域' }))
      await waitFor(() => expect(screen.getByText(/暂存截图：100×80/)).toBeTruthy())
      ipc.handlers.capture_commit_annotated = () => Promise.reject(new Error('commit failed'))
      await user.click(screen.getByRole('button', { name: '确认打码并附加' }))
      await waitFor(() => expect(screen.getByText('commit failed')).toBeTruthy())
      ipc.handlers.capture_commit_annotated = () => Promise.reject('raw commit')
      await user.click(screen.getByRole('button', { name: '确认打码并附加' }))
      await waitFor(() => expect(screen.getByText('提交截图标注失败')).toBeTruthy())
      ipc.handlers.capture_cancel_temp = () => true
      await user.click(screen.getByRole('button', { name: '取消并清理' }))
      await waitFor(() => expect(screen.getByText('已取消并彻底清理临时截图')).toBeTruthy())
      expect(screen.queryByLabelText('截图标注与打码画布')).toBeNull()

      // Context unavailable branch for canvas drawing.
      ctxAvailable = false
      await user.click(screen.getByRole('button', { name: '捕获选定区域' }))
      await waitFor(() => expect(screen.getByLabelText('截图标注与打码画布')).toBeTruthy())

      // Ephemeral mode blocks committing a previously staged capture.
      ipc.handlers.ephemeral_session_create = () => makeConversation({ id: 'eph-capture-123456', title: '临时' })
      ipc.handlers.ephemeral_session_close = () => true
      await user.click(screen.getByRole('button', { name: '关闭截图标注' }))
      await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
      await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
      await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
      await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
      await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
      await user.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
      await user.click(screen.getByRole('menuitem', { name: '屏幕截图标注' }))
      await user.click(screen.getByRole('button', { name: '确认打码并附加' }))
      await waitFor(() =>
        expect(screen.getByText('临时会话不支持提交截图附件（不会写入本地磁盘）')).toBeTruthy(),
      )
      await user.click(screen.getByRole('button', { name: '关闭截图标注' }))
      await user.click(screen.getByRole('button', { name: '关闭并清空临时会话' }))
      await waitFor(() => expect(screen.queryByTestId('ephemeral-session-banner')).toBeNull())
      view.unmount()
    } finally {
      HTMLCanvasElement.prototype.getContext = originalGetContext
      HTMLCanvasElement.prototype.toDataURL = originalToDataURL
      globalThis.Image = originalImage
    }
  })

  it('handles ephemeral session enable/send/events/validation/rejects/close and teardown', async () => {
    const user = userEvent.setup()
    const ephId = 'eph-1234567890abcdef'
    const ephConv = makeConversation({ id: ephId, title: '临时' })
    ipc.messagesByConv[fx.convId] = [
      makeMessage({ id: 'eph-u', role: 'user', content: '常规问题', createdAt: 1 }),
      makeMessage({
        id: 'eph-a',
        content: '常规回复',
        createdAt: 2,
        parentMessageId: 'eph-u',
        variantId: 'variant-eph',
      }),
    ]
    ipc.handlers.ephemeral_session_create = () => ephConv
    ipc.handlers.ephemeral_session_close = () => true
    ipc.handlers.chat_cancel = () => null
    await seedStore()
    const view = render(<ChatPane />)
    expect(await screen.findByText('常规问题')).toBeTruthy()

    // Enable ephemeral mode via redacted modal tab.
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    const ephemeralCheckbox = screen.getByRole('checkbox', { name: /临时会话模式/ })
    await user.click(ephemeralCheckbox)
    await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
    expect(screen.getByText(/已开启临时会话/)).toBeTruthy()
    const ephDraftKey = `__ephemeral__:${ephId}`
    expect((ephemeralCheckbox as HTMLInputElement).checked).toBe(true)
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))

    // Ephemeral draft & web search toggle route to in-memory draft key.
    const textarea = screen.getByRole('textbox', { name: '消息输入框' })
    await user.type(textarea, '临时问题')
    expect(getState().drafts[ephDraftKey]?.text).toBe('临时问题')
    const webToggle = screen.getByRole('button', { name: /联网搜索已/ })
    await user.click(webToggle)
    await waitFor(() => expect(getState().drafts[ephDraftKey]?.webSearchEnabled).toBe(false))

    // Ephemeral attachment import rejection via hidden file input.
    const hiddenInput = view.container.querySelector('input[type="file"]') as HTMLInputElement
    Object.defineProperty(hiddenInput, 'files', {
      value: [fakeUpload('eph.txt', 5, 'text/plain')],
      configurable: true,
    })
    fireEvent.change(hiddenInput)
    await waitFor(() =>
      expect(screen.getByText('临时会话不支持导入附件（附件不会写入本地磁盘）')).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Send validation rejects sources in ephemeral mode.
    const attached = makeAttachedSource('S1', 'https://example.com/eph', 'Eph source')
    updateDraftSources(ephDraftKey, [attached])
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() =>
      expect(screen.getByText('临时会话不支持附件、来源引用或编辑目标，请移除后再发送')).toBeTruthy(),
    )
    updateDraftSources(ephDraftKey, [])
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Ephemeral send with delta/reasoning/usage/done and stop button.
    let ephSendArgs: Record<string, unknown> | null = null
    let ephChannel: { onmessage?: (event: ChatEvent) => void } | null = null
    ipc.handlers.chat_send = (args) => {
      ephSendArgs = args
      ephChannel = args.onEvent as { onmessage?: (event: ChatEvent) => void }
      return { requestId: 'eph-req-1', userMessageId: 'u', assistantMessageId: 'a' }
    }
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(ephSendArgs).toBeTruthy())
    expect(ephSendArgs).toMatchObject({ conversationId: ephId, content: '临时问题', modelId: fx.modelId })
    await waitFor(() => expect(screen.getByRole('button', { name: '停止生成' })).toBeTruthy())
    await act(async () => {
      ephChannel?.onmessage?.({ type: 'delta', text: '临时回复' })
      ephChannel?.onmessage?.({ type: 'reasoningDelta', text: '临时思考' })
      ephChannel?.onmessage?.({
        type: 'usage',
        inputTokens: 1,
        outputTokens: 2,
        reasoningTokens: 3,
        durationMs: 10,
        tps: 5,
      } as never)
    })
    await waitFor(() => expect(screen.getByText('临时回复')).toBeTruthy())
    ipc.handlers.chat_cancel = () => Promise.reject({ kind: 'internal', message: 'eph cancel down' })
    await user.click(screen.getByRole('button', { name: '停止生成' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_cancel' && c.args.requestId === 'eph-req-1')).toBe(true),
    )
    ipc.handlers.chat_cancel = () => null
    await act(async () => {
      ephChannel?.onmessage?.({ type: 'done' })
    })
    await waitFor(() => expect(screen.queryByRole('button', { name: '停止生成' })).toBeNull())

    // Error event on a second ephemeral send.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 2))
    })
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '会出错')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(ephChannel).toBeTruthy())
    await act(async () => {
      ephChannel?.onmessage?.({
        type: 'error',
        error: { kind: 'provider', message: '临时错误' },
      } as never)
    })
    await waitFor(() => expect(screen.getByText('临时错误')).toBeTruthy())

    // Send rejection path.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 2))
    })
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '发送失败')
    ipc.handlers.chat_send = () => Promise.reject({ kind: 'internal', message: '临时发送失败' })
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getAllByText('临时发送失败').length).toBeGreaterThan(0))
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Ephemeral branch/favorite/variant rejects in branch drawer.
    await user.click(screen.getByRole('button', { name: '分支重答' }))
    await user.click(screen.getByRole('button', { name: '以此模型分支重答' }))
    await waitFor(() => expect(screen.getByText('临时会话不支持分支重答（不会写入本地数据库）')).toBeTruthy())
    await user.click(screen.getAllByRole('button', { name: '收藏' })[0]!)
    await waitFor(() => expect(screen.getByText('临时会话不支持消息收藏（不会写入本地数据库）')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: /切回原回复/ }))
    await waitFor(() => expect(screen.getByText('临时会话不支持切换分支（不会写入本地数据库）')).toBeTruthy())

    // Ephemeral mention reject.
    await user.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
    await user.click(screen.getByRole('menuitem', { name: '@ 引用上下文' }))
    ipc.handlers.mention_search_candidates = () => [
      {
        kind: 'conversation' as const,
        id: 'conv-mention-1234',
        scope: 'conversation',
        excerptHash: 'h',
        label: '临时引用',
        valid: true,
      },
    ]
    await user.click(screen.getByRole('button', { name: '检索 @ 引用' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '校验并插入' })).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '校验并插入' }))
    await waitFor(() =>
      expect(screen.getByText('临时会话不支持 @ 引用（不会读取或写入当前会话绑定）')).toBeTruthy(),
    )

    // Ephemeral compare reject.
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '多模型并行比较' }))
    await user.click(screen.getByRole('button', { name: '发起并行比较' }))
    await waitFor(() => expect(screen.getByText('临时会话不支持并行比较（不会写入本地数据库）')).toBeTruthy())

    // Ephemeral research create + execute rejects.
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    await waitFor(() =>
      expect(screen.getByText('临时会话不支持创建专题研究（不会写入本地数据库）')).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '知道了' }))
    setResearchProgress(fx.convId, {
      runId: 'run-eph',
      batchId: null,
      stage: 'awaitingConfirm',
      budgetUsed: 0,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '临时研究',
    })
    ipc.handlers.research_run_confirm = () => makeRun({ id: 'run-eph', stage: 'searching' })
    await user.click(await screen.findByRole('button', { name: '开始本阶段' }))
    await waitFor(() =>
      expect(screen.getByText('临时会话不支持执行专题研究（不会写入本地数据库）')).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '知道了' }))

    // Ephemeral capture reject.
    await user.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
    await user.click(screen.getByRole('menuitem', { name: '屏幕截图标注' }))
    await user.click(screen.getByRole('button', { name: '捕获选定区域' }))
    await waitFor(() =>
      expect(screen.getByText('临时会话不支持截屏暂存或提交附件（不会写入本地磁盘）')).toBeTruthy(),
    )
    await user.click(screen.getByRole('button', { name: '关闭截图标注' }))

    // Ephemeral redacted preview passes ephemeral flag and null DB-backed fields.
    await user.click(screen.getByRole('button', { name: '上下文与临时脱敏预览' }))
    let redactedArgs: Record<string, unknown> | null = null
    ipc.handlers.chat_preview_redacted_request = (args) => {
      redactedArgs = args
      return {
        requestId: 'rp-eph',
        conversationId: ephId,
        ephemeral: true,
        modelId: fx.modelId,
        redactedPreview: { ephemeral: true },
        redactedSegments: 0,
        estimatedBytes: 10,
        blockedReason: null,
        trimmed: false,
      }
    }
    await user.click(screen.getByRole('button', { name: '查看脱敏请求载荷' }))
    await waitFor(() => expect(redactedArgs).toBeTruthy())
    expect(redactedArgs).toMatchObject({
      conversationId: ephId,
      ephemeral: true,
      attachments: [],
      sources: [],
      editTarget: null,
      activeArtifact: null,
      searchProviderId: null,
      webSearchEnabled: null,
      toolApprovalPolicy: null,
    })

    // Close and teardown ephemeral session.
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
    await user.click(screen.getByRole('button', { name: '关闭并清空临时会话' }))
    await waitFor(() => expect(screen.queryByTestId('ephemeral-session-banner')).toBeNull())
    expect(ipc.calls.some((c) => c.cmd === 'ephemeral_session_close' && c.args.conversationId === ephId)).toBe(true)
    expect(getState().drafts[ephDraftKey]?.text).toBe('')
    expect(screen.getByText('已关闭并清空临时会话内存')).toBeTruthy()
    view.unmount()
  })

  it('auto-closes ephemeral mode on conversation switch and cleans up on unmount', async () => {
    const user = userEvent.setup()
    const conv1 = makeConversation({ id: 'conv-eph-home' })
    const conv2 = makeConversation({ id: 'conv-eph-other', title: 'Other' })
    ipc.conversations = [conv1, conv2]
    fx.convId = conv1.id
    ipc.messagesByConv = { [conv1.id]: [], [conv2.id]: [] }
    ipc.handlers.ephemeral_session_create = () => makeConversation({ id: 'eph-switch-123456', title: '临时' })
    ipc.handlers.ephemeral_session_close = (args) =>
      args.conversationId === 'eph-stale-111111'
        ? Promise.reject({ kind: 'internal', message: 'stale close down' })
        : true
    ipc.handlers.chat_cancel = () => null
    await seedStore()
    const view = render(<ChatPane />)
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
    await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
    await act(async () => {
      selectConversation(conv2.id)
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByTestId('ephemeral-session-banner')).toBeNull())
    expect(screen.getByText('切换会话已自动关闭临时会话并取消在途请求')).toBeTruthy()
    expect(ipc.calls.some((c) => c.cmd === 'ephemeral_session_close' && c.args.conversationId === 'eph-switch-123456')).toBe(true)
    view.unmount()

    // Stale create: two concurrent enable clicks only keep the second session.
    fx.convId = conv1.id
    ipc.conversations = [conv1]
    ipc.messagesByConv = { [conv1.id]: [] }
    let resolveFirst: ((value: unknown) => void) | null = null
    let resolveSecond: ((value: unknown) => void) | null = null
    let createCount = 0
    ipc.handlers.ephemeral_session_create = () => {
      createCount += 1
      return new Promise((resolve) => {
        if (createCount === 1) resolveFirst = resolve
        else resolveSecond = resolve
      })
    }
    const staleView = render(<ChatPane />)
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    const checkbox = screen.getByRole('checkbox', { name: /临时会话模式/ })
    await user.click(checkbox)
    await user.click(checkbox)
    await waitFor(() => expect(createCount).toBe(2))
    await act(async () => {
      resolveFirst?.(makeConversation({ id: 'eph-stale-111111' }))
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'ephemeral_session_close' && c.args.conversationId === 'eph-stale-111111')).toBe(true),
    )
    await act(async () => {
      resolveSecond?.(makeConversation({ id: 'eph-second-222222' }))
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByText(/eph-second-2/)).toBeTruthy())
    staleView.unmount()
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'ephemeral_session_close' && c.args.conversationId === 'eph-second-222222')).toBe(true),
    )

    // Create failure with Error and non-Error shapes.
    ipc.handlers.ephemeral_session_create = () => Promise.reject(new Error('create failed'))
    const failView = render(<ChatPane />)
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
    await waitFor(() => expect(screen.getByText('create failed')).toBeTruthy())
    failView.unmount()
    ipc.handlers.ephemeral_session_create = () => Promise.reject('bad create')
    const failView2 = render(<ChatPane />)
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
    await waitFor(() => expect(screen.getByText('开启临时会话失败')).toBeTruthy())
    failView2.unmount()
  })

  it('tears down in-flight ephemeral requests on unmount and cancels branch requests on unmount', async () => {
    const user = userEvent.setup()
    const ephId = 'eph-unmount-123456'
    ipc.handlers.ephemeral_session_create = () => makeConversation({ id: ephId, title: '临时' })
    let resolveCancel: (() => void) | null = null
    ipc.handlers.chat_cancel = () => new Promise<null>((resolve) => {
      resolveCancel = () => resolve(null)
    })
    ipc.handlers.ephemeral_session_close = () => true
    ipc.handlers.chat_send = () => ({ requestId: 'eph-unmount-req', userMessageId: 'u', assistantMessageId: 'a' })
    await seedStore()
    const view = render(<ChatPane />)
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
    await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
    const ephKey = `__ephemeral__:${ephId}`
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '未完成')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '停止生成' })).toBeTruthy())

    // Start close teardown then unmount before cancel resolves (gen mismatch path).
    await user.click(screen.getByRole('button', { name: '关闭并清空临时会话' }))
    await waitFor(() => expect(resolveCancel).toBeTruthy())
    view.unmount()
    await act(async () => {
      resolveCancel?.()
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'ephemeral_session_close' && c.args.conversationId === ephId)).toBe(true),
    )
    expect(getState().drafts[ephKey]?.text).toBe('')

    // Normal branch request pending on unmount cancels via chat_cancel.
    ipc.conversations = [makeConversation({ id: 'conv-branch-unmount' })]
    fx.convId = 'conv-branch-unmount'
    ipc.messagesByConv = {
      [fx.convId]: [
        makeMessage({ id: 'bu-1', role: 'user', content: '分支', createdAt: 1 }),
        makeMessage({ id: 'ba-1', role: 'assistant', content: '分支原答', createdAt: 2 }),
      ],
    }
    ipc.handlers.chat_branch_retry = () => new Promise(() => {})
    await seedStore()
    const branchView = render(<ChatPane />)
    expect(await screen.findByText('分支')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '分支重答' }))
    await user.click(screen.getByRole('button', { name: '以此模型分支重答' }))
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_branch_retry')).toBe(true),
    )
    const branchReq = ipc.calls.filter((c) => c.cmd === 'chat_branch_retry').at(-1)?.args.requestId
    branchView.unmount()
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_cancel' && c.args.requestId === branchReq)).toBe(true),
    )
  })
})

describe('ChatPane ephemeral staged-asset validation and cleanup edge cases', () => {
  it('validates staged attachments in ephemeral mode and cleans up both normal and ephemeral draft keys', async () => {
    const user = userEvent.setup()
    const normalConv = makeConversation({ id: 'conv-stage-normal', title: 'Normal' })
    const specialConv = makeConversation({ id: '__ephemeral__:eph-same', title: 'Special' })
    ipc.conversations = [normalConv, specialConv]
    fx.convId = normalConv.id
    ipc.messagesByConv = { [normalConv.id]: [], [specialConv.id]: [] }
    const img: AssetRecord = {
      id: 'stage-img',
      sha256: 'f'.repeat(64),
      originalName: 'stage.png',
      kind: 'image',
      mime: 'image/png',
      sizeBytes: 10,
      parseStatus: 'parsed',
      parseError: null,
      meta: null,
      refCount: 1,
      confirmed: true,
      createdAt: 1,
      updatedAt: 1,
    }
    ipc.handlers.attachment_import_bytes = () => ({ assets: [img], rejected: [] })
    ipc.handlers.attachment_preview = () => ({
      asset: img,
      textPreview: null,
      pageCount: null,
      sheetNames: [],
      rowCount: null,
      colCount: null,
      width: 10,
      height: 20,
      imageDataUrl: 'data:image/png;base64,QQ==',
      warnings: [],
    })
    ipc.handlers.ephemeral_session_create = () => makeConversation({ id: 'eph-same', title: '临时' })
    ipc.handlers.ephemeral_session_close = () => true
    ipc.handlers.chat_cancel = () => null
    await seedStore()
    const view = render(<ChatPane />)
    const dropzone = view.container.firstElementChild as HTMLElement

    // Stage an attachment on the normal conversation draft key.
    fireDrop(dropzone, [fakeUpload('stage.png', 10, 'image/png')])
    await waitFor(() => expect(screen.getByText('stage.png')).toBeTruthy())

    // Switch to a conversation whose id collides with the ephemeral draft key pattern.
    await act(async () => {
      selectConversation(specialConv.id)
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.queryByText('stage.png')).toBeNull())
    fireDrop(dropzone, [fakeUpload('stage.png', 10, 'image/png')])
    await waitFor(() => expect(screen.getByText('stage.png')).toBeTruthy())
    await waitFor(() => expect(view.container.querySelector('img[alt="stage.png"]')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '预览 stage.png（图片）' }))
    const dialog = await screen.findByRole('dialog', { name: '附件预览：stage.png' })
    await user.click(within(dialog).getByRole('button', { name: '确定' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

    // Enable ephemeral mode: session id 'eph-same' yields the same draft key, so staged assets remain.
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
    await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '带附件的临时消息')
    const composerSend = screen
      .getAllByRole('button', { name: '发送' })
      .find((button) => button.getAttribute('type') === 'submit')!
    await user.click(composerSend)
    await waitFor(() =>
      expect(screen.getByText('临时会话不支持附件、来源引用或编辑目标，请移除后再发送')).toBeTruthy(),
    )

    // Closing teardown removes ephemeral-keyed staged entries and preserves normal-keyed entries.
    await user.click(screen.getByRole('button', { name: '关闭并清空临时会话' }))
    await waitFor(() => expect(screen.queryByTestId('ephemeral-session-banner')).toBeNull())
    expect(screen.queryByText('stage.png')).toBeNull()
    expect(getState().drafts['__ephemeral__:eph-same']?.text).toBe('')
    view.unmount()
  })
})

describe('ChatPane teardown and unmount failure cleanup', () => {
  it('swallows cancel/close failures during explicit teardown', async () => {
    const user = userEvent.setup()
    const ephId = 'eph-teardown-fail-1'
    ipc.handlers.ephemeral_session_create = () => makeConversation({ id: ephId, title: '临时' })
    ipc.handlers.chat_send = () => ({ requestId: 'eph-teardown-req', userMessageId: 'u', assistantMessageId: 'a' })
    ipc.handlers.chat_cancel = () => Promise.reject({ kind: 'internal', message: 'cancel down' })
    ipc.handlers.ephemeral_session_close = () => Promise.reject({ kind: 'internal', message: 'close down' })
    await seedStore()
    const view = render(<ChatPane />)
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
    await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '失败清理')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '停止生成' })).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '关闭并清空临时会话' }))
    await waitFor(() => expect(screen.queryByTestId('ephemeral-session-banner')).toBeNull())
    expect(ipc.calls.some((c) => c.cmd === 'chat_cancel' && c.args.requestId === 'eph-teardown-req')).toBe(true)
    expect(ipc.calls.some((c) => c.cmd === 'ephemeral_session_close' && c.args.conversationId === ephId)).toBe(true)
    expect(getState().drafts[`__ephemeral__:${ephId}`]?.text).toBe('')
    view.unmount()
  })

  it('swallows cancel/close failures during unmount for ephemeral and branch requests', async () => {
    const user = userEvent.setup()
    const ephId = 'eph-unmount-fail-1'
    ipc.handlers.ephemeral_session_create = () => makeConversation({ id: ephId, title: '临时' })
    ipc.handlers.chat_send = () => ({ requestId: 'eph-unmount-req-2', userMessageId: 'u', assistantMessageId: 'a' })
    ipc.handlers.chat_cancel = () => Promise.reject({ kind: 'internal', message: 'cancel down' })
    ipc.handlers.ephemeral_session_close = () => Promise.reject({ kind: 'internal', message: 'close down' })
    await seedStore()
    const view = render(<ChatPane />)
    await user.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    await user.click(screen.getByRole('radio', { name: '脱敏请求预览' }))
    await user.click(screen.getByRole('checkbox', { name: /临时会话模式/ }))
    await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
    await user.click(screen.getByRole('button', { name: '关闭上下文与脱敏预览' }))
    const ephKey = `__ephemeral__:${ephId}`
    await user.type(screen.getByRole('textbox', { name: '消息输入框' }), '卸载清理')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '停止生成' })).toBeTruthy())
    view.unmount()
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_cancel' && c.args.requestId === 'eph-unmount-req-2')).toBe(true),
    )
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'ephemeral_session_close' && c.args.conversationId === ephId)).toBe(true),
    )
    expect(getState().drafts[ephKey]?.text).toBe('')
    expect(getState().drafts[ephKey]?.sources).toEqual([])
    expect(getState().drafts[ephKey]?.tempSearchProviderId).toBeNull()
    expect(getState().drafts[ephKey]?.webSearchEnabled).toBe(false)

    // Pending branch retry on unmount also swallows cancel failure.
    ipc.conversations = [makeConversation({ id: 'conv-branch-fail-unmount' })]
    fx.convId = 'conv-branch-fail-unmount'
    ipc.messagesByConv = {
      [fx.convId]: [
        makeMessage({ id: 'bfu-1', role: 'user', content: '分支失败清理', createdAt: 1 }),
        makeMessage({ id: 'bfa-1', role: 'assistant', content: '分支失败原答', createdAt: 2 }),
      ],
    }
    ipc.handlers.chat_branch_retry = () => new Promise(() => {})
    ipc.handlers.chat_cancel = () => Promise.reject({ kind: 'internal', message: 'branch cancel down' })
    await seedStore()
    const branchView = render(<ChatPane />)
    expect(await screen.findByText('分支失败清理')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '分支重答' }))
    await user.click(screen.getByRole('button', { name: '以此模型分支重答' }))
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === 'chat_branch_retry')).toBe(true))
    const branchReq = ipc.calls.filter((c) => c.cmd === 'chat_branch_retry').at(-1)?.args.requestId
    branchView.unmount()
    await waitFor(() =>
      expect(ipc.calls.some((c) => c.cmd === 'chat_cancel' && c.args.requestId === branchReq)).toBe(true),
    )
  })
})

describe('ChatPane composer integration edges: insert menu, @ trigger, Esc modals, empty context, ephemeralToggleSeq', () => {
  it('covers ComposerInsertMenu file selection/rejection, outside click and Escape', async () => {
    const user = userEvent.setup()
    const { ComposerInsertMenu } = await import('@/features/chat/chat-pane')
    const onOpenChange = mock((_: boolean) => {})
    const onFilesSelected = mock((_: File[]) => {})
    const onFilesRejected = mock((_: Array<{ name: string; reason: string }>, __: string | null) => {})
    const view = render(
      <div>
        <button type="button">外部区域</button>
        <ComposerInsertMenu
          open
          onOpenChange={onOpenChange}
          fileDisabled={false}
          onFilesSelected={onFilesSelected}
          onFilesRejected={onFilesRejected}
          onOpenCapture={() => {}}
          onOpenMentions={() => {}}
        />
      </div>,
    )

    // Clicking outside closes the menu.
    fireEvent.mouseDown(screen.getByRole('button', { name: '外部区域' }))
    expect(onOpenChange).toHaveBeenCalledWith(false)

    // Escape closes the menu.
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onOpenChange).toHaveBeenCalledWith(false)

    // Clicking 添加附件 triggers hidden input click and closes menu.
    const input = view.container.querySelector('input[type="file"]') as HTMLInputElement
    const clickMock = mock(() => {})
    input.click = clickMock
    await user.click(screen.getByRole('menuitem', { name: '添加附件' }))
    expect(clickMock).toHaveBeenCalled()

    // File input change: empty list no-op, batchError, rejected item, and accepted file.
    Object.defineProperty(input, 'files', { value: [], configurable: true })
    fireEvent.change(input)
    const tooMany = Array.from({ length: 11 }, (_, i) => fakeUpload(`f${i}.txt`, 5, 'text/plain'))
    Object.defineProperty(input, 'files', { value: tooMany, configurable: true })
    fireEvent.change(input)
    expect(onFilesRejected).toHaveBeenCalled()
    const badExt = fakeUpload('bad.exe', 10, 'application/octet-stream')
    const goodTxt = fakeUpload('ok.txt', 10, 'text/plain')
    Object.defineProperty(input, 'files', { value: [badExt, goodTxt], configurable: true })
    fireEvent.change(input)
    expect(onFilesSelected).toHaveBeenCalled()
    view.unmount()
  })

  it('covers @ auto-open, Escape closing sheet/modals, empty activeId context and ephemeralToggleSeq', async () => {
    ipc.conversations = []
    await seedStore()
    selectModel(fx.modelId)
    const onEphemeralModeChange = mock((_: boolean) => {})
    ipc.handlers.ephemeral_session_create = () => makeConversation({ id: 'eph-seq-123456', title: '临时' })
    ipc.handlers.ephemeral_session_close = () => true

    const emptyView = render(
      <ChatPane ephemeralToggleSeq={0} onEphemeralModeChange={onEphemeralModeChange} />,
    )
    // Open context modal when activeId is null -> shows empty conversation hint, then Escape & backdrop close.
    fireEvent.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    expect(await screen.findByText('发送首条消息后即可管理会话上下文与压缩摘要。')).toBeTruthy()
    fireEvent.keyDown(screen.getByRole('dialog', { name: '上下文与脱敏预览' }), { key: 'Escape' })
    expect(screen.getByRole('button', { name: '上下文与脱敏预览' })).toBeTruthy()

    // Backdrop click on context modal.
    fireEvent.click(screen.getByRole('button', { name: '上下文与脱敏预览' }))
    const ctxDialog = await screen.findByRole('dialog', { name: '上下文与脱敏预览' })
    fireEvent.click(ctxDialog.parentElement!.firstElementChild!)

    // Open capture modal then Escape & backdrop close it.
    fireEvent.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '屏幕截图标注' }))
    fireEvent.keyDown(await screen.findByRole('dialog', { name: '屏幕截图标注与打码' }), { key: 'Escape' })
    fireEvent.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '屏幕截图标注' }))
    const capDialog = await screen.findByRole('dialog', { name: '屏幕截图标注与打码' })
    fireEvent.click(capDialog.parentElement!.firstElementChild!)

    // Hidden file input rejections (batchError and per-file rejection).
    const hiddenInput = emptyView.container.querySelector('input[type="file"]') as HTMLInputElement
    const tooMany = Array.from({ length: 11 }, (_, i) => fakeUpload(`m${i}.txt`, 5, 'text/plain'))
    Object.defineProperty(hiddenInput, 'files', { value: tooMany, configurable: true })
    fireEvent.change(hiddenInput)
    expect(await screen.findByRole('alert')).toBeTruthy()
    Object.defineProperty(hiddenInput, 'files', { value: [fakeUpload('bad.exe', 10, 'application/octet-stream')], configurable: true })
    fireEvent.change(hiddenInput)
    expect(await screen.findByRole('alert')).toBeTruthy()

    // Typing '@' opens mentions sheet; Escape closes it.
    const textarea = screen.getByRole('textbox', { name: '消息输入框' })
    fireEvent.change(textarea, { target: { value: '@' } })
    expect(await screen.findByRole('button', { name: '检索 @ 引用' })).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('button', { name: '检索 @ 引用' })).toBeNull())

    // Incrementing ephemeralToggleSeq toggles ephemeral mode on and notifies parent.
    emptyView.rerender(
      <ChatPane ephemeralToggleSeq={1} onEphemeralModeChange={onEphemeralModeChange} />,
    )
    await waitFor(() => expect(screen.getByTestId('ephemeral-session-banner')).toBeTruthy())
    await waitFor(() => expect(onEphemeralModeChange).toHaveBeenCalledWith(true))
    emptyView.unmount()
  })

  it('covers message evidence button and closing workspaceToolNotice', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'conv-ev-btn' })
    ipc.conversations = [conv]
    fx.convId = conv.id
    ipc.messagesByConv = {
      [conv.id]: [
        makeMessage({ id: 'eu-1', role: 'user', content: 'q', createdAt: 1 }),
        makeMessage({ id: 'ea-1', role: 'assistant', content: 'a', createdAt: 2 }),
      ],
    }
    ipc.handlers.ephemeral_session_create = () => makeConversation({ id: 'eph-notice-1234', title: '临时' })
    ipc.handlers.ephemeral_session_close = () => true
    await seedStore()
    const msgView = render(<ChatPane />)
    expect(await screen.findByText('a')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '证据核查' }))
    expect(await screen.findByRole('button', { name: '核查当前回答依据' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '关闭浮层' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: '核查当前回答依据' })).toBeNull())

    // Close compare and mentions sheets via 关闭浮层 button.
    await user.click(screen.getByRole('button', { name: '创作工具与专题研究' }))
    await user.click(screen.getByRole('button', { name: '多模型并行比较' }))
    expect(await screen.findByRole('button', { name: '发起并行比较' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '关闭浮层' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: '发起并行比较' })).toBeNull())
    await user.click(screen.getByRole('button', { name: '插入文件、截图或引用' }))
    await user.click(await screen.findByRole('menuitem', { name: '@ 引用上下文' }))
    expect(await screen.findByRole('button', { name: '检索 @ 引用' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '关闭浮层' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: '检索 @ 引用' })).toBeNull())

    // Trigger workspaceToolNotice (via favorite toggle) then dismiss via 关闭 button.
    ipc.handlers.message_set_favorite = () => null
    await user.click(screen.getAllByRole('button', { name: '收藏' })[0]!)
    expect(await screen.findByText('已收藏该消息')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '关闭' }))
    await waitFor(() => expect(screen.queryByText('已收藏该消息')).toBeNull())
    msgView.unmount()
  })
})
