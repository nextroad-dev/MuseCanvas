import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { Message, ToolCallSummary } from '@/lib/contract'
import {
  hasVisibleMessageContent,
  isSupersededArtifactFailure,
  resolveMessageBlocks,
  shouldRenderToolCallBlock,
} from '@/features/chat/message-blocks'
import { mergeLoadedMessages, migratePendingApprovals, type PendingToolApproval } from '@/state/store'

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
