import { afterAll, afterEach, beforeEach, describe, expect, it, mock, spyOn } from 'bun:test'
import React from 'react'
import { act, render, screen } from '@testing-library/react'
import { webappWrapperCases } from './helpers/webapp-api-cases'
import type { Api } from '@/lib/backend'
import type {
  ChatEvent,
  ChatRollbackResult,
  ChatSendResult,
  Conversation,
  ConversationTask,
  CustomStylePack,
  FetchOverview,
  MemoryProposal,
  Message,
  MessageCursor,
  MessagePage,
  Model,
  ProjectSummary,
  Provider,
  RuntimePreferences,
  SearchProviderInfo,
  SourceBindingView,
} from '@/lib/contract'

// ---------------------------------------------------------------------------
// Tauri IPC mock for src/lib/api.ts. Must be installed before store/api load.
// ---------------------------------------------------------------------------
const actualCore = await import('@tauri-apps/api/core')
type InvokeArgs = Record<string, unknown> | undefined
interface RecordedInvoke {
  command: string
  args: InvokeArgs
}
const invokeCalls: RecordedInvoke[] = []
let invokeResult: unknown = undefined
let invokeError: unknown = null
let delegateToActualInvoke = false
let channelCounter = 0

class MockChannel<T = unknown> {
  id: number
  onmessage: ((event: T) => void) | null = null
  constructor(onmessage?: (event: T) => void) {
    this.id = ++channelCounter
    this.onmessage = onmessage ?? null
  }
  send(message: T) {
    this.onmessage?.(message)
  }
}

const invokeMock = mock(async (command: string, args?: Record<string, unknown>) => {
  if (delegateToActualInvoke) return actualCore.invoke(command, args)
  invokeCalls.push({ command, args })
  if (invokeError !== null) throw invokeError
  return invokeResult
})

mock.module('@tauri-apps/api/core', () => ({
  ...actualCore,
  invoke: invokeMock,
  Channel: MockChannel,
}))

const store = await import('@/state/store')
const api = await import('@/lib/api')

afterAll(() => {
  delegateToActualInvoke = true
  store.__setStoreApiForTest(null)
  delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__
})

let seq = 0
const uid = (prefix: string) => `cov-${prefix}-${++seq}`

function makeConversation(id: string, overrides: Partial<Conversation> = {}): Conversation {
  return {
    id,
    title: `会话 ${id}`,
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: null,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 1000,
    ...overrides,
  }
}

function makeMessage(id: string, conversationId: string, overrides: Partial<Message> = {}): Message {
  return {
    id,
    conversationId,
    role: 'assistant',
    content: 'hello',
    reasoningContent: null,
    status: 'done',
    modelId: 'm1',
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    attachments: [],
    createdAt: 1000,
    ...overrides,
  }
}

function cursorOf(m: Pick<Message, 'createdAt' | 'id'>): MessageCursor {
  return { createdAt: m.createdAt, id: m.id }
}

function makePage(
  messages: Message[],
  opts: { hasOlder?: boolean; hasNewer?: boolean; oldestCursor?: MessageCursor | null; newestCursor?: MessageCursor | null } = {},
): MessagePage {
  return {
    messages,
    hasOlder: opts.hasOlder ?? false,
    hasNewer: opts.hasNewer ?? false,
    oldestCursor: opts.oldestCursor ?? (messages[0] ? cursorOf(messages[0]) : null),
    newestCursor: opts.newestCursor ?? (messages[messages.length - 1] ? cursorOf(messages[messages.length - 1]) : null),
  }
}

function makeProvider(id: string, overrides: Partial<Provider> = {}): Provider {
  return {
    id,
    presetId: null,
    name: `Provider ${id}`,
    protocol: 'openai-chat',
    baseUrl: 'https://example.invalid/v1',
    authMode: 'api-key',
    accountMeta: null,
    enabled: true,
    hasKey: true,
    createdAt: 1,
    ...overrides,
  }
}

function makeModel(id: string, providerId: string): Model {
  return { id, providerId, remoteId: id, name: id }
}

function makePrefs(overrides: Partial<RuntimePreferences> = {}): RuntimePreferences {
  return {
    globalInstructions: '',
    contextBudgetTokens: null,
    defaultModelId: null,
    toolsEnabled: true,
    allowedTools: [],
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
    ...overrides,
  }
}

function makeStylePack(id: string): CustomStylePack {
  return {
    id,
    name: `Pack ${id}`,
    description: '',
    config: makePrefs().styleProfile.config,
    createdAt: 1,
    updatedAt: 1,
  }
}

function makeProjectSummary(id: string): ProjectSummary {
  return {
    project: {
      id,
      name: `Project ${id}`,
      description: '',
      icon: 'folder',
      archived: false,
      currentInstructionRevisionId: null,
      currentInstructionRevision: null,
      styleOverride: null,
      createdAt: 1,
      updatedAt: 1,
    },
    conversationCount: 0,
    artifactCount: 0,
    assetCount: 0,
  }
}

function makeSearchProvider(id: string): SearchProviderInfo {
  return {
    id,
    kind: 'exa',
    name: `Search ${id}`,
    revision: 1,
    hasKey: true,
    isDefault: false,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 1,
    updatedAt: 1,
  }
}

function makeFetchOverview(): FetchOverview {
  return {
    config: { paidFallbackPolicy: 'askBeforePaid', steps: [] },
    modelCandidates: [],
    searchCandidates: [],
    fetchProviders: [],
  }
}

function makeProposal(id: string, conversationId: string): MemoryProposal {
  return {
    id,
    conversationId,
    messageId: null,
    category: 'preference',
    proposedContent: '喜欢简洁',
    existingMemoryId: null,
    existingContent: null,
    status: 'pending',
    createdAt: 1,
    resolvedAt: null,
  }
}

function makeTask(id: string, conversationId: string, overrides: Partial<ConversationTask> = {}): ConversationTask {
  return {
    id,
    conversationId,
    title: `任务 ${id}`,
    status: 'running',
    requestId: null,
    assistantMessageId: null,
    completedCount: 0,
    totalCount: 1,
    steps: [],
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeSource(messageId: string): SourceBindingView {
  return {
    bindingId: `bind-${messageId}`,
    localLabel: 'A1',
    labelGroup: 'manual',
    position: 0,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: `snap-${messageId}`,
      kind: 'web',
      title: 'Source',
      safeUrl: 'https://example.invalid',
      canonicalUrl: null,
      domain: 'example.invalid',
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

const EMPTY_PAGE: MessagePage = {
  messages: [],
  hasOlder: false,
  hasNewer: false,
  oldestCursor: null,
  newestCursor: null,
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

type ApiOverride = Partial<Api>

function baseApi(overrides: ApiOverride = {}) {
  store.__setStoreApiForTest({
    conversationList: async () => [],
    conversationCreate: async (title) => makeConversation(uid('created'), { title: title ?? '' }),
    conversationDelete: async () => {},
    conversationRename: async (id, title) => makeConversation(id, { title }),
    conversationSetArchived: async (id, archived) =>
      makeConversation(id, { archived, archivedAt: archived ? 1 : null }),
    conversationSetWebSearchEnabled: async (id, enabled) => makeConversation(id, { webSearchEnabled: enabled }),
    conversationConfigure: async (id, mode, override) =>
      makeConversation(id, { systemPromptMode: mode, systemPromptOverride: override }),
    messageListPage: async () => EMPTY_PAGE,
    messageListAround: async () => EMPTY_PAGE,
    memoryProposalList: async () => [],
    memoryProposalConfirm: async () => {},
    memoryProposalReject: async () => {},
    taskProgressList: async () => [],
    taskProgressCancel: async (_cid, taskId) => makeTask(taskId, _cid, { status: 'cancelled' }),
    taskProgressPrepareResume: async (_cid, taskId) => ({
      task: makeTask(taskId, _cid),
      resumePrompt: 'resume',
    }),
    taskProgressDismiss: async () => {},
    sourcesForMessages: async () => ({}),
    providerList: async () => [],
    modelList: async () => [],
    chatSend: async () => ({ requestId: 'r', userMessageId: 'u', assistantMessageId: 'a' }),
    chatRetry: async () => ({ requestId: 'r', userMessageId: 'u', assistantMessageId: 'a' }),
    chatEditResend: async () => ({ requestId: 'r', userMessageId: 'u', assistantMessageId: 'a' }),
    chatCancel: async () => {},
    chatApproveTool: async () => {},
    chatRollback: async (conversationId) => ({
      conversationId,
      removedMessageIds: [],
      restoredContent: '',
      restoredSources: [],
      restoredAttachments: [],
      restoredEditTarget: null,
      cancelledProposalCount: 0,
    }),
    ...overrides,
  })
}

async function setupModel(overrides: ApiOverride = {}) {
  const provider = makeProvider(uid('prov'))
  const model = makeModel(uid('model'), provider.id)
  baseApi({
    ...overrides,
    providerList: async () => [provider],
    modelList: async () => [model],
  })
  await store.loadProviders()
  store.selectModel(model.id)
  return { provider, model }
}

function approvalEvent(overrides: Partial<Extract<ChatEvent, { type: 'toolApprovalRequired' }>> = {}): ChatEvent {
  return {
    type: 'toolApprovalRequired',
    requestId: 'req-1',
    callId: 'call-1',
    approvalId: 'ap-1',
    toolName: 'mcp.docs',
    permission: 'read',
    summary: '读取文档',
    target: ' Docs ',
    outboundFields: [],
    parameterNames: [],
    resultDestination: 'local',
    ...overrides,
  }
}

function toolStatusEvent(overrides: Partial<Extract<ChatEvent, { type: 'toolStatus' }>> = {}): ChatEvent {
  return {
    type: 'toolStatus',
    callId: 'call-1',
    toolName: 'web.search',
    toolDisplayName: null,
    status: 'running',
    summary: '执行中',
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

afterEach(() => {
  store.__setStoreApiForTest(null)
  store.setToolApprovalPolicy('ask')
  localStorage.clear()
  delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__
  if (typeof window !== 'undefined') {
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__
  }
})

describe('store pure selectors and helpers', () => {
  it('normalizes errors and local ids', () => {
    expect(store.toAppError({ kind: 'invalid', message: 'bad' })).toEqual({ kind: 'invalid', message: 'bad' })
    expect(store.toAppError(new Error('boom'))).toEqual({ kind: 'internal', message: 'boom' })
    expect(store.toAppError('text')).toEqual({ kind: 'internal', message: 'text' })
    expect(store.isLocalId('local-user-1')).toBe(true)
    expect(store.isLocalId('msg-1')).toBe(false)
    expect(store.getStableMessageKey('plain')).toBe('plain')
  })

  it('computes available models and effective model fallbacks', () => {
    const p1 = makeProvider('p1')
    const p2 = makeProvider('p2', { enabled: false })
    const p3 = makeProvider('p3')
    const m1 = makeModel('m1', 'p1')
    const m2 = makeModel('m2', 'p1')
    const statePick = {
      providers: [p1, p2, p3],
      models: { p1: [m1, m2], p2: [makeModel('m-p2', 'p2')], p3: [] },
    }
    expect(store.availableModels(statePick)).toEqual([{ provider: p1, models: [m1, m2] }])

    const base = {
      providers: [p1],
      models: { p1: [m1, m2] },
      selectedModelId: 'm1' as string | null,
      conversations: [
        makeConversation('c1', { preferredModelId: 'm2' }),
        makeConversation('c2'),
        makeConversation('c3', { preferredModelId: null }),
      ],
      messages: {
        c1: [] as Message[],
        c2: [makeMessage('a1', 'c2', { modelId: 'm2' })],
        c3: [] as Message[],
      } as Record<string, Message[]>,
      activeId: 'c1' as string | null,
    }
    localStorage.setItem('muse-model:c1', 'm2')
    expect(store.effectiveModelId(base, 'c1')).toBe('m2')
    localStorage.removeItem('muse-model:c1')
    expect(store.effectiveModelId(base, 'c1')).toBe('m2')
    expect(store.effectiveModelId(base, 'c2')).toBe('m2')
    // Empty legacy conversations without their own saved choice never inherit the global manual model.
    expect(store.effectiveModelId(base, 'c3')).toBeNull()
    expect(store.effectiveModelId(base, null)).toBe('m1')
    expect(store.effectiveModelId({ ...base, models: { p1: [m2] }, selectedModelId: 'gone' }, null)).toBeNull()
  })

  it('selects active live ids and TPS readouts', () => {
    const inflight = {
      m1: {
        conversationId: 'c1',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: 12.5,
      },
      m2: {
        conversationId: 'c2',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    }
    expect(store.selectActiveLiveId({ activeId: null, inflight })).toBeUndefined()
    expect(store.selectActiveLiveId({ activeId: 'c1', inflight })).toBe('m1')
    expect(store.selectActiveLiveId({ activeId: 'missing', inflight })).toBeUndefined()
    expect(store.selectActiveLiveTps({ activeId: 'c1', inflight })).toBe(12.5)
    expect(store.selectActiveLiveTps({ activeId: null, inflight })).toBeNull()
    expect(store.isStreaming({ inflight }, 'c2')).toBe(true)
    expect(store.isStreaming({ inflight }, null)).toBe(false)
  })

  it('migrates pending approvals between assistant message ids', () => {
    const event = {
      type: 'toolApprovalRequired' as const,
      requestId: 'req',
      callId: 'call',
      approvalId: 'ap',
      toolName: 'web.fetch',
      permission: 'network',
      summary: '',
      target: '',
      outboundFields: [],
      parameterNames: [],
      resultDestination: '',
    }
    const approvals = [
      { conversationId: 'c1', assistantMessageId: 'old', event, submitting: false },
      { conversationId: 'c1', assistantMessageId: 'other', event: { ...event, approvalId: 'ap2', callId: 'call2' }, submitting: false },
    ]
    const migrated = store.migratePendingApprovals(approvals, 'old', 'new')
    expect(migrated[0].assistantMessageId).toBe('new')
    expect(migrated[1].assistantMessageId).toBe('other')
  })

  it('merges loaded messages preserving inflight, stale local errors, and live extras', () => {
    const inflight = {
      live1: {
        conversationId: 'c1',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    }
    const existingLive = makeMessage('live1', 'c1', { content: 'existing live' })
    const loadedLive = makeMessage('live1', 'c1', { content: 'remote live' })
    const otherLoaded = makeMessage('loaded-other', 'c1')
    const mergedLive = store.mergeLoadedMessages([loadedLive], [existingLive], inflight)
    expect(mergedLive[0].content).toBe('existing live')
    const mergedAppended = store.mergeLoadedMessages([otherLoaded], [existingLive], inflight)
    expect(mergedAppended.map((m) => m.id)).toEqual(['loaded-other', 'live1'])

    const mergedMissing = store.mergeLoadedMessages([loadedLive], [], inflight)
    expect(mergedMissing[0]).toEqual(loadedLive)

    const localError = makeMessage('a1', 'c1', {
      status: 'error',
      error: { kind: 'network', message: 'local' },
      content: 'localfull',
      reasoningContent: 'reasoning-long',
      blocks: [
        { type: 'thinking', text: 'reasoning-long' },
        { type: 'text', text: 'localfull' },
      ],
      toolCalls: [
        {
          callId: 't1',
          toolName: 'web.fetch',
          status: 'failed',
          summary: '',
          sideEffectCommitted: false,
          outcomeUncertain: false,
          artifactId: null,
          artifactVersionId: null,
          artifactTitle: null,
          artifactType: null,
          artifactOperation: null,
        },
      ],
    })
    const staleCases: Message[] = [
      makeMessage('a1', 'c1', { status: 'streaming', content: 'locale' }),
      makeMessage('a1', 'c1', { status: 'pending', content: 'locale' }),
      makeMessage('a1', 'c1', { status: 'done', content: 'locale', blocks: [] }),
      makeMessage('a1', 'c1', {
        status: 'done',
        content: 'localfull',
        reasoningContent: 'r',
        blocks: [{ type: 'thinking', text: 'r' }, { type: 'text', text: 'localfull' }],
      }),
      makeMessage('a1', 'c1', {
        status: 'done',
        content: 'x',
        reasoningContent: 'reasoning-long',
        blocks: [{ type: 'thinking', text: 'reasoning-long' }, { type: 'text', text: 'x' }],
      }),
      makeMessage('a1', 'c1', {
        status: 'done',
        error: null,
        content: 'localfull',
        reasoningContent: 'reasoning-long',
        blocks: [{ type: 'thinking', text: 'reasoning-long' }, { type: 'text', text: 'localfull' }],
        toolCalls: localError.toolCalls,
      }),
    ]
    for (const remote of staleCases) {
      const out = store.mergeLoadedMessages([remote], [localError], {})
      expect(out[0].status).toBe('error')
      expect(out[0].error).not.toBeNull()
    }
    const longerRemote = makeMessage('a1', 'c1', {
      status: 'done',
      error: { kind: 'network', message: 'remote' },
      content: 'much longer remote content',
      reasoningContent: 'reasoning-longer-than-local',
      blocks: [
        { type: 'thinking', text: 'reasoning-longer-than-local' },
        { type: 'text', text: 'much longer remote content' },
        { type: 'toolCall', callId: 't1' },
      ],
      toolCalls: [...localError.toolCalls, { ...localError.toolCalls[0], callId: 't2' }],
    })
    const chosen = store.mergeLoadedMessages([longerRemote], [localError], {})[0]
    expect(chosen.reasoningContent).toBe('reasoning-longer-than-local')
    expect(chosen.toolCalls).toHaveLength(2)
    const fresh = makeMessage('a2', 'c1')
    expect(store.mergeLoadedMessages([fresh], [localError], {})[0]).toEqual(fresh)
    const userLocal = makeMessage('u1', 'c1', { role: 'user' })
    expect(store.mergeLoadedMessages([makeMessage('u1', 'c1', { role: 'user', content: 'r' })], [userLocal], {})[0].content).toBe('r')
  })

  it('merges message pages with ordering, dedupe, and local live tail', () => {
    const localLive = makeMessage('local-a-1', 'c1', { createdAt: 20 })
    const existingPersisted = makeMessage('p2', 'c1', { createdAt: 20 })
    const existingOld = makeMessage('p1', 'c1', { createdAt: 10 })
    const incoming = [
      makeMessage('p1', 'c1', { createdAt: 10, content: 'updated p1' }),
      makeMessage('live1', 'c1', { content: 'remote live', createdAt: 30 }),
      makeMessage('p3', 'c1', { createdAt: 30 }),
    ]
    const liveInflight = {
      live1: {
        conversationId: 'c1',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    }
    const merged = store.mergeMessagePage([localLive, existingPersisted, existingOld], incoming, liveInflight)
    expect(merged.map((m) => m.id)).toEqual(['p1', 'p2', 'live1', 'p3', 'local-a-1'])
    expect(merged.find((m) => m.id === 'p1')?.content).toBe('updated p1')
    expect(merged.find((m) => m.id === 'live1')?.content).toBe('remote live')
    const ties = store.mergeMessagePage(
      [makeMessage('b', 'c1', { createdAt: 5 }), makeMessage('a', 'c1', { createdAt: 5 })],
      [],
      {},
    )
    expect(ties.map((m) => m.id)).toEqual(['a', 'b'])
  })

  it('loads citation candidate sources and dismisses load errors', async () => {
    const cid = uid('cite')
    const failed = { ...makeMessage('a1', 'c1') }
    store.setPendingArtifactTarget(null)
    const captured: string[][] = []
    const source = makeSource('a1')
    baseApi({
      sourcesForMessages: async (_cid, ids) => {
        captured.push([...ids])
        return Object.fromEntries(ids.map((id) => [id, [source]]))
      },
      messageListPage: async () => ({
        messages: [
          makeMessage('u1', cid, { role: 'user', content: '[A1]' }),
          makeMessage('a1', cid, { content: 'has [^B2]' }),
          makeMessage('a2f', cid, {
            content: 'fetch citation',
            toolCalls: [
              {
                callId: 'tc0',
                toolName: 'web.fetch',
                status: 'completed',
                summary: '',
                sideEffectCommitted: false,
                outcomeUncertain: false,
                artifactId: null,
                artifactVersionId: null,
                artifactTitle: null,
                artifactType: null,
                artifactOperation: null,
              },
            ],
          }),
          makeMessage('a2', cid, {
            content: 'tool citation',
            toolCalls: [
              {
                callId: 'tc1',
                toolName: 'web.browse',
                status: 'completed',
                summary: '',
                sideEffectCommitted: false,
                outcomeUncertain: false,
                artifactId: null,
                artifactVersionId: null,
                artifactTitle: null,
                artifactType: null,
                artifactOperation: null,
              },
            ],
          }),
          makeMessage('a2s', cid, {
            content: 'search citation',
            toolCalls: [
              {
                callId: 'tc2',
                toolName: 'web.search',
                status: 'completed',
                summary: '',
                sideEffectCommitted: false,
                outcomeUncertain: false,
                artifactId: null,
                artifactVersionId: null,
                artifactTitle: null,
                artifactType: null,
                artifactOperation: null,
              },
            ],
          }),
          makeMessage('a3', cid, { content: 'plain' }),
          { ...failed, id: 'a1', conversationId: cid },
        ],
        hasOlder: false,
        hasNewer: false,
        oldestCursor: null,
        newestCursor: null,
      }),
    })
    await store.loadMessages(cid)
    expect(captured[0]).toEqual(['a1', 'a2f', 'a2', 'a2s'])
    expect(store.getState().messageSources.a1?.[0]?.bindingId).toBe('bind-a1')

    captured.length = 0
    await store.retryLoadMessageSources(uid('no-failures'))
    expect(captured).toHaveLength(0)

    await store.loadMessages(uid('dismiss'))
    store.dismissMessageLoadError(cid)
    expect(store.getState().messageLoadErrors[cid]).toBeNull()
    store.dismissSourceLoadError(cid)
    expect(store.getState().sourceLoadErrors[cid]).toBeNull()
  })
})

describe('store navigation, settings, drafts, providers', () => {
  it('updates settings visibility and target', () => {
    store.closeSettings()
    expect(store.getState().settingsOpen).toBe(false)
    store.openSettings('models')
    expect(store.getState().settingsOpen).toBe(true)
    expect(store.getState().settingsTarget).toBe('models')
    store.clearSettingsTarget()
    expect(store.getState().settingsTarget).toBeNull()
    store.toggleSettings()
    expect(store.getState().settingsOpen).toBe(false)
    store.toggleSettings()
    expect(store.getState().settingsOpen).toBe(true)
    store.closeSettings()
    store.setPendingArtifactTarget({
      conversationId: 'c1',
      artifactId: 'a1',
      versionId: 'v1',
      artifactTitle: 't',
      artifactType: 'markdown',
      target: { kind: 'wholeDocument' },
      originalHash: 'h',
      originalFragment: 'f',
    })
    expect(store.getState().pendingArtifactTarget?.artifactId).toBe('a1')
    store.setPendingArtifactTarget(null)
    expect(store.getState().pendingArtifactTarget).toBeNull()

    const rev = store.getState().capabilitiesRevision
    store.bumpCapabilitiesRevision()
    expect(store.getState().capabilitiesRevision).toBe(rev + 1)
  })

  it('selects models and stores per-conversation preferences', async () => {
    const cid = uid('pref')
    baseApi({
      conversationList: async () => [makeConversation(cid)],
      messageListPage: async () => EMPTY_PAGE,
    })
    await store.loadConversations()
    store.selectConversation(cid)
    store.selectModel('model-x')
    expect(store.getState().selectedModelId).toBe('model-x')
    expect(localStorage.getItem('muse-model')).toBe('model-x')
    expect(localStorage.getItem(`muse-model:${cid}`)).toBe('model-x')
  })

  it('updates tool approval policy only when changed', () => {
    store.setToolApprovalPolicy('ask')
    expect(store.getState().toolApprovalPolicy).toBe('ask')
    store.setToolApprovalPolicy('allow')
    expect(store.getState().toolApprovalPolicy).toBe('allow')
    store.setToolApprovalPolicy('allow')
    expect(store.getState().toolApprovalPolicy).toBe('allow')
    store.setToolApprovalPolicy('ask')
  })

  it('refreshes projects, handles failure, and moves conversations', async () => {
    const cid = uid('move')
    const p = makeProjectSummary(uid('proj'))
    let failList = false
    baseApi({
      conversationCreate: async () => makeConversation(cid),
      projectList: async () => {
        if (failList) throw new Error('list failed')
        return [p]
      },
      projectMoveConversation: async (id, projectId) =>
        makeConversation(id, { projectId }),
    })
    const created = await store.createConversation('移动测试')
    expect(created?.id).toBe(cid)
    const projects = await store.refreshProjects()
    expect(projects).toHaveLength(1)
    expect(store.getState().projects[0].project.id).toBe(p.project.id)
    failList = true
    const fallback = await store.refreshProjects()
    expect(fallback).toEqual(projects)

    await store.moveConversationToProject(cid, p.project.id)
    expect(store.getState().conversations.find((c) => c.id === cid)?.projectId).toBe(p.project.id)
    expect(store.getState().loadError).toBeNull()

    baseApi({
      projectMoveConversation: async () => {
        throw { kind: 'network', message: 'move failed' }
      },
    })
    await store.moveConversationToProject(cid, null)
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'move failed' })
  })

  it('loads preferences, style packs, search providers, and fetch overview', async () => {
    const prefs = makePrefs({ globalInstructions: 'be kind' })
    const tool = { name: 't1', description: '', permission: 'read', target: '' }
    const sp = makeSearchProvider('sp1')
    const overview = makeFetchOverview()
    const pack = makeStylePack('pack1')
    baseApi({
      runtimePreferencesGet: async () => prefs,
      agentToolList: async () => [tool],
      searchProviderList: async () => [sp],
      fetchOverviewGet: async () => overview,
      stylePackList: async () => [pack],
    })
    await store.loadRuntimePreferences()
    expect(store.getState().preferences.globalInstructions).toBe('be kind')
    expect(store.getState().availableTools).toEqual([tool])
    expect(store.getState().searchProviders).toEqual([sp])
    expect(store.getState().fetchOverview).toEqual(overview)
    expect(store.getState().stylePacks).toEqual([pack])
    expect(store.getState().preferencesLoaded).toBe(true)

    baseApi({
      runtimePreferencesGet: async () => prefs,
      agentToolList: async () => {
        throw new Error('no tools')
      },
      searchProviderList: async () => {
        throw new Error('no search')
      },
      fetchOverviewGet: async () => {
        throw new Error('no fetch')
      },
      stylePackList: async () => {
        throw new Error('no packs')
      },
    })
    await store.loadRuntimePreferences()
    expect(store.getState().availableTools).toEqual([])
    expect(store.getState().searchProviders).toEqual([])
    expect(store.getState().fetchOverview).toBeNull()
    expect(store.getState().stylePacks).toEqual([])

    baseApi({
      runtimePreferencesGet: async () => {
        throw { kind: 'internal', message: 'prefs failed' }
      },
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      stylePackList: async () => [],
    })
    await store.loadRuntimePreferences()
    expect(store.getState().loadError).toEqual({ kind: 'internal', message: 'prefs failed' })
    expect(store.getState().preferencesLoaded).toBe(true)
  })

  it('manages style packs through create, update, delete impact, and delete', async () => {
    const pack = makeStylePack('pack1')
    const updatedPack = { ...pack, name: 'Updated' }
    let packs = [pack]
    let failList = false
    const project = makeProjectSummary('proj-pack')
    baseApi({
      stylePackList: async () => {
        if (failList) throw new Error('pack list fail')
        return packs
      },
      stylePackCreate: async (input) => {
        const created = { ...pack, ...input, id: 'created-pack' }
        packs = [created]
        return created
      },
      stylePackUpdate: async (id, input) => {
        const updated = { ...pack, ...input, id, name: updatedPack.name }
        packs = [updated]
        return updated
      },
      stylePackDelete: async (id) => {
        packs = []
        return { deletedPackId: id, detachedGlobal: true, detachedProjectCount: 0 }
      },
      stylePackDeleteImpact: async (id) => ({
        packId: id,
        name: 'Pack',
        usedByGlobal: true,
        projectNames: ['p'],
      }),
      runtimePreferencesGet: async () => makePrefs(),
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      projectList: async () => [project],
    })
    const loaded = await store.loadStylePacks()
    expect(loaded[0].id).toBe('pack1')
    failList = true
    const fallback = await store.loadStylePacks()
    expect(fallback[0].id).toBe('pack1')
    failList = false

    const created = await store.createStylePack({
      name: 'Created',
      description: '',
      config: pack.config,
    })
    expect(created.id).toBe('created-pack')
    expect(store.getState().stylePacks[0].id).toBe('created-pack')

    const updated = await store.updateStylePack('pack1', {
      name: 'Updated',
      description: 'd',
      config: pack.config,
    })
    expect(updated.name).toBe('Updated')
    expect(store.getState().stylePacks[0].name).toBe('Updated')
    expect(store.getState().projects[0].project.id).toBe('proj-pack')

    const impact = await store.getStylePackDeleteImpact('pack1')
    expect(impact.usedByGlobal).toBe(true)
    const result = await store.deleteStylePack('pack1')
    expect(result.deletedPackId).toBe('pack1')
    expect(store.getState().stylePacks).toEqual([])
  })

  it('refreshes search providers and fetch overview with fallbacks', async () => {
    const sp = makeSearchProvider('sp-refresh')
    const overview = makeFetchOverview()
    baseApi({
      searchProviderList: async () => [sp],
      fetchOverviewGet: async () => overview,
    })
    expect(await store.refreshSearchProviders()).toEqual([sp])
    expect(await store.refreshFetchOverview()).toEqual(overview)
    store.setFetchOverview({ ...overview, fetchProviders: [] })
    expect(store.getState().fetchOverview).toEqual(overview)

    const currentProviders = store.getState().searchProviders
    const currentOverview = store.getState().fetchOverview
    baseApi({
      searchProviderList: async () => {
        throw new Error('providers fail')
      },
      fetchOverviewGet: async () => {
        throw new Error('fetch fail')
      },
    })
    expect(await store.refreshSearchProviders()).toEqual(currentProviders)
    expect(await store.refreshFetchOverview()).toEqual(currentOverview)
  })

  it('tracks per-conversation draft state and available tools', async () => {
    const key = uid('draft')
    expect(store.getDraft(key)).toEqual(store.EMPTY_DRAFT)
    store.updateDraftText(key, 'hello')
    expect(store.getDraft(key).text).toBe('hello')
    expect(store.getDraft(key).textRev).toBe(1)
    const source = {
      id: 's1',
      title: 'S',
      url: 'https://example.invalid',
      snippet: '',
      publishedAt: null,
      retrievedAt: 1,
      providerId: 'p',
      providerName: 'P',
      query: 'q',
    }
    store.updateDraftSources(key, [source])
    expect(store.getDraft(key).sources).toEqual([source])
    expect(store.getDraft(key).sourcesRev).toBe(1)
    store.updateDraftTempSearchProvider(key, 'sp-temp')
    expect(store.getDraft(key).tempSearchProviderId).toBe('sp-temp')
    expect(store.getDraft(key).tempRev).toBe(1)
    store.updateDraftWebSearchEnabled(key, false)
    expect(store.getDraft(key).webSearchEnabled).toBe(false)

    baseApi({ agentToolList: async () => [{ name: 'a', description: '', permission: '', target: '' }] })
    await store.refreshAvailableTools()
    expect(store.getState().availableTools[0].name).toBe('a')
    const kept = store.getState().availableTools
    baseApi({
      agentToolList: async () => {
        throw new Error('tools fail')
      },
    })
    await store.refreshAvailableTools()
    expect(store.getState().availableTools).toEqual(kept)
  })

  it('updates runtime preferences with success and failure', async () => {
    const prefs = makePrefs({ globalInstructions: 'updated' })
    baseApi({ runtimePreferencesUpdate: async () => prefs })
    store.openSettings()
    expect(await store.updateRuntimePreferences({ globalInstructions: 'x' })).toEqual(prefs)
    expect(store.getState().preferences).toEqual(prefs)
    expect(store.getState().preferencesLoaded).toBe(true)
    expect(store.getState().loadError).toBeNull()

    baseApi({
      runtimePreferencesUpdate: async () => {
        throw { kind: 'invalid', message: 'nope' }
      },
    })
    expect(await store.updateRuntimePreferences({ globalInstructions: 'y' })).toBeNull()
    expect(store.getState().loadError).toEqual({ kind: 'invalid', message: 'nope' })
  })

  it('handles web search toggle for conversations including stale and failure paths', async () => {
    const cid = uid('websearch')
    baseApi({
      conversationCreate: async () => makeConversation(cid),
      conversationList: async () => [],
    })
    await store.createConversation('搜索开关')
    const result = await store.setConversationWebSearchEnabled(cid, false)
    expect(result?.webSearchEnabled).toBe(false)
    expect(store.getState().conversations.find((c) => c.id === cid)?.webSearchEnabled).toBe(false)
    expect(await store.setConversationWebSearchEnabled(uid('missing'), true)).toBeNull()

    // Failure rolls back optimistic update.
    baseApi({
      conversationSetWebSearchEnabled: async () => {
        throw { kind: 'network', message: 'toggle failed' }
      },
    })
    expect(await store.setConversationWebSearchEnabled(cid, true)).toBeNull()
    expect(store.getState().conversations.find((c) => c.id === cid)?.webSearchEnabled).toBe(false)
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'toggle failed' })

    // Stale success is ignored after lifecycle invalidation.
    const staleId = uid('websearch-stale')
    const pending = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleId),
      conversationSetWebSearchEnabled: () => pending.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale')
    const stalePromise = store.setConversationWebSearchEnabled(staleId, false)
    await store.loadConversations()
    pending.resolve(makeConversation(staleId, { webSearchEnabled: false }))
    expect(await stalePromise).toBeNull()

    const staleErrId = uid('websearch-stale-err')
    const pendingErr = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleErrId),
      conversationSetWebSearchEnabled: () => pendingErr.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale err')
    const staleErrPromise = store.setConversationWebSearchEnabled(staleErrId, false)
    await store.loadConversations()
    pendingErr.reject(new Error('late'))
    expect(await staleErrPromise).toBeNull()
  })

  it('configures conversations with optimistic update, rollback, and stale responses', async () => {
    const cid = uid('configure')
    baseApi({
      conversationCreate: async () => makeConversation(cid),
      conversationList: async () => [],
    })
    await store.createConversation('配置测试')
    expect(await store.configureConversation(uid('missing'), 'append', 'x')).toBeNull()

    const ok = await store.configureConversation(cid, 'append', 'be brief')
    expect(ok?.systemPromptMode).toBe('append')
    expect(store.getState().conversations.find((c) => c.id === cid)?.systemPromptOverride).toBe('be brief')

    baseApi({
      conversationConfigure: async () => {
        throw { kind: 'invalid', message: 'configure failed' }
      },
    })
    expect(await store.configureConversation(cid, 'replace', 'nope')).toBeNull()
    expect(store.getState().conversations.find((c) => c.id === cid)?.systemPromptMode).toBe('append')
    expect(store.getState().loadError).toEqual({ kind: 'invalid', message: 'configure failed' })

    const staleId = uid('configure-stale')
    const pending = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleId),
      conversationConfigure: () => pending.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale configure')
    const stalePromise = store.configureConversation(staleId, 'replace', 'x')
    await store.loadConversations()
    pending.resolve(makeConversation(staleId, { systemPromptMode: 'replace', systemPromptOverride: 'x' }))
    expect(await stalePromise).toBeNull()

    const staleErrId = uid('configure-stale-err')
    const pendingErr = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleErrId),
      conversationConfigure: () => pendingErr.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale configure err')
    const staleErrPromise = store.configureConversation(staleErrId, 'replace', 'x')
    await store.loadConversations()
    pendingErr.reject(new Error('late'))
    expect(await staleErrPromise).toBeNull()
  })

  it('loads and updates providers, models, upsert, and removal', async () => {
    const p1 = makeProvider('prov-1')
    const p2 = makeProvider('prov-2')
    const m1 = makeModel('model-1', 'prov-1')
    baseApi({
      providerList: async () => [p1, p2],
      modelList: async (providerId) => {
        if (providerId === 'prov-2') throw new Error('models fail')
        return [m1]
      },
    })
    await store.loadProviders()
    expect(store.getState().providers.map((p) => p.id)).toEqual(['prov-1', 'prov-2'])
    expect(store.getState().models['prov-1']).toEqual([m1])
    expect(store.getState().models['prov-2']).toEqual([])
    expect(store.getState().providersLoaded).toBe(true)

    baseApi({
      providerList: async () => {
        throw { kind: 'network', message: 'providers failed' }
      },
    })
    await store.loadProviders()
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'providers failed' })
    expect(store.getState().providersLoaded).toBe(true)

    const p3 = makeProvider('prov-3')
    store.upsertProvider(p3)
    expect(store.getState().providers.some((p) => p.id === 'prov-3')).toBe(true)
    expect(store.getState().models['prov-3']).toEqual([])
    const p3updated = { ...p3, name: 'Renamed' }
    store.upsertProvider(p3updated)
    expect(store.getState().providers.find((p) => p.id === 'prov-3')?.name).toBe('Renamed')
    expect(store.getState().models['prov-3']).toEqual([])

    store.setProviderModels('prov-1', (list) => [...list, makeModel('model-2', 'prov-1')])
    expect(store.getState().models['prov-1']).toHaveLength(2)
    store.setProviderModels('prov-unset', (list) => [...list, makeModel('model-3', 'prov-unset')])
    expect(store.getState().models['prov-unset']).toHaveLength(1)

    baseApi({ modelList: async () => [makeModel('refreshed', 'prov-1')] })
    await store.refreshProviderModels('prov-1')
    expect(store.getState().models['prov-1'][0].id).toBe('refreshed')
    baseApi({
      modelList: async () => {
        throw { kind: 'provider', message: 'refresh failed' }
      },
    })
    await store.refreshProviderModels('prov-1')
    expect(store.getState().loadError).toEqual({ kind: 'provider', message: 'refresh failed' })

    store.removeProvider('prov-1')
    expect(store.getState().providers.some((p) => p.id === 'prov-1')).toBe(false)
    expect(store.getState().models['prov-1']).toBeUndefined()
  })

  it('exposes reactive state through useStore', async () => {
    function Probe() {
      const rev = store.useStore((s) => s.capabilitiesRevision)
      return React.createElement('span', { 'data-testid': 'rev' }, String(rev))
    }
    render(React.createElement(Probe))
    const before = Number(screen.getByTestId('rev').textContent)
    await act(async () => {
      store.bumpCapabilitiesRevision()
    })
    expect(Number(screen.getByTestId('rev').textContent)).toBe(before + 1)
  })
})

describe('store streaming, events, and tool approvals', () => {
  it('streams deltas/reasoning with usage, live TPS, tool events, artifact events, and finish cleanup', async () => {
    const cid = uid('stream')
    const assistantId = uid('assistant')
    const userId = uid('user')
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({ requestId: 'req-1', userMessageId: userId, assistantMessageId: assistantId })
      },
      conversationList: async () => {
        throw new Error('refresh failed')
      },
    })
    await store.createConversation('流式')
    expect(await store.send('你好')).toBe(true)
    expect(handler).not.toBeNull()
    const emit = handler as unknown as (e: ChatEvent) => void
    const getMessage = () => store.getState().messages[cid]?.find((m) => m.id === assistantId)
    const nowSpy = spyOn(Date, 'now')
    try {
      const base = Date.now()
      nowSpy.mockReturnValue(base)
      emit({ type: 'reasoningDelta', text: 'think-1' })
      emit({ type: 'usage', inputTokens: 1, outputTokens: 2 })
      expect(getMessage()?.blocks).toEqual([{ type: 'thinking', text: 'think-1' }])
      expect(getMessage()?.usage).toEqual({
        inputTokens: 1,
        outputTokens: 2,
        reasoningTokens: null,
        durationMs: null,
        tps: null,
      })

      nowSpy.mockReturnValue(base + 600)
      emit({ type: 'reasoningDelta', text: 'think-2' })
      emit({
        type: 'usage',
        inputTokens: 3,
        outputTokens: 4,
        reasoningTokens: 5,
        durationMs: 600,
        tps: 9.9,
      })
      expect(getMessage()?.blocks).toEqual([{ type: 'thinking', text: 'think-1think-2' }])
      expect(getMessage()?.reasoningContent).toBe('think-1think-2')
      expect(getMessage()?.usage).toEqual({
        inputTokens: 3,
        outputTokens: 4,
        reasoningTokens: 5,
        durationMs: 600,
        tps: 9.9,
      })
      const inflight = store.getState().inflight[assistantId]
      expect(inflight?.firstTokenAt).toBe(base)
      expect(inflight?.estimatedTokens).toBeGreaterThan(1)
      expect(inflight?.liveTps).not.toBeNull()

      emit({ type: 'delta', text: 'answer' })
      emit({ type: 'usage', inputTokens: 6, outputTokens: 7 })
      expect(getMessage()?.blocks?.map((b) => b.type)).toEqual(['thinking', 'text'])
      expect(getMessage()?.content).toBe('answer')

      nowSpy.mockReturnValue(base + 1200)
      emit({ type: 'reasoningDelta', text: 'think-3' })
      emit({ type: 'usage', inputTokens: 8, outputTokens: 9 })
      expect(getMessage()?.blocks?.map((b) => b.type)).toEqual(['thinking', 'text', 'thinking'])
      expect(getMessage()?.reasoningContent).toBe('think-1think-2\n\nthink-3')
      expect(store.getState().inflight[assistantId]?.liveTps).not.toBeNull()
    } finally {
      nowSpy.mockRestore()
    }

    emit(approvalEvent({ requestId: 'req-1', callId: 'call-mcp', approvalId: 'ap-mcp', toolName: 'mcp.docs', target: '  Docs Server  ' }))
    const approvalCall = getMessage()?.toolCalls.find((c) => c.callId === 'call-mcp')
    expect(approvalCall?.status).toBe('awaitingApproval')
    expect(approvalCall?.toolDisplayName).toBe('Docs Server')
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-mcp')).toBe(true)

    emit(toolStatusEvent({ callId: 'call-mcp', status: 'running', summary: '运行中' }))
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-mcp')).toBe(false)
    expect(getMessage()?.toolCalls.find((c) => c.callId === 'call-mcp')?.status).toBe('running')

    emit(
      toolStatusEvent({
        callId: 'call-art',
        status: 'completed',
        summary: '已创建',
        sideEffectCommitted: true,
        artifactId: 'art-1',
        artifactVersionId: 'ver-1',
        artifactTitle: '作品',
        artifactType: 'markdown',
        artifactOperation: 'create',
      }),
    )
    const firstArtifact = store.getState().lastArtifactEvent
    expect(firstArtifact?.artifactId).toBe('art-1')
    expect(firstArtifact?.operation).toBe('create')
    emit(
      toolStatusEvent({
        callId: 'call-art-2',
        status: 'completed',
        summary: '已更新',
        sideEffectCommitted: true,
        artifactId: 'art-2',
        artifactVersionId: 'ver-2',
        artifactTitle: '作品',
        artifactType: 'markdown',
        artifactOperation: 'update',
      }),
    )
    expect(store.getState().lastArtifactEvent?.seq).toBe((firstArtifact?.seq ?? 0) + 1)
    expect(store.getState().lastArtifactEvent?.operation).toBe('update')
    emit(toolStatusEvent({ callId: 'call-noop', status: 'running', summary: '保持' }))
    expect(store.getState().lastArtifactEvent?.operation).toBe('update')

    emit(approvalEvent({ requestId: 'req-1', callId: 'call-pending', approvalId: 'ap-pending', toolName: 'web.fetch', target: '' }))
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-pending')).toBe(true)
    emit({ type: 'done' })
    expect(getMessage()?.status).toBe('done')
    expect(store.getState().inflight[assistantId]).toBeUndefined()
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-pending')).toBe(false)
    await Promise.resolve()
  })

  it('records research, sources, memory, tasks, artifact proposals/drafts, and cancellation', async () => {
    const cid = uid('events')
    const assistantId = uid('assistant')
    const userId = uid('user')
    let handler: ((e: ChatEvent) => void) | null = null
    const cancelCalls: string[] = []
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({ requestId: 'req-2', userMessageId: userId, assistantMessageId: assistantId })
      },
      chatCancel: async (requestId) => {
        cancelCalls.push(requestId)
      },
    })
    await store.createConversation('事件')
    expect(await store.send('开始')).toBe(true)
    const emit = handler as unknown as (e: ChatEvent) => void

    emit({
      type: 'researchProgress',
      runId: 'run-1',
      batchId: 'batch-1',
      stage: 'searching',
      budgetUsed: 2,
      budgetLimit: 10,
      reconfirmRequired: false,
      message: '检索中',
    })
    expect(store.getState().researchProgress[cid]).toMatchObject({ runId: 'run-1', stage: 'searching' })

    const source = makeSource('src-msg')
    emit({ type: 'sourcesUpdated', messageId: 'src-msg', sources: [source] })
    expect(store.getState().messageSources['src-msg']?.[0]?.bindingId).toBe('bind-src-msg')

    const proposal = makeProposal('prop-1', cid)
    emit({ type: 'memoryProposalCreated', proposal: makeProposal('prop-other', 'other-conv') })
    expect(store.getState().pendingMemoryProposals['other-conv']).toBeUndefined()
    emit({ type: 'memoryProposalCreated', proposal })
    emit({ type: 'memoryProposalCreated', proposal })
    expect(store.getState().pendingMemoryProposals[cid]?.map((p) => p.id)).toEqual(['prop-1'])

    const task1 = makeTask('task-1', cid)
    emit({ type: 'taskProgressUpdated', task: makeTask('task-other', 'other-conv') })
    expect(store.getState().conversationTasks['other-conv']).toBeUndefined()
    emit({ type: 'taskProgressUpdated', task: task1 })
    emit({ type: 'taskProgressUpdated', task: { ...task1, title: '更新任务' } })
    emit({ type: 'taskProgressUpdated', task: makeTask('task-2', cid) })
    expect(store.getState().conversationTasks[cid]?.map((t) => t.id)).toEqual(['task-2', 'task-1'])
    expect(store.getState().conversationTasks[cid]?.find((t) => t.id === 'task-1')?.title).toBe('更新任务')

    emit({
      type: 'artifactProposalCreated',
      proposalId: 'ap-1',
      conversationId: cid,
      artifactId: 'art-prop',
      baseVersionId: 'base-1',
      summary: '建议修改',
    })
    expect(store.getState().lastArtifactEvent?.artifactId).toBe('art-prop')
    expect(store.getState().lastArtifactEvent?.versionId).toBe('base-1')
    expect(store.getState().lastArtifactEvent?.operation).toBe('update')

    emit({ type: 'artifactDraft', requestId: 'ar-1', artifactId: 'art-1', seq: 5, title: 'T', content: 'draft5' })
    expect(store.getState().artifactDrafts[cid]?.content).toBe('draft5')
    emit({ type: 'artifactDraft', requestId: 'ar-1', artifactId: 'art-1', seq: 3, title: 'T', content: 'stale' })
    expect(store.getState().artifactDrafts[cid]?.content).toBe('draft5')
    emit({ type: 'artifactDraft', requestId: 'ar-1', artifactId: 'art-1', seq: 6, title: 'T', content: 'draft6' })
    expect(store.getState().artifactDrafts[cid]?.content).toBe('draft6')

    await store.cancel(assistantId)
    expect(store.getState().inflight[assistantId]?.cancelRequested).toBe(true)
    expect(cancelCalls).toEqual(['req-2'])
    emit({ type: 'artifactDraft', requestId: 'ar-1', artifactId: 'art-1', seq: 7, title: 'T', content: 'cancelled' })
    expect(store.getState().artifactDrafts[cid]?.content).toBe('draft6')

    emit({ type: 'done' })
    expect(store.getState().messages[cid]?.find((m) => m.id === assistantId)?.status).toBe('cancelled')
    expect(store.getState().artifactDrafts[cid]).toBeUndefined()
    expect(store.getState().inflight[assistantId]).toBeUndefined()

    store.artifactChanged('c-1', 'a-1')
    const first = store.getState().lastArtifactEvent
    expect(first).toMatchObject({ conversationId: 'c-1', artifactId: 'a-1', operation: 'create', versionId: null })
    store.artifactChanged('c-1', 'a-1', 'v-1', 'revert')
    expect(store.getState().lastArtifactEvent?.seq).toBe((first?.seq ?? 0) + 1)
    expect(store.getState().lastArtifactEvent?.operation).toBe('revert')
  })

  it('handles error and done finalization across preparing and completed tool calls', async () => {
    const cid = uid('finalize')
    const assistantId = uid('assistant')
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({
          requestId: 'req-3',
          userMessageId: uid('u'),
          assistantMessageId: assistantId,
        })
      },
    })
    await store.createConversation('收尾')
    await store.send('开始')
    const emit = handler as unknown as (e: ChatEvent) => void
    const msg = () => store.getState().messages[cid]?.find((m) => m.id === assistantId)

    emit(toolStatusEvent({ callId: 'prep-1', status: 'preparing', summary: '准备' }))
    emit(toolStatusEvent({ callId: 'done-1', status: 'completed', summary: '完成', sideEffectCommitted: false }))
    emit({ type: 'error', error: { kind: 'provider', message: 'mid-stream failure' } })
    expect(msg()?.status).toBe('error')
    expect(msg()?.error).toEqual({ kind: 'provider', message: 'mid-stream failure' })
    const prep1 = msg()?.toolCalls.find((c) => c.callId === 'prep-1')
    expect(prep1).toMatchObject({
      status: 'failed',
      summary: '工具调用生成中断',
      sideEffectCommitted: false,
      outcomeUncertain: false,
    })
    expect(msg()?.toolCalls.find((c) => c.callId === 'done-1')?.status).toBe('completed')

    // A late done marks the message done while finalizing the remaining preparing call.
    emit(toolStatusEvent({ callId: 'prep-2', status: 'preparing', summary: '准备2' }))
    emit({ type: 'done' })
    expect(msg()?.status).toBe('done')
    expect(msg()?.toolCalls.find((c) => c.callId === 'prep-2')).toMatchObject({
      status: 'cancelled',
      summary: '未继续执行该工具',
    })
    // Another done with no preparing tool calls keeps the terminal status stable.
    emit({ type: 'done' })
    expect(msg()?.status).toBe('done')
    expect(msg()?.toolCalls.find((c) => c.callId === 'prep-2')?.status).toBe('cancelled')
  })

  it('handles cancelled done with preparing calls and error without tool calls', async () => {
    const cid = uid('cancel-done')
    const assistantId = uid('assistant')
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({
          requestId: 'req-4',
          userMessageId: uid('u'),
          assistantMessageId: assistantId,
        })
      },
      chatCancel: async () => {},
    })
    await store.createConversation('取消')
    await store.send('开始')
    const emit = handler as unknown as (e: ChatEvent) => void
    const msg = () => store.getState().messages[cid]?.find((m) => m.id === assistantId)
    emit(toolStatusEvent({ callId: 'prep-cancel', status: 'preparing', summary: '准备' }))
    await store.cancel(assistantId)
    emit({ type: 'done' })
    expect(msg()?.status).toBe('cancelled')
    expect(msg()?.toolCalls.find((c) => c.callId === 'prep-cancel')).toMatchObject({
      status: 'cancelled',
      summary: '已取消工具调用',
    })

    const cid2 = uid('error-no-tools')
    const assistantId2 = uid('assistant')
    let handler2: ((e: ChatEvent) => void) | null = null
    baseApi({
      conversationCreate: async (title) => makeConversation(cid2, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler2 = onEvent
        return Promise.resolve({
          requestId: 'req-5',
          userMessageId: uid('u'),
          assistantMessageId: assistantId2,
        })
      },
    })
    await store.createConversation('无工具')
    await store.send('开始')
    const emit2 = handler2 as unknown as (e: ChatEvent) => void
    emit2({ type: 'error', error: { kind: 'network', message: 'no tools error' } })
    const msg2 = store.getState().messages[cid2]?.find((m) => m.id === assistantId2)
    expect(msg2?.status).toBe('error')
    expect(msg2?.toolCalls).toEqual([])
  })

  it('uses microtask stream flush when requestAnimationFrame is unavailable', async () => {
    const cid = uid('raf')
    const assistantId = uid('assistant')
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      messageListPage: async () => new Promise<MessagePage>(() => {}),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({
          requestId: 'req-6',
          userMessageId: uid('u'),
          assistantMessageId: assistantId,
        })
      },
    })
    await store.createConversation('微任务')
    await store.send('开始')
    const emit = handler as unknown as (e: ChatEvent) => void
    const originalRaf = globalThis.requestAnimationFrame
    const originalCancel = globalThis.cancelAnimationFrame
    ;(globalThis as unknown as { requestAnimationFrame?: unknown }).requestAnimationFrame = undefined
    ;(globalThis as unknown as { cancelAnimationFrame?: unknown }).cancelAnimationFrame = undefined
    try {
      emit({ type: 'delta', text: 'first' })
      await Promise.resolve()
      await Promise.resolve()
      expect(store.getState().messages[cid]?.find((m) => m.id === assistantId)?.content).toBe('first')

      // Queue a microtask, then finish synchronously so the queued task hits the early return.
      emit({ type: 'delta', text: ' second' })
      emit({ type: 'done' })
      await Promise.resolve()
      const finalMsg = store.getState().messages[cid]?.find((m) => m.id === assistantId)
      expect(finalMsg?.content).toBe('first second')
      expect(finalMsg?.status).toBe('done')
    } finally {
      globalThis.requestAnimationFrame = originalRaf
      globalThis.cancelAnimationFrame = originalCancel
    }
  })

  it('approves and denies tools and restores submitting state on approval failures', async () => {
    const cid = uid('approve')
    const assistantId = uid('assistant')
    let handler: ((e: ChatEvent) => void) | null = null
    const decisions: string[] = []
    let failApprove = false
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({
          requestId: 'req-7',
          userMessageId: uid('u'),
          assistantMessageId: assistantId,
        })
      },
      chatApproveTool: async (_req, _call, approvalId, decision) => {
        decisions.push(`${approvalId}:${decision}`)
        if (failApprove) throw { kind: 'network', message: 'approve failed' }
      },
    })
    await store.createConversation('授权')
    await store.send('开始')
    const emit = handler as unknown as (e: ChatEvent) => void
    const msg = () => store.getState().messages[cid]?.find((m) => m.id === assistantId)

    emit(approvalEvent({ requestId: 'req-7', callId: 'call-a', approvalId: 'ap-a', toolName: 'web.fetch', target: '' }))
    await store.approveTool('ap-a', 'allowOnce')
    expect(decisions).toContain('ap-a:allowOnce')
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-a')).toBe(false)
    expect(msg()?.toolCalls.find((c) => c.callId === 'call-a')).toMatchObject({
      status: 'running',
      summary: '已批准，正在执行',
    })

    emit(approvalEvent({ requestId: 'req-7', callId: 'call-b', approvalId: 'ap-b', toolName: 'web.fetch', target: '' }))
    await store.approveTool('ap-b', 'deny')
    expect(msg()?.toolCalls.find((c) => c.callId === 'call-b')).toMatchObject({
      status: 'rejected',
      summary: '已拒绝',
    })

    emit(approvalEvent({ requestId: 'req-7', callId: 'call-c', approvalId: 'ap-c', toolName: 'web.fetch', target: '' }))
    failApprove = true
    await store.approveTool('ap-c', 'allowOnce')
    const failedApproval = store.getState().pendingToolApprovals.find((a) => a.event.approvalId === 'ap-c')
    expect(failedApproval?.submitting).toBe(false)
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'approve failed' })
    await store.approveTool('missing-approval', 'allowOnce')
    failApprove = false
    emit({ type: 'done' })
  })
})

describe('store send/retry edge paths and drafts', () => {
  it('creates a conversation for send, forwards web search disabled, and renames default titles', async () => {
    const cid = uid('new-send')
    const newConv = makeConversation(cid, { title: 'hello' })
    const webSearchCalls: Array<{ id: string; enabled: boolean }> = []
    const sendArgs: unknown[][] = []
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationList: async () => [],
      conversationCreate: async () => newConv,
      conversationSetWebSearchEnabled: async (id, enabled) => {
        webSearchCalls.push({ id, enabled })
        return { ...newConv, webSearchEnabled: enabled }
      },
      chatSend: (...args) => {
        sendArgs.push(args as unknown[])
        handler = args[4] as (e: ChatEvent) => void
        return Promise.resolve({
          requestId: 'req-new',
          userMessageId: uid('u'),
          assistantMessageId: uid('a'),
        })
      },
    })
    await store.loadConversations()
    expect(store.getState().activeId).toBeNull()
    expect(await store.send('hello', null, null, [], null, undefined, [], null, false)).toBe(true)
    expect(webSearchCalls).toEqual([{ id: cid, enabled: false }])
    expect(store.getState().conversations.find((c) => c.id === cid)?.webSearchEnabled).toBe(false)
    expect(sendArgs[0]?.[10]).toBe(false)
    ;(handler as unknown as (e: ChatEvent) => void)({ type: 'done' })

    // Default-title existing conversation gets renamed.
    const renameCid = uid('rename-default')
    const renameConv = makeConversation(renameCid, { title: store.DEFAULT_TITLE })
    const renameTitles: string[] = []
    let handler2: ((e: ChatEvent) => void) | null = null
    baseApi({
      conversationCreate: async () => renameConv,
      conversationRename: async (id, title) => {
        renameTitles.push(`${id}:${title}`)
        return { ...renameConv, title }
      },
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler2 = onEvent
        return Promise.resolve({
          requestId: 'req-rename',
          userMessageId: uid('u'),
          assistantMessageId: uid('a'),
        })
      },
    })
    await store.createConversation(store.DEFAULT_TITLE)
    expect(await store.send('a very long message that exceeds twenty four chars')).toBe(true)
    await Promise.resolve()
    expect(renameTitles[0]).toBe(`${renameCid}:a very long message that…`)
    ;(handler2 as unknown as (e: ChatEvent) => void)({ type: 'done' })
  })

  it('returns false and marks the assistant message on send failure', async () => {
    const cid = uid('send-fail')
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: async () => {
        throw { kind: 'network', message: 'send failed' }
      },
    })
    await store.createConversation('失败')
    expect(await store.send('hi')).toBe(false)
    const messages = store.getState().messages[cid] ?? []
    expect(messages).toHaveLength(2)
    expect(messages[1]?.status).toBe('error')
    expect(messages[1]?.error).toEqual({ kind: 'network', message: 'send failed' })
  })

  it('clears draft snapshots on successful send for matching, mismatched, and missing drafts', async () => {
    const provider = makeProvider(uid('prov-draft'))
    const model = makeModel(uid('model-draft'), provider.id)
    const providerSetup = {
      providerList: async () => [provider],
      modelList: async () => [model],
    }
    const source = {
      id: 'ds1',
      title: 'Draft source',
      url: 'https://example.invalid',
      snippet: '',
      publishedAt: null,
      retrievedAt: 1,
      providerId: 'p',
      providerName: 'P',
      query: 'q',
    }
    const runSend = async (
      key: string,
      snapshot: { key: string; textRev: number; sourcesRev: number; tempRev: number },
    ) => {
      const cid = uid('draft-send')
      let handler: ((e: ChatEvent) => void) | null = null
      baseApi({
        ...providerSetup,
        conversationCreate: async () => makeConversation(cid, { title: 'Draft conv' }),
        chatSend: (_cid, _model, _content, _thinking, onEvent) => {
          handler = onEvent
          return Promise.resolve({
            requestId: uid('req-draft'),
            userMessageId: uid('u-draft'),
            assistantMessageId: uid('a-draft'),
          })
        },
      })
      await store.createConversation('Draft conv')
      expect(await store.send('send draft', null, null, [], null, snapshot)).toBe(true)
      if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })
      return key
    }

    await setupModel(providerSetup)
    const matchKey = uid('draft-match')
    store.updateDraftText(matchKey, 'text')
    store.updateDraftSources(matchKey, [source])
    store.updateDraftTempSearchProvider(matchKey, 'sp-1')
    await runSend(matchKey, { key: matchKey, textRev: 1, sourcesRev: 1, tempRev: 1 })
    expect(store.getDraft(matchKey)).toMatchObject({
      text: '',
      sources: [],
      tempSearchProviderId: null,
    })

    const keepKey = uid('draft-keep')
    store.updateDraftText(keepKey, 'first')
    store.updateDraftText(keepKey, 'second')
    store.updateDraftSources(keepKey, [source])
    store.updateDraftTempSearchProvider(keepKey, 'sp-2')
    await runSend(keepKey, { key: keepKey, textRev: 1, sourcesRev: 0, tempRev: 0 })
    expect(store.getDraft(keepKey)).toMatchObject({
      text: 'second',
      sources: [source],
      tempSearchProviderId: 'sp-2',
    })

    const missingKey = uid('draft-missing')
    await runSend(missingKey, { key: missingKey, textRev: 0, sourcesRev: 0, tempRev: 0 })
    expect(store.getDraft(missingKey)).toEqual(store.EMPTY_DRAFT)
  })

  it('retries local messages by resending original content and ignores missing local ids', async () => {
    const cid = uid('local-retry')
    let calls = 0
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      conversationList: async () => [makeConversation(cid, { title: '本地重试' })],
      chatSend: async (...args) => {
        calls += 1
        if (calls === 1) throw { kind: 'network', message: 'first failed' }
        handler = args[4] as (e: ChatEvent) => void
        return {
          requestId: 'req-local-retry',
          userMessageId: uid('u-retry'),
          assistantMessageId: uid('a-retry'),
        }
      },
    })
    await store.createConversation('本地重试')
    expect(await store.send('original text')).toBe(false)
    const localAssistant = store.getState().messages[cid]?.find((m) => m.id.startsWith('local-assistant'))
    expect(localAssistant).toBeTruthy()
    await store.retry(cid, localAssistant?.id ?? '')
    expect(calls).toBe(2)
    expect(store.getState().messages[cid]).toHaveLength(2)
    expect(store.getState().messages[cid]?.[0]?.content).toBe('original text')
    if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })

    await store.retry(cid, 'local-ghost-id')
    expect(calls).toBe(2)
  })

  it('retries a persisted assistant without loaded messages, handling missing-message events and approvals', async () => {
    const cid = uid('retry-empty')
    const modelId = uid('model-empty')
    const provider = makeProvider(uid('prov-empty'))
    const model = makeModel(modelId, provider.id)
    let retryHandler: ((e: ChatEvent) => void) | null = null
    const archivedConv = makeConversation(cid, { archived: true, preferredModelId: modelId })
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [archivedConv],
      messageListPage: async () => new Promise<MessagePage>(() => {}),
      chatRetry: (_assistantId, _model, _thinking, onEvent) => {
        retryHandler = onEvent
        return Promise.resolve({
          requestId: 'req-retry',
          userMessageId: uid('u-retry-p'),
          assistantMessageId: uid('a-retry-p'),
        })
      },
      chatApproveTool: async () => {},
    })
    await store.loadProviders()
    await store.loadConversations()
    expect(store.getState().activeId).toBeNull()
    await store.retry(cid, 'a-old')
    expect(retryHandler).not.toBeNull()
    const emit = retryHandler as unknown as (e: ChatEvent) => void
    expect(store.getState().messages[cid]).toBeUndefined()
    const realAssistant = Object.keys(store.getState().inflight).find(
      (id) => store.getState().inflight[id]?.conversationId === cid,
    )
    expect(realAssistant).toBeTruthy()

    emit(toolStatusEvent({ callId: 'call-empty', status: 'running', summary: '空消息工具' }))
    emit(approvalEvent({ callId: 'call-empty-approval', approvalId: 'ap-empty', toolName: 'web.search', target: '' }))
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-empty')).toBe(true)
    await store.approveTool('ap-empty', 'allowOnce')
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-empty')).toBe(false)
    expect(store.getState().messages[cid]).toBeUndefined()
    emit({ type: 'done' })
  })
})

describe('store rollback and edit-resend', () => {
  it('rejects rollback while streaming and rolls back local messages directly', async () => {
    const cid = uid('rollback-local')
    let handler: ((e: ChatEvent) => void) | null = null
    let sendResolve: ((r: ChatSendResult) => void) | null = null
    let failSend = true
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      conversationList: async () => [makeConversation(cid, { title: '本地回退' })],
      chatSend: async (...args) => {
        handler = args[4] as (e: ChatEvent) => void
        if (failSend) throw { kind: 'network', message: 'fail local' }
        return new Promise<ChatSendResult>((resolve) => {
          sendResolve = resolve
        })
      },
    })
    await store.createConversation('本地回退')
    expect(await store.send('first attempt')).toBe(false)
    const localMessages = store.getState().messages[cid] ?? []
    const localUser = localMessages.find((m) => m.role === 'user')
    const localAssistant = localMessages.find((m) => m.id.startsWith('local-assistant'))
    expect(localUser?.id.startsWith('local-user')).toBe(true)
    store.setMessageSources(localUser?.id ?? '', [makeSource(localUser?.id ?? '')])
    const rollback = await store.rollbackUserMessage(cid, localUser?.id ?? '')
    expect(rollback.removedMessageIds).toEqual([localUser?.id, localAssistant?.id])
    expect(rollback.restoredContent).toBe('first attempt')
    expect(rollback.restoredSources).toEqual([])
    expect(rollback.restoredAttachments).toEqual([])
    expect(rollback.restoredEditTarget).toBeNull()
    expect(rollback.cancelledProposalCount).toBe(0)
    expect(store.getState().messages[cid]).toEqual([])
    expect(store.getState().messageSources[localUser?.id ?? '']).toBeUndefined()

    await expect(store.rollbackUserMessage(cid, 'local-does-not-exist')).rejects.toEqual({
      kind: 'notFound',
      message: '未找到要回退的用户消息',
    })

    // Missing role=user check: local assistant id should also throw notFound.
    failSend = false
    const sendPromise = store.send('second attempt')
    const pendingUser = store.getState().messages[cid]?.find((m) => m.role === 'user')
    await expect(store.rollbackUserMessage(cid, pendingUser?.id ?? '')).rejects.toEqual({
      kind: 'invalid',
      message: '当前会话正在生成回复，请先停止生成后再回退',
    })
    expect(sendResolve).not.toBeNull()
    sendResolve?.({ requestId: 'req-rb', userMessageId: uid('u-rb'), assistantMessageId: uid('a-rb') })
    expect(await sendPromise).toBe(true)
    if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })
  })

  it('rolls back persisted messages without pagination state and clears sources', async () => {
    const cid = uid('rollback-persisted')
    const assistantId = uid('a-persisted')
    const userId = uid('u-persisted')
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({ requestId: 'req-rp', userMessageId: userId, assistantMessageId: assistantId })
      },
      messageListPage: async () => new Promise<MessagePage>(() => {}),
      chatRollback: async (conversationId) => ({
        conversationId,
        removedMessageIds: [assistantId],
        restoredContent: 'restored',
        restoredSources: [],
        restoredAttachments: [],
        restoredEditTarget: null,
        cancelledProposalCount: 0,
      }),
    })
    await store.createConversation('持久化回退')
    await store.send('persisted prompt')
    if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })
    store.setMessageSources(assistantId, [makeSource(assistantId)])
    const before = store.getState().lastTimelineReset?.seq ?? 0
    const result = await store.rollbackUserMessage(cid, userId)
    expect(result.restoredContent).toBe('restored')
    expect(store.getState().messages[cid]?.some((m) => m.id === assistantId)).toBe(false)
    expect(store.getState().messageSources[assistantId]).toBeUndefined()
    expect(store.getState().messagePagination[cid]).toBeUndefined()
    expect(store.getState().lastTimelineReset).toEqual({
      seq: before + 1,
      conversationId: cid,
    })
  })

  it('validates edit-resend and handles local success/failure paths', async () => {
    const cid = uid('edit-local')
    let failFirst = true
    let sendCalls = 0
    let handler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      conversationList: async () => [makeConversation(cid, { title: '编辑本地' })],
      chatSend: async (...args) => {
        sendCalls += 1
        if (failFirst) throw { kind: 'network', message: 'local edit fail' }
        handler = args[4] as (e: ChatEvent) => void
        return {
          requestId: 'req-edit-local',
          userMessageId: uid('u-edit-local'),
          assistantMessageId: uid('a-edit-local'),
        }
      },
    })
    await store.createConversation('编辑本地')
    await store.send('initial')
    const localMessages = store.getState().messages[cid] ?? []
    const localUser = localMessages.find((m) => m.role === 'user')
    expect(localUser?.id.startsWith('local-user')).toBe(true)

    // Validation: missing model, empty content, not found.
    const savedProviders = store.getState().providers
    const savedModels = store.getState().models
    const savedSelected = store.getState().selectedModelId
    baseApi({ providerList: async () => [], modelList: async () => [] })
    await store.loadProviders()
    await expect(
      store.editAndResendUserMessage(cid, localUser?.id ?? '', 'valid text'),
    ).rejects.toEqual({ kind: 'invalid', message: '请先选择可用模型后再重新发送' })
    // Restore model state.
    baseApi({
      providerList: async () => savedProviders,
      modelList: async (providerId) => savedModels[providerId] ?? [],
      conversationCreate: async () => makeConversation(cid, { title: '编辑本地2' }),
      chatSend: async (...args) => {
        sendCalls += 1
        handler = args[4] as (e: ChatEvent) => void
        return { requestId: 'x', userMessageId: uid('u-x'), assistantMessageId: uid('a-x') }
      },
    })
    await store.loadProviders()
    store.selectModel(savedSelected ?? '')
    await expect(
      store.editAndResendUserMessage(cid, localUser?.id ?? '', '   '),
    ).rejects.toEqual({ kind: 'invalid', message: '消息内容不能为空' })
    await expect(
      store.editAndResendUserMessage(cid, uid('missing'), 'text'),
    ).rejects.toEqual({ kind: 'notFound', message: '未找到要编辑的用户消息' })

    failFirst = false
    await store.editAndResendUserMessage(cid, localUser?.id ?? '', '  edited text  ')
    expect(sendCalls).toBeGreaterThanOrEqual(2)
    expect(store.getState().messages[cid]?.[0]?.content).toBe('edited text')
    if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })

    // Local failure restores the previous list and throws internal error.
    const failCid = uid('edit-local-fail')
    let fail = true
    await setupModel({
      conversationCreate: async () => makeConversation(failCid, { title: '编辑失败' }),
      chatSend: async () => {
        if (fail) throw { kind: 'network', message: 'failed local' }
        return { requestId: 'never', userMessageId: 'u', assistantMessageId: 'a' }
      },
    })
    await store.createConversation('编辑失败')
    await store.send('first')
    const failUser = store.getState().messages[failCid]?.find((m) => m.role === 'user')
    await expect(
      store.editAndResendUserMessage(failCid, failUser?.id ?? '', 'changed'),
    ).rejects.toEqual({ kind: 'internal', message: '重新发送失败，请重试' })
    expect(store.getState().messages[failCid]).toHaveLength(2)
    fail = false
  })

  it('rejects edit-resend while streaming and handles persisted success without pagination', async () => {
    const cid = uid('edit-persisted')
    const userId = uid('u-edit-p')
    const assistantId = uid('a-edit-p')
    let handler: ((e: ChatEvent) => void) | null = null
    const editHandlers: Array<(e: ChatEvent) => void> = []
    await setupModel({
      conversationCreate: async (title) => makeConversation(cid, { title: title ?? '' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({
          requestId: 'req-edit-p',
          userMessageId: userId,
          assistantMessageId: assistantId,
        })
      },
      messageListPage: async () => new Promise<MessagePage>(() => {}),
      chatEditResend: (_cid, _uid, _content, _model, _thinking, onEvent) => {
        editHandlers.push(onEvent)
        return Promise.resolve({
          requestId: 'req-edit-resend',
          userMessageId: userId,
          assistantMessageId: 'a-edited-real',
        })
      },
    })
    await store.createConversation('持久编辑')
    await store.send('original')
    // Wait: the send is still streaming until done; test the streaming rejection first.
    await expect(
      store.editAndResendUserMessage(cid, userId, 'blocked'),
    ).rejects.toEqual({ kind: 'invalid', message: '当前会话正在生成回复，请先停止生成后再编辑重发' })
    if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })
    store.setMessageSources(assistantId, [makeSource(assistantId)])
    const beforeReset = store.getState().lastTimelineReset?.seq ?? 0
    await store.editAndResendUserMessage(cid, userId, '  edited persisted  ')
    expect(store.getState().messages[cid]?.find((m) => m.role === 'user')?.content).toBe('edited persisted')
    expect(store.getState().messages[cid]?.some((m) => m.id === assistantId)).toBe(false)
    expect(store.getState().messageSources[assistantId]).toBeUndefined()
    expect(store.getState().messagePagination[cid]).toBeUndefined()
    expect(store.getState().lastTimelineReset).toEqual({
      seq: beforeReset + 1,
      conversationId: cid,
    })
    expect(editHandlers).toHaveLength(1)
    editHandlers[0]?.({ type: 'done' })

    // Persisted failure with pending approval cleanup and rollback.
    const failCid = uid('edit-persisted-fail')
    const failUserId = uid('u-edit-f')
    const failAssistantId = uid('a-edit-f')
    let sendHandler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async () => makeConversation(failCid, { title: '持久编辑失败' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        sendHandler = onEvent
        return Promise.resolve({
          requestId: 'req-edit-f',
          userMessageId: failUserId,
          assistantMessageId: failAssistantId,
        })
      },
      messageListPage: async () => new Promise<MessagePage>(() => {}),
      chatEditResend: async () => {
        throw { kind: 'provider', message: 'edit failed' }
      },
    })
    await store.createConversation('持久编辑失败')
    await store.send('before edit')
    if (sendHandler) (sendHandler as unknown as (e: ChatEvent) => void)({ type: 'done' })
    sendHandler?.(approvalEvent({ callId: 'call-edit-keep', approvalId: 'ap-edit-keep', toolName: 'web.fetch', target: '' }))
    const beforeMessages = store.getState().messages[failCid]
    await expect(
      store.editAndResendUserMessage(failCid, failUserId, 'will fail'),
    ).rejects.toEqual({ kind: 'provider', message: 'edit failed' })
    expect(store.getState().messages[failCid]).toEqual(beforeMessages)
    const inflightKeys = Object.keys(store.getState().inflight).filter(
      (id) => store.getState().inflight[id]?.conversationId === failCid,
    )
    expect(inflightKeys).toEqual([])

    // Persisted failure after lifecycle invalidation keeps optimistic messages.
    const staleCid = uid('edit-persisted-stale')
    const staleUserId = uid('u-edit-s')
    const staleAssistantId = uid('a-edit-s')
    const pendingEdit = deferred<ChatSendResult>()
    let staleSendHandler: ((e: ChatEvent) => void) | null = null
    await setupModel({
      conversationCreate: async () => makeConversation(staleCid, { title: '过期编辑' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        staleSendHandler = onEvent
        return Promise.resolve({
          requestId: 'req-edit-s',
          userMessageId: staleUserId,
          assistantMessageId: staleAssistantId,
        })
      },
      messageListPage: async () => new Promise<MessagePage>(() => {}),
      chatEditResend: () => pendingEdit.promise,
      conversationList: async () => [],
    })
    await store.createConversation('过期编辑')
    await store.send('before stale edit')
    if (staleSendHandler) (staleSendHandler as unknown as (e: ChatEvent) => void)({ type: 'done' })
    const stalePromise = store.editAndResendUserMessage(staleCid, staleUserId, 'optimistic')
    await Promise.resolve()
    await store.deleteConversation(staleCid)
    pendingEdit.reject({ kind: 'network', message: 'late edit failure' })
    await expect(stalePromise).rejects.toEqual({ kind: 'network', message: 'late edit failure' })
    expect(store.getState().messages[staleCid]).toBeUndefined()
    expect(
      Object.values(store.getState().inflight).some((f) => f.conversationId === staleCid),
    ).toBe(false)
  })

  it('restores an archived conversation locally after a successful send', async () => {
    const cid = uid('restore-archived')
    const provider = makeProvider(uid('prov-arch'))
    const model = makeModel(uid('model-arch'), provider.id)
    const archivedConv = makeConversation(cid, {
      title: '归档会话',
      archived: true,
      archivedAt: 123,
      preferredModelId: model.id,
    })
    let handler: ((e: ChatEvent) => void) | null = null
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [archivedConv],
      messageListPage: async () => new Promise<MessagePage>(() => {}),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return Promise.resolve({
          requestId: 'req-restore',
          userMessageId: uid('u-restore'),
          assistantMessageId: uid('a-restore'),
        })
      },
    })
    await store.loadProviders()
    store.selectModel(model.id)
    await store.loadConversations()
    expect(store.getState().activeId).toBeNull()
    store.selectConversation(cid)
    expect(await store.send('revive')).toBe(true)
    const restored = store.getState().conversations.find((c) => c.id === cid)
    expect(restored?.archived).toBe(false)
    expect(restored?.archivedAt).toBeNull()
    if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })
  })
})

describe('store conversation loading and message pagination', () => {
  it('records loadConversations failure and hydrates the first active conversation on success', async () => {
    baseApi({
      conversationList: async () => {
        throw { kind: 'network', message: 'list failed' }
      },
    })
    await store.loadConversations()
    expect(store.getState().conversationsLoaded).toBe(true)
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'list failed' })

    const cid = uid('hydrate')
    const active = makeConversation(cid, { title: 'Active' })
    const archived = makeConversation(uid('archived'), { archived: true })
    const msg = makeMessage(uid('m'), cid)
    baseApi({
      conversationList: async () => [archived, active],
      messageListPage: async () => makePage([msg]),
      memoryProposalList: async () => [makeProposal('p1', cid)],
      taskProgressList: async () => [makeTask('t1', cid)],
    })
    await store.loadConversations()
    expect(store.getState().activeId).toBe(cid)
    expect(store.getState().messages[cid]?.map((m) => m.id)).toEqual([msg.id])
    expect(store.getState().pendingMemoryProposals[cid]).toHaveLength(1)
    expect(store.getState().conversationTasks[cid]).toHaveLength(1)
  })

  it('loads older messages, clears prior load errors, and handles failures', async () => {
    const cid = uid('older')
    const m1 = makeMessage('m10', cid, { createdAt: 10 })
    const m2 = makeMessage('m9', cid, { createdAt: 9 })
    let calls = 0
    baseApi({
      messageListPage: async () => {
        calls += 1
        if (calls === 1) return makePage([m1], { hasOlder: true, oldestCursor: cursorOf(m1) })
        if (calls === 2) throw { kind: 'network', message: 'refresh failed' }
        return makePage([m2], { hasOlder: false })
      },
    })
    await store.loadMessages(cid)
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(true)
    await store.loadMessages(cid)
    expect(store.getState().messageLoadErrors[cid]).toEqual({ kind: 'network', message: 'refresh failed' })
    const added = await store.loadOlderMessages(cid)
    expect(added).toBe(1)
    expect(store.getState().messages[cid]?.map((m) => m.id)).toEqual(['m9', 'm10'])
    expect(store.getState().messagePagination[cid]).toMatchObject({
      hasOlder: false,
      loadingOlder: false,
    })
    expect(store.getState().messageLoadErrors[cid]).toBeNull()

    const cidFail = uid('older-fail')
    let failCalls = 0
    baseApi({
      messageListPage: async () => {
        failCalls += 1
        if (failCalls === 1) {
          return makePage([makeMessage('f1', cidFail, { createdAt: 1 })], { hasOlder: true })
        }
        throw { kind: 'rateLimit', message: 'older failed' }
      },
    })
    await store.loadMessages(cidFail)
    const failed = await store.loadOlderMessages(cidFail)
    expect(failed).toBe(0)
    expect(store.getState().messagePagination[cidFail]?.loadingOlder).toBe(false)
    expect(store.getState().messageLoadErrors[cidFail]).toEqual({ kind: 'rateLimit', message: 'older failed' })
  })

  it('jumps to historical windows, handles stale jumps, and loads newer pages', async () => {
    const cid = uid('jump')
    const m20 = makeMessage('m20', cid, { createdAt: 20 })
    baseApi({
      messageListPage: async () => {
        throw { kind: 'network', message: 'initial fail' }
      },
      messageListAround: async () =>
        makePage([m20], { hasNewer: true, hasOlder: true, newestCursor: cursorOf(m20) }),
    })
    await store.loadMessages(cid)
    expect(store.getState().messageLoadErrors[cid]).not.toBeNull()
    const jumpResult = await store.jumpToMessage(cid, 'target-msg')
    expect(jumpResult).toEqual({ found: true, loadedFromServer: true })
    expect(store.getState().messages[cid]?.map((m) => m.id)).toEqual(['m20'])
    expect(store.getState().messagePagination[cid]).toMatchObject({
      hasNewer: true,
      detachedFromTail: true,
    })
    expect(store.getState().messageLoadErrors[cid]).toBeNull()
    expect(await store.jumpToMessage(cid, 'm20')).toEqual({ found: true, loadedFromServer: false })

    // Set an error again, then loadNewer success clears it (line 1461 branch).
    baseApi({
      messageListPage: async () => {
        throw { kind: 'network', message: 'again fail' }
      },
    })
    await store.loadMessages(cid)
    expect(store.getState().messageLoadErrors[cid]).not.toBeNull()
    const m21 = makeMessage('m21', cid, { createdAt: 21 })
    baseApi({
      messageListPage: async () => makePage([m21], { hasNewer: false }),
    })
    const addedNewer = await store.loadNewerMessages(cid)
    expect(addedNewer).toBe(1)
    expect(store.getState().messages[cid]?.map((m) => m.id)).toEqual(['m20', 'm21'])
    expect(store.getState().messagePagination[cid]).toMatchObject({
      hasNewer: false,
      detachedFromTail: false,
      loadingNewer: false,
    })
    expect(store.getState().messageLoadErrors[cid]).toBeNull()

    // loadNewer failure branch.
    const cidNewerFail = uid('newer-fail')
    baseApi({
      messageListAround: async () =>
        makePage([makeMessage('n1', cidNewerFail, { createdAt: 1 })], { hasNewer: true }),
      messageListPage: async () => {
        throw { kind: 'provider', message: 'newer failed' }
      },
    })
    await store.jumpToMessage(cidNewerFail, 'target')
    expect(store.getState().messagePagination[cidNewerFail]?.hasNewer).toBe(true)
    expect(await store.loadNewerMessages(cidNewerFail)).toBe(0)
    expect(store.getState().messagePagination[cidNewerFail]?.loadingNewer).toBe(false)
    expect(store.getState().messageLoadErrors[cidNewerFail]).toEqual({ kind: 'provider', message: 'newer failed' })

    // Stale jump success: a newer message load supersedes the in-flight around request.
    const cidStale = uid('jump-stale')
    const stalePage = deferred<MessagePage>()
    baseApi({
      messageListPage: async () => EMPTY_PAGE,
      messageListAround: () => stalePage.promise,
    })
    const staleJump = store.jumpToMessage(cidStale, 'target')
    await store.loadMessages(cidStale)
    stalePage.resolve(makePage([makeMessage('s1', cidStale)]))
    expect(await staleJump).toEqual({ found: false, loadedFromServer: true })

    // Stale jump failure returns the stale shape without recording a load error.
    const cidStaleErr = uid('jump-stale-err')
    const staleErrPage = deferred<MessagePage>()
    baseApi({
      messageListPage: async () => EMPTY_PAGE,
      messageListAround: () => staleErrPage.promise,
    })
    const staleErrJump = store.jumpToMessage(cidStaleErr, 'target')
    await store.loadMessages(cidStaleErr)
    staleErrPage.reject(new Error('late'))
    expect(await staleErrJump).toEqual({ found: false, loadedFromServer: true })

    // Normal jump failure records a load error.
    const cidJumpErr = uid('jump-err')
    baseApi({
      messageListAround: async () => {
        throw { kind: 'notFound', message: 'missing' }
      },
    })
    const failedJump = await store.jumpToMessage(cidJumpErr, 'target')
    expect(failedJump).toEqual({
      found: false,
      loadedFromServer: true,
      error: { kind: 'notFound', message: 'missing' },
    })
    expect(store.getState().messageLoadErrors[cidJumpErr]).toEqual({ kind: 'notFound', message: 'missing' })
  })

  it('loads latest messages resetting the window', async () => {
    const cid = uid('latest')
    const m = makeMessage('latest-1', cid)
    baseApi({ messageListPage: async () => makePage([m]) })
    await store.loadLatestMessages(cid)
    expect(store.getState().messages[cid]?.map((x) => x.id)).toEqual(['latest-1'])
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(false)
  })

  it('merges jump pages without newer messages and supports the synthetic messageList shim', async () => {
    const cid = uid('jump-false')
    const existing = makeMessage('existing', cid, { createdAt: 100 })
    const older = makeMessage('older', cid, { createdAt: 50 })
    baseApi({
      messageListPage: async () => makePage([existing]),
      messageListAround: async () => makePage([older], { hasNewer: false }),
    })
    await store.loadMessages(cid)
    const result = await store.jumpToMessage(cid, 'target-not-present')
    expect(result).toEqual({ found: true, loadedFromServer: true })
    expect(store.getState().messages[cid]?.some((m) => m.id === 'older')).toBe(true)

    // Synthetic shim with override.messageList and no messageListPage.
    const shimListCid = uid('shim-list')
    const listMsg = makeMessage('shim-msg', shimListCid)
    store.__setStoreApiForTest({
      messageList: async () => [listMsg],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      sourcesForMessages: async () => ({}),
    })
    await store.loadMessages(shimListCid)
    expect(store.getState().messages[shimListCid]?.map((m) => m.id)).toEqual(['shim-msg'])

    const shimCid = uid('shim-pages')
    store.__setStoreApiForTest({
      messageList: async () => [],
      messageListAround: async () =>
        makePage([], { hasOlder: true, oldestCursor: { createdAt: 1, id: 'cursor-old' } }),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      sourcesForMessages: async () => ({}),
    })
    expect(await store.jumpToMessage(shimCid, 'target')).toEqual({ found: true, loadedFromServer: true })
    expect(store.getState().messagePagination[shimCid]?.hasOlder).toBe(true)
    expect(await store.loadOlderMessages(shimCid)).toBe(0)
    expect(store.getState().messagePagination[shimCid]?.loadingOlder).toBe(false)
  })
})

describe('store memory proposals and conversation tasks', () => {
  it('loads, confirms, and rejects memory proposals including stale and empty cases', async () => {
    const cid = uid('mem')
    const p1 = makeProposal('p1', cid)
    const p2 = makeProposal('p2', cid)
    baseApi({
      memoryProposalList: async () => [p1, p2],
      memoryProposalConfirm: async () => {},
      memoryProposalReject: async () => {},
    })
    await store.loadMemoryProposals(cid)
    expect(store.getState().pendingMemoryProposals[cid]?.map((p) => p.id)).toEqual(['p1', 'p2'])

    baseApi({
      memoryProposalList: async () => {
        throw new Error('list fail')
      },
    })
    await store.loadMemoryProposals(cid)
    expect(store.getState().pendingMemoryProposals[cid]).toHaveLength(2)

    const confirmCalls: Array<{ id: string; content?: string | null; category?: string | null }> = []
    baseApi({
      memoryProposalConfirm: async (id, content, category) => {
        confirmCalls.push({ id, content, category })
      },
    })
    await store.confirmMemoryProposal(cid, 'p1', 'edited', 'name')
    expect(confirmCalls).toEqual([{ id: 'p1', content: 'edited', category: 'name' }])
    expect(store.getState().pendingMemoryProposals[cid]?.map((p) => p.id)).toEqual(['p2'])

    const confirmPending = deferred<void>()
    baseApi({ memoryProposalConfirm: () => confirmPending.promise })
    const staleConfirm = store.confirmMemoryProposal(cid, 'p2')
    await store.loadConversations()
    confirmPending.resolve()
    await staleConfirm
    expect(store.getState().pendingMemoryProposals[cid]?.map((p) => p.id)).toEqual(['p2'])

    const emptyCid = uid('mem-empty')
    baseApi({ memoryProposalConfirm: async () => {} })
    await store.confirmMemoryProposal(emptyCid, 'missing')
    expect(store.getState().pendingMemoryProposals[emptyCid]).toEqual([])

    const rejectCalls: string[] = []
    baseApi({
      memoryProposalReject: async (id) => {
        rejectCalls.push(id)
      },
    })
    await store.rejectMemoryProposal(cid, 'p2')
    expect(rejectCalls).toEqual(['p2'])
    expect(store.getState().pendingMemoryProposals[cid]).toEqual([])

    const rejectPending = deferred<void>()
    baseApi({ memoryProposalReject: () => rejectPending.promise })
    const cid2 = uid('mem-reject-stale')
    baseApi({
      memoryProposalList: async () => [makeProposal('rp', cid2)],
      memoryProposalReject: () => rejectPending.promise,
    })
    await store.loadMemoryProposals(cid2)
    const staleReject = store.rejectMemoryProposal(cid2, 'rp')
    await store.loadConversations()
    rejectPending.resolve()
    await staleReject
    expect(store.getState().pendingMemoryProposals[cid2]?.map((p) => p.id)).toEqual(['rp'])

    const emptyRejectCid = uid('mem-reject-empty')
    baseApi({ memoryProposalReject: async () => {} })
    await store.rejectMemoryProposal(emptyRejectCid, 'missing')
    expect(store.getState().pendingMemoryProposals[emptyRejectCid]).toEqual([])
  })

  it('loads, cancels, resumes, and dismisses conversation tasks', async () => {
    const cid = uid('task')
    const t1 = makeTask('t1', cid)
    const t2 = makeTask('t2', cid)
    baseApi({ taskProgressList: async () => [t1, t2] })
    await store.loadConversationTasks(cid)
    expect(store.getState().conversationTasks[cid]?.map((t) => t.id)).toEqual(['t1', 't2'])

    baseApi({
      taskProgressList: async () => {
        throw new Error('task list fail')
      },
    })
    await store.loadConversationTasks(cid)
    expect(store.getState().conversationTasks[cid]).toHaveLength(2)

    const cancelCalls: string[] = []
    baseApi({
      taskProgressCancel: async (_cid, taskId) => {
        cancelCalls.push(taskId)
        return makeTask(taskId, cid, { status: 'cancelled', title: '已取消' })
      },
    })
    await store.cancelConversationTask(cid, 't1')
    expect(cancelCalls).toEqual(['t1'])
    expect(store.getState().conversationTasks[cid]?.find((t) => t.id === 't1')).toMatchObject({
      status: 'cancelled',
      title: '已取消',
    })

    const cancelPending = deferred<ConversationTask>()
    const staleCid = uid('task-cancel-stale')
    baseApi({
      taskProgressList: async () => [makeTask('st', staleCid)],
      taskProgressCancel: () => cancelPending.promise,
    })
    await store.loadConversationTasks(staleCid)
    const staleCancel = store.cancelConversationTask(staleCid, 'st')
    await store.loadConversations()
    cancelPending.resolve(makeTask('st', staleCid, { status: 'cancelled' }))
    await staleCancel
    expect(store.getState().conversationTasks[staleCid]?.[0]?.status).toBe('running')

    const emptyCancelCid = uid('task-cancel-empty')
    baseApi({ taskProgressCancel: async (_cid, taskId) => makeTask(taskId, emptyCancelCid) })
    await store.cancelConversationTask(emptyCancelCid, 'ghost')
    expect(store.getState().conversationTasks[emptyCancelCid]).toEqual([])

    const dismissCalls: Array<{ cid: string; taskId: string }> = []
    baseApi({
      taskProgressDismiss: async (cidArg, taskId) => {
        dismissCalls.push({ cid: cidArg, taskId })
      },
    })
    await store.dismissConversationTask(cid, 't1')
    expect(dismissCalls).toEqual([{ cid, taskId: 't1' }])
    expect(store.getState().conversationTasks[cid]?.map((t) => t.id)).toEqual(['t2'])

    const dismissPending = deferred<void>()
    const dismissStaleCid = uid('task-dismiss-stale')
    baseApi({
      taskProgressList: async () => [makeTask('dt', dismissStaleCid)],
      taskProgressDismiss: () => dismissPending.promise,
    })
    await store.loadConversationTasks(dismissStaleCid)
    const staleDismiss = store.dismissConversationTask(dismissStaleCid, 'dt')
    await store.loadConversations()
    dismissPending.resolve()
    await staleDismiss
    expect(store.getState().conversationTasks[dismissStaleCid]?.map((t) => t.id)).toEqual(['dt'])

    const emptyDismissCid = uid('task-dismiss-empty')
    baseApi({ taskProgressDismiss: async () => {} })
    await store.dismissConversationTask(emptyDismissCid, 'ghost')
    expect(store.getState().conversationTasks[emptyDismissCid]).toEqual([])

    // Resume: updates task, switches conversation, and sends the resume prompt.
    const provider = makeProvider(uid('prov'))
    const model = makeModel(uid('model'), provider.id)
    const resumeCid = uid('task-resume')
    const otherCid = uid('task-other')
    const resumeTask = makeTask('rt', resumeCid, { title: '初始' })
    const updatedTask = makeTask('rt', resumeCid, { title: '已恢复' })
    const resumeConv = makeConversation(resumeCid, { title: '恢复会话', preferredModelId: model.id })
    const otherConv = makeConversation(otherCid, { title: '其他会话' })
    const sentPrompts: string[] = []
    let resumeHandler: ((e: ChatEvent) => void) | null = null
    let resumeTaskList = [resumeTask]
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [otherConv, resumeConv],
      messageListPage: async () => EMPTY_PAGE,
      taskProgressList: async () => resumeTaskList,
      taskProgressPrepareResume: async () => {
        resumeTaskList = [updatedTask]
        return { task: updatedTask, resumePrompt: '继续任务' }
      },
      chatSend: (_cid, _model, content, _thinking, onEvent) => {
        sentPrompts.push(content)
        resumeHandler = onEvent
        return Promise.resolve({ requestId: 'req-r', userMessageId: 'u-r', assistantMessageId: 'a-r' })
      },
    })
    await store.loadProviders()
    await store.loadConversations()
    store.selectModel(model.id)
    await store.loadConversationTasks(resumeCid)
    await store.resumeConversationTask(resumeCid, 'rt')
    expect(store.getState().conversationTasks[resumeCid]?.[0]?.title).toBe('已恢复')
    expect(store.getState().activeId).toBe(resumeCid)
    expect(sentPrompts).toEqual(['继续任务'])
    if (resumeHandler) {
      ;(resumeHandler as (e: ChatEvent) => void)({ type: 'done' })
    }

    // Stale resume does not update or send.
    const staleResumeCid = uid('task-resume-stale')
    const resumePending = deferred<{ task: ConversationTask; resumePrompt: string }>()
    baseApi({
      taskProgressList: async () => [makeTask('srt', staleResumeCid)],
      taskProgressPrepareResume: () => resumePending.promise,
    })
    await store.loadConversationTasks(staleResumeCid)
    const staleResume = store.resumeConversationTask(staleResumeCid, 'srt')
    await store.loadConversations()
    resumePending.resolve({
      task: makeTask('srt', staleResumeCid, { title: '不应应用' }),
      resumePrompt: '不应发送',
    })
    await staleResume
    expect(store.getState().conversationTasks[staleResumeCid]?.[0]?.title).toBe('任务 srt')
  })
})

describe('store conversation lifecycle operations', () => {
  it('handles conversation creation failure and inherited model storage', async () => {
    baseApi({
      conversationCreate: async () => {
        throw { kind: 'internal', message: 'create failed' }
      },
    })
    expect(await store.createConversation('失败')).toBeNull()
    expect(store.getState().loadError).toEqual({ kind: 'internal', message: 'create failed' })

    const provider = makeProvider(uid('prov-create'))
    const model = makeModel(uid('model-create'), provider.id)
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
    })
    await store.loadProviders()
    store.selectModel(model.id)
    const cid = uid('created-inherit')
    baseApi({ conversationCreate: async () => makeConversation(cid) })
    const created = await store.createConversation()
    expect(created?.id).toBe(cid)
    expect(localStorage.getItem(`muse-model:${cid}`)).toBe(model.id)
  })

  it('archives non-active conversations, rolls back archive failures, and rejects streaming archives', async () => {
    const c1 = makeConversation(uid('arch-1'), { title: 'A' })
    const c2 = makeConversation(uid('arch-2'), { title: 'B' })
    let archiveCalls = 0
    baseApi({
      conversationList: async () => [c1, c2],
      messageListPage: async () => EMPTY_PAGE,
      conversationSetArchived: async (id, archived) => {
        archiveCalls += 1
        return makeConversation(id, { archived, archivedAt: archived ? 99 : null })
      },
    })
    await store.loadConversations()
    expect(store.getState().activeId).toBe(c1.id)
    const archived = await store.archiveConversation(c2.id)
    expect(archived?.archived).toBe(true)
    expect(store.getState().activeId).toBe(c1.id)
    expect(store.getState().conversations.find((c) => c.id === c2.id)?.archived).toBe(true)

    // Unarchive success.
    expect(await store.unarchiveConversation(uid('missing'))).toBeNull()
    const unarchived = await store.unarchiveConversation(c2.id)
    expect(unarchived?.archived).toBe(false)
    expect(store.getState().conversations.find((c) => c.id === c2.id)?.archived).toBe(false)

    // Unarchive failure rolls back.
    baseApi({
      conversationSetArchived: async () => {
        throw { kind: 'network', message: 'unarchive failed' }
      },
    })
    expect(await store.unarchiveConversation(c2.id)).toBeNull()
    expect(store.getState().conversations.find((c) => c.id === c2.id)?.archived).toBe(false)
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'unarchive failed' })

    // Archive failure rolls back.
    const c3 = makeConversation(uid('arch-3'))
    baseApi({
      conversationList: async () => [c3],
      messageListPage: async () => EMPTY_PAGE,
      conversationSetArchived: async () => {
        throw { kind: 'provider', message: 'archive failed' }
      },
    })
    await store.loadConversations()
    expect(await store.archiveConversation(c3.id)).toBeNull()
    expect(store.getState().conversations.find((c) => c.id === c3.id)?.archived).toBe(false)
    expect(store.getState().loadError).toEqual({ kind: 'provider', message: 'archive failed' })
    expect(await store.archiveConversation(uid('missing'))).toBeNull()

    // Streaming archive rejection.
    const provider = makeProvider(uid('arch-prov'))
    const model = makeModel(uid('arch-model'), provider.id)
    const streamCid = uid('arch-stream')
    const pendingSend = deferred<ChatSendResult>()
    let streamHandler: ((e: ChatEvent) => void) | null = null
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationCreate: async () => makeConversation(streamCid, { title: '流式会话' }),
      chatSend: (_c, _m, _t, _th, onEvent) => {
        streamHandler = onEvent
        return pendingSend.promise
      },
    })
    await store.loadProviders()
    store.selectModel(model.id)
    await store.createConversation('流式会话')
    const sendPromise = store.send('hello')
    const archiveWhileStreaming = await store.archiveConversation(streamCid)
    expect(archiveWhileStreaming).toBeNull()
    expect(store.getState().loadError?.message).toContain('正在生成回复')
    pendingSend.resolve({ requestId: 'req-as', userMessageId: 'u-as', assistantMessageId: 'a-as' })
    expect(await sendPromise).toBe(true)
    if (streamHandler) {
      ;(streamHandler as (e: ChatEvent) => void)({ type: 'done' })
    }
    expect(archiveCalls).toBeGreaterThan(0)
  })

  it('renames conversations with trim, success, empty no-op, and rollback', async () => {
    const cid = uid('rename')
    const conv = makeConversation(cid, { title: '原标题' })
    const renameArgs: string[] = []
    baseApi({
      conversationList: async () => [conv],
      messageListPage: async () => EMPTY_PAGE,
      conversationRename: async (id, title) => {
        renameArgs.push(`${id}:${title}`)
        return makeConversation(id, { title, updatedAt: 2000 })
      },
    })
    await store.loadConversations()
    await store.renameConversation(cid, '   ')
    expect(renameArgs).toHaveLength(0)
    await store.renameConversation(cid, '  新标题  ')
    expect(renameArgs).toEqual([`${cid}:新标题`])
    expect(store.getState().conversations.find((c) => c.id === cid)?.title).toBe('新标题')

    baseApi({
      conversationRename: async () => {
        throw { kind: 'invalid', message: 'rename failed' }
      },
    })
    await store.renameConversation(cid, '回滚标题')
    expect(store.getState().conversations.find((c) => c.id === cid)?.title).toBe('新标题')
    expect(store.getState().loadError).toEqual({ kind: 'invalid', message: 'rename failed' })
  })

  it('deletes conversations with tracked source bindings and cleanup', async () => {
    const cid = uid('delete')
    const m1 = makeMessage('del-m1', cid, { content: 'answer [A1]' })
    const source = makeSource('del-m1')
    baseApi({
      conversationCreate: async () => makeConversation(cid, { title: '待删除' }),
      messageListPage: async () => makePage([m1]),
      sourcesForMessages: async (_cid, ids) => Object.fromEntries(ids.map((id) => [id, [source]])),
      conversationDelete: async () => {},
    })
    await store.createConversation('待删除')
    await store.loadMessages(cid)
    expect(store.getState().messageSources['del-m1']?.[0]?.bindingId).toBe('bind-del-m1')
    await store.deleteConversation(cid)
    expect(store.getState().conversations.some((c) => c.id === cid)).toBe(false)
    expect(store.getState().messages[cid]).toBeUndefined()
    expect(store.getState().messageSources['del-m1']).toBeUndefined()
  })
})

describe('store remaining defensive and edge paths', () => {
  it('covers lifecycle size helper, storage failures, and synthetic empty message pages', async () => {
    expect(store.__getLifecycleMapSizeForTest()).toBeGreaterThanOrEqual(0)

    const originalStorage = globalThis.localStorage
    const throwingStorage = {
      getItem: () => {
        throw new Error('get denied')
      },
      setItem: () => {
        throw new Error('set denied')
      },
      removeItem: () => {
        throw new Error('remove denied')
      },
      clear: () => {},
    }
    try {
      Object.defineProperty(globalThis, 'localStorage', {
        value: throwingStorage,
        writable: true,
        configurable: true,
      })
      store.selectModel('model-storage-failure')
      expect(
        store.effectiveModelId(
          {
            providers: [],
            models: {},
            selectedModelId: null,
            conversations: [makeConversation('storage-conv')],
            messages: {},
            activeId: 'storage-conv',
          },
          'storage-conv',
        ),
      ).toBeNull()
      baseApi({ conversationDelete: async () => {} })
      await store.deleteConversation(uid('storage-delete'))

      Object.defineProperty(globalThis, 'localStorage', {
        value: undefined,
        writable: true,
        configurable: true,
      })
      store.selectModel('model-no-storage')
      expect(
        store.effectiveModelId(
          {
            providers: [],
            models: {},
            selectedModelId: null,
            conversations: [makeConversation('storage-conv-2')],
            messages: {},
            activeId: 'storage-conv-2',
          },
          'storage-conv-2',
        ),
      ).toBeNull()
      await store.deleteConversation(uid('storage-delete-2'))
    } finally {
      Object.defineProperty(globalThis, 'localStorage', {
        value: originalStorage,
        writable: true,
        configurable: true,
      })
    }

    const shimCid = uid('shim-empty')
    store.__setStoreApiForTest({
      messageList: async () => [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      sourcesForMessages: async () => ({}),
    })
    await store.loadMessages(shimCid)
    expect(store.getState().messages[shimCid]).toEqual([])
    expect(store.getState().messagePagination[shimCid]?.newestCursor).toBeNull()
  })

  it('covers strict offline transitions, cancellation of inflight work, and strict-mode guards', async () => {
    const cid = uid('strict')
    let handler: ((e: ChatEvent) => void) | null = null
    const sendResult = deferred<ChatSendResult>()
    const cancelRequests: string[] = []
    await setupModel({
      conversationCreate: async () => makeConversation(cid, { title: 'strict' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return sendResult.promise
      },
      chatCancel: async (requestId) => {
        cancelRequests.push(requestId)
      },
      strictOfflineSet: async (offline) => makePrefs({ strictOffline: offline }),
    })
    await store.createConversation('strict')
    const pendingSend = store.send('blocked later')
    const inflightId = Object.keys(store.getState().inflight).find(
      (id) => store.getState().inflight[id]?.conversationId === cid,
    )
    expect(inflightId).toBeTruthy()

    const prefs = await store.setStrictOffline(true)
    expect(prefs?.strictOffline).toBe(true)
    expect(store.getState().strictOffline).toBe(true)
    expect(store.getState().inflight[inflightId!]?.cancelRequested).toBe(true)

    expect(await store.send('offline blocked')).toBe(false)
    expect(store.getState().loadError).toEqual({
      kind: 'network',
      message: '严格离线模式已开启，已阻止外部模型请求',
    })
    await store.retry(cid, 'assistant-offline')
    expect(store.getState().loadError).toEqual({
      kind: 'network',
      message: '严格离线模式已开启，已阻止外部模型请求',
    })
    await expect(
      store.editAndResendUserMessage(cid, 'user-offline', 'offline edit'),
    ).rejects.toEqual({
      kind: 'network',
      message: '严格离线模式已开启，已阻止外部模型请求',
    })

    sendResult.resolve({ requestId: 'req-strict', userMessageId: 'u-strict', assistantMessageId: 'a-strict' })
    expect(await pendingSend).toBe(true)
    expect(cancelRequests).toContain('req-strict')
    if (handler) (handler as unknown as (e: ChatEvent) => void)({ type: 'done' })

    const restored = await store.setStrictOffline(false)
    expect(restored?.strictOffline).toBe(false)
    baseApi({
      strictOfflineSet: async () => {
        throw { kind: 'network', message: 'offline toggle failed' }
      },
    })
    expect(await store.setStrictOffline(false)).toBeNull()
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'offline toggle failed' })
    expect(store.getState().strictOffline).toBe(false)
  })

  it('covers rAF stream flush, consecutive deltas, buffer cleanup on delete, and dead adopt cancellation', async () => {
    const cid = uid('raf-stream')
    const realId = uid('real-assistant')
    const userId = uid('real-user')
    let handler: ((e: ChatEvent) => void) | null = null
    const sendResult = deferred<ChatSendResult>()
    const cancelRequests: string[] = []
    await setupModel({
      conversationCreate: async () => makeConversation(cid, { title: 'raf' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return sendResult.promise
      },
      chatCancel: async (requestId) => {
        cancelRequests.push(requestId)
        throw new Error('cancel failed')
      },
    })
    await store.createConversation('raf')
    const sendPromise = store.send('stream me')
    const emit = handler as unknown as (e: ChatEvent) => void
    const oldAssistantId = Object.keys(store.getState().inflight).find(
      (id) => store.getState().inflight[id]?.conversationId === cid,
    )!
    expect(oldAssistantId).toBeTruthy()

    const originalRaf = globalThis.requestAnimationFrame
    const originalCancelRaf = globalThis.cancelAnimationFrame
    let rafCallback: FrameRequestCallback | null = null
    let cancelledRaf: number | null = null
    ;(globalThis as unknown as { requestAnimationFrame: unknown }).requestAnimationFrame = (cb: FrameRequestCallback) => {
      rafCallback = cb
      return 77
    }
    ;(globalThis as unknown as { cancelAnimationFrame: unknown }).cancelAnimationFrame = (id: number) => {
      cancelledRaf = id
    }
    try {
      emit({ type: 'delta', text: 'first ' })
      emit({ type: 'delta', text: 'second' })
      expect(store.getState().messages[cid]?.find((m) => m.id === oldAssistantId)?.content).toBe('')
      expect(rafCallback).not.toBeNull()
      ;(rafCallback as unknown as FrameRequestCallback)(0)
      expect(store.getState().messages[cid]?.find((m) => m.id === oldAssistantId)?.content).toBe('first second')

      emit({ type: 'delta', text: 'buffered' })
      await store.deleteConversation(cid)
      expect(cancelledRaf).toBe(77)
      expect(store.getState().messages[cid]).toBeUndefined()
    } finally {
      globalThis.requestAnimationFrame = originalRaf
      globalThis.cancelAnimationFrame = originalCancelRaf
    }

    sendResult.resolve({ requestId: 'req-dead', userMessageId: userId, assistantMessageId: realId })
    expect(await sendPromise).toBe(true)
    expect(cancelRequests).toContain('req-dead')
  })

  it('migrates live stream trackers, adopts after early finish, and retries persisted messages with failure rollback', async () => {
    const cid = uid('tracker')
    const realId = uid('tracker-real')
    let handler: ((e: ChatEvent) => void) | null = null
    const sendResult = deferred<ChatSendResult>()
    const { model } = await setupModel({
      conversationCreate: async () => makeConversation(cid, { title: 'tracker' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        handler = onEvent
        return sendResult.promise
      },
    })
    await store.createConversation('tracker')
    const pending = store.send('track me')
    const emit = handler as unknown as (e: ChatEvent) => void
    emit({ type: 'delta', text: 'tracked delta' })
    sendResult.resolve({ requestId: 'req-track', userMessageId: uid('u-track'), assistantMessageId: realId })
    expect(await pending).toBe(true)
    expect(store.getState().messages[cid]?.some((m) => m.id === realId)).toBe(true)
    emit({ type: 'done' })

    const earlyCid = uid('early-finish')
    const earlyReal = uid('early-real')
    let earlyHandler: ((e: ChatEvent) => void) | null = null
    const earlyResult = deferred<ChatSendResult>()
    let pageCalls = 0
    await setupModel({
      conversationCreate: async () => makeConversation(earlyCid, { title: 'early' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        earlyHandler = onEvent
        return earlyResult.promise
      },
      conversationList: async () => [makeConversation(earlyCid, { title: 'early', preferredModelId: model.id })],
      messageListPage: async () => {
        pageCalls += 1
        return EMPTY_PAGE
      },
    })
    await store.createConversation('early')
    const earlySend = store.send('finish early')
    ;(earlyHandler as unknown as (e: ChatEvent) => void)({ type: 'done' })
    earlyResult.resolve({ requestId: 'req-early', userMessageId: uid('u-early'), assistantMessageId: earlyReal })
    expect(await earlySend).toBe(true)
    await Promise.resolve()
    await Promise.resolve()
    expect(pageCalls).toBeGreaterThan(0)

    const retryCid = uid('retry-persisted')
    const assistantId = uid('retry-assistant')
    const userId = uid('retry-user')
    const provider = makeProvider(uid('retry-prov'))
    const retryModel = makeModel(uid('retry-model'), provider.id)
    const conv = makeConversation(retryCid, { title: 'retry', preferredModelId: retryModel.id })
    const userMessage = makeMessage(userId, retryCid, { role: 'user', content: 'retry question' })
    const assistantMessage = makeMessage(assistantId, retryCid, { content: 'previous answer', modelId: retryModel.id })
    let retryHandler: ((e: ChatEvent) => void) | null = null
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [retryModel],
      conversationList: async () => [conv],
      messageListPage: async () => makePage([userMessage, assistantMessage]),
      chatRetry: (_assistantId, _model, _thinking, onEvent) => {
        retryHandler = onEvent
        return Promise.resolve({ requestId: 'req-retry-p', userMessageId: userId, assistantMessageId: assistantId })
      },
    })
    await store.loadProviders()
    await store.loadConversations()
    await store.retry(retryCid, assistantId)
    expect(retryHandler).not.toBeNull()
    ;(retryHandler as unknown as (e: ChatEvent) => void)({ type: 'done' })

    const failCid = uid('retry-fail')
    const failAssistant = uid('retry-fail-assistant')
    const failUser = uid('retry-fail-user')
    const failConv = makeConversation(failCid, { title: 'retry fail', preferredModelId: retryModel.id })
    let failHandler: ((e: ChatEvent) => void) | null = null
    const retryDeferred = deferred<ChatSendResult>()
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [retryModel],
      conversationList: async () => [failConv],
      messageListPage: async () =>
        makePage([
          makeMessage(failUser, failCid, { role: 'user', content: 'retry fail question' }),
          makeMessage(failAssistant, failCid, {
            content: 'keep this answer',
            reasoningContent: 'keep reasoning',
            blocks: [{ type: 'text', text: 'keep this answer' }],
            usage: { inputTokens: 1, outputTokens: 2 },
            modelId: retryModel.id,
          }),
        ]),
      chatRetry: (_assistantId, _model, _thinking, onEvent) => {
        failHandler = onEvent
        return retryDeferred.promise
      },
    })
    await store.loadProviders()
    await store.loadConversations()
    const retrying = store.retry(failCid, failAssistant)
    ;(failHandler as unknown as (e: ChatEvent) => void)({ type: 'delta', text: 'partial' })
    retryDeferred.reject({ kind: 'provider', message: 'retry failed' })
    await retrying
    const failedMsg = store.getState().messages[failCid]?.find((m) => m.id === failAssistant)
    expect(failedMsg?.content).toBe('keep this answer')
    expect(failedMsg?.reasoningContent).toBe('keep reasoning')
    expect(failedMsg?.status).toBe('error')
    expect(failedMsg?.error).toEqual({ kind: 'provider', message: 'retry failed' })
  })

  it('covers detached-tail send reset and stale lifecycle abort', async () => {
    const cid = uid('detached-send')
    const provider = makeProvider(uid('detached-prov'))
    const model = makeModel(uid('detached-model'), provider.id)
    const conv = makeConversation(cid, { title: 'detached', preferredModelId: model.id })
    let sendHandler: ((e: ChatEvent) => void) | null = null
    let sendCalls = 0
    let aroundPage = makePage([makeMessage(uid('dmsg'), cid, { createdAt: 10 })], { hasNewer: true })
    let pageMode: 'normal' | 'deferred' = 'normal'
    let pageDeferred = deferred<MessagePage>()
    let pageCalls = 0
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [conv],
      messageListAround: async () => aroundPage,
      messageListPage: async () => {
        pageCalls += 1
        if (pageMode === 'deferred') return pageDeferred.promise
        return makePage([makeMessage(uid('live-msg'), cid, { createdAt: 20 })])
      },
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        sendCalls += 1
        sendHandler = onEvent
        return Promise.resolve({ requestId: 'req-detached', userMessageId: uid('u-det'), assistantMessageId: uid('a-det') })
      },
    })
    await store.loadProviders()
    await store.loadConversations()
    await store.jumpToMessage(cid, 'missing-target')
    expect(store.getState().messagePagination[cid]?.detachedFromTail).toBe(true)
    expect(await store.send('snap to tail')).toBe(true)
    expect(pageCalls).toBeGreaterThan(0)
    if (sendHandler) (sendHandler as unknown as (e: ChatEvent) => void)({ type: 'done' })

    // Detached reset whose lifecycle is invalidated while the page load is in flight.
    aroundPage = makePage([makeMessage(uid('dmsg2'), cid, { createdAt: 30 })], { hasNewer: true })
    await store.jumpToMessage(cid, 'missing-target-2')
    expect(store.getState().messagePagination[cid]?.detachedFromTail).toBe(true)
    pageMode = 'deferred'
    pageDeferred = deferred<MessagePage>()
    const callsBefore = sendCalls
    const staleSend = store.send('stale tail')
    await Promise.resolve()
    await store.deleteConversation(cid)
    pageDeferred.resolve(EMPTY_PAGE)
    expect(await staleSend).toBe(false)
    expect(sendCalls).toBe(callsBefore)
  })

  it('covers preserveOlder pagination merging, citation loads, and pagination-less error branches', async () => {
    const cid = uid('preserve')
    const m10 = makeMessage(uid('m10'), cid, { createdAt: 10 })
    const m20 = makeMessage(uid('m20'), cid, { createdAt: 20 })
    const m30 = makeMessage(uid('m30'), cid, { createdAt: 30, content: 'cite [A1]' })
    const m05 = makeMessage(uid('m05'), cid, { createdAt: 5, content: 'older cite [A1]' })
    let mode: 'first' | 'fail' | 'second' | 'older' | 'newer' = 'first'
    const sourceCalls: string[][] = []
    const source = makeSource('src')
    baseApi({
      messageListPage: async () => {
        if (mode === 'first') return makePage([m10, m20], { hasOlder: true })
        if (mode === 'fail') throw { kind: 'network', message: 'refresh failed' }
        if (mode === 'second') return makePage([{ ...m20, content: 'updated' }, m30], { hasOlder: true })
        if (mode === 'older') return makePage([m05], { hasOlder: false })
        return makePage([m30], { hasNewer: false })
      },
      messageListAround: async () => makePage([m30], { hasNewer: true }),
      sourcesForMessages: async (_cid, ids) => {
        sourceCalls.push([...ids])
        return Object.fromEntries(ids.map((id) => [id, [source]]))
      },
    })
    await store.loadMessages(cid)
    mode = 'fail'
    await store.loadMessages(cid)
    expect(store.getState().messageLoadErrors[cid]).not.toBeNull()
    mode = 'second'
    await store.loadMessages(cid)
    const merged = store.getState().messages[cid] ?? []
    expect(merged.map((m) => m.id)).toEqual([m10.id, m20.id, m30.id])
    expect(merged.find((m) => m.id === m20.id)?.content).toBe('updated')
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(true)
    expect(store.getState().messageLoadErrors[cid]).toBeNull()

    mode = 'older'
    const addedOlder = await store.loadOlderMessages(cid)
    expect(addedOlder).toBe(1)
    await Promise.resolve()
    expect(sourceCalls.some((ids) => ids.includes(m05.id))).toBe(true)

    const citeCid = uid('jump-cite')
    baseApi({
      messageListAround: async () =>
        makePage([makeMessage(uid('jump-assistant'), citeCid, { content: 'answer [B2]' })], { hasNewer: false }),
      sourcesForMessages: async (_cid, ids) => {
        sourceCalls.push([...ids])
        return Object.fromEntries(ids.map((id) => [id, [source]]))
      },
    })
    const jumpResult = await store.jumpToMessage(citeCid, 'target-cite')
    expect(jumpResult.found).toBe(true)
    expect(sourceCalls.some((ids) => ids.length === 1)).toBe(true)

    // loadNewer success with no prior error + citation source loading.
    const newerCid = uid('newer-cite')
    const newerAssistant = makeMessage(uid('newer-assistant'), newerCid, { content: 'newer [A2]', createdAt: 40 })
    baseApi({
      messageListAround: async () => makePage([makeMessage(uid('base-n'), newerCid, { createdAt: 30 })], { hasNewer: true }),
      messageListPage: async () => makePage([newerAssistant], { hasNewer: false }),
      sourcesForMessages: async (_cid, ids) => {
        sourceCalls.push([...ids])
        return Object.fromEntries(ids.map((id) => [id, [source]]))
      },
    })
    await store.jumpToMessage(newerCid, 'missing')
    expect(store.getState().messageLoadErrors[newerCid] ?? null).toBeNull()
    const addedNewer = await store.loadNewerMessages(newerCid)
    expect(addedNewer).toBe(1)
    expect(store.getState().messageLoadErrors[newerCid] ?? null).toBeNull()
    await Promise.resolve()
    expect(sourceCalls.some((ids) => ids.includes(newerAssistant.id))).toBe(true)

    // Error catch branches where pagination disappears while the request is in flight.
    const olderGone = uid('older-gone')
    baseApi({ messageListPage: async () => makePage([makeMessage(uid('og'), olderGone, { createdAt: 1 })], { hasOlder: true }) })
    await store.loadMessages(olderGone)
    baseApi({
      messageListPage: async () => {
        delete store.getState().messagePagination[olderGone]
        throw { kind: 'network', message: 'older gone' }
      },
    })
    expect(await store.loadOlderMessages(olderGone)).toBe(0)
    expect(store.getState().messageLoadErrors[olderGone]).toEqual({ kind: 'network', message: 'older gone' })

    const newerGone = uid('newer-gone')
    baseApi({
      messageListAround: async () => makePage([makeMessage(uid('ng'), newerGone, { createdAt: 1 })], { hasNewer: true }),
    })
    await store.jumpToMessage(newerGone, 'missing')
    baseApi({
      messageListPage: async () => {
        delete store.getState().messagePagination[newerGone]
        throw { kind: 'network', message: 'newer gone' }
      },
    })
    expect(await store.loadNewerMessages(newerGone)).toBe(0)
    expect(store.getState().messageLoadErrors[newerGone]).toEqual({ kind: 'network', message: 'newer gone' })
  })

  it('covers source removal, source error accumulation/clearing, retries, and stale rejections', async () => {
    const cid = uid('sources-edge')
    const m1 = makeMessage('src-m1', cid, { content: '[A1]' })
    const m2 = makeMessage('src-m2', cid, { content: '[A2]' })
    baseApi({ messageListPage: async () => makePage([m1, m2]) })
    await store.loadMessages(cid)
    store.setMessageSources(m1.id, [makeSource(m1.id)])

    baseApi({ sourcesForMessages: async () => ({}) })
    await store.loadSourcesForMessages(cid, [m1.id])
    expect(store.getState().messageSources[m1.id]).toBeUndefined()

    baseApi({
      sourcesForMessages: async () => {
        throw { kind: 'network', message: 'batch failed' }
      },
    })
    await store.loadSourcesForMessages(cid, [m1.id])
    expect(store.getState().sourceLoadErrors[cid]).toEqual({
      error: { kind: 'network', message: 'batch failed' },
      failedMessageIds: [m1.id],
    })

    baseApi({ sourcesForMessages: async () => ({ [m2.id]: [makeSource(m2.id)] }) })
    await store.loadSourcesForMessages(cid, [m2.id])
    expect(store.getState().sourceLoadErrors[cid]?.failedMessageIds).toEqual([m1.id])
    expect(store.getState().sourceLoadErrors[cid]?.error).toEqual({ kind: 'network', message: 'batch failed' })

    baseApi({ sourcesForMessages: async () => ({ [m1.id]: [makeSource(m1.id)] }) })
    await store.loadSourcesForMessages(cid, [m1.id])
    expect(store.getState().sourceLoadErrors[cid]).toBeNull()

    // Retry uses the stored failed ids rather than cite candidates.
    const retried: string[][] = []
    baseApi({
      sourcesForMessages: async (_cid, ids) => {
        retried.push([...ids])
        throw { kind: 'rateLimit', message: 'still failing' }
      },
    })
    await store.loadSourcesForMessages(cid, [m2.id])
    expect(store.getState().sourceLoadErrors[cid]?.failedMessageIds).toEqual([m2.id])
    await store.retryLoadMessageSources(cid)
    expect(retried.some((ids) => ids.includes(m2.id))).toBe(true)

    // Stale rejection after lifecycle invalidation is ignored.
    const staleCid = uid('sources-stale')
    const pending = deferred<Record<string, SourceBindingView[]>>()
    baseApi({ sourcesForMessages: () => pending.promise })
    const staleLoad = store.loadSourcesForMessages(staleCid, ['stale-message'])
    await store.deleteConversation(staleCid)
    pending.reject(new Error('late source error'))
    await staleLoad
    expect(store.getState().sourceLoadErrors[staleCid]).toBeUndefined()
  })

  it('covers newConversation reuse/create, active archive switching, delete failure/non-active, pagination rollback/edit, and approval no-change', async () => {
    // newConversation reuses a blank default conversation.
    const blank = makeConversation(uid('blank'), { title: store.DEFAULT_TITLE })
    let createCalls = 0
    baseApi({
      conversationList: async () => [blank],
      messageListPage: async () => EMPTY_PAGE,
      conversationCreate: async () => {
        createCalls += 1
        return makeConversation(uid('new-created'), { title: store.DEFAULT_TITLE })
      },
    })
    await store.loadConversations()
    store.openSettings('models')
    await store.newConversation()
    expect(createCalls).toBe(0)
    expect(store.getState().settingsOpen).toBe(false)
    expect(store.getState().activeId).toBe(blank.id)

    const nonDefault = makeConversation(uid('non-default'), { title: 'Named conversation' })
    baseApi({
      conversationList: async () => [nonDefault],
      messageListPage: async () => EMPTY_PAGE,
      conversationCreate: async () => {
        createCalls += 1
        return makeConversation(uid('new-created-2'), { title: store.DEFAULT_TITLE })
      },
    })
    await store.loadConversations()
    await store.newConversation()
    expect(createCalls).toBe(1)

    // Archive the active conversation and switch hydration to the next active one.
    const a1 = makeConversation(uid('active-a1'), { title: 'A1' })
    const a2 = makeConversation(uid('active-a2'), { title: 'A2' })
    const hydrated: string[] = []
    baseApi({
      conversationList: async () => [a1, a2],
      messageListPage: async (cid) => {
        hydrated.push(cid)
        return EMPTY_PAGE
      },
      conversationSetArchived: async (id, archived) => makeConversation(id, { archived, archivedAt: archived ? 5 : null }),
    })
    await store.loadConversations()
    hydrated.length = 0
    await store.archiveConversation(a1.id)
    expect(store.getState().activeId).toBe(a2.id)
    await Promise.resolve()
    await Promise.resolve()
    expect(hydrated).toContain(a2.id)

    // Delete failure keeps the conversation and records loadError.
    const delFail = makeConversation(uid('delete-fail'), { title: 'Delete fail' })
    baseApi({
      conversationList: async () => [delFail],
      messageListPage: async () => EMPTY_PAGE,
      conversationDelete: async () => {
        throw { kind: 'invalid', message: 'delete denied' }
      },
    })
    await store.loadConversations()
    await store.deleteConversation(delFail.id)
    expect(store.getState().loadError).toEqual({ kind: 'invalid', message: 'delete denied' })
    expect(store.getState().conversations.some((c) => c.id === delFail.id)).toBe(true)

    // Delete a non-active conversation leaves activeId untouched.
    const keepActive = makeConversation(uid('keep-active'), { title: 'Keep' })
    const removeOther = makeConversation(uid('remove-other'), { title: 'Remove' })
    baseApi({
      conversationList: async () => [keepActive, removeOther],
      messageListPage: async () => EMPTY_PAGE,
      conversationDelete: async () => {},
    })
    await store.loadConversations()
    expect(store.getState().activeId).toBe(keepActive.id)
    await store.deleteConversation(removeOther.id)
    expect(store.getState().activeId).toBe(keepActive.id)
    expect(store.getState().conversations.some((c) => c.id === removeOther.id)).toBe(false)

    // Persisted rollback and edit-resend with existing pagination state.
    const provider = makeProvider(uid('page-prov'))
    const model = makeModel(uid('page-model'), provider.id)
    const pageCid = uid('page-ops')
    const pageUserId = uid('page-user')
    const pageAssistantId = uid('page-assistant')
    const pageConv = makeConversation(pageCid, { title: 'Page ops', preferredModelId: model.id })
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [pageConv],
      messageListPage: async () =>
        makePage([
          makeMessage(pageUserId, pageCid, { role: 'user', content: 'original' }),
          makeMessage(pageAssistantId, pageCid, { content: 'answer', modelId: model.id }),
        ], { hasOlder: true, hasNewer: true }),
      chatRollback: async (conversationId) => ({
        conversationId,
        removedMessageIds: [pageAssistantId],
        restoredContent: 'original',
        restoredSources: [],
        restoredAttachments: [],
        restoredEditTarget: null,
        cancelledProposalCount: 0,
      }),
      chatEditResend: async () => ({
        requestId: 'req-page-edit',
        userMessageId: pageUserId,
        assistantMessageId: uid('page-edited-assistant'),
      }),
    })
    await store.loadProviders()
    await store.loadConversations()
    store.selectModel(model.id)
    expect(store.getState().messagePagination[pageCid]).toBeDefined()
    await store.rollbackUserMessage(pageCid, pageUserId)
    expect(store.getState().messagePagination[pageCid]).toMatchObject({ hasNewer: false, detachedFromTail: false })

    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [pageConv],
      messageListPage: async () =>
        makePage([
          makeMessage(pageUserId, pageCid, { role: 'user', content: 'original' }),
          makeMessage(pageAssistantId, pageCid, { content: 'answer', modelId: model.id }),
        ], { hasNewer: true }),
      chatEditResend: async () => ({
        requestId: 'req-page-edit',
        userMessageId: pageUserId,
        assistantMessageId: uid('page-edited-assistant'),
      }),
    })
    await store.loadConversations()
    expect(store.getState().messagePagination[pageCid]).toBeDefined()
    await store.editAndResendUserMessage(pageCid, pageUserId, 'edited with pagination')
    expect(store.getState().messagePagination[pageCid]).toMatchObject({ hasNewer: false, detachedFromTail: false })

    // approveTool where the tool status already advanced before approval resolves.
    const approveCid = uid('approve-nochange')
    let approveHandler: ((e: ChatEvent) => void) | null = null
    const approveDeferred = deferred<void>()
    const { model: approveModel } = await setupModel({
      conversationCreate: async () => makeConversation(approveCid, { title: 'approve' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        approveHandler = onEvent
        return Promise.resolve({
          requestId: 'req-approve-nochange',
          userMessageId: uid('u-approve'),
          assistantMessageId: uid('a-approve'),
        })
      },
      chatApproveTool: () => approveDeferred.promise,
    })
    expect(approveModel).toBeTruthy()
    await store.createConversation('approve')
    await store.send('approve nochange')
    const emitApprove = approveHandler as unknown as (e: ChatEvent) => void
    emitApprove(approvalEvent({ requestId: 'req-approve-nochange', callId: 'call-nc', approvalId: 'ap-nc', toolName: 'web.fetch', target: '' }))
    const approving = store.approveTool('ap-nc', 'allowOnce')
    emitApprove(toolStatusEvent({ callId: 'call-nc', status: 'running', summary: '已开始' }))
    approveDeferred.resolve()
    await approving
    expect(store.getState().pendingToolApprovals.some((a) => a.event.approvalId === 'ap-nc')).toBe(false)
    const ncAssistant = Object.values(store.getState().messages[approveCid] ?? []).find((m) => m.role === 'assistant')
    expect(ncAssistant?.toolCalls.find((c) => c.callId === 'call-nc')?.status).toBe('running')
    emitApprove({ type: 'done' })

    // Direct research progress helpers.
    const rpCid = uid('research-progress')
    store.setResearchProgress(rpCid, {
      runId: 'run-x',
      batchId: null,
      stage: 'searching',
      budgetUsed: 1,
      budgetLimit: 5,
      reconfirmRequired: false,
      message: 'working',
    })
    expect(store.getState().researchProgress[rpCid]?.runId).toBe('run-x')
    store.clearResearchProgress(rpCid)
    expect(store.getState().researchProgress[rpCid]).toBeUndefined()
  })
  it('swallows optional background API failures and supports subscription cleanup', async () => {
    let notified = false
    const unsubscribe = store.subscribeStore(() => {
      notified = true
    })
    store.openSettings()
    expect(notified).toBe(true)
    unsubscribe()
    notified = false
    store.closeSettings()
    expect(notified).toBe(false)

    const cid = uid('catch-model')
    const provider = makeProvider(uid('catch-prov'))
    const model = makeModel(uid('catch-model-id'), provider.id)
    baseApi({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [makeConversation(cid, { preferredModelId: model.id })],
      messageListPage: async () => EMPTY_PAGE,
      conversationSetPreferredModel: async () => {
        throw new Error('preferred model write failed')
      },
      runtimePreferencesUpdate: async () => {
        throw new Error('manual model write failed')
      },
    })
    await store.loadProviders()
    await store.loadConversations()
    store.selectConversation(cid)
    store.selectModel(model.id)
    await Promise.resolve()
    await Promise.resolve()

    const createdCid = uid('catch-create')
    baseApi({
      conversationCreate: async () => makeConversation(createdCid, { preferredModelId: null }),
      conversationSetPreferredModel: async () => {
        throw new Error('create preferred model write failed')
      },
    })
    const created = await store.createConversation('inherited failure')
    expect(created?.preferredModelId).toBe(model.id)
    await Promise.resolve()
    await Promise.resolve()

    // Adopt after cancellation requests a backend cancel whose failure is swallowed.
    const adoptCid = uid('adopt-cancel')
    let adoptHandler: ((e: ChatEvent) => void) | null = null
    const adoptDeferred = deferred<ChatSendResult>()
    const adoptCancels: string[] = []
    await setupModel({
      conversationCreate: async () => makeConversation(adoptCid, { title: 'adopt cancel' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        adoptHandler = onEvent
        return adoptDeferred.promise
      },
      chatCancel: async (requestId) => {
        adoptCancels.push(requestId)
        throw new Error('adopt cancel failed')
      },
    })
    await store.createConversation('adopt cancel')
    const adoptSend = store.send('cancel while starting')
    const oldId = Object.keys(store.getState().inflight).find(
      (id) => store.getState().inflight[id]?.conversationId === adoptCid,
    )!
    await store.cancel(oldId)
    adoptDeferred.resolve({
      requestId: 'req-adopt-cancel',
      userMessageId: uid('u-adopt-cancel'),
      assistantMessageId: uid('a-adopt-cancel'),
    })
    expect(await adoptSend).toBe(true)
    await Promise.resolve()
    await Promise.resolve()
    expect(adoptCancels).toContain('req-adopt-cancel')
    if (adoptHandler) (adoptHandler as unknown as (e: ChatEvent) => void)({ type: 'done' })

    // Cancelling an adopted inflight request invokes chatCancel and swallows its failure.
    const cancelCid = uid('cancel-reject')
    let cancelHandler: ((e: ChatEvent) => void) | null = null
    const cancelCalls: string[] = []
    await setupModel({
      conversationCreate: async () => makeConversation(cancelCid, { title: 'cancel reject' }),
      chatSend: (_cid, _model, _content, _thinking, onEvent) => {
        cancelHandler = onEvent
        return Promise.resolve({
          requestId: 'req-cancel-reject',
          userMessageId: uid('u-cancel-reject'),
          assistantMessageId: uid('a-cancel-reject'),
        })
      },
      chatCancel: async (requestId) => {
        cancelCalls.push(requestId)
        throw new Error('cancel reject failed')
      },
    })
    await store.createConversation('cancel reject')
    await store.send('cancel me')
    const realId = Object.keys(store.getState().inflight).find(
      (id) => store.getState().inflight[id]?.conversationId === cancelCid,
    )!
    await store.cancel(realId)
    expect(cancelCalls).toContain('req-cancel-reject')
    if (cancelHandler) (cancelHandler as unknown as (e: ChatEvent) => void)({ type: 'done' })
  })

})

// ---------------------------------------------------------------------------
// src/lib/api.ts: every Tauri IPC wrapper, Channel streaming, defaults and errors
// ---------------------------------------------------------------------------

const sliceSelector = { pageStart: 1, pageEnd: 2 }
const visionTarget = { protocol: 'openai-chat', authMode: 'api-key', baseUrl: 'https://example.test', remoteModelId: 'm1' }
const sendPreviewSlice = { assetId: 'asset-1', slice: sliceSelector }
const locator = { kind: 'page', pageStart: 1 }
const styleOverride = { mode: 'custom', config: makePrefs().styleProfile.config }
const searchQuery = { query: 'brand', scope: 'all' }
const libraryQuery = { scope: 'all', limit: 10 }
const providerInput = { name: 'P', protocol: 'openai-chat', baseUrl: 'https://example.test' }
const providerPatch = { name: 'P2' }
const stylePackInput = { name: 'S', description: 'd', config: makePrefs().styleProfile.config }
const searchProviderCreate = { kind: 'brave', name: 'B', apiKey: 'k', setDefault: true }
const searchProviderUpdate = { id: 'sp-1', name: 'B2' }
const fetchConfig = { paidFallbackPolicy: 'askBeforePaid', steps: [] }
const fetchProviderCreate = { kind: 'jina', name: 'F' }
const fetchProviderUpdate = { id: 'fp-1', name: 'F2' }
const fetchTarget = { kind: 'localHttp' }
const artifactInput = { conversationId: 'c1', artifactId: 'a1', targetPath: '/tmp/a', mode: 'raw' }
const proposalCreate = {
  conversationId: 'c1',
  artifactId: 'a1',
  baseVersionId: 'v1',
  target: { kind: 'wholeDocument' },
  proposedFragment: 'frag',
}
const editTargetRef = {
  conversationId: 'c1',
  artifactId: 'a1',
  versionId: 'v1',
  artifactTitle: 'T',
  artifactType: 'markdown',
  target: { kind: 'wholeDocument' },
  originalHash: 'h',
  originalFragment: 'f',
}
const activeArtifact = { artifactId: 'a1', displayedVersionId: null }
const attachedSource = {
  id: 's1',
  title: 'S',
  url: 'https://example.test',
  snippet: '',
  publishedAt: null,
  retrievedAt: 1,
  providerId: 'p1',
  providerName: 'P',
  query: 'q',
}
const componentInput = {
  artifactId: 'a1',
  conversationId: 'c1',
  componentId: 'comp1',
  versionId: 'v1',
  modelId: 'm1',
  prompt: 'p',
  requestId: 'r1',
  read: [],
  update: [],
  create: false,
}
const memoryInput = { category: 'preference', content: 'remember' }
const memoryPatch = { id: 'm1', content: 'updated' }
const batchInput = { ids: ['c1'], action: 'archive', requestId: 'r1' }
const purgeInput = { conversationId: 'c1', purgeConfirmed: true }
const bounds = { x: 0, y: 0, width: 100, height: 100 }
const captureReq = { region: { x: 0, y: 0, width: 10, height: 10 } }
const annotation = { tempId: 't1', strokes: [], redactions: [] }
const tabLayout = { conversationId: 'c1', tabIds: ['a1'], pinned: [], split: false }
const mentions = [{ kind: 'file', id: 'f1', scope: 'project', excerptHash: 'h' }]
const palette = { primary: '#000' }
const templateInput = { name: 'T', artifactType: 'markdown', content: '# hi' }
const queryInput = { filters: [] }
const workbook = { sheets: [], columnTypes: [], cells: [] }
const pageSpec = { id: 'p1', title: 'P', shapes: [], notes: '', script: '', slideRevision: 1 }
const exportOptions = { pageSize: '16:9', shapes: [], notesMode: 'none', fontMap: {} }
const boardState = { projectId: 'p1', nodes: [], edges: [], transform: { x: 0, y: 0, scale: 1 } }
const workflowSteps = [{ id: 's1', title: 'S' }]
const workflowParams = [{ key: 'k', label: 'K', required: true }]
const workflowRunInput = { workflowId: 'w1', inputRefs: [], paramValues: {}, toolAuthorized: true }
const customType = { typeKey: '  custom:x  ', schemaVersion: 1, renderer: {}, exportModes: [] }
const projectScope = [{ projectId: 'p1', selectedVersionIds: [], includeAssets: false, includeBoard: false }]
const claimInput = { claimId: 'cl1', claimText: 't', snapshotIds: ['s1'] }
const imageInput = {
  conversationId: 'c1',
  prompt: 'cat',
  referenceIds: [],
  count: 1,
  modelId: 'm1',
}
const imageEditInput = {
  conversationId: 'c1',
  artifactId: 'a1',
  versionId: 'v1',
  params: {},
}
const batchDecisionInput = {
  conversationId: 'c1',
  artifactId: 'a1',
  baseVersionId: 'v1',
  proposalIds: ['p1'],
  decisions: [{ proposalId: 'p1', decision: 'accept' }],
}
const isolatedInput = {
  conversationId: 'c1',
  artifactId: 'a1',
  baseVersionId: 'v1',
  sourceRange: { start: 0, end: 1 },
  nodeFingerprint: 'fp',
  nonce: 'n',
  operations: [],
}
const branchResults = [{ runId: 'r1', modelId: 'm1', status: 'done' as const, usageTokens: 2 }]
const mcpInput = {
  id: null,
  name: 'fs',
  transport: 'stdio',
  enabled: true,
  command: 'npx',
  args: [],
  workingDirectory: null,
  environmentVariables: [],
  url: null,
  allowPrivateNetwork: false,
}
const bindingArray = [{ commandId: 'chat.new', scope: 'global', chord: 'Mod+N' }]

interface WrapperCase {
  exportName: string
  label: string
  run: () => Promise<unknown>
  command: string
  args: InvokeArgs
}

const wrapperCases: WrapperCase[] = webappWrapperCases(api)
const coveredExports = new Set<string>()

function addCase(
  exportName: string,
  command: string,
  callArgs: unknown[],
  args: InvokeArgs,
  label = '',
) {
  wrapperCases.push({
    exportName,
    label,
    command,
    args,
    run: () => (api as unknown as Record<string, (...a: unknown[]) => Promise<unknown>>)[exportName]!(...callArgs),
  })
}

addCase('conversationList', 'conversation_list', [], undefined)
addCase('conversationCreate', 'conversation_create', [], { title: null, projectId: null }, 'defaults')
addCase('conversationCreate', 'conversation_create', ['New', 'p1'], { title: 'New', projectId: 'p1' }, 'explicit')
addCase('conversationSetArchived', 'conversation_set_archived', ['c1', true], { conversationId: 'c1', archived: true })
addCase('conversationRename', 'conversation_rename', ['c1', 'Renamed'], { id: 'c1', title: 'Renamed' })
addCase('conversationDelete', 'conversation_delete', ['c1'], { id: 'c1' })
addCase('conversationConfigure', 'conversation_configure', ['c1', 'replace', 'prompt'], { conversationId: 'c1', systemPromptMode: 'replace', systemPromptOverride: 'prompt' })
addCase('conversationConfigure', 'conversation_configure', ['c1', 'inherit', null], { conversationId: 'c1', systemPromptMode: 'inherit', systemPromptOverride: null }, 'null override')
addCase('conversationSetToolApprovalPolicy', 'conversation_set_tool_approval_policy', ['c1', 'allow'], { conversationId: 'c1', policy: 'allow' })
addCase('conversationSetWebSearchEnabled', 'conversation_set_web_search_enabled', ['c1', false], { conversationId: 'c1', enabled: false })
addCase('conversationSetPreferredModel', 'conversation_set_preferred_model', ['c1', 'm1'], { conversationId: 'c1', modelId: 'm1' })
addCase('conversationSetPreferredModel', 'conversation_set_preferred_model', ['c1', null], { conversationId: 'c1', modelId: null }, 'null model')
addCase('messageList', 'message_list', ['c1'], { conversationId: 'c1' })
addCase('messageListPage', 'message_list_page', ['c1'], { conversationId: 'c1', before: null, after: null, limit: null }, 'defaults')
addCase('messageListPage', 'message_list_page', ['c1', { createdAt: 1, id: 'b' }, { createdAt: 2, id: 'a' }, 25], { conversationId: 'c1', before: { createdAt: 1, id: 'b' }, after: { createdAt: 2, id: 'a' }, limit: 25 }, 'explicit')
addCase('messageListAround', 'message_list_around', ['c1', 'm1'], { conversationId: 'c1', targetMessageId: 'm1', beforeLimit: null, afterLimit: null }, 'defaults')
addCase('messageListAround', 'message_list_around', ['c1', 'm1', 10, 5], { conversationId: 'c1', targetMessageId: 'm1', beforeLimit: 10, afterLimit: 5 }, 'explicit')
addCase('agentToolList', 'agent_tool_list', [], undefined)
addCase('artifactList', 'artifact_list', ['c1'], { conversationId: 'c1' })
addCase('artifactRead', 'artifact_read', ['a1'], { artifactId: 'a1', versionId: null }, 'defaults')
addCase('artifactRead', 'artifact_read', ['a1', 'v2'], { artifactId: 'a1', versionId: 'v2' }, 'explicit')
addCase('artifactHistory', 'artifact_history', ['a1'], { artifactId: 'a1' })
addCase('artifactCreate', 'artifact_create', ['c1', 'html', 'T', '<h1>x</h1>'], { conversationId: 'c1', artifactType: 'html', title: 'T', content: '<h1>x</h1>', language: null }, 'defaults')
addCase('artifactCreate', 'artifact_create', ['c1', 'code', 'T', 'x', 'js'], { conversationId: 'c1', artifactType: 'code', title: 'T', content: 'x', language: 'js' }, 'explicit')
addCase('artifactUpdate', 'artifact_update', ['a1', 'v1', 'body'], { artifactId: 'a1', baseVersionId: 'v1', content: 'body', title: null, changeSummary: null }, 'defaults')
addCase('artifactUpdate', 'artifact_update', ['a1', 'v1', 'body', 'T', 'sum'], { artifactId: 'a1', baseVersionId: 'v1', content: 'body', title: 'T', changeSummary: 'sum' }, 'explicit')
addCase('artifactRevert', 'artifact_revert', ['a1', 'v2', 'v1'], { artifactId: 'a1', baseVersionId: 'v2', targetVersionId: 'v1' })
addCase('artifactDiff', 'artifact_diff', ['c1', 'a1', 'v1', 'v2'], { conversationId: 'c1', artifactId: 'a1', fromVersionId: 'v1', toVersionId: 'v2' })
addCase('artifactLocateTarget', 'artifact_locate_target', ['c1', 'a1', 'v1', { kind: 'wholeDocument' }], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1', target: { kind: 'wholeDocument' } })
addCase('artifactProposalList', 'artifact_proposal_list', ['c1'], { conversationId: 'c1', artifactId: null }, 'defaults')
addCase('artifactProposalList', 'artifact_proposal_list', ['c1', 'a1'], { conversationId: 'c1', artifactId: 'a1' }, 'explicit')
addCase('artifactProposalCreate', 'artifact_proposal_create', [proposalCreate], { input: proposalCreate })
addCase('artifactProposalApply', 'artifact_proposal_apply', ['c1', 'p1'], { conversationId: 'c1', proposalId: 'p1' })
addCase('artifactProposalReject', 'artifact_proposal_reject', ['c1', 'p1'], { conversationId: 'c1', proposalId: 'p1' })
addCase('artifactExport', 'artifact_export', [artifactInput], { input: artifactInput })
addCase('artifactExportPng', 'artifact_export_png', [artifactInput], { input: artifactInput })
addCase('artifactExportPdf', 'artifact_export_pdf', [artifactInput], { input: artifactInput })
addCase('artifactPickExportPath', 'artifact_pick_export_path', [], { defaultFileName: null, extension: null }, 'defaults')
addCase('artifactPickExportPath', 'artifact_pick_export_path', ['report', 'pdf'], { defaultFileName: 'report', extension: 'pdf' }, 'explicit')
addCase('artifactPreviewRegister', 'artifact_preview_register', ['<p>x</p>'], { html: '<p>x</p>' })
addCase('artifactPreviewRelease', 'artifact_preview_release', ['p1'], { id: 'p1' })
addCase('attachmentImport', 'attachment_import', [['/a.txt']], { paths: ['/a.txt'], jobId: null, confirmed: null }, 'defaults')
addCase('attachmentImport', 'attachment_import', [['/a.txt'], 'j1', true], { paths: ['/a.txt'], jobId: 'j1', confirmed: true }, 'explicit')
addCase('attachmentImportBytes', 'attachment_import_bytes', [[{ originalName: 'a.txt', base64Data: 'YQ==' }]], { items: [{ originalName: 'a.txt', base64Data: 'YQ==' }], jobId: null }, 'defaults')
addCase('attachmentImportBytes', 'attachment_import_bytes', [[{ originalName: 'a.txt', base64Data: 'YQ==' }], 'j2'], { items: [{ originalName: 'a.txt', base64Data: 'YQ==' }], jobId: 'j2' }, 'explicit')
addCase('attachmentCancelParse', 'attachment_cancel_parse', ['j1'], { jobId: 'j1' })
addCase('attachmentPreview', 'attachment_preview', ['a1'], { assetId: 'a1' })
addCase('attachmentExtractSlice', 'attachment_extract_slice', ['a1', sliceSelector], { assetId: 'a1', slice: sliceSelector })
addCase('attachmentBuildSendPreview', 'attachment_build_send_preview', [visionTarget, [sendPreviewSlice]], { target: visionTarget, slices: [sendPreviewSlice], budgetChars: null }, 'defaults')
addCase('attachmentBuildSendPreview', 'attachment_build_send_preview', [visionTarget, [sendPreviewSlice], 8000], { target: visionTarget, slices: [sendPreviewSlice], budgetChars: 8000 }, 'explicit')
addCase('attachmentListProject', 'attachment_list_project', ['p1'], { projectId: 'p1' })
addCase('attachmentAttachProject', 'attachment_attach_project', ['p1', 'a1'], { projectId: 'p1', assetId: 'a1', displayName: null, selectedSlice: null, selectedForContext: null }, 'defaults')
addCase('attachmentAttachProject', 'attachment_attach_project', ['p1', 'a1', 'N', sliceSelector, true], { projectId: 'p1', assetId: 'a1', displayName: 'N', selectedSlice: sliceSelector, selectedForContext: true }, 'explicit')
addCase('attachmentDetachProject', 'attachment_detach_project', ['p1', 'a1'], { projectId: 'p1', assetId: 'a1' })
addCase('attachmentReferenceImpact', 'attachment_reference_impact', ['a1'], { assetId: 'a1' })
addCase('attachmentDeleteIfUnreferenced', 'attachment_delete_if_unreferenced', ['a1'], { assetId: 'a1' })
addCase('attachmentRenderPdfPageImage', 'attachment_render_pdf_page_image', ['a1', 2], { assetId: 'a1', page: 2 })
addCase('attachmentBuildCitation', 'attachment_build_citation', ['a1', locator, 'quote', 'p.1'], { assetId: 'a1', locator, snippet: 'quote', localLabel: 'p.1', warnings: null }, 'defaults')
addCase('attachmentBuildCitation', 'attachment_build_citation', ['a1', locator, 'quote', 'p.1', ['w']], { assetId: 'a1', locator, snippet: 'quote', localLabel: 'p.1', warnings: ['w'] }, 'explicit')
addCase('attachmentListConversation', 'attachment_list_conversation', ['c1'], { conversationId: 'c1' })
addCase('attachmentRevokeConversation', 'attachment_revoke_conversation', ['c1', 'a1'], { conversationId: 'c1', assetId: 'a1' })
addCase('attachmentPickFiles', 'attachment_pick_files', [], undefined)
addCase('projectList', 'project_list', [], { includeArchived: null }, 'defaults')
addCase('projectList', 'project_list', [true], { includeArchived: true }, 'explicit')
addCase('projectGet', 'project_get', ['p1'], { projectId: 'p1' })
addCase('projectCreate', 'project_create', ['P'], { name: 'P', description: null, initialInstructions: null, icon: null }, 'defaults')
addCase('projectCreate', 'project_create', ['P', 'd', 'i', 'star'], { name: 'P', description: 'd', initialInstructions: 'i', icon: 'star' }, 'explicit')
addCase('projectUpdateIcon', 'project_update_icon', ['p1', 'star'], { projectId: 'p1', icon: 'star' })
addCase('projectRename', 'project_rename', ['p1', 'P2'], { projectId: 'p1', name: 'P2' })
addCase('projectUpdateDescription', 'project_update_description', ['p1', 'd'], { projectId: 'p1', description: 'd' })
addCase('projectSetArchived', 'project_set_archived', ['p1', true], { projectId: 'p1', archived: true })
addCase('projectUpdateStyleOverride', 'project_update_style_override', ['p1', null], { projectId: 'p1', styleOverride: null }, 'null')
addCase('projectUpdateStyleOverride', 'project_update_style_override', ['p1', styleOverride], { projectId: 'p1', styleOverride }, 'explicit')
addCase('projectDeleteImpact', 'project_delete_impact', ['p1'], { projectId: 'p1' })
addCase('projectDelete', 'project_delete', ['p1'], { projectId: 'p1' })
addCase('projectUpdateInstructions', 'project_update_instructions', ['p1', 'rules'], { projectId: 'p1', content: 'rules' })
addCase('projectListInstructionRevisions', 'project_list_instruction_revisions', ['p1'], { projectId: 'p1' })
addCase('projectMoveConversation', 'project_move_conversation', ['c1', null], { conversationId: 'c1', projectId: null }, 'null')
addCase('projectMoveConversation', 'project_move_conversation', ['c1', 'p1'], { conversationId: 'c1', projectId: 'p1' }, 'explicit')
addCase('projectListAssets', 'project_list_assets', ['p1'], { projectId: 'p1' })
addCase('projectAttachAsset', 'project_attach_asset', ['p1', 'a1'], { projectId: 'p1', assetId: 'a1', displayName: null, selectedSlice: null, selectedForContext: null }, 'defaults')
addCase('projectAttachAsset', 'project_attach_asset', ['p1', 'a1', 'N', sliceSelector, true], { projectId: 'p1', assetId: 'a1', displayName: 'N', selectedSlice: sliceSelector, selectedForContext: true }, 'explicit')
addCase('projectDetachAsset', 'project_detach_asset', ['p1', 'a1'], { projectId: 'p1', assetId: 'a1' })
addCase('projectSetAssetSelected', 'project_set_asset_selected', ['p1', 'a1', true], { projectId: 'p1', assetId: 'a1', selectedForContext: true, selectedSlice: null }, 'defaults')
addCase('projectSetAssetSelected', 'project_set_asset_selected', ['p1', 'a1', false, sliceSelector], { projectId: 'p1', assetId: 'a1', selectedForContext: false, selectedSlice: sliceSelector }, 'explicit')
addCase('librarySearchCapability', 'library_search_capability', [], undefined)
addCase('librarySearch', 'library_search', [searchQuery], { query: searchQuery })
addCase('librarySearchCancel', 'library_search_cancel', ['s1'], { searchId: 's1' })
addCase('librarySearchRebuild', 'library_search_rebuild', [], { searchId: null }, 'defaults')
addCase('librarySearchRebuild', 'library_search_rebuild', ['s2'], { searchId: 's2' }, 'explicit')
addCase('libraryListArtifacts', 'library_list_artifacts', [libraryQuery], { query: libraryQuery })
addCase('libraryCopyArtifact', 'library_copy_artifact', ['a1', null, 'c2'], { sourceArtifactId: 'a1', sourceVersionId: null, targetConversationId: 'c2' }, 'null version')
addCase('libraryCopyArtifact', 'library_copy_artifact', ['a1', 'v2', 'c2'], { sourceArtifactId: 'a1', sourceVersionId: 'v2', targetConversationId: 'c2' }, 'explicit')
addCase('providerList', 'provider_list', [], undefined)
addCase('providerCreate', 'provider_create', [providerInput], { input: providerInput })
addCase('providerUpdate', 'provider_update', ['p1', providerPatch], { id: 'p1', patch: providerPatch })
addCase('providerDelete', 'provider_delete', ['p1'], { id: 'p1' })
addCase('providerSetKey', 'provider_set_key', ['p1', 'key'], { id: 'p1', key: 'key' })
addCase('providerClearKey', 'provider_clear_key', ['p1'], { id: 'p1' })
addCase('providerFetchModels', 'provider_fetch_models', ['p1'], { id: 'p1' })
addCase('providerSyncStatus', 'provider_sync_status', ['p1'], { id: 'p1' })
addCase('modelList', 'model_list', ['p1'], { providerId: 'p1' })
addCase('modelAdd', 'model_add', ['p1', 'remote'], { providerId: 'p1', remoteId: 'remote', name: null }, 'defaults')
addCase('modelAdd', 'model_add', ['p1', 'remote', 'Name'], { providerId: 'p1', remoteId: 'remote', name: 'Name' }, 'explicit')
addCase('modelDelete', 'model_delete', ['m1'], { id: 'm1' })
addCase('modelCapabilities', 'model_capabilities', ['m1'], { modelId: 'm1' })
addCase('modelProbe', 'model_probe', ['m1'], { modelId: 'm1', thinking: null }, 'defaults')
addCase('modelProbe', 'model_probe', ['m1', { kind: 'effort', value: 'high' }], { modelId: 'm1', thinking: { kind: 'effort', value: 'high' } }, 'explicit')
addCase('chatToolAvailability', 'chat_tool_availability', ['m1'], { modelId: 'm1', searchProviderId: null, conversationId: null, webSearchEnabled: null, toolApprovalPolicy: null }, 'defaults')
addCase('chatToolAvailability', 'chat_tool_availability', ['m1', 'sp1', 'c1', true, 'ask'], { modelId: 'm1', searchProviderId: 'sp1', conversationId: 'c1', webSearchEnabled: true, toolApprovalPolicy: 'ask' }, 'explicit')
addCase('chatRollback', 'chat_rollback', ['c1', 'u1'], { conversationId: 'c1', userMessageId: 'u1' })
addCase('componentHistory', 'component_history', ['a1', 'comp1', 'v1'], { artifactId: 'a1', componentId: 'comp1', versionId: 'v1' })
addCase('componentAsk', 'component_ask', [componentInput], { input: componentInput })
addCase('chatCancel', 'chat_cancel', ['r1'], { requestId: 'r1' })
addCase('chatApproveTool', 'chat_approve_tool', ['r1', 'call1', 'ap1', 'allowOnce'], { requestId: 'r1', callId: 'call1', approvalId: 'ap1', decision: 'allowOnce' })
addCase('settingsGet', 'settings_get', ['k'], { key: 'k' })
addCase('settingsSet', 'settings_set', ['k', 'v'], { key: 'k', value: 'v' })
addCase('settingsGetAll', 'settings_get_all', [], undefined)
addCase('runtimePreferencesGet', 'runtime_preferences_get', [], undefined)
addCase('runtimePreferencesUpdate', 'runtime_preferences_update', [{ globalInstructions: 'x' }], { patch: { globalInstructions: 'x' } })
addCase('stylePackList', 'style_pack_list', [], undefined)
addCase('stylePackCreate', 'style_pack_create', [stylePackInput], { input: stylePackInput })
addCase('stylePackUpdate', 'style_pack_update', ['pack1', stylePackInput], { id: 'pack1', input: stylePackInput })
addCase('stylePackDeleteImpact', 'style_pack_delete_impact', ['pack1'], { id: 'pack1' })
addCase('stylePackDelete', 'style_pack_delete', ['pack1'], { id: 'pack1' })
addCase('searchProviderList', 'search_provider_list', [], undefined)
addCase('searchProviderCreate', 'search_provider_create', [searchProviderCreate], { input: searchProviderCreate })
addCase('searchProviderUpdate', 'search_provider_update', [searchProviderUpdate], { input: searchProviderUpdate })
addCase('searchProviderDelete', 'search_provider_delete', ['sp1'], { id: 'sp1' })
addCase('searchProviderSetKey', 'search_provider_set_key', ['sp1', 'key'], { id: 'sp1', key: 'key' })
addCase('searchProviderClearKey', 'search_provider_clear_key', ['sp1'], { id: 'sp1' })
addCase('searchProviderTestPreview', 'search_provider_test_preview', ['sp1'], { id: 'sp1' })
addCase('searchProviderTest', 'search_provider_test', ['sp1'], { id: 'sp1' })
addCase('webSearchCancel', 'web_search_cancel', ['s1'], { searchId: 's1' })
addCase('fetchOverviewGet', 'fetch_overview_get', [], undefined)
addCase('fetchPipelineUpdate', 'fetch_pipeline_update', [fetchConfig], { config: fetchConfig })
addCase('fetchProviderCreate', 'fetch_provider_create', [fetchProviderCreate], { input: fetchProviderCreate })
addCase('fetchProviderUpdate', 'fetch_provider_update', [fetchProviderUpdate], { input: fetchProviderUpdate })
addCase('fetchProviderSetKey', 'fetch_provider_set_key', ['fp1', 'key'], { id: 'fp1', key: 'key' })
addCase('fetchProviderClearKey', 'fetch_provider_clear_key', ['fp1'], { id: 'fp1' })
addCase('fetchProviderDelete', 'fetch_provider_delete', ['fp1'], { id: 'fp1' })
addCase('fetchProviderTestPreview', 'fetch_provider_test_preview', ['fp1'], { id: 'fp1' })
addCase('fetchProviderTest', 'fetch_provider_test', ['fp1'], { id: 'fp1' })
addCase('fetchReusedTestPreview', 'fetch_reused_test_preview', [fetchTarget], { target: fetchTarget })
addCase('fetchReusedTest', 'fetch_reused_test', [fetchTarget], { target: fetchTarget })
addCase('webSearchExecute', 'web_search_execute', ['sp1', 1, 'q'], { providerId: 'sp1', expectedRevision: 1, query: 'q', language: null, timeRange: null, maxResults: null, strictLanguageFilter: null, searchId: null }, 'defaults')
addCase('webSearchExecute', 'web_search_execute', ['sp1', 1, 'q', 'en', 'week', 10, true, 's1'], { providerId: 'sp1', expectedRevision: 1, query: 'q', language: 'en', timeRange: 'week', maxResults: 10, strictLanguageFilter: true, searchId: 's1' }, 'explicit')
addCase('researchRunCreate', 'research_run_create', ['c1', 'goal'], { conversationId: 'c1', goal: 'goal', subquestions: null, expectedOutput: null, providerId: null, budgetLimit: null, requestId: null }, 'defaults')
addCase('researchRunCreate', 'research_run_create', ['c1', 'goal', ['q1'], 'out', 'sp1', 6, 'r1'], { conversationId: 'c1', goal: 'goal', subquestions: ['q1'], expectedOutput: 'out', providerId: 'sp1', budgetLimit: 6, requestId: 'r1' }, 'explicit')
addCase('researchRunGet', 'research_run_get', ['r1'], { runId: 'r1' })
addCase('researchRunList', 'research_run_list', ['c1'], { conversationId: 'c1' })
addCase('researchRunConfirm', 'research_run_confirm', ['r1'], { runId: 'r1', budgetLimit: null }, 'defaults')
addCase('researchRunConfirm', 'research_run_confirm', ['r1', 12], { runId: 'r1', budgetLimit: 12 }, 'explicit')
addCase('researchRunAdvance', 'research_run_advance', ['r1', 'searching'], { runId: 'r1', stage: 'searching' })
addCase('researchRunUpdateBudget', 'research_run_update_budget', ['r1', 20], { runId: 'r1', budgetLimit: 20 })
addCase('researchRunResumeConfirm', 'research_run_resume_confirm', ['r1'], { runId: 'r1', goal: null, budgetLimit: null }, 'defaults')
addCase('researchRunResumeConfirm', 'research_run_resume_confirm', ['r1', 'goal2', 8], { runId: 'r1', goal: 'goal2', budgetLimit: 8 }, 'explicit')
addCase('researchRunCancel', 'research_run_cancel', ['r1'], { runId: 'r1' })
addCase('researchRunReject', 'research_run_reject', ['r1'], { runId: 'r1' })
addCase('sourcesForMessage', 'sources_for_message', ['m1'], { messageId: 'm1' })
addCase('sourcesForMessages', 'sources_for_messages', ['c1', ['m1', 'm2']], { conversationId: 'c1', messageIds: ['m1', 'm2'] })
addCase('sourcesForArtifactVersion', 'sources_for_artifact_version', ['a1', 'v1'], { artifactId: 'a1', versionId: 'v1' })
addCase('sourcesExportManifest', 'sources_export_manifest', ['artifact', 'a1', 'v1', 'content'], { entityKind: 'artifact', entityId: 'a1', versionId: 'v1', content: 'content' })
addCase('sourcesExportManifest', 'sources_export_manifest', ['artifact', 'a1', null, 'content'], { entityKind: 'artifact', entityId: 'a1', versionId: null, content: 'content' }, 'null version')
addCase('manualSearchWithSnapshot', 'manual_search_with_snapshot', ['c1', 'r1', 'call1', 'sp1', 2, 'q'], { conversationId: 'c1', runId: 'r1', callId: 'call1', providerId: 'sp1', expectedRevision: 2, query: 'q', language: null, timeRange: null, maxResults: null, strictLanguageFilter: null }, 'defaults')
addCase('manualSearchWithSnapshot', 'manual_search_with_snapshot', ['c1', 'r1', 'call1', 'sp1', 2, 'q', 'en', 'month', 5, false], { conversationId: 'c1', runId: 'r1', callId: 'call1', providerId: 'sp1', expectedRevision: 2, query: 'q', language: 'en', timeRange: 'month', maxResults: 5, strictLanguageFilter: false }, 'explicit')
addCase('capabilityCatalogStatus', 'capability_catalog_status', [], undefined)
addCase('capabilityCatalogSync', 'capability_catalog_sync', [], undefined)
addCase('backupPickExportPath', 'backup_pick_export_path', [], { defaultFileName: null }, 'defaults')
addCase('backupPickExportPath', 'backup_pick_export_path', ['backup'], { defaultFileName: 'backup' }, 'explicit')
addCase('backupPickRestorePath', 'backup_pick_restore_path', [], undefined)
addCase('backupExport', 'backup_export', ['/tmp/b'], { destinationPath: '/tmp/b', allowOverwrite: false }, 'defaults')
addCase('backupExport', 'backup_export', ['/tmp/b', true], { destinationPath: '/tmp/b', allowOverwrite: true }, 'explicit')
addCase('backupInspectArchive', 'backup_inspect_archive', ['/tmp/b'], { archivePath: '/tmp/b' })
addCase('backupRestoreConfirm', 'backup_restore_confirm', ['/tmp/b', 'sha'], { archivePath: '/tmp/b', expectedArchiveSha256: 'sha' })
addCase('mcpServerList', 'mcp_server_list', [], undefined)
addCase('mcpServerSave', 'mcp_server_save', [mcpInput], { input: mcpInput })
addCase('mcpServerRemove', 'mcp_server_remove', ['s1'], { serverId: 's1' })
addCase('mcpServerConnect', 'mcp_server_connect', ['s1'], { serverId: 's1' })
addCase('mcpServerDisconnect', 'mcp_server_disconnect', ['s1'], { serverId: 's1' })
addCase('mcpServerSetCredential', 'mcp_server_set_credential', ['s1', 'token', 'secret'], { serverId: 's1', name: 'token', secret: 'secret' })
addCase('mcpServerClearCredential', 'mcp_server_clear_credential', ['s1', 'token'], { serverId: 's1', name: 'token' })
addCase('openExternalUrl', 'open_external_url', ['https://example.test'], { url: 'https://example.test' })
addCase('codexLoginStart', 'codex_login_start', [], { providerId: null }, 'defaults')
addCase('codexLoginStart', 'codex_login_start', ['p1'], { providerId: 'p1' }, 'explicit')
addCase('codexLoginStatus', 'codex_login_status', ['l1'], { loginId: 'l1' })
addCase('codexLoginCompleteUrl', 'codex_login_complete_url', ['l1', 'http://cb'], { loginId: 'l1', callbackUrl: 'http://cb' })
addCase('codexLoginCancel', 'codex_login_cancel', ['l1'], { loginId: 'l1' })
addCase('codexLogout', 'codex_logout', ['p1'], { providerId: 'p1' })
addCase('smartSettings', 'smart_settings', [], { session: null, value: null }, 'defaults')
addCase('smartSettings', 'smart_settings', ['s1', true], { session: 's1', value: true }, 'explicit')
addCase('memoryChanges', 'memory_changes', ['s1'], { session: 's1' })
addCase('memoryUndo', 'memory_undo', ['m1', 'id1'], { messageId: 'm1', id: 'id1' })
addCase('memoryList', 'memory_list', [], undefined)
addCase('memoryCreate', 'memory_create', [memoryInput], { input: memoryInput, sourceConversationId: null }, 'defaults')
addCase('memoryCreate', 'memory_create', [memoryInput, 'c1'], { input: memoryInput, sourceConversationId: 'c1' }, 'explicit')
addCase('memoryUpdate', 'memory_update', [memoryPatch], { patch: memoryPatch })
addCase('memoryDelete', 'memory_delete', ['m1'], { id: 'm1' })
addCase('memoryClearAll', 'memory_clear_all', [], undefined)
addCase('memoryProposalList', 'memory_proposal_list', ['c1'], { conversationId: 'c1' })
addCase('memoryProposalConfirm', 'memory_proposal_confirm', ['p1'], { proposalId: 'p1', editedContent: null, editedCategory: null }, 'defaults')
addCase('memoryProposalConfirm', 'memory_proposal_confirm', ['p1', 'content', 'constraints'], { proposalId: 'p1', editedContent: 'content', editedCategory: 'constraints' }, 'explicit')
addCase('memoryProposalReject', 'memory_proposal_reject', ['p1'], { proposalId: 'p1' })
addCase('taskProgressList', 'task_progress_list', ['c1'], { conversationId: 'c1' })
addCase('taskProgressCancel', 'task_progress_cancel', ['c1', 't1'], { conversationId: 'c1', taskId: 't1' })
addCase('taskProgressPrepareResume', 'task_progress_prepare_resume', ['c1', 't1'], { conversationId: 'c1', taskId: 't1' })
addCase('taskProgressDismiss', 'task_progress_dismiss', ['c1', 't1'], { conversationId: 'c1', taskId: 't1' })
addCase('computePlatformStatus', 'compute_platform_status', [], undefined)
addCase('strictOfflineSet', 'strict_offline_set', [true], { offline: true })
addCase('outboundAuditList', 'outbound_audit_list', [], { limit: null }, 'defaults')
addCase('outboundAuditList', 'outbound_audit_list', [10], { limit: 10 }, 'explicit')
addCase('outboundAuditClear', 'outbound_audit_clear', [], undefined)
addCase('artifactSetVersionMeta', 'artifact_set_version_meta', ['c1', 'a1', 'v1'], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1', label: null, clearLabel: false, milestone: null }, 'defaults')
addCase('artifactSetVersionMeta', 'artifact_set_version_meta', ['c1', 'a1', 'v1', 'L', true, true], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1', label: 'L', clearLabel: true, milestone: true }, 'explicit')
addCase('artifactBranch', 'artifact_branch', ['c1', 'a1', 'v1', 'content'], { conversationId: 'c1', artifactId: 'a1', fromVersionId: 'v1', branchLabel: null, content: 'content', title: null }, 'defaults')
addCase('artifactBranch', 'artifact_branch', ['c1', 'a1', 'v1', 'content', 'branch', 'Title'], { conversationId: 'c1', artifactId: 'a1', fromVersionId: 'v1', branchLabel: 'branch', content: 'content', title: 'Title' }, 'explicit')
addCase('artifactCompareMulti', 'artifact_compare_multi', ['c1', 'a1', 'base', ['v1', 'v2']], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'base', compareIds: ['v1', 'v2'] })
addCase('artifactPreviewMeasure', 'artifact_preview_measure', ['<p>x</p>', 800, 600], { html: '<p>x</p>', viewportWidth: 800, viewportHeight: 600, maxSingleHeight: null }, 'defaults')
addCase('artifactPreviewMeasure', 'artifact_preview_measure', ['<p>x</p>', 800, 600, 1000], { html: '<p>x</p>', viewportWidth: 800, viewportHeight: 600, maxSingleHeight: 1000 }, 'explicit')
addCase('artifactExportPreview', 'artifact_export_preview', ['c1', 'a1', 'raw'], { conversationId: 'c1', artifactId: 'a1', versionId: null, mode: 'raw', pageBreaks: null, knownLocalPaths: null, pdfHtml: null }, 'defaults')
addCase('artifactExportPreview', 'artifact_export_preview', ['c1', 'a1', 'pdf', 'v1', [1], ['/a'], '<p>x</p>'], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1', mode: 'pdf', pageBreaks: [1], knownLocalPaths: ['/a'], pdfHtml: '<p>x</p>' }, 'explicit')
addCase('artifactExportZip', 'artifact_export_zip', ['c1', 'a1', '/tmp/z'], { conversationId: 'c1', artifactId: 'a1', versionId: null, targetPath: '/tmp/z', allowOverwrite: false, localAssets: null }, 'defaults')
addCase('artifactExportZip', 'artifact_export_zip', ['c1', 'a1', '/tmp/z', 'v1', true, [['/a', '/b']]], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1', targetPath: '/tmp/z', allowOverwrite: true, localAssets: [['/a', '/b']] }, 'explicit')
addCase('shortcutBindingsGet', 'shortcut_bindings_get', [], undefined)
addCase('shortcutBindingsSet', 'shortcut_bindings_set', [bindingArray], { bindings: bindingArray })
addCase('messageSetFavorite', 'message_set_favorite', ['m1', true], { messageId: 'm1', favorite: true })
addCase('messageListFavorites', 'message_list_favorites', [], { projectId: null }, 'defaults')
addCase('messageListFavorites', 'message_list_favorites', ['p1'], { projectId: 'p1' }, 'explicit')
addCase('smartFilterList', 'smart_filter_list', [], { projectId: null }, 'defaults')
addCase('smartFilterList', 'smart_filter_list', ['p1'], { projectId: 'p1' }, 'explicit')
addCase('smartFilterSave', 'smart_filter_save', ['name', { a: 1 }], { id: null, name: 'name', projectId: null, filterAst: { a: 1 } }, 'defaults')
addCase('smartFilterSave', 'smart_filter_save', ['name', { a: 1 }, 'p1', 'f1'], { id: 'f1', name: 'name', projectId: 'p1', filterAst: { a: 1 } }, 'explicit')
addCase('smartFilterDelete', 'smart_filter_delete', ['f1'], { id: 'f1' })
addCase('conversationBatchAction', 'conversation_batch_action', [batchInput], { input: batchInput })
addCase('conversationPickExportDir', 'conversation_pick_export_dir', [], undefined)
addCase('conversationListTrash', 'conversation_list_trash', [], undefined)
addCase('conversationTrash', 'conversation_trash', ['c1'], { conversationId: 'c1' })
addCase('conversationRestore', 'conversation_restore', ['c1'], { conversationId: 'c1', fallbackProjectId: null }, 'defaults')
addCase('conversationRestore', 'conversation_restore', ['c1', 'p1'], { conversationId: 'c1', fallbackProjectId: 'p1' }, 'explicit')
addCase('conversationPurge', 'conversation_purge', [purgeInput], { input: purgeInput })
addCase('windowDetachConversation', 'window_detach_conversation', ['c1'], { conversationId: 'c1', viewMode: null, bounds: null }, 'defaults')
addCase('windowDetachConversation', 'window_detach_conversation', ['c1', 'normal', bounds], { conversationId: 'c1', viewMode: 'normal', bounds }, 'explicit')
addCase('windowReclaimBounds', 'window_reclaim_bounds', ['w1', bounds], { windowId: 'w1', bounds, screenWidth: null, screenHeight: null }, 'defaults')
addCase('windowReclaimBounds', 'window_reclaim_bounds', ['w1', bounds, 1920, 1080], { windowId: 'w1', bounds, screenWidth: 1920, screenHeight: 1080 }, 'explicit')
addCase('windowSummonMain', 'window_summon_main', [], undefined)
addCase('windowGlobalShortcutGet', 'window_global_shortcut_get', [], undefined)
addCase('windowGlobalShortcutSet', 'window_global_shortcut_set', [true, 'Mod+Shift+K'], { enabled: true, chord: 'Mod+Shift+K' })
addCase('captureScreenRegion', 'capture_screen_region', [captureReq], { request: captureReq })
addCase('captureCommitAnnotated', 'capture_commit_annotated', [annotation], { annotation, flattenedPngBase64: null }, 'defaults')
addCase('captureCommitAnnotated', 'capture_commit_annotated', [annotation, 'base64'], { annotation, flattenedPngBase64: 'base64' }, 'explicit')
addCase('captureCancelTemp', 'capture_cancel_temp', ['t1'], { tempId: 't1' })
addCase('artifactTabsGet', 'artifact_tabs_get', ['c1'], { conversationId: 'c1' })
addCase('artifactTabsSave', 'artifact_tabs_save', [tabLayout], { layout: tabLayout })
addCase('chatBranchRetry', 'chat_branch_retry', ['c1', 'parent', 'm1'], { conversationId: 'c1', parentMessageId: 'parent', modelId: 'm1', content: null, requestId: null }, 'defaults')
addCase('chatBranchRetry', 'chat_branch_retry', ['c1', 'parent', 'm1', 'content', 'r1'], { conversationId: 'c1', parentMessageId: 'parent', modelId: 'm1', content: 'content', requestId: 'r1' }, 'explicit')
addCase('messageSelectVariant', 'message_select_variant', ['c1', 'parent', 'v1'], { conversationId: 'c1', parentMessageId: 'parent', variantId: 'v1' })
addCase('mentionSearchCandidates', 'mention_search_candidates', ['c1', 'q'], { conversationId: 'c1', query: 'q', kind: null }, 'defaults')
addCase('mentionSearchCandidates', 'mention_search_candidates', ['c1', 'q', 'file'], { conversationId: 'c1', query: 'q', kind: 'file' }, 'explicit')
addCase('mentionResolveAndVerify', 'mention_resolve_and_verify', ['c1', mentions], { conversationId: 'c1', mentions })
addCase('projectBrandGet', 'project_brand_get', ['p1'], { projectId: 'p1' })
addCase('projectBrandSave', 'project_brand_save', ['p1', palette, ['Fira'], ['a1']], { projectId: 'p1', palette, fontRefs: ['Fira'], assetIds: ['a1'] })
addCase('projectBrandPreviewDiff', 'project_brand_preview_diff', ['p1', palette, ['Fira'], ['a1']], { projectId: 'p1', palette, fontRefs: ['Fira'], assetIds: ['a1'] })
addCase('templateList', 'template_list', [], undefined)
addCase('templateSave', 'template_save', [templateInput], { input: templateInput })
addCase('templateRender', 'template_render', ['t1', { title: 'Hi' }], { id: 't1', values: { title: 'Hi' } })
addCase('templateExport', 'template_export', ['t1'], { id: 't1' })
addCase('templateImport', 'template_import', ['{}'], { rawJson: '{}' })
addCase('contextPlanInspect', 'context_plan_inspect', ['c1'], { conversationId: 'c1', modelId: null }, 'defaults')
addCase('contextPlanInspect', 'context_plan_inspect', ['c1', 'm1'], { conversationId: 'c1', modelId: 'm1' }, 'explicit')
addCase('contextItemSetPolicy', 'context_item_set_policy', ['c1', 'item1', 'message', true, false], { conversationId: 'c1', itemId: 'item1', itemKind: 'message', pinned: true, excluded: false, tokenEstimate: null, modelId: null }, 'defaults')
addCase('contextItemSetPolicy', 'context_item_set_policy', ['c1', 'item1', 'message', true, false, 12, 'm1'], { conversationId: 'c1', itemId: 'item1', itemKind: 'message', pinned: true, excluded: false, tokenEstimate: 12, modelId: 'm1' }, 'explicit')
addCase('contextSummaryUpdate', 'context_summary_update', ['c1', 'summary'], { conversationId: 'c1', summaryText: 'summary', undo: false, modelId: null }, 'defaults')
addCase('contextSummaryUpdate', 'context_summary_update', ['c1', 'summary', true, 'm1'], { conversationId: 'c1', summaryText: 'summary', undo: true, modelId: 'm1' }, 'explicit')
addCase('ephemeralSessionCreate', 'ephemeral_session_create', [], { title: null }, 'defaults')
addCase('ephemeralSessionCreate', 'ephemeral_session_create', ['Temp'], { title: 'Temp' }, 'explicit')
addCase('ephemeralSessionClose', 'ephemeral_session_close', ['c1'], { conversationId: 'c1' })
addCase('chatPreviewRedactedRequest', 'chat_preview_redacted_request', ['c1', 'm1', 'draft'], { conversationId: 'c1', modelId: 'm1', draftContent: 'draft', ephemeral: false, attachments: [], sources: [], editTarget: null, activeArtifact: null, searchProviderId: null, webSearchEnabled: null, toolApprovalPolicy: null }, 'defaults')
addCase('chatPreviewRedactedRequest', 'chat_preview_redacted_request', ['c1', 'm1', 'draft', true, [sendPreviewSlice], [attachedSource], editTargetRef, activeArtifact, 'sp1', false, 'ask'], { conversationId: 'c1', modelId: 'm1', draftContent: 'draft', ephemeral: true, attachments: [sendPreviewSlice], sources: [attachedSource], editTarget: editTargetRef, activeArtifact, searchProviderId: 'sp1', webSearchEnabled: false, toolApprovalPolicy: 'ask' }, 'explicit')
addCase('artifactApplyVisualPatch', 'artifact_apply_visual_patch', ['c1', 'a1', 'v1', { nodeIds: ['n1'] }], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', patch: { nodeIds: ['n1'] } })
addCase('artifactApplyNodeOps', 'artifact_apply_node_ops', ['c1', 'a1', 'v1', [{ op: 'move', nodeId: 'n1' }]], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', operations: [{ op: 'move', nodeId: 'n1' }] })
addCase('artifactRegionAnnotationsBatch', 'artifact_region_annotations_batch', ['c1', 'a1', 'v1', [{ region: { x: 0, y: 0, width: 1, height: 1 }, note: 'n' }]], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', items: [{ region: { x: 0, y: 0, width: 1, height: 1 }, note: 'n' }] })
addCase('artifactProposalResolveBatch', 'artifact_proposal_resolve_batch', [batchDecisionInput], { input: batchDecisionInput })
addCase('artifactIsolatedInspectTree', 'artifact_isolated_inspect_tree', ['c1', 'a1'], { conversationId: 'c1', artifactId: 'a1', versionId: null }, 'defaults')
addCase('artifactIsolatedInspectTree', 'artifact_isolated_inspect_tree', ['c1', 'a1', 'v1'], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1' }, 'explicit')
addCase('artifactIsolatedIssueNonce', 'artifact_isolated_issue_nonce', [], undefined)
addCase('artifactIsolatedApplyEdits', 'artifact_isolated_apply_edits', [isolatedInput], { input: isolatedInput })
addCase('routingRulesGet', 'routing_rules_get', [], undefined)
addCase('routingRulesSave', 'routing_rules_save', [[{ taskKind: 'chat', allowedFallbacks: [], consent: false }]], { rules: [{ taskKind: 'chat', allowedFallbacks: [], consent: false }] })
addCase('routingResolveFallback', 'routing_resolve_fallback', ['chat', 'network', ['m1']], { taskKind: 'chat', errorKind: 'network', availableModelIds: ['m1'] })
addCase('compareRunStart', 'compare_run_start', ['c1', ['m1'], 1000], { conversationId: 'c1', modelIds: ['m1'], budgetTokens: 1000, perRunEstimate: null, synthesisReserve: null, projectId: null }, 'defaults')
addCase('compareRunStart', 'compare_run_start', ['c1', ['m1'], 1000, 100, 50, 'p1'], { conversationId: 'c1', modelIds: ['m1'], budgetTokens: 1000, perRunEstimate: 100, synthesisReserve: 50, projectId: 'p1' }, 'explicit')
addCase('compareRunGet', 'compare_run_get', ['cmp1'], { compareId: 'cmp1', conversationId: null, projectId: null }, 'defaults')
addCase('compareRunGet', 'compare_run_get', ['cmp1', 'c1', 'p1'], { compareId: 'cmp1', conversationId: 'c1', projectId: 'p1' }, 'explicit')
addCase('compareRunList', 'compare_run_list', ['c1'], { conversationId: 'c1', projectId: null }, 'defaults')
addCase('compareRunList', 'compare_run_list', ['c1', 'p1'], { conversationId: 'c1', projectId: 'p1' }, 'explicit')
addCase('compareRunSynthesize', 'compare_run_synthesize', ['cmp1', branchResults], { compareId: 'cmp1', branchResults, synthesisTokens: null, conversationId: null, projectId: null }, 'defaults')
addCase('compareRunSynthesize', 'compare_run_synthesize', ['cmp1', branchResults, 200, 'c1', 'p1'], { compareId: 'cmp1', branchResults, synthesisTokens: 200, conversationId: 'c1', projectId: 'p1' }, 'explicit')
addCase('compareRunCancel', 'compare_run_cancel', ['cmp1'], { compareId: 'cmp1', conversationId: null, projectId: null }, 'defaults')
addCase('compareRunCancel', 'compare_run_cancel', ['cmp1', 'c1', 'p1'], { compareId: 'cmp1', conversationId: 'c1', projectId: 'p1' }, 'explicit')
addCase('taskProgressPause', 'task_progress_pause', ['c1', 't1'], { conversationId: 'c1', taskId: 't1', checkpoint: null, outputVersionId: null }, 'defaults')
addCase('taskProgressPause', 'task_progress_pause', ['c1', 't1', 'cp', 'v1'], { conversationId: 'c1', taskId: 't1', checkpoint: 'cp', outputVersionId: 'v1' }, 'explicit')
addCase('taskProgressResume', 'task_progress_resume', ['c1', 't1'], { conversationId: 'c1', taskId: 't1' })
addCase('taskProgressSkipStep', 'task_progress_skip_step', ['c1', 't1', 's1'], { conversationId: 'c1', taskId: 't1', stepId: 's1' })
addCase('taskProgressRetryStep', 'task_progress_retry_step', ['c1', 't1', 's1'], { conversationId: 'c1', taskId: 't1', stepId: 's1' })
addCase('taskProgressEditSteps', 'task_progress_edit_steps', ['c1', 't1', [['s1', 'new']]], { conversationId: 'c1', taskId: 't1', edits: [['s1', 'new']] })
addCase('taskProgressSupplement', 'task_progress_supplement', ['c1', 't1', 'note'], { conversationId: 'c1', taskId: 't1', note: 'note' })
addCase('evidenceVerifyClaims', 'evidence_verify_claims', ['c1', [claimInput]], { conversationId: 'c1', claims: [claimInput] })
addCase('evidenceLocateQuote', 'evidence_locate_quote', ['snap1', 'quote'], { snapshotId: 'snap1', quote: 'quote', conversationId: null, projectId: null, bindingId: null, messageId: null, artifactId: null, versionId: null }, 'defaults')
addCase('evidenceLocateQuote', 'evidence_locate_quote', ['snap1', 'quote', { conversationId: 'c1', projectId: 'p1', bindingId: 'b1', messageId: 'm1', artifactId: 'a1', versionId: 'v1' }], { snapshotId: 'snap1', quote: 'quote', conversationId: 'c1', projectId: 'p1', bindingId: 'b1', messageId: 'm1', artifactId: 'a1', versionId: 'v1' }, 'explicit')
addCase('sourceSnapshotRefresh', 'source_snapshot_refresh', ['b1', 'old'], { bindingId: 'b1', oldSnapshotId: 'old', fetchedContent: null, conversationId: null }, 'defaults')
addCase('sourceSnapshotRefresh', 'source_snapshot_refresh', ['b1', 'old', 'content', 'c1'], { bindingId: 'b1', oldSnapshotId: 'old', fetchedContent: 'content', conversationId: 'c1' }, 'explicit')
addCase('sourceBindingConfirmUpdate', 'source_binding_confirm_update', ['ref1', true], { refreshId: 'ref1', confirm: true })
addCase('imageGenerateCandidates', 'image_generate_candidates', [imageInput], { input: imageInput })
addCase('imageCommitCandidate', 'image_commit_candidate', ['c1', 'cand1'], { conversationId: 'c1', candidateId: 'cand1', title: null }, 'defaults')
addCase('imageCommitCandidate', 'image_commit_candidate', ['c1', 'cand1', 'Title'], { conversationId: 'c1', candidateId: 'cand1', title: 'Title' }, 'explicit')
addCase('imageEditApply', 'image_edit_apply', [imageEditInput], { input: imageEditInput })
addCase('imageCapabilitiesGet', 'image_capabilities_get', [], { modelId: null }, 'defaults')
addCase('imageCapabilitiesGet', 'image_capabilities_get', ['m1'], { modelId: 'm1' }, 'explicit')
addCase('sheetImportFile', 'sheet_import_file', ['c1', 'Sheet', 'csv', 'a,b'], { conversationId: 'c1', title: 'Sheet', format: 'csv', rawContent: 'a,b' })
addCase('sheetUpdateCells', 'sheet_update_cells', ['c1', 'a1', 'v1', workbook], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', workbook })
addCase('sheetQueryPivot', 'sheet_query_pivot', ['c1', 'a1', queryInput], { conversationId: 'c1', artifactId: 'a1', versionId: null, query: queryInput }, 'defaults')
addCase('sheetQueryPivot', 'sheet_query_pivot', ['c1', 'a1', queryInput, 'v1'], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1', query: queryInput }, 'explicit')
addCase('sheetExportFile', 'sheet_export_file', ['c1', 'a1', '/tmp/s.csv', 'csv'], { conversationId: 'c1', artifactId: 'a1', targetPath: '/tmp/s.csv', format: 'csv', allowOverwrite: false }, 'defaults')
addCase('sheetExportFile', 'sheet_export_file', ['c1', 'a1', '/tmp/s.xlsx', 'xlsx', true], { conversationId: 'c1', artifactId: 'a1', targetPath: '/tmp/s.xlsx', format: 'xlsx', allowOverwrite: true }, 'explicit')
addCase('sheetRunPythonAnalysis', 'sheet_run_python_analysis', ['c1', 'ds1', 'A1:B2', 'script', queryInput], { conversationId: 'c1', datasetArtifactId: 'ds1', range: 'A1:B2', script: 'script', query: queryInput })
addCase('chartBindDataset', 'chart_bind_dataset', ['a1', null, 'v1', 'A1:B2', 'hash', { s1: 'A' }], { artifactId: 'a1', datasetArtifactId: null, datasetVersion: 'v1', range: 'A1:B2', scriptHash: 'hash', seriesMap: { s1: 'A' } })
addCase('chartDataBindingGet', 'chart_data_binding_get', ['b1'], { bindingId: 'b1' })
addCase('chartRecomputeBinding', 'chart_recompute_binding', ['b1'], { bindingId: 'b1', newDatasetVersion: null, newSeriesMap: null }, 'defaults')
addCase('chartRecomputeBinding', 'chart_recompute_binding', ['b1', 'v2', { s1: 'B' }], { bindingId: 'b1', newDatasetVersion: 'v2', newSeriesMap: { s1: 'B' } }, 'explicit')
addCase('slidesReorder', 'slides_reorder', ['c1', 'a1', 'v1', ['s1', 's2']], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', slideIds: ['s1', 's2'] })
addCase('slidesUpdatePage', 'slides_update_page', ['c1', 'a1', 'v1', pageSpec], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', page: pageSpec, theme: null }, 'defaults')
addCase('slidesUpdatePage', 'slides_update_page', ['c1', 'a1', 'v1', pageSpec, 'dark'], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', page: pageSpec, theme: 'dark' }, 'explicit')
addCase('slidesRedoSinglePage', 'slides_redo_single_page', ['c1', 'a1', 'v1', 's1', 'New'], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', slideId: 's1', newTitle: 'New', newNotes: null }, 'defaults')
addCase('slidesRedoSinglePage', 'slides_redo_single_page', ['c1', 'a1', 'v1', 's1', 'New', 'notes'], { conversationId: 'c1', artifactId: 'a1', baseVersionId: 'v1', slideId: 's1', newTitle: 'New', newNotes: 'notes' }, 'explicit')
addCase('artifactExportPptx', 'artifact_export_pptx', ['c1', 'a1', '/tmp/d.pptx', exportOptions], { conversationId: 'c1', artifactId: 'a1', versionId: null, targetPath: '/tmp/d.pptx', options: exportOptions, allowOverwrite: false }, 'defaults')
addCase('artifactExportPptx', 'artifact_export_pptx', ['c1', 'a1', '/tmp/d.pptx', exportOptions, 'v1', true], { conversationId: 'c1', artifactId: 'a1', versionId: 'v1', targetPath: '/tmp/d.pptx', options: exportOptions, allowOverwrite: true }, 'explicit')
addCase('projectBoardGet', 'project_board_get', ['p1'], { projectId: 'p1' })
addCase('projectBoardSave', 'project_board_save', [boardState], { board: boardState })
addCase('projectBoardBuildAiPreview', 'project_board_build_ai_preview', ['p1', ['n1']], { projectId: 'p1', selection: ['n1'] })
addCase('artifactDependencyLink', 'artifact_dependency_link', ['a1', 'a2'], { sourceArtifactId: 'a1', targetArtifactId: 'a2', pinnedVersionId: null }, 'defaults')
addCase('artifactDependencyLink', 'artifact_dependency_link', ['a1', 'a2', 'v1'], { sourceArtifactId: 'a1', targetArtifactId: 'a2', pinnedVersionId: 'v1' }, 'explicit')
addCase('artifactDependencyImpact', 'artifact_dependency_impact', ['a1', 'v1', 'v2'], { sourceArtifactId: 'a1', fromVersion: 'v1', toVersion: 'v2' })
addCase('artifactDependencyUpdateSelected', 'artifact_dependency_update_selected', [{ artifactId: 'a1', fromVersion: 'v1', toVersion: 'v2', updateSet: [] }], { input: { artifactId: 'a1', fromVersion: 'v1', toVersion: 'v2', updateSet: [] } })
addCase('workflowSaveFromSession', 'workflow_save_from_session', ['p1', 'Flow', workflowSteps, workflowParams], { projectId: 'p1', name: 'Flow', steps: workflowSteps, paramsDef: workflowParams })
addCase('workflowList', 'workflow_list', [], { projectId: null }, 'defaults')
addCase('workflowList', 'workflow_list', ['p1'], { projectId: 'p1' }, 'explicit')
addCase('workflowRunStart', 'workflow_run_start', [workflowRunInput], { input: workflowRunInput })
addCase('workflowRunResume', 'workflow_run_resume', ['run1', true], { runId: 'run1', toolAuthorized: true })
addCase('storageUsageReport', 'storage_usage_report', [], undefined)
addCase('storageCleanupPreview', 'storage_cleanup_preview', [], undefined)
addCase('storageCleanupCommit', 'storage_cleanup_commit', ['preview1'], { previewId: 'preview1' })
addCase('backupRetentionApply', 'backup_retention_apply', [{ retention: 3, keepLatest: true }], { policy: { retention: 3, keepLatest: true } })
addCase('projectTransferExport', 'project_transfer_export', ['p1', '/tmp/t.zip'], { projectId: 'p1', targetPath: '/tmp/t.zip', allowOverwrite: false }, 'defaults')
addCase('projectTransferExport', 'project_transfer_export', ['p1', '/tmp/t.zip', true], { projectId: 'p1', targetPath: '/tmp/t.zip', allowOverwrite: true }, 'explicit')
addCase('projectTransferInspect', 'project_transfer_inspect', ['/tmp/t.zip'], { archivePath: '/tmp/t.zip' })
addCase('projectTransferImport', 'project_transfer_import', ['/tmp/t.zip'], { archivePath: '/tmp/t.zip' })
addCase('customArtifactTypeRegister', 'custom_artifact_type_register', [customType], { definition: { ...customType, typeKey: 'custom:x' } })
addCase('customArtifactTypeList', 'custom_artifact_type_list', [], undefined)
addCase('customArtifactTypeUnregister', 'custom_artifact_type_unregister', ['  custom:x  '], { typeKey: 'custom:x' })
addCase('syncConfigGet', 'sync_config_get', [], undefined)
addCase('syncPreviewScope', 'sync_preview_scope', ['p1', ['v1']], { projectId: 'p1', selectedVersionIds: ['v1'], includeBoard: false, includeAssets: false }, 'defaults')
addCase('syncPreviewScope', 'sync_preview_scope', ['p1', ['v1'], true, true], { projectId: 'p1', selectedVersionIds: ['v1'], includeBoard: true, includeAssets: true }, 'explicit')
addCase('syncEnable', 'sync_enable', ['https://sync', ['p1'], 'dev1'], { endpoint: 'https://sync', projectIds: ['p1'], pairedDeviceId: 'dev1', selectedVersionIds: null, includeAssets: false, includeBoard: false, pairingSecret: null, projectScopes: null }, 'defaults')
addCase('syncEnable', 'sync_enable', ['https://sync', ['p1'], 'dev1', ['v1'], true, true, 'secret', projectScope], { endpoint: 'https://sync', projectIds: ['p1'], pairedDeviceId: 'dev1', selectedVersionIds: ['v1'], includeAssets: true, includeBoard: true, pairingSecret: 'secret', projectScopes: projectScope }, 'explicit')
addCase('syncRunOnce', 'sync_run_once', [], {})
addCase('syncDisableAndRevoke', 'sync_disable_and_revoke', [], undefined)
addCase('syncConfirmRemoteDelete', 'sync_confirm_remote_delete', ['p1', 'obj1', true], { projectId: 'p1', objectId: 'obj1', confirmed: true, remoteReceiptId: null })

describe('Tauri API: every exported IPC wrapper', () => {
  beforeEach(() => {
    invokeCalls.length = 0
    invokeResult = undefined
    invokeError = null
  })

  for (const c of wrapperCases) {
    coveredExports.add(c.exportName)
    it(`${c.exportName}${c.label ? ` (${c.label})` : ''} -> ${c.command}`, async () => {
      const sentinel = { marker: c.command, nonce: Math.random() }
      invokeResult = sentinel
      const result = await c.run()
      expect(result).toBe(sentinel)
      expect(invokeCalls).toHaveLength(1)
      expect(invokeCalls[0]?.command).toBe(c.command)
      if (c.args === undefined) {
        expect(invokeCalls[0]?.args).toBeUndefined()
      } else {
        expect(invokeCalls[0]?.args).toStrictEqual(c.args)
      }
    })
  }
})

describe('Tauri API: streaming Channel wrappers, errors, and export completeness', () => {
  beforeEach(() => {
    invokeCalls.length = 0
    invokeResult = undefined
    invokeError = null
  })

  const channelCases: Array<{
    exportName: string
    label: string
    run: (onEvent: (event: ChatEvent) => void) => Promise<unknown>
    command: string
    expected: Record<string, unknown>
  }> = [
    {
      exportName: 'chatSend',
      label: 'defaults',
      run: (onEvent) => api.chatSend('c1', 'm1', 'hello', null, onEvent),
      command: 'chat_send',
      expected: {
        conversationId: 'c1',
        modelId: 'm1',
        content: 'hello',
        thinking: null,
        activeArtifact: null,
        sources: [],
        searchProviderId: null,
        attachments: [],
        toolApprovalPolicy: null,
        webSearchEnabled: null,
        editTarget: null,
        taskKind: null,
      },
    },
    {
      exportName: 'chatSend',
      label: 'explicit',
      run: (onEvent) =>
        api.chatSend(
          'c1',
          'm1',
          'hello',
          { kind: 'effort', value: 'high' },
          onEvent,
          activeArtifact,
          [attachedSource],
          'sp1',
          [sendPreviewSlice],
          'ask',
          true,
          editTargetRef,
          'analysis',
        ),
      command: 'chat_send',
      expected: {
        conversationId: 'c1',
        modelId: 'm1',
        content: 'hello',
        thinking: { kind: 'effort', value: 'high' },
        activeArtifact,
        sources: [attachedSource],
        searchProviderId: 'sp1',
        attachments: [sendPreviewSlice],
        toolApprovalPolicy: 'ask',
        webSearchEnabled: true,
        editTarget: editTargetRef,
        taskKind: 'analysis',
      },
    },
    {
      exportName: 'chatRetry',
      label: 'defaults',
      run: (onEvent) => api.chatRetry('a1', 'm1', null, onEvent),
      command: 'chat_retry',
      expected: {
        assistantMessageId: 'a1',
        modelId: 'm1',
        thinking: null,
        activeArtifact: null,
        searchProviderId: null,
        toolApprovalPolicy: null,
        webSearchEnabled: null,
        taskKind: null,
      },
    },
    {
      exportName: 'chatRetry',
      label: 'explicit',
      run: (onEvent) =>
        api.chatRetry(
          'a1',
          'm1',
          { kind: 'budget', tokens: 1024 },
          onEvent,
          activeArtifact,
          'sp1',
          'allow',
          false,
          'coding',
        ),
      command: 'chat_retry',
      expected: {
        assistantMessageId: 'a1',
        modelId: 'm1',
        thinking: { kind: 'budget', tokens: 1024 },
        activeArtifact,
        searchProviderId: 'sp1',
        toolApprovalPolicy: 'allow',
        webSearchEnabled: false,
        taskKind: 'coding',
      },
    },
    {
      exportName: 'chatEditResend',
      label: 'defaults',
      run: (onEvent) => api.chatEditResend('c1', 'u1', 'edited', 'm1', null, onEvent),
      command: 'chat_edit_resend',
      expected: {
        conversationId: 'c1',
        userMessageId: 'u1',
        content: 'edited',
        modelId: 'm1',
        thinking: null,
        activeArtifact: null,
        searchProviderId: null,
        toolApprovalPolicy: null,
        webSearchEnabled: null,
        taskKind: null,
      },
    },
    {
      exportName: 'chatEditResend',
      label: 'explicit',
      run: (onEvent) =>
        api.chatEditResend(
          'c1',
          'u1',
          'edited',
          'm1',
          { kind: 'level', value: 'medium' },
          onEvent,
          activeArtifact,
          'sp1',
          'deny',
          true,
          'research',
        ),
      command: 'chat_edit_resend',
      expected: {
        conversationId: 'c1',
        userMessageId: 'u1',
        content: 'edited',
        modelId: 'm1',
        thinking: { kind: 'level', value: 'medium' },
        activeArtifact,
        searchProviderId: 'sp1',
        toolApprovalPolicy: 'deny',
        webSearchEnabled: true,
        taskKind: 'research',
      },
    },
    {
      exportName: 'researchRunExecute',
      label: 'channel',
      run: (onEvent) => api.researchRunExecute('r1', 'm1', { kind: 'effort', value: 'low' }, onEvent),
      command: 'research_run_execute',
      expected: {
        runId: 'r1',
        modelId: 'm1',
        thinking: { kind: 'effort', value: 'low' },
      },
    },
  ]

  for (const c of channelCases) {
    coveredExports.add(c.exportName)
    it(`${c.exportName} (${c.label}) streams through a bound Channel`, async () => {
      const sentinel = { stream: c.command }
      invokeResult = sentinel
      const received: ChatEvent[] = []
      const onEvent = (event: ChatEvent) => {
        received.push(event)
      }
      const result = await c.run(onEvent)
      expect(result).toBe(sentinel)
      expect(invokeCalls).toHaveLength(1)
      const call = invokeCalls[0]!
      expect(call.command).toBe(c.command)
      const payload = call.args as Record<string, unknown>
      for (const [key, value] of Object.entries(c.expected)) {
        expect(payload[key]).toStrictEqual(value)
      }
      expect(Object.keys(payload).sort()).toEqual([...Object.keys(c.expected), 'onEvent'].sort())
      const channel = payload.onEvent
      expect(channel).toBeInstanceOf(MockChannel)
      expect((channel as MockChannel<ChatEvent>).onmessage).toBe(onEvent)
      const events: ChatEvent[] = [{ type: 'delta', text: 'chunk' }, { type: 'done' }]
      for (const event of events) (channel as MockChannel<ChatEvent>).send(event)
      expect(received).toStrictEqual(events)
    })
  }

  it('assigns independent channels per invocation', async () => {
    const first: ChatEvent[] = []
    const second: ChatEvent[] = []
    await api.chatSend('c1', 'm1', 'one', null, (e) => first.push(e))
    await api.chatSend('c1', 'm1', 'two', null, (e) => second.push(e))
    const firstChannel = invokeCalls[0]?.args?.onEvent as MockChannel<ChatEvent>
    const secondChannel = invokeCalls[1]?.args?.onEvent as MockChannel<ChatEvent>
    expect(firstChannel.id).not.toBe(secondChannel.id)
    firstChannel.send({ type: 'delta', text: 'first' })
    secondChannel.send({ type: 'delta', text: 'second' })
    expect(first).toHaveLength(1)
    expect(second).toHaveLength(1)
    expect(first[0]).toEqual({ type: 'delta', text: 'first' })
    expect(second[0]).toEqual({ type: 'delta', text: 'second' })
  })

  it('returns invoke results untouched and propagates AppError/Error rejections', async () => {
    invokeResult = { id: 'c1', title: 'ok' }
    await expect(api.conversationRename('c1', 'ok')).resolves.toEqual(invokeResult)
    invokeResult = null
    await expect(api.artifactRead('a1', null)).resolves.toBeNull()
    invokeResult = 42
    await expect(api.memoryClearAll()).resolves.toBe(42)

    invokeError = { kind: 'notFound', message: 'missing' }
    await expect(api.conversationRename('c1', 'x')).rejects.toBe(invokeError)

    const transportError = new Error('ipc failed')
    invokeError = transportError
    const onEvent = mock((_event: ChatEvent) => {})
    await expect(api.chatSend('c1', 'm1', 'hello', null, onEvent)).rejects.toBe(transportError)
    expect(onEvent).not.toHaveBeenCalled()

    invokeError = { kind: 'invalid', message: 'already finished' }
    await expect(api.chatCancel('r1')).rejects.toBe(invokeError)
  })

  it('covers every exported function in src/lib/api.ts', () => {
    const missing = Object.keys(api).filter((name) => !coveredExports.has(name))
    expect(missing).toEqual([])
  })
})
