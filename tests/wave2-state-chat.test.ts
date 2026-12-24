import { afterEach, describe, expect, it, spyOn } from 'bun:test'
import * as store from '@/state/store'
import type { Api } from '@/lib/backend'
import type {
  ChatEvent,
  ChatRollbackResult,
  ChatSendResult,
  Conversation,
  ConversationTask,
  MemoryProposal,
  Message,
  MessagePage,
  Model,
  Provider,
  SourceBindingView,
} from '@/lib/contract'

let seq = 0
const uid = (prefix: string) => `w2chat-${prefix}-${++seq}`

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

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

afterEach(() => {
  store.__setStoreApiForTest(null)
  store.setToolApprovalPolicy('ask')
  localStorage.clear()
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
