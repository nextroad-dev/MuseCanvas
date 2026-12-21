import { afterEach, beforeEach, describe, expect, it } from 'bun:test'
import type {
  ChatEvent,
  Conversation,
  ConversationTask,
  MemoryProposal,
  Message,
  Model,
  Provider,
  SourceBindingView,
} from '@/lib/contract'

function createMemoryStorage(): Storage {
  const map = new Map<string, string>()
  return {
    get length() {
      return map.size
    },
    clear: () => map.clear(),
    getItem: (k: string) => map.get(k) ?? null,
    key: (i: number) => [...map.keys()][i] ?? null,
    removeItem: (k: string) => {
      map.delete(k)
    },
    setItem: (k: string, v: string) => {
      map.set(k, v)
    },
  } as Storage
}

if (typeof globalThis.localStorage === 'undefined') {
  globalThis.localStorage = createMemoryStorage()
}

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
  reject: (reason?: unknown) => void
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeConversation(id: string, title = `会话 ${id}`): Conversation {
  return {
    id,
    title,
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: 'p1-model-1',
    toolApprovalPolicy: 'allow',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 1000,
  }
}

function makeMessage(id: string, conversationId: string, content = 'hello', overrides: Partial<Message> = {}): Message {
  return {
    id,
    conversationId,
    role: 'assistant',
    content,
    reasoningContent: null,
    status: 'done',
    modelId: 'p1-model-1',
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

function makeSource(id: string, label = 'A1'): SourceBindingView {
  return {
    bindingId: `bind-${id}`,
    localLabel: label,
    labelGroup: 'manual',
    position: 0,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: `snap-${id}`,
      kind: 'web',
      title: `Source ${id}`,
      safeUrl: `https://example.invalid/${id}`,
      canonicalUrl: `https://example.invalid/${id}`,
      domain: 'example.invalid',
      retrievedAt: 1000,
      publishedAt: null,
      providerId: 'sp-1',
      providerDisplayName: 'Search',
      providerKind: null,
      batchId: null,
      runId: null,
      queryText: 'q',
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
      createdAt: 1000,
    },
  }
}

function makeProposal(id: string, conversationId: string): MemoryProposal {
  return {
    id,
    conversationId,
    messageId: null,
    category: 'preference',
    proposedContent: `Pref ${id}`,
    existingMemoryId: null,
    existingContent: null,
    status: 'pending',
    createdAt: 1000,
    resolvedAt: null,
  }
}

function makeTask(id: string, conversationId: string): ConversationTask {
  return {
    id,
    conversationId,
    title: `Task ${id}`,
    status: 'running',
    requestId: null,
    assistantMessageId: null,
    completedCount: 0,
    totalCount: 1,
    steps: [{ id: `step-${id}`, seq: 1, title: 'Step 1', status: 'running', updatedAt: 1000 }],
    createdAt: 1000,
    updatedAt: 1000,
  }
}

const TEST_PROVIDER: Provider = {
  id: 'p1-prov',
  presetId: null,
  name: 'Test Provider',
  protocol: 'openai-chat',
  baseUrl: 'https://example.invalid/v1',
  authMode: 'api-key',
  accountMeta: null,
  enabled: true,
  hasKey: true,
  createdAt: 1,
}

const TEST_MODEL: Model = {
  id: 'p1-model-1',
  providerId: TEST_PROVIDER.id,
  remoteId: 'test-model',
  name: 'Test Model',
}

describe('Phase 1: conversation state & async consistency (US1-US3)', () => {
  let origStorage: Storage

  beforeEach(() => {
    origStorage = globalThis.localStorage
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    globalThis.localStorage = origStorage
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
  })

  it('US1.1: late loadMessages response & error after deleteConversation do not resurrect cache or pollute loadError', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-del-msg-a')
    const convB = makeConversation('p1-del-msg-b')
    const msgA = deferred<Message[]>()
    const msgB = deferred<Message[]>()

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB],
      messageList: (cid) => (cid === convA.id ? msgA.promise : msgB.promise),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationDelete: async () => {},
    })

    const loadConvPromise = store.loadConversations()
    // Let conversationList resolve and trigger loadMessages(convA)
    await Promise.resolve()
    await Promise.resolve()

    await store.deleteConversation(convA.id)
    expect(store.getState().activeId).toBe(convB.id)
    expect(store.getState().messages[convA.id]).toBeUndefined()

    // Now the stale loadMessages(convA) resolves late!
    msgA.resolve([makeMessage('late-m-a', convA.id, 'should never reappear')])
    msgB.resolve([makeMessage('real-m-b', convB.id, 'valid B')])
    await loadConvPromise
    await Promise.resolve()

    expect(store.getState().messages[convA.id]).toBeUndefined()
    expect(store.getState().messages[convB.id]?.map((m) => m.id)).toEqual(['real-m-b'])

    // Also verify late rejection from deleted conversation does not pollute loadError.
    const convC = makeConversation('p1-del-err-c')
    const errC = deferred<Message[]>()
    store.__setStoreApiForTest({
      conversationList: async () => [convC, convB],
      messageList: (cid) => (cid === convC.id ? errC.promise : Promise.resolve([makeMessage('real-m-b', convB.id)])),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationDelete: async () => {},
    })
    await store.loadConversations().catch(() => {})
    const loadC = store.loadMessages(convC.id)
    await store.deleteConversation(convC.id)
    errC.reject({ kind: 'notFound', message: 'conversation already deleted' })
    await loadC
    expect(store.getState().loadError).toBeNull()
    expect(store.getState().messages[convC.id]).toBeUndefined()
  })

  it('US1.2: late sources, memory proposals, and task responses after deleteConversation do not resurrect caches', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-del-res-a')
    const convB = makeConversation('p1-del-res-b')
    const citedMsg = makeMessage('p1-cited-a1', convA.id, 'Answer with citation [A1]')

    const srcA = deferred<Record<string, SourceBindingView[]>>()
    const propA = deferred<MemoryProposal[]>()
    const taskA = deferred<ConversationTask[]>()

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB],
      messageList: async (cid) => (cid === convA.id ? [citedMsg] : []),
      sourcesForMessages: () => srcA.promise,
      memoryProposalList: (cid) => (cid === convA.id ? propA.promise : Promise.resolve([])),
      taskProgressList: (cid) => (cid === convA.id ? taskA.promise : Promise.resolve([])),
      conversationDelete: async () => {},
    })

    // Seed conversations without blocking on sources
    store.selectConversation(convA.id)
    // Ensure conversations list has A and B
    await Promise.resolve()
    const initDone = store.loadConversations()
    await Promise.resolve()
    await Promise.resolve()

    // Trigger proposals and tasks loads for A
    const pLoad = store.loadMemoryProposals(convA.id)
    const tLoad = store.loadConversationTasks(convA.id)

    await store.deleteConversation(convA.id)

    srcA.resolve({ [citedMsg.id]: [makeSource('late-src-a', 'A1')] })
    propA.resolve([makeProposal('late-prop-a', convA.id)])
    taskA.resolve([makeTask('late-task-a', convA.id)])
    await Promise.all([initDone, pLoad, tLoad])
    await Promise.resolve()

    expect(store.getState().messageSources[citedMsg.id]).toBeUndefined()
    expect(store.getState().pendingMemoryProposals[convA.id]).toBeUndefined()
    expect(store.getState().conversationTasks[convA.id]).toBeUndefined()
  })

  it('US1.3: deleteConversation purges existing pendingMemoryProposals and conversationTasks and blocks late stream events / adopt', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-stream-del-a')
    const convB = makeConversation('p1-stream-del-b')
    let onEventA: ((e: ChatEvent) => void) | null = null
    const sendRes = deferred<{ requestId: string; userMessageId: string; assistantMessageId: string }>()
    const cancelledRequests: string[] = []
    let msgListCallsA = 0

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB],
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      messageList: async (cid) => {
        if (cid === convA.id) msgListCallsA += 1
        return []
      },
      memoryProposalList: async (cid) => (cid === convA.id ? [makeProposal('prop-a1', convA.id)] : []),
      taskProgressList: async (cid) => (cid === convA.id ? [makeTask('task-a1', convA.id)] : []),
      conversationDelete: async () => {},
      chatCancel: async (reqId) => {
        cancelledRequests.push(reqId)
      },
      chatSend: (_cid, _mid, _content, _thinking, onEvent) => {
        onEventA = onEvent
        return sendRes.promise
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectConversation(convA.id)
    store.selectModel(TEST_MODEL.id)
    await store.loadMemoryProposals(convA.id)
    await store.loadConversationTasks(convA.id)

    expect(store.getState().pendingMemoryProposals[convA.id]).toHaveLength(1)
    expect(store.getState().conversationTasks[convA.id]).toHaveLength(1)

    const sendCall = store.send('hello before delete')
    expect(onEventA).not.toBeNull()

    const beforeDeleteMsgCalls = msgListCallsA
    await store.deleteConversation(convA.id)

    expect(store.getState().pendingMemoryProposals[convA.id]).toBeUndefined()
    expect(store.getState().conversationTasks[convA.id]).toBeUndefined()

    // Late stream events arrive after deletion
    onEventA!({
      type: 'researchProgress',
      runId: 'run-1',
      batchId: null,
      stage: 'searching',
      budgetUsed: 1,
      budgetLimit: 2,
      reconfirmRequired: false,
      message: 'late research',
    })
    onEventA!({ type: 'sourcesUpdated', messageId: 'late-msg-id', sources: [makeSource('s1')] })
    onEventA!({ type: 'memoryProposalCreated', proposal: makeProposal('late-p', convA.id) })
    onEventA!({ type: 'taskProgressUpdated', task: makeTask('late-t', convA.id) })
    onEventA!({
      type: 'artifactDraft',
      requestId: 'req-late',
      artifactId: 'art-1',
      seq: 1,
      title: 'Draft',
      content: 'late',
    })

    // Late chatSend response resolves after deletion: must cancel backend request and NOT reload messages!
    sendRes.resolve({ requestId: 'req-late-cancel', userMessageId: 'u-late', assistantMessageId: 'a-late' })
    await sendCall
    await Promise.resolve()

    expect(cancelledRequests).toContain('req-late-cancel')
    expect(msgListCallsA).toBe(beforeDeleteMsgCalls)
    expect(store.getState().researchProgress[convA.id]).toBeUndefined()
    expect(store.getState().messageSources['late-msg-id']).toBeUndefined()
    expect(store.getState().pendingMemoryProposals[convA.id]).toBeUndefined()
    expect(store.getState().conversationTasks[convA.id]).toBeUndefined()
    expect(store.getState().artifactDrafts[convA.id]).toBeUndefined()
  })

  it('US1.4: two out-of-order loadMessages requests for the same conversation keep the newer snapshot', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-ooo-a')
    const req1 = deferred<Message[]>()
    const req2 = deferred<Message[]>()
    let call = 0

    store.__setStoreApiForTest({
      conversationList: async () => [convA],
      messageList: () => {
        call += 1
        return call === 1 ? req1.promise : req2.promise
      },
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })

    const p1 = store.loadMessages(convA.id)
    const p2 = store.loadMessages(convA.id)

    // Newer request (req2) resolves FIRST
    req2.resolve([
      makeMessage('m1', convA.id, 'first'),
      makeMessage('m2', convA.id, 'newer second'),
    ])
    await p2
    expect(store.getState().messages[convA.id]?.map((m) => m.id)).toEqual(['m1', 'm2'])

    // Older request (req1) resolves SECOND with stale snapshot
    req1.resolve([makeMessage('m1', convA.id, 'stale only first')])
    await p1

    expect(store.getState().messages[convA.id]?.map((m) => m.id)).toEqual(['m1', 'm2'])
    expect(store.getState().messages[convA.id]?.[0]?.content).toBe('first')
  })

  it('US1.5: backend delete failure keeps conversation and caches intact and usable', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-fail-del-a')
    const convB = makeConversation('p1-fail-del-b')

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB],
      messageList: async (cid) => [makeMessage(`m-${cid}`, cid, `body-${cid}`)],
      memoryProposalList: async (cid) => [makeProposal(`p-${cid}`, cid)],
      taskProgressList: async (cid) => [makeTask(`t-${cid}`, cid)],
      conversationDelete: async () => {
        throw { kind: 'internal', message: 'database is locked' }
      },
    })

    await store.loadConversations()
    store.selectConversation(convA.id)
    await Promise.resolve()
    await Promise.resolve()

    await store.deleteConversation(convA.id)

    expect(store.getState().conversations.some((c) => c.id === convA.id)).toBe(true)
    expect(store.getState().activeId).toBe(convA.id)
    expect(store.getState().messages[convA.id]?.[0]?.content).toBe(`body-${convA.id}`)
    expect(store.getState().pendingMemoryProposals[convA.id]).toHaveLength(1)
    expect(store.getState().conversationTasks[convA.id]).toHaveLength(1)
    expect(store.getState().loadError?.message).toBe('database is locked')

    // Conversation A remains usable after failed delete
    await store.loadMessages(convA.id)
    expect(store.getState().messages[convA.id]?.[0]?.id).toBe(`m-${convA.id}`)
  })

  it('US2.1: deleting active conversation A auto-switches to B with unified loading (messages, proposals, tasks) and reuses message cache', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-act-a')
    const convB = makeConversation('p1-act-b')
    const convC = makeConversation('p1-act-c')
    const calls = { msg: [] as string[], prop: [] as string[], task: [] as string[] }

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB, convC],
      messageList: async (cid) => {
        calls.msg.push(cid)
        return [makeMessage(`m-${cid}`, cid)]
      },
      memoryProposalList: async (cid) => {
        calls.prop.push(cid)
        return [makeProposal(`prop-${cid}`, cid)]
      },
      taskProgressList: async (cid) => {
        calls.task.push(cid)
        return [makeTask(`task-${cid}`, cid)]
      },
      conversationDelete: async () => {},
    })

    await store.loadConversations()
    expect(store.getState().activeId).toBe(convA.id)
    // Initial activation of A should also have loaded proposals & tasks
    expect(calls.prop).toContain(convA.id)
    expect(calls.task).toContain(convA.id)

    // Delete active A -> auto-switch to uncached B: must load messages, proposals, tasks for B!
    calls.msg.length = 0
    calls.prop.length = 0
    calls.task.length = 0
    await store.deleteConversation(convA.id)
    await Promise.resolve()
    await Promise.resolve()

    expect(store.getState().activeId).toBe(convB.id)
    expect(calls.msg).toEqual([convB.id])
    expect(calls.prop).toEqual([convB.id])
    expect(calls.task).toEqual([convB.id])
    expect(store.getState().pendingMemoryProposals[convB.id]?.[0]?.id).toBe(`prop-${convB.id}`)
    expect(store.getState().conversationTasks[convB.id]?.[0]?.id).toBe(`task-${convB.id}`)

    // Pre-cache C's messages, switch back to B, then delete B -> auto-switch to C must REUSE cached messages while refreshing proposals & tasks!
    store.selectConversation(convC.id)
    await Promise.resolve()
    await Promise.resolve()
    store.selectConversation(convB.id)
    await Promise.resolve()
    await Promise.resolve()

    calls.msg.length = 0
    calls.prop.length = 0
    calls.task.length = 0
    await store.deleteConversation(convB.id)
    await Promise.resolve()
    await Promise.resolve()

    expect(store.getState().activeId).toBe(convC.id)
    expect(calls.msg).toEqual([]) // Reused cached messages for C!
    expect(calls.prop).toEqual([convC.id])
    expect(calls.task).toEqual([convC.id])

    // Delete last conversation C -> empty state, activeId === null, no extra loads
    calls.msg.length = 0
    calls.prop.length = 0
    calls.task.length = 0
    await store.deleteConversation(convC.id)
    await Promise.resolve()

    expect(store.getState().conversations).toEqual([])
    expect(store.getState().activeId).toBeNull()
    expect(calls.msg).toEqual([])
    expect(calls.prop).toEqual([])
    expect(calls.task).toEqual([])
  })

  it('US2.2: deleting background conversation leaves foreground untouched with zero redundant loads; rapid switching respects last selection', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-bg-a')
    const convB = makeConversation('p1-bg-b')
    const convC = makeConversation('p1-bg-c')
    const msgA = deferred<Message[]>()
    const msgB = deferred<Message[]>()
    const msgC = deferred<Message[]>()
    const calls = { msg: [] as string[], prop: [] as string[], task: [] as string[] }

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB, convC],
      messageList: (cid) => {
        calls.msg.push(cid)
        if (cid === convA.id) return msgA.promise
        if (cid === convB.id) return msgB.promise
        return msgC.promise
      },
      memoryProposalList: async (cid) => {
        calls.prop.push(cid)
        return []
      },
      taskProgressList: async (cid) => {
        calls.task.push(cid)
        return []
      },
      conversationDelete: async () => {},
    })

    // Rapid switch A -> B -> C
    store.selectConversation(convA.id)
    store.selectConversation(convB.id)
    store.selectConversation(convC.id)
    expect(store.getState().activeId).toBe(convC.id)

    // Background conversation A resolves legally even though activeId is C
    msgA.resolve([makeMessage('ma', convA.id, 'A content')])
    msgB.resolve([makeMessage('mb', convB.id, 'B content')])
    msgC.resolve([makeMessage('mc', convC.id, 'C content')])
    await Promise.all([msgA.promise, msgB.promise, msgC.promise])
    await Promise.resolve()
    await Promise.resolve()

    expect(store.getState().activeId).toBe(convC.id)
    expect(store.getState().messages[convA.id]?.[0]?.content).toBe('A content')
    expect(store.getState().messages[convB.id]?.[0]?.content).toBe('B content')
    expect(store.getState().messages[convC.id]?.[0]?.content).toBe('C content')

    // Populate conversations list and delete background convB while viewing convC
    await store.loadConversations()
    store.selectConversation(convC.id)
    await Promise.resolve()
    calls.msg.length = 0
    calls.prop.length = 0
    calls.task.length = 0

    await store.deleteConversation(convB.id)
    await Promise.resolve()

    expect(store.getState().activeId).toBe(convC.id)
    expect(calls.msg).toEqual([])
    expect(calls.prop).toEqual([])
    expect(calls.task).toEqual([])
  })

  it('US3: localStorage failure during deleteConversation or createConversation does not break state or falsely report DB failure', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-ls-a')
    const convB = makeConversation('p1-ls-b')

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB],
      messageList: async () => [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationDelete: async () => {},
      conversationCreate: async (title) => makeConversation('p1-ls-created', title ?? '新会话'),
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectModel(TEST_MODEL.id)

    // Inject throwing localStorage!
    globalThis.localStorage = {
      length: 0,
      clear: () => {
        throw new Error('storage disabled')
      },
      getItem: () => {
        throw new Error('storage read failed')
      },
      key: () => null,
      removeItem: () => {
        throw new Error('QuotaExceededError / storage blocked')
      },
      setItem: () => {
        throw new Error('QuotaExceededError / storage blocked')
      },
    } as Storage

    // Backend delete succeeds, localStorage.removeItem throws -> UI MUST still remove convA and keep loadError null!
    await store.deleteConversation(convA.id)
    expect(store.getState().conversations.some((c) => c.id === convA.id)).toBe(false)
    expect(store.getState().activeId).toBe(convB.id)
    expect(store.getState().loadError).toBeNull()

    // createConversation must also succeed cleanly when localStorage.setItem throws!
    const created = await store.createConversation('测试新建')
    expect(created?.id).toBe('p1-ls-created')
    expect(store.getState().conversations.some((c) => c.id === 'p1-ls-created')).toBe(true)
    expect(store.getState().activeId).toBe('p1-ls-created')
    expect(store.getState().loadError).toBeNull()

    // selectModel and effectiveModelId must not crash when localStorage throws!
    expect(() => store.selectModel(TEST_MODEL.id)).not.toThrow()
    expect(() => store.effectiveModelId(store.getState())).not.toThrow()
  })

  it('US1.6 & US2.3: user switching to C mid-delete is not overridden; parallel resources on same conversation do not cancel each other', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-mid-a')
    const convB = makeConversation('p1-mid-b')
    const convC = makeConversation('p1-mid-c')
    const delA = deferred<void>()
    const msgC = deferred<Message[]>()
    const propC = deferred<MemoryProposal[]>()
    const taskC = deferred<ConversationTask[]>()

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB, convC],
      messageList: (cid) => (cid === convC.id ? msgC.promise : Promise.resolve([])),
      memoryProposalList: (cid) => (cid === convC.id ? propC.promise : Promise.resolve([])),
      taskProgressList: (cid) => (cid === convC.id ? taskC.promise : Promise.resolve([])),
      conversationDelete: () => delA.promise,
    })

    await store.loadConversations()
    expect(store.getState().activeId).toBe(convA.id)

    // Start deleting active convA, then user manually selects convC before backend delete returns
    const delPromise = store.deleteConversation(convA.id)
    store.selectConversation(convC.id)
    expect(store.getState().activeId).toBe(convC.id)

    delA.resolve()
    await delPromise

    // activeId MUST remain convC (NOT overwritten with convB!)
    expect(store.getState().activeId).toBe(convC.id)

    // All three distinct resources for convC resolve in reverse order — none may cancel another
    taskC.resolve([makeTask('tc-1', convC.id)])
    propC.resolve([makeProposal('pc-1', convC.id)])
    msgC.resolve([makeMessage('mc-1', convC.id, 'C message')])
    await Promise.all([msgC.promise, propC.promise, taskC.promise])
    await Promise.resolve()

    expect(store.getState().messages[convC.id]?.map((m) => m.id)).toEqual(['mc-1'])
    expect(store.getState().pendingMemoryProposals[convC.id]?.map((p) => p.id)).toEqual(['pc-1'])
    expect(store.getState().conversationTasks[convC.id]?.map((t) => t.id)).toEqual(['tc-1'])
  })

  it('US1.7: background loadMessages error does not pollute foreground loadError, and lifecycle map stays bounded after deletes', async () => {
    const store = await import('@/state/store')
    const convFg = makeConversation('p1-err-fg')
    const convBg = makeConversation('p1-err-bg')
    const bgMsg = deferred<Message[]>()

    store.__setStoreApiForTest({
      conversationList: async () => [convFg, convBg],
      messageList: (cid) => (cid === convBg.id ? bgMsg.promise : Promise.resolve([makeMessage('fg-m', convFg.id)])),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationDelete: async () => {},
    })

    await store.loadConversations()
    store.selectConversation(convBg.id)
    store.selectConversation(convFg.id)
    expect(store.getState().activeId).toBe(convFg.id)

    bgMsg.reject({ kind: 'internal', message: 'background db read failed' })
    await Promise.resolve()
    await Promise.resolve()
    await Promise.resolve()

    // Foreground loadError stays null; background error is scoped to convBg
    expect(store.getState().loadError).toBeNull()
    expect(store.getState().messageLoadErrors[convBg.id]?.message).toBe('background db read failed')

    // Lifecycle map does not grow unboundedly across delete cycles
    const sizeBefore = store.__getLifecycleMapSizeForTest()
    await store.deleteConversation(convBg.id)
    await store.deleteConversation(convFg.id)
    expect(store.__getLifecycleMapSizeForTest()).toBeLessThan(sizeBefore)
    expect(store.__getLifecycleMapSizeForTest()).toBe(0)
  })

  it('US1.8: late sources response after rollbackUserMessage does not resurrect sources for removed messages', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('p1-rb-a')
    const u1 = makeMessage('rb-u1', convA.id, 'prompt', { role: 'user', modelId: null })
    const a1 = makeMessage('rb-a1', convA.id, 'answer [A1]', { role: 'assistant' })
    const srcDeferred = deferred<Record<string, SourceBindingView[]>>()

    store.__setStoreApiForTest({
      conversationList: async () => [convA],
      messageList: async () => [u1, a1],
      sourcesForMessages: () => srcDeferred.promise,
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatRollback: async () => ({
        conversationId: convA.id,
        removedMessageIds: [u1.id, a1.id],
        restoredContent: 'prompt',
        restoredSources: [],
        restoredAttachments: [],
        restoredEditTarget: null,
        cancelledProposalCount: 0,
      }),
    })

    const loadP = store.loadMessages(convA.id)
    await Promise.resolve()
    await Promise.resolve()

    // Roll back u1 + a1 while sources for a1 are still in flight
    store.__setStoreApiForTest({
      conversationList: async () => [convA],
      messageList: async () => [],
      sourcesForMessages: () => srcDeferred.promise,
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatRollback: async () => ({
        conversationId: convA.id,
        removedMessageIds: [u1.id, a1.id],
        restoredContent: 'prompt',
        restoredSources: [],
        restoredAttachments: [],
        restoredEditTarget: null,
        cancelledProposalCount: 0,
      }),
    })
    await store.rollbackUserMessage(convA.id, u1.id)

    srcDeferred.resolve({ [a1.id]: [makeSource('stale-rb-src', 'A1')] })
    await loadP
    await Promise.resolve()

    expect(store.getState().messageSources[a1.id]).toBeUndefined()
  })
})
