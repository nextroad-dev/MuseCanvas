import { afterEach, describe, expect, it } from 'bun:test'
import * as store from '@/state/store'
import type {
  ChatEvent,
  ChatSendResult,
  Conversation,
  ConversationTask,
  MemoryProposal,
  Message,
  MessageCursor,
  MessagePage,
  Model,
  Provider,
  SourceBindingView,
} from '@/lib/contract'

let seq = 0
const uid = (prefix: string) => `w2c-${prefix}-${++seq}`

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

function cursorOf(m: Message): MessageCursor {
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

function makeProvider(id: string): Provider {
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
  }
}

function makeModel(id: string, providerId: string): Model {
  return { id, providerId, remoteId: id, name: id }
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

function baseApi(overrides: Parameters<typeof store.__setStoreApiForTest>[0] = {}) {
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
    chatCancel: async () => {},
    ...overrides,
  })
}

afterEach(() => {
  store.__setStoreApiForTest(null)
  store.setToolApprovalPolicy('ask')
  localStorage.clear()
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
