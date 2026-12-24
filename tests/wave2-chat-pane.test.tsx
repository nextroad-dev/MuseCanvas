import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { ChatPane } from '@/features/chat/chat-pane'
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
  updateDraftSources,
  updateDraftTempSearchProvider,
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
  Provider,
  ResearchRun,
  RuntimePreferences,
  SearchProviderInfo,
  SourceBindingView,
  SourceSnapshot,
  ToolAvailability,
} from '@/lib/contract'
import type { ChatPaneProps } from '@/features/chat/chat-pane'

type InvokeHandler = (args: Record<string, unknown>) => unknown

const realLocalStorage = globalThis.localStorage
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
  globalThis.localStorage = realLocalStorage
  window.matchMedia = originalMatchMedia
  window.setTimeout = originalWindowSetTimeout
  globalThis.requestAnimationFrame = originalRaf
  globalThis.cancelAnimationFrame = originalCancelRaf
  globalThis.ResizeObserver = originalResizeObserver
  closeSettings()
  setPendingArtifactTarget(null)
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
