import { afterEach, describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { ChatEvent, ComputeResultDetail, Conversation, Message, Model, Provider, ToolCallSummary } from '@/lib/contract'
import {
  friendlyToolLabel,
  hasVisibleMessageContent,
  isActiveArtifactDraft,
  isActiveToolCall,
  isProminentToolCall,
  isSupersededArtifactFailure,
  resolveMessageBlocks,
  shouldRenderToolCallBlock,
  toolActiveDetail,
  toolActiveHeading,
  toolStatusLabel,
  toolSummaryText,
} from '@/features/chat/message-blocks'
import {
  __setStoreApiForTest,
  approveTool,
  getState,
  loadConversations,
  loadProviders,
  mergeLoadedMessages,
  migratePendingApprovals,
  selectConversation,
  selectModel,
  send,
  type PendingToolApproval,
} from '@/state/store'

if (typeof globalThis.localStorage === 'undefined') {
  const map = new Map<string, string>()
  globalThis.localStorage = {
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

function makeMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: 'msg-1',
    conversationId: 'conv-1',
    role: 'assistant',
    content: '',
    reasoningContent: null,
    status: 'done',
    modelId: 'model-1',
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    createdAt: 1,
    ...overrides,
  }
}

function makeToolCall(overrides: Partial<ToolCallSummary> = {}): ToolCallSummary {
  return {
    callId: 'call-1',
    toolName: 'artifact.create',
    status: 'failed',
    summary: '图表或数据格式有误，这次没有保存。',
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

describe('tool failure rendering and thinking preservation', () => {
  it('keeps prior and post-failure thinking blocks visible when an artifact tool fails', () => {
    const failedCall = makeToolCall({ callId: 'call-fail', status: 'failed' })
    const msg = makeMessage({
      status: 'error',
      reasoningContent: '第一段思考\n\n第二段思考',
      error: { kind: 'invalid', message: '这次没能整理好作品。' },
      toolCalls: [failedCall],
      blocks: [
        { type: 'thinking', text: '第一段思考' },
        { type: 'toolCall', callId: 'call-fail' },
        { type: 'thinking', text: '第二段思考' },
      ],
    })

    const blocks = resolveMessageBlocks(msg)
    const thinkingBlocks = blocks.filter((b) => b.type === 'thinking')
    expect(thinkingBlocks.map((b) => b.text)).toEqual(['第一段思考', '第二段思考'])

    const map = new Map([[failedCall.callId, failedCall]])
    expect(hasVisibleMessageContent(blocks, map, msg.toolCalls, new Set())).toBe(true)
    expect(shouldRenderToolCallBlock(failedCall, blocks, 1, msg.toolCalls, false)).toBe(true)
  })

  it('hides only the superseded artifact failure row after retry succeeds while preserving all thinking blocks', () => {
    const failedCall = makeToolCall({ callId: 'call-1', status: 'failed' })
    const okCall = makeToolCall({
      callId: 'call-2',
      status: 'completed',
      sideEffectCommitted: true,
      artifactId: 'art-1',
      artifactVersionId: 'ver-1',
      artifactOperation: 'create',
      summary: '已保存「季度报告」',
    })
    const msg = makeMessage({
      content: '已完成报告。',
      reasoningContent: '先规划结构\n\n修正字段后重新保存',
      toolCalls: [failedCall, okCall],
      blocks: [
        { type: 'thinking', text: '先规划结构' },
        { type: 'toolCall', callId: 'call-1' },
        { type: 'thinking', text: '修正字段后重新保存' },
        { type: 'toolCall', callId: 'call-2' },
        { type: 'text', text: '已完成报告。' },
      ],
    })

    const blocks = resolveMessageBlocks(msg)
    expect(isSupersededArtifactFailure(failedCall, msg.toolCalls)).toBe(true)
    expect(shouldRenderToolCallBlock(failedCall, blocks, 1, msg.toolCalls, false)).toBe(false)
    expect(shouldRenderToolCallBlock(okCall, blocks, 3, msg.toolCalls, false)).toBe(true)
    expect(blocks.filter((b) => b.type === 'thinking')).toHaveLength(2)
  })

  it('does not throw when tool call metadata or block fields are malformed', () => {
    const malformed = {
      ...makeMessage({
        reasoningContent: '思考内容',
        content: '回退正文',
      }),
      toolCalls: [
        { callId: 'c1', toolName: undefined, status: 'failed', summary: undefined, sideEffectCommitted: false, outcomeUncertain: false },
      ] as unknown as ToolCallSummary[],
      blocks: [
        { type: 'thinking', text: undefined },
        { type: 'toolCall', callId: 'c1' },
      ] as unknown as Message['blocks'],
    }
    const blocks = resolveMessageBlocks(malformed)
    expect(blocks.some((b) => b.type === 'thinking' && b.text === '思考内容')).toBe(true)
    expect(blocks.some((b) => b.type === 'text' && b.text === '回退正文')).toBe(true)
  })

  it('chat-pane does not blanket-hide thinking blocks on artifactIssue and guards with ErrorBoundary', () => {
    const chatPane = readFileSync(join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'), 'utf8')
    expect(chatPane).not.toContain('if (artifactIssue) return null')
    expect(chatPane).toContain('ErrorBoundary')
  })
})

describe('store approval adoption and reload merge protection', () => {
  it('migrates pendingToolApprovals assistantMessageId from temp id to real id', () => {
    const approvals: PendingToolApproval[] = [
      {
        conversationId: 'conv-1',
        assistantMessageId: 'local-assistant-1',
        submitting: false,
        event: {
          type: 'toolApprovalRequired',
          requestId: 'req-1',
          callId: 'call-1',
          approvalId: 'apr-1',
          toolName: 'web.search',
          permission: 'search',
          summary: 'search',
          target: 'tavily',
          outboundFields: ['query'],
          parameterNames: ['query'],
          resultDestination: 'model',
        },
      },
    ]

    const migrated = migratePendingApprovals(approvals, 'local-assistant-1', 'real-assistant-1')
    expect(migrated[0]?.assistantMessageId).toBe('real-assistant-1')
  })

  it('preserves local thinking and blocks when reloaded backend snapshot is stale after error', () => {
    const localError = makeMessage({
      id: 'msg-err',
      status: 'error',
      reasoningContent: '失败前已经输出的完整思考',
      content: '部分正文',
      error: { kind: 'internal', message: 'disk full' },
      blocks: [
        { type: 'thinking', text: '失败前已经输出的完整思考' },
        { type: 'toolCall', callId: 'call-1' },
        { type: 'text', text: '部分正文' },
      ],
      toolCalls: [makeToolCall({ callId: 'call-1' })],
    })
    const staleRemote = makeMessage({
      id: 'msg-err',
      status: 'streaming',
      reasoningContent: null,
      content: '',
      error: null,
      blocks: [],
      toolCalls: [],
    })

    const merged = mergeLoadedMessages([staleRemote], [localError], {})
    expect(merged).toHaveLength(1)
    expect(merged[0]?.status).toBe('error')
    expect(merged[0]?.reasoningContent).toBe('失败前已经输出的完整思考')
    expect(merged[0]?.blocks).toEqual(localError.blocks)
    expect(merged[0]?.error?.message).toBe('disk full')
  })
})

describe('tool status continuity across state transitions (defect 3 regression)', () => {
  afterEach(() => {
    __setStoreApiForTest(null)
  })

  it('keeps non-artifact tools visible across running -> completed -> next thinking -> text without disappearing', () => {
    const toolNames = ['web.search', 'web.fetch', 'python.exec', 'task.plan', 'artifact.read', 'mcp.custom']
    for (const toolName of toolNames) {
      const runningCall = makeToolCall({
        callId: `c-${toolName}`,
        toolName,
        status: 'running',
        summary: '正在执行',
      })
      const completedCall = makeToolCall({
        callId: `c-${toolName}`,
        toolName,
        status: 'completed',
        summary: '执行完成',
      })

      // Stage 1: running after initial thinking
      const blocksBeforeNextThinking: Message['blocks'] = [
        { type: 'thinking', text: '先查一下资料' },
        { type: 'toolCall', callId: runningCall.callId },
      ]
      expect(shouldRenderToolCallBlock(runningCall, blocksBeforeNextThinking, 1, [runningCall], false)).toBe(true)

      // Stage 2: completed BEFORE next thinking arrives (previously vanished here!)
      expect(shouldRenderToolCallBlock(completedCall, blocksBeforeNextThinking, 1, [completedCall], false)).toBe(true)

      // Stage 3: next thinking and final text arrive
      const blocksAfter: Message['blocks'] = [
        { type: 'thinking', text: '先查一下资料' },
        { type: 'toolCall', callId: completedCall.callId },
        { type: 'thinking', text: '整理结论' },
        { type: 'text', text: '这是最终答案。' },
      ]
      expect(shouldRenderToolCallBlock(completedCall, blocksAfter, 1, [completedCall], false)).toBe(true)
    }
  })

  it('does not regress to waiting dots when a message has only a toolCall block transitioning running -> completed', () => {
    const blocks: Message['blocks'] = [{ type: 'toolCall', callId: 'c1' }]
    const running = makeToolCall({ callId: 'c1', toolName: 'web.search', status: 'running', summary: '检索中' })
    const completed = makeToolCall({ callId: 'c1', toolName: 'web.search', status: 'completed', summary: '已检索 5 条结果' })

    expect(hasVisibleMessageContent(blocks, new Map([['c1', running]]), [running], new Set())).toBe(true)
    expect(hasVisibleMessageContent(blocks, new Map([['c1', completed]]), [completed], new Set())).toBe(true)
  })

  it('handles active, superseded, historical, rejected, and failed artifact drafts accurately', () => {
    // 1. Live single-step active draft
    const draftStep1 = makeToolCall({
      callId: 'c-draft-1',
      toolName: 'artifact.create',
      status: 'completed',
      summary: '已编排「六月月报」草稿 · 1',
      artifactId: 'art-comp-1',
      artifactOperation: 'draft',
      sideEffectCommitted: false,
    })
    expect(isActiveArtifactDraft(draftStep1, [draftStep1], true)).toBe(true)
    expect(shouldRenderToolCallBlock(draftStep1, [{ type: 'toolCall', callId: 'c-draft-1' }], 0, [draftStep1], false)).toBe(true)
    expect(toolStatusLabel(draftStep1, true)).toBe('编排中')
    expect(toolSummaryText(draftStep1, true)).toBe('正在整理作品，尚未保存。')

    // 2. Live multi-step draft: earlier step turns into concise completed row while latest step stays active;
    //    a separate artifact's draft in the same turn stays independent.
    const draftStep2 = makeToolCall({
      callId: 'c-draft-2',
      toolName: 'artifact.patch',
      status: 'completed',
      summary: '已编排「六月月报」草稿 · 2',
      artifactId: 'art-comp-1',
      artifactOperation: 'draft',
      sideEffectCommitted: false,
    })
    const otherArtifactDraft = makeToolCall({
      callId: 'c-draft-other',
      toolName: 'artifact.create',
      status: 'completed',
      summary: '已编排「附图」草稿 · 1',
      artifactId: 'art-comp-2',
      artifactOperation: 'draft',
      sideEffectCommitted: false,
    })
    const multiStepCalls = [draftStep1, otherArtifactDraft, draftStep2]
    expect(isActiveArtifactDraft(draftStep1, multiStepCalls, true)).toBe(false)
    expect(isProminentToolCall(draftStep1)).toBe(false)
    expect(toolSummaryText(draftStep1, false)).toBe('已编排「六月月报」草稿 · 1')
    expect(isActiveArtifactDraft(draftStep2, multiStepCalls, true)).toBe(true)
    expect(isActiveArtifactDraft(otherArtifactDraft, multiStepCalls, true)).toBe(true)

    // 3. Committed or historical (non-live) draft no longer displays '编排中'
    const committedFinal = makeToolCall({
      callId: 'c-draft-2',
      toolName: 'artifact.patch',
      status: 'completed',
      summary: '已保存「六月月报」',
      artifactId: 'art-comp-1',
      artifactVersionId: 'ver-1',
      artifactOperation: 'create',
      sideEffectCommitted: true,
    })
    expect(isActiveArtifactDraft(draftStep1, [draftStep1, committedFinal], true)).toBe(false)
    expect(isActiveArtifactDraft(draftStep1, [draftStep1], false)).toBe(false)
    expect(toolSummaryText(draftStep1, false)).toBe('已编排「六月月报」草稿 · 1')

    // 4. Rejected draft (backend keeps artifactOperation: 'draft') preserves real status and rejection summary
    const rejectedDraft = makeToolCall({
      callId: 'c-draft-rej',
      toolName: 'artifact.patch',
      status: 'rejected',
      summary: '用户未批准保存，草稿已放弃',
      artifactId: 'art-comp-1',
      artifactOperation: 'draft',
      sideEffectCommitted: false,
    })
    expect(isActiveArtifactDraft(rejectedDraft, [rejectedDraft], true)).toBe(false)
    expect(isActiveArtifactDraft(rejectedDraft, [rejectedDraft], false)).toBe(false)
    expect(isProminentToolCall(rejectedDraft)).toBe(true)
    expect(toolStatusLabel(rejectedDraft, false)).toBe('已拒绝')
    expect(toolSummaryText(rejectedDraft, false)).toBe('用户未批准保存，草稿已放弃')

    // 5. Failed draft (backend keeps artifactOperation: 'draft') preserves '未完成' and real error summary
    const failedDraft = makeToolCall({
      callId: 'c-draft-fail',
      toolName: 'artifact.patch',
      status: 'failed',
      summary: '「六月月报」未保存：图表数据格式有误',
      artifactId: 'art-comp-1',
      artifactOperation: 'draft',
      sideEffectCommitted: false,
    })
    expect(isActiveArtifactDraft(failedDraft, [failedDraft], true)).toBe(false)
    expect(isActiveArtifactDraft(failedDraft, [failedDraft], false)).toBe(false)
    expect(isProminentToolCall(failedDraft)).toBe(true)
    expect(toolStatusLabel(failedDraft, false)).toBe('未完成')
    expect(toolSummaryText(failedDraft, false)).toBe('「六月月报」未保存：图表数据格式有误')

    // Wiring invariant in chat-pane.tsx
    const chatPane = readFileSync(join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'), 'utf8')
    expect(chatPane).toContain('const isActiveDraft = isActiveArtifactDraft(call, toolCalls, live)')
    expect(chatPane).toContain('const isProminent = isProminentToolCall(call) || isActiveDraft')
    expect(chatPane).toContain('toolSummaryText(call, isActiveDraft)')
    expect(chatPane).toContain('toolStatusLabel(call, isActiveDraft)')
    expect(chatPane).toContain('!isActiveDraft')
  })

  it('propagates computeResult in real-time toolStatus events and transitions approveTool smoothly without race regression', async () => {
    const convId = `tool-continuity-${Date.now()}`
    const provider: Provider = {
      id: 'tool-prov-1',
      presetId: null,
      name: 'Tool Prov',
      protocol: 'openai-chat',
      baseUrl: 'https://example.invalid/v1',
      authMode: 'api-key',
      accountMeta: null,
      enabled: true,
      hasKey: true,
      createdAt: 1,
    }
    const model: Model = {
      id: 'tool-model-1',
      providerId: provider.id,
      remoteId: 'tool-model',
      name: 'Tool Model',
    }
    const conv: Conversation = {
      id: convId,
      title: '工具连续性测试',
      projectId: null,
      systemPromptMode: 'inherit',
      systemPromptOverride: null,
      contextBudgetTokens: null,
      preferredModelId: model.id,
      toolApprovalPolicy: 'ask',
      webSearchEnabled: true,
      archived: false,
      archivedAt: null,
      createdAt: 1,
      updatedAt: 1,
    }

    let capturedOnEvent: ((e: ChatEvent) => void) | null = null
    let resolveSend!: (r: { requestId: string; userMessageId: string; assistantMessageId: string }) => void
    const sendPromise = new Promise<{ requestId: string; userMessageId: string; assistantMessageId: string }>((r) => {
      resolveSend = r
    })
    let resolveApprove1!: () => void
    const approvePromise1 = new Promise<void>((r) => {
      resolveApprove1 = r
    })
    let approveCallCount = 0

    __setStoreApiForTest({
      conversationList: async () => [conv],
      messageList: async () => [],
      providerList: async () => [provider],
      modelList: async () => [model],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatSend: (_cid, _mid, _content, _thinking, onEvent) => {
        capturedOnEvent = onEvent
        return sendPromise
      },
      chatApproveTool: async () => {
        approveCallCount += 1
        if (approveCallCount === 1) return approvePromise1
      },
    })

    await loadProviders()
    await loadConversations()
    selectConversation(convId)
    selectModel(model.id)

    const sendTask = send('运行 Python 并校验授权过渡')
    expect(capturedOnEvent).not.toBeNull()

    // 1. Approval arrives before adopt(); user clicks allowOnce while adopt() migrates the temp id.
    capturedOnEvent!({
      type: 'toolApprovalRequired',
      requestId: 'req-t1',
      callId: 'call-py-1',
      approvalId: 'apr-py-1',
      toolName: 'python.exec',
      permission: 'compute',
      summary: '执行 Python 计算',
      target: 'sandbox',
      outboundFields: [],
      parameterNames: ['code'],
      resultDestination: 'model',
    })

    const approveTask = approveTool('apr-py-1', 'allowOnce')
    // adopt() completes while chatApproveTool IPC is in flight!
    resolveSend({
      requestId: 'req-t1',
      userMessageId: 'real-u-t1',
      assistantMessageId: 'real-a-t1',
    })
    await sendTask

    // Now chatApproveTool resolves: must target migrated real-a-t1 and transition directly to 'running'.
    resolveApprove1()
    await approveTask

    const msgAfterApprove = getState().messages[convId]?.find((m) => m.id === 'real-a-t1')
    const pyCallAfterApprove = msgAfterApprove?.toolCalls.find((c) => c.callId === 'call-py-1')
    expect(pyCallAfterApprove?.status).toBe('running')
    expect(pyCallAfterApprove?.summary).toBe('已批准，正在执行')
    expect(getState().pendingToolApprovals.some((a) => a.event.approvalId === 'apr-py-1')).toBe(false)

    // 2. Backend emits completed toolStatus with computeResult -> store preserves computeResult and marks prominent.
    const computeDetail: ComputeResultDetail = {
      code: 'print(2 + 2)',
      stdout: '4\n',
      stderr: '',
      exitCode: 0,
      timedOut: false,
      durationMs: 12,
      truncated: false,
      outputFiles: [],
    }
    capturedOnEvent!({
      type: 'toolStatus',
      callId: 'call-py-1',
      toolName: 'python.exec',
      status: 'completed',
      summary: 'Python 计算完成',
      sideEffectCommitted: false,
      outcomeUncertain: false,
      artifactId: null,
      artifactVersionId: null,
      artifactTitle: null,
      artifactType: null,
      artifactOperation: null,
      computeResult: computeDetail,
    })

    const msgAfterCompute = getState().messages[convId]?.find((m) => m.id === 'real-a-t1')
    const pyCallDone = msgAfterCompute?.toolCalls.find((c) => c.callId === 'call-py-1')
    expect(pyCallDone?.computeResult).toEqual(computeDetail)
    expect(isProminentToolCall(pyCallDone!)).toBe(true)

    // 3. Race protection: if backend toolStatus(completed) arrives BEFORE approveTool IPC resolves,
    // approveTool must NOT regress status back to 'running'.
    let resolveLateApprove!: () => void
    __setStoreApiForTest({
      conversationList: async () => [conv],
      messageList: async () => [],
      chatApproveTool: () => new Promise<void>((r) => {
        resolveLateApprove = r
      }),
    })
    capturedOnEvent!({
      type: 'toolApprovalRequired',
      requestId: 'req-t1',
      callId: 'call-race-2',
      approvalId: 'apr-race-2',
      toolName: 'web.search',
      permission: 'search',
      summary: '联网检索',
      target: 'tavily',
      outboundFields: ['query'],
      parameterNames: ['query'],
      resultDestination: 'model',
    })
    const lateApproveTask = approveTool('apr-race-2', 'allowOnce')
    capturedOnEvent!({
      type: 'toolStatus',
      callId: 'call-race-2',
      toolName: 'web.search',
      status: 'completed',
      summary: '已检索 3 条结果',
      sideEffectCommitted: false,
      outcomeUncertain: false,
      artifactId: null,
      artifactVersionId: null,
      artifactTitle: null,
      artifactType: null,
      artifactOperation: null,
    })
    resolveLateApprove()
    await lateApproveTask

    const raceCall = getState().messages[convId]
      ?.find((m) => m.id === 'real-a-t1')
      ?.toolCalls.find((c) => c.callId === 'call-race-2')
    expect(raceCall?.status).toBe('completed')
    expect(raceCall?.summary).toBe('已检索 3 条结果')

    capturedOnEvent!({ type: 'done' })
  })

  it('exits unknown waiting state immediately on preparing toolStatus, formats active tool labels/MCP names, and cleans up dangling preparing calls on error', async () => {
    const preparingSearch = makeToolCall({
      callId: 'c-prep-1',
      toolName: 'web.search',
      status: 'preparing',
      summary: '正在准备联网检索…',
    })
    const blocks: Message['blocks'] = [{ type: 'toolCall', callId: 'c-prep-1' }]
    expect(hasVisibleMessageContent(blocks, new Map([['c-prep-1', preparingSearch]]), [preparingSearch], new Set())).toBe(true)
    expect(isActiveToolCall(preparingSearch, false)).toBe(true)
    expect(isProminentToolCall(preparingSearch)).toBe(true)
    expect(toolStatusLabel(preparingSearch)).toBe('准备中')
    expect(toolActiveHeading(preparingSearch)).toBe('正在使用 联网检索')
    expect(toolActiveDetail(preparingSearch)).toBe('')

    const preparingAsk = makeToolCall({
      callId: 'c-prep-ask',
      toolName: 'web.search',
      status: 'preparing',
      summary: '正在准备调用参数，稍后确认授权',
    })
    expect(toolActiveHeading(preparingAsk)).toBe('正在准备 联网检索')
    expect(toolActiveDetail(preparingAsk)).toBe('正在准备调用参数，稍后确认授权')

    const runningMcp = makeToolCall({
      callId: 'c-mcp-1',
      toolName: 'mcp.deadbeef12345678.feedface87654321',
      toolDisplayName: 'Docs Server / search_docs',
      status: 'running',
      summary: '正在调用外部工具…',
    })
    expect(friendlyToolLabel(runningMcp.toolName, runningMcp.toolDisplayName)).toBe('Docs Server / search_docs')
    expect(friendlyToolLabel(runningMcp.toolName, null)).toBe('外部工具')
    expect(toolActiveHeading(runningMcp)).toBe('正在使用 Docs Server / search_docs')
    expect(toolActiveDetail(runningMcp)).toBe('正在调用外部工具…')

    const convId = `tool-prep-cleanup-${Date.now()}`
    const provider: Provider = {
      id: 'prep-prov-1',
      presetId: null,
      name: 'Prep Prov',
      protocol: 'openai-chat',
      baseUrl: 'https://example.invalid/v1',
      authMode: 'api-key',
      accountMeta: null,
      enabled: true,
      hasKey: true,
      createdAt: 1,
    }
    const model: Model = {
      id: 'prep-model-1',
      providerId: provider.id,
      remoteId: 'prep-model',
      name: 'Prep Model',
    }
    const conv: Conversation = {
      id: convId,
      title: '准备态收敛测试',
      projectId: null,
      systemPromptMode: 'inherit',
      systemPromptOverride: null,
      contextBudgetTokens: null,
      preferredModelId: model.id,
      toolApprovalPolicy: 'allow',
      webSearchEnabled: true,
      archived: false,
      archivedAt: null,
      createdAt: 1,
      updatedAt: 1,
    }
    let capturedOnEvent: ((e: ChatEvent) => void) | null = null
    __setStoreApiForTest({
      conversationList: async () => [conv],
      messageList: async () => [],
      providerList: async () => [provider],
      modelList: async () => [model],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatSend: async (_cid, _mid, _content, _thinking, onEvent) => {
        capturedOnEvent = onEvent
        return {
          requestId: 'req-prep-1',
          userMessageId: 'u-prep-1',
          assistantMessageId: 'a-prep-1',
        }
      },
    })
    await loadProviders()
    await loadConversations()
    selectConversation(convId)
    selectModel(model.id)

    await send('帮我查资料')
    capturedOnEvent!({
      type: 'toolStatus',
      callId: 'c-dangling',
      toolName: 'mcp.deadbeef.feedface',
      toolDisplayName: 'Docs / query',
      status: 'preparing',
      summary: '正在准备调用外部工具…',
      sideEffectCommitted: false,
      outcomeUncertain: false,
      artifactId: null,
      artifactVersionId: null,
      artifactTitle: null,
      artifactType: null,
      artifactOperation: null,
    })
    const liveMsg = getState().messages[convId]?.find((m) => m.id === 'a-prep-1')
    expect(liveMsg?.toolCalls[0]?.status).toBe('preparing')
    expect(liveMsg?.toolCalls[0]?.toolDisplayName).toBe('Docs / query')

    // Stream errors without a backend cleanup event -> store must still finalize preparing call.
    capturedOnEvent!({ type: 'error', error: { kind: 'network', message: 'connection dropped' } })
    const erroredMsg = getState().messages[convId]?.find((m) => m.id === 'a-prep-1')
    expect(erroredMsg?.toolCalls[0]?.status).toBe('failed')
    expect(erroredMsg?.toolCalls[0]?.sideEffectCommitted).toBe(false)
  })
})
