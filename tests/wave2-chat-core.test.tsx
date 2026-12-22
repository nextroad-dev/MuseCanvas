import { afterEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { prefersReducedMotion } from 'motion-dom'
import userEvent from '@testing-library/user-event'
import {
  friendlyToolLabel,
  hasVisibleMessageContent,
  isActiveArtifactDraft,
  isActiveToolCall,
  isArtifactToolName,
  isBetweenThinkingBlocks,
  isProminentToolCall,
  isSupersededArtifactFailure,
  resolveMessageBlocks,
  safeString,
  safeToolCalls,
  shouldRenderToolCallBlock,
  toolActiveDetail,
  toolActiveHeading,
  toolStatusLabel,
  toolSummaryText,
} from '@/features/chat/message-blocks'
import {
  distanceFromBottom,
  hasScrollableDescendantInDirection,
  resolveQuantizedStep,
  resolveScrollEvent,
  resolveWheelIntent,
  shouldAbortAnimationBeforeWrite,
  type AutoScrollSnapshot,
} from '@/features/chat/auto-scroll'
import {
  easeOutCubic,
  easeScrollTop,
  estimateTokens,
  estimateTokensIncremental,
  resolveBlockReasoningTokens,
  stepAnimatedNumber,
  tweenDurationMs,
  tweenValue,
  useAnimatedNumber,
} from '@/features/chat/thinking-metrics'
import {
  AnimatedGlobeIcon,
  AnimatedThinkingBulb,
  resolveThinkingIntensity,
} from '@/features/chat/animated-icons'
import { ModelPicker } from '@/features/chat/model-picker'
import { PythonResultCard } from '@/features/chat/python-result-card'
import {
  TaskProgressCard,
  canCancelTask,
  canResumeTask,
  getCollapsedStepHint,
  getTaskProgressPercent,
  isTaskTerminal,
  taskStatusLabel,
} from '@/features/chat/task-progress-card'
import type {
  ComputeResultDetail,
  ConversationTask,
  Message,
  Model,
  Provider,
  TaskProgressStep,
  TaskStepStatus,
  ThinkingOption,
  ToolCallSummary,
} from '@/lib/contract'

const originalMatchMedia = window.matchMedia
const originalRaf = globalThis.requestAnimationFrame
const originalCancelRaf = globalThis.cancelAnimationFrame

afterEach(() => {
  cleanup()
  window.matchMedia = originalMatchMedia
  globalThis.requestAnimationFrame = originalRaf
  globalThis.cancelAnimationFrame = originalCancelRaf
})

function makeToolCall(overrides: Partial<ToolCallSummary> = {}): ToolCallSummary {
  return {
    callId: 'call-1',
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

function makeReducedMotionMatchMedia(matches: boolean) {
  return ((query: string) =>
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

describe('message-blocks remaining branches', () => {
  it('covers safe helpers and every friendly tool label fallback', () => {
    expect(safeString('x')).toBe('x')
    expect(safeString(123)).toBe('')
    expect(safeToolCalls(null)).toEqual([])
    expect(safeToolCalls([makeToolCall(), { callId: 1 } as unknown as ToolCallSummary, null as unknown as ToolCallSummary])).toHaveLength(1)
    expect(isArtifactToolName('artifact.create')).toBe(true)
    expect(isArtifactToolName('web.search')).toBe(false)
    expect(isArtifactToolName(null)).toBe(false)

    expect(friendlyToolLabel('x', ' 自定义 ')).toBe('自定义')
    const cases: Array<[string, string]> = [
      ['artifact.create', '创建作品'],
      ['artifact.patch', '编排作品'],
      ['artifact.commit', '保存作品修改'],
      ['artifact.update', '更新作品'],
      ['artifact.read', '读取作品'],
      ['artifact.list', '查看作品列表'],
      ['artifact.guide', '作品使用指南'],
      ['web.search', '联网检索'],
      ['web.fetch', '读取网页'],
      ['web.browse', '内部浏览器'],
      ['python.exec', 'Python 计算'],
      ['memory.propose', '记忆整理'],
      ['attachment.read_authorized', '读取附件'],
      ['conversation.search', '检索历史会话'],
      ['conversation.read', '读取历史会话'],
      ['task.plan', '规划任务'],
      ['task.update', '更新任务进度'],
      ['mcp.server_tool', '外部工具'],
      ['custom.tool', 'custom.tool'],
      ['   ', '工具'],
    ]
    for (const [name, expected] of cases) {
      expect(friendlyToolLabel(name)).toBe(expected)
    }
    expect(friendlyToolLabel(undefined)).toBe('工具')
  })

  it('handles active headings/details for every status', () => {
    expect(isActiveToolCall(makeToolCall({ status: 'preparing' }))).toBe(true)
    expect(isActiveToolCall(makeToolCall({ status: 'running' }))).toBe(true)
    expect(isActiveToolCall(makeToolCall({ status: 'completed' }), true)).toBe(true)
    expect(isActiveToolCall(makeToolCall({ status: 'completed' }))).toBe(false)

    expect(toolActiveHeading(makeToolCall({ status: 'completed' }), true)).toBe('正在编排作品')
    expect(toolActiveHeading(makeToolCall({ toolName: 'artifact.create', status: 'preparing', summary: '等待确认授权' }))).toBe(
      '正在准备 创建作品',
    )
    expect(toolActiveHeading(makeToolCall({ toolName: 'web.search', status: 'preparing', summary: '准备' }))).toBe(
      '正在使用 联网检索',
    )
    expect(toolActiveHeading(makeToolCall({ toolName: 'web.search', status: 'running' }))).toBe('正在使用 联网检索')
    expect(toolActiveHeading(makeToolCall({ toolName: 'web.search', status: 'completed' }))).toBe('已完成 · 联网检索')

    expect(toolActiveDetail(makeToolCall({ status: 'running', summary: '' }))).toBe('')
    expect(toolActiveDetail(makeToolCall({ status: 'running', summary: '正在使用 联网检索...' }))).toBe('')
    expect(toolActiveDetail(makeToolCall({ status: 'running', summary: '正在 联网检索…' }))).toBe('')
    expect(toolActiveDetail(makeToolCall({ status: 'running', summary: '准备 联网检索' }))).toBe('准备 联网检索')
    expect(toolActiveDetail(makeToolCall({ status: 'running', summary: '正在准备 联网检索' }))).toBe('')
    expect(toolActiveDetail(makeToolCall({ status: 'running', summary: '正在查询资料' }))).toBe('正在查询资料')
  })

  it('resolves blocks from explicit blocks, derived content, missing tool calls and invalid entries', () => {
    const callA = makeToolCall({ callId: 'a' })
    const callB = makeToolCall({ callId: 'b' })
    const msg = makeMessage({
      content: 'content text',
      reasoningContent: 'reasoning text',
      toolCalls: [callA, callB],
      blocks: [
        null as unknown as Message['blocks'][number],
        { type: 'unknown', text: 'x' } as unknown as Message['blocks'][number],
        { type: 'thinking', text: 'block thought' },
        { type: 'text', text: 'block text' },
        { type: 'toolCall', callId: 'a' },
        { type: 'toolCall', callId: '' },
      ],
    })
    const resolved = resolveMessageBlocks(msg)
    expect(resolved.map((b) => b.type)).toEqual(['thinking', 'text', 'toolCall', 'toolCall'])
    expect(resolved[3]).toEqual({ type: 'toolCall', callId: 'b' })

    // Explicit blocks without thinking/text get reasoning/content prepended/appended.
    const enriched = resolveMessageBlocks(
      makeMessage({
        content: 'fallback content',
        reasoningContent: 'fallback reasoning',
        blocks: [{ type: 'toolCall', callId: 'x' }],
        toolCalls: [],
      }),
    )
    expect(enriched).toEqual([
      { type: 'thinking', text: 'fallback reasoning' },
      { type: 'toolCall', callId: 'x' },
      { type: 'text', text: 'fallback content' },
    ])

    // Blocks array present with only invalid entries and no tool calls -> derived fallback path.
    const derived = resolveMessageBlocks(
      makeMessage({
        content: 'derived content',
        reasoningContent: 'derived reasoning',
        toolCalls: [callA],
        blocks: [],
      }),
    )
    expect(derived).toEqual([
      { type: 'thinking', text: 'derived reasoning' },
      { type: 'text', text: 'derived content' },
      { type: 'toolCall', callId: 'a' },
    ])

    // Invalid explicit blocks still absorb tool calls, reasoning and content.
    const normalizedFromInvalidBlocks = resolveMessageBlocks(
      makeMessage({
        content: 'derived content',
        reasoningContent: 'derived reasoning',
        toolCalls: [callA],
        blocks: [{ type: 'unknown' } as unknown as Message['blocks'][number]],
      }),
    )
    expect(normalizedFromInvalidBlocks).toEqual([
      { type: 'thinking', text: 'derived reasoning' },
      { type: 'toolCall', callId: 'a' },
      { type: 'text', text: 'derived content' },
    ])
    expect(
      resolveMessageBlocks(
        makeMessage({
          content: '',
          reasoningContent: '   ',
          blocks: undefined,
          toolCalls: [],
        }),
      ),
    ).toEqual([])
  })

  it('computes isBetweenThinkingBlocks across thinking/text boundaries', () => {
    const thinking: Message['blocks'] = [
      { type: 'thinking', text: 'before' },
      { type: 'toolCall', callId: 'c1' },
      { type: 'thinking', text: 'after' },
    ]
    expect(isBetweenThinkingBlocks(thinking, 1)).toBe(true)
    expect(isBetweenThinkingBlocks(thinking, 0)).toBe(false)
    expect(
      isBetweenThinkingBlocks(
        [
          { type: 'thinking', text: '   ' },
          { type: 'toolCall', callId: 'c1' },
          { type: 'thinking', text: 'after' },
        ],
        1,
      ),
    ).toBe(false)
    expect(
      isBetweenThinkingBlocks(
        [
          { type: 'thinking', text: 'before' },
          { type: 'text', text: 'visible' },
          { type: 'toolCall', callId: 'c1' },
        ],
        2,
      ),
    ).toBe(false)
    expect(
      isBetweenThinkingBlocks(
        [
          { type: 'thinking', text: 'before' },
          { type: 'toolCall', callId: 'c1' },
          { type: 'text', text: 'visible' },
          { type: 'thinking', text: 'later' },
        ],
        1,
      ),
    ).toBe(false)
    expect(
      isBetweenThinkingBlocks(
        [
          { type: 'thinking', text: 'before' },
          { type: 'toolCall', callId: 'c1' },
        ],
        1,
      ),
    ).toBe(false)
    expect(
      isBetweenThinkingBlocks(
        [
          { type: 'thinking', text: 'before' },
          { type: 'toolCall', callId: 'c1' },
          { type: 'thinking', text: '  ' },
        ],
        1,
      ),
    ).toBe(false)
    expect(
      isBetweenThinkingBlocks(
        [
          { type: 'thinking', text: '  ' },
          { type: 'toolCall', callId: 'c1' },
        ],
        1,
      ),
    ).toBe(false)
    expect(
      isBetweenThinkingBlocks(
        [
          { type: 'text', text: '' },
          { type: 'toolCall', callId: 'c1' },
          { type: 'thinking', text: 'after' },
        ],
        1,
      ),
    ).toBe(false)
  })

  it('detects active artifact drafts, superseded failures and prominence', () => {
    const call = makeToolCall({
      callId: 'draft-1',
      toolName: 'artifact.create',
      status: 'completed',
      artifactOperation: 'draft',
    })
    expect(isActiveArtifactDraft(call, [call], false)).toBe(false)
    expect(isActiveArtifactDraft(makeToolCall({ ...call, status: 'failed' }), [call], true)).toBe(false)
    expect(isActiveArtifactDraft(makeToolCall({ ...call, outcomeUncertain: true }), [call], true)).toBe(false)
    expect(isActiveArtifactDraft(makeToolCall({ ...call, artifactOperation: 'create' }), [call], true)).toBe(false)
    // Idx -1 -> active draft.
    expect(isActiveArtifactDraft(call, [makeToolCall({ callId: 'other' })], true)).toBe(true)

    const withArtifactId = makeToolCall({
      callId: 'draft-2',
      toolName: 'artifact.patch',
      status: 'completed',
      artifactOperation: 'draft',
      artifactId: 'art-1',
    })
    expect(isActiveArtifactDraft(withArtifactId, [withArtifactId], true)).toBe(true)
    expect(
      isActiveArtifactDraft(
        withArtifactId,
        [withArtifactId, makeToolCall({ callId: 'next', status: 'completed', artifactId: 'art-1' })],
        true,
      ),
    ).toBe(false)
    expect(
      isActiveArtifactDraft(
        withArtifactId,
        [withArtifactId, makeToolCall({ callId: 'next', status: 'running', artifactId: 'art-1' })],
        true,
      ),
    ).toBe(true)
    expect(
      isActiveArtifactDraft(
        withArtifactId,
        [withArtifactId, makeToolCall({ callId: 'next', status: 'completed', artifactId: 'art-2' })],
        true,
      ),
    ).toBe(true)

    const noArtifactId = { ...call, artifactId: null }
    const superseding = (overrides: Partial<ToolCallSummary>) =>
      makeToolCall({ callId: 'next', status: 'completed', ...overrides })
    expect(isActiveArtifactDraft(noArtifactId, [noArtifactId, superseding({ toolName: 'artifact.create', artifactOperation: 'create' })], true)).toBe(false)
    expect(isActiveArtifactDraft(noArtifactId, [noArtifactId, superseding({ toolName: 'artifact.update', artifactOperation: 'update' })], true)).toBe(false)
    expect(isActiveArtifactDraft(noArtifactId, [noArtifactId, superseding({ toolName: 'artifact.create', artifactOperation: 'draft' })], true)).toBe(false)
    expect(isActiveArtifactDraft(noArtifactId, [noArtifactId, superseding({ toolName: 'artifact.create', artifactOperation: 'read' })], true)).toBe(true)
    expect(isActiveArtifactDraft(noArtifactId, [noArtifactId, superseding({ toolName: 'web.search', artifactOperation: 'create' })], true)).toBe(true)
    expect(isActiveArtifactDraft(noArtifactId, [noArtifactId, superseding({ status: 'failed', toolName: 'artifact.create', artifactOperation: 'create' })], true)).toBe(true)

    const failed = makeToolCall({ callId: 'f1', toolName: 'artifact.patch', status: 'failed' })
    expect(isSupersededArtifactFailure(failed, [failed])).toBe(false)
    expect(isSupersededArtifactFailure(failed, [makeToolCall({ callId: 'x' })])).toBe(false)
    expect(
      isSupersededArtifactFailure(failed, [
        failed,
        makeToolCall({ callId: 'c2', toolName: 'artifact.patch', status: 'completed', sideEffectCommitted: true }),
      ]),
    ).toBe(true)
    expect(
      isSupersededArtifactFailure(
        { ...failed, outcomeUncertain: true },
        [failed, makeToolCall({ callId: 'c2', toolName: 'artifact.patch', status: 'completed', sideEffectCommitted: true })],
      ),
    ).toBe(false)
    expect(isSupersededArtifactFailure(makeToolCall({ status: 'failed', toolName: 'web.search' }), [])).toBe(false)

    expect(isProminentToolCall(makeToolCall({ status: 'completed', sideEffectCommitted: true, artifactOperation: 'create' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'completed', sideEffectCommitted: true, artifactOperation: 'update' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'completed', sideEffectCommitted: true, artifactOperation: 'read' }))).toBe(false)
    expect(isProminentToolCall(makeToolCall({ status: 'completed', outcomeUncertain: true }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'preparing' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'awaitingApproval' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'running' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'failed' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'cancelled' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'rejected' }))).toBe(true)
    expect(isProminentToolCall(makeToolCall({ status: 'completed', computeResult: {} as ComputeResultDetail }))).toBe(true)
  })

  it('maps summaries, status labels and render visibility', () => {
    expect(toolSummaryText(makeToolCall({ summary: 'hello' }), true)).toBe('正在整理作品，尚未保存。')
    expect(toolSummaryText(makeToolCall({ toolName: 'artifact.read', outcomeUncertain: true, summary: 'x' }))).toBe(
      '暂时无法查看作品，请稍后重试。',
    )
    expect(toolSummaryText(makeToolCall({ toolName: 'artifact.list', outcomeUncertain: true, summary: 'x' }))).toBe(
      '暂时无法查看作品，请稍后重试。',
    )
    expect(toolSummaryText(makeToolCall({ toolName: 'artifact.create', outcomeUncertain: true, summary: 'x' }))).toBe(
      '暂时无法确认是否已保存，请先查看作品列表。',
    )
    expect(toolSummaryText(makeToolCall({ summary: 'normal' }))).toBe('normal')
    expect(toolSummaryText(makeToolCall({ summary: null as unknown as string }))).toBe('')

    expect(toolStatusLabel(makeToolCall({ toolName: 'artifact.create' }), true)).toBe('编排中')
    expect(toolStatusLabel(makeToolCall({ toolName: 'artifact.create', outcomeUncertain: true }))).toBe('待确认')
    expect(toolStatusLabel(makeToolCall({ toolName: 'artifact.create', status: 'failed' }))).toBe('未完成')
    expect(toolStatusLabel(makeToolCall({ status: 'completed', outcomeUncertain: true }))).toBe('结果不确定')
    expect(toolStatusLabel(makeToolCall({ status: 'preparing' }))).toBe('准备中')
    expect(toolStatusLabel(makeToolCall({ status: 'awaitingApproval' }))).toBe('等待授权')
    expect(toolStatusLabel(makeToolCall({ status: 'running' }))).toBe('使用中')
    expect(toolStatusLabel(makeToolCall({ status: 'completed' }))).toBe('已完成')
    expect(toolStatusLabel(makeToolCall({ status: 'rejected' }))).toBe('已拒绝')
    expect(toolStatusLabel(makeToolCall({ status: 'failed' }))).toBe('失败')
    expect(toolStatusLabel(makeToolCall({ status: 'cancelled' }))).toBe('已取消')
    expect(toolStatusLabel(makeToolCall({ status: 'weird' as ToolCallSummary['status'] }))).toBe('处理中')

    const call = makeToolCall({ callId: 'c', status: 'running' })
    const blocks: Message['blocks'] = [{ type: 'toolCall', callId: 'c' }]
    expect(shouldRenderToolCallBlock(undefined, blocks, 0, [call], true)).toBe(true)
    expect(shouldRenderToolCallBlock(undefined, blocks, 0, [call], false)).toBe(false)
    expect(shouldRenderToolCallBlock(call, blocks, 0, [call], false)).toBe(true)
    expect(shouldRenderToolCallBlock(makeToolCall({ status: 'cancelled' }), blocks, 0, [], false)).toBe(true)
    expect(shouldRenderToolCallBlock(makeToolCall({ status: 'weird' as ToolCallSummary['status'] }), blocks, 0, [], false)).toBe(false)
    expect(
      shouldRenderToolCallBlock(
        makeToolCall({ status: 'weird' as ToolCallSummary['status'] }),
        [
          { type: 'thinking', text: 'before' },
          { type: 'toolCall', callId: 'c' },
          { type: 'thinking', text: 'after' },
        ],
        1,
        [],
        false,
      ),
    ).toBe(true)
    expect(
      shouldRenderToolCallBlock(
        makeToolCall({ status: 'completed' }),
        blocks,
        0,
        [],
        false,
      ),
    ).toBe(true)
    expect(
      shouldRenderToolCallBlock(
        makeToolCall({ status: 'cancelled' }),
        [
          { type: 'thinking', text: 'before' },
          { type: 'toolCall', callId: 'c' },
          { type: 'thinking', text: 'after' },
        ],
        1,
        [],
        false,
      ),
    ).toBe(true)

    const map = new Map([['c', call]])
    expect(hasVisibleMessageContent([{ type: 'thinking', text: '  ' }, { type: 'text', text: '' }], map, [call], new Set())).toBe(false)
    expect(hasVisibleMessageContent([{ type: 'thinking', text: ' x ' }], map, [call], new Set())).toBe(true)
    expect(hasVisibleMessageContent([{ type: 'text', text: 'x' }], map, [call], new Set())).toBe(true)
    expect(hasVisibleMessageContent([{ type: 'toolCall', callId: 'c' }], map, [call], new Set(['c']))).toBe(true)
    expect(
      hasVisibleMessageContent(
        [{ type: 'weird' } as unknown as Message['blocks'][number]],
        map,
        [call],
        new Set(),
      ),
    ).toBe(false)
  })
})

describe('auto-scroll remaining branches', () => {
  it('covers quantized scroll steps and wheel/scroll resolutions', () => {
    expect(resolveQuantizedStep(10, 12, 10, 100)).toEqual({ fallbackTarget: 12, reachedEnd: false })
    expect(resolveQuantizedStep(10, 10.2, 10, 100)).toEqual({ fallbackTarget: 11, reachedEnd: false })
    expect(resolveQuantizedStep(10, 12, 10, 10)).toEqual({ fallbackTarget: null, reachedEnd: true })
    expect(resolveQuantizedStep(10, 12, 11.5, 100)).toEqual({ fallbackTarget: null, reachedEnd: false })
    expect(resolveQuantizedStep(10, 99.8, 11, 100)).toEqual({ fallbackTarget: null, reachedEnd: false })
    expect(resolveQuantizedStep(10, 50, 99.6, 100)).toEqual({ fallbackTarget: null, reachedEnd: true })

    expect(distanceFromBottom({ scrollTop: 100, scrollHeight: 200, clientHeight: 50 })).toBe(50)
    expect(distanceFromBottom({ scrollTop: 300, scrollHeight: 200, clientHeight: 50 })).toBe(0)

    const base: AutoScrollSnapshot = {
      stick: true,
      lastScrollTop: 50,
      lastScrollHeight: 200,
      programmaticScrollTop: null,
      animActive: false,
    }
    expect(
      resolveScrollEvent(
        { ...base, programmaticScrollTop: 100, animActive: true },
        { scrollTop: 100.5, scrollHeight: 200, clientHeight: 100 },
        48,
      ),
    ).toEqual({ stick: true, cancelAnimation: false, shouldReengageAnimation: false, programmaticScrollTop: 100 })
    expect(
      resolveScrollEvent(
        { ...base, programmaticScrollTop: 100, animActive: false },
        { scrollTop: 100, scrollHeight: 200, clientHeight: 100 },
        48,
      ).programmaticScrollTop,
    ).toBeNull()
    expect(
      resolveScrollEvent(
        base,
        { scrollTop: 90, scrollHeight: 150, clientHeight: 60 },
        48,
      ),
    ).toEqual({ stick: true, cancelAnimation: false, shouldReengageAnimation: false, programmaticScrollTop: null })
    expect(
      resolveScrollEvent(
        base,
        { scrollTop: 10, scrollHeight: 200, clientHeight: 100 },
        48,
      ),
    ).toEqual({ stick: false, cancelAnimation: true, shouldReengageAnimation: false, programmaticScrollTop: null })
    expect(
      resolveScrollEvent(
        { ...base, stick: false },
        { scrollTop: 80, scrollHeight: 200, clientHeight: 100 },
        48,
      ),
    ).toEqual({ stick: true, cancelAnimation: false, shouldReengageAnimation: true, programmaticScrollTop: null })
    expect(
      resolveScrollEvent(
        { ...base, stick: false },
        { scrollTop: 99, scrollHeight: 200, clientHeight: 100 },
        48,
      ),
    ).toEqual({ stick: true, cancelAnimation: false, shouldReengageAnimation: false, programmaticScrollTop: null })
    expect(
      resolveScrollEvent(
        base,
        { scrollTop: 55, scrollHeight: 300, clientHeight: 100 },
        48,
      ),
    ).toEqual({ stick: true, cancelAnimation: false, shouldReengageAnimation: true, programmaticScrollTop: null })
    expect(
      resolveScrollEvent(
        { ...base, stick: true, animActive: true },
        { scrollTop: 55, scrollHeight: 300, clientHeight: 100 },
        48,
      ).shouldReengageAnimation,
    ).toBe(false)
    expect(
      resolveScrollEvent(
        { ...base, stick: false },
        { scrollTop: 55, scrollHeight: 300, clientHeight: 100 },
        48,
      ),
    ).toEqual({ stick: false, cancelAnimation: false, shouldReengageAnimation: false, programmaticScrollTop: null })

    expect(resolveWheelIntent(-1, { scrollTop: 10, scrollHeight: 300, clientHeight: 100 }, 48)).toBe('detach')
    expect(resolveWheelIntent(-1, { scrollTop: 0, scrollHeight: 300, clientHeight: 100 }, 48)).toBe('none')
    expect(resolveWheelIntent(1, { scrollTop: 200, scrollHeight: 300, clientHeight: 100 }, 48)).toBe('attach')
    expect(resolveWheelIntent(1, { scrollTop: 0, scrollHeight: 300, clientHeight: 100 }, 48)).toBe('none')
    expect(resolveWheelIntent(0, { scrollTop: 0, scrollHeight: 300, clientHeight: 100 }, 48)).toBe('none')

    expect(shouldAbortAnimationBeforeWrite(10, 50, { scrollTop: 10, scrollHeight: 300, clientHeight: 100 })).toBe(true)
    expect(shouldAbortAnimationBeforeWrite(10, 50, { scrollTop: 200, scrollHeight: 300, clientHeight: 100 })).toBe(false)
    expect(shouldAbortAnimationBeforeWrite(50, 50, { scrollTop: 50, scrollHeight: 300, clientHeight: 100 })).toBe(false)
    expect(estimateTokens('中文abc')).toBeGreaterThan(0)
    expect(resolveBlockReasoningTokens(2, 100)).toBeNull()
    expect(resolveBlockReasoningTokens(1, null)).toBeNull()
    expect(resolveBlockReasoningTokens(1, 0)).toBeNull()
    expect(resolveBlockReasoningTokens(1, 42)).toBe(42)
  })

  it('detects scrollable descendants in the wheel direction', () => {
    const boundary = document.createElement('div')
    const wrapper = document.createElement('div')
    const scrollable = document.createElement('div')
    const leaf = document.createElement('span')
    const hidden = document.createElement('div')
    boundary.appendChild(wrapper)
    wrapper.appendChild(scrollable)
    scrollable.appendChild(leaf)
    wrapper.appendChild(hidden)
    document.body.appendChild(boundary)

    Object.defineProperty(scrollable, 'scrollHeight', { value: 200, configurable: true })
    Object.defineProperty(scrollable, 'clientHeight', { value: 100, configurable: true })
    Object.defineProperty(scrollable, 'scrollTop', { value: 50, configurable: true, writable: true })
    Object.defineProperty(hidden, 'scrollHeight', { value: 200, configurable: true })
    Object.defineProperty(hidden, 'clientHeight', { value: 100, configurable: true })
    hidden.style.overflowY = 'hidden'
    scrollable.style.overflowY = 'auto'

    expect(hasScrollableDescendantInDirection(leaf, boundary, 0)).toBe(false)
    expect(hasScrollableDescendantInDirection(null, boundary, -1)).toBe(false)
    expect(hasScrollableDescendantInDirection(boundary, boundary, -1)).toBe(false)
    expect(hasScrollableDescendantInDirection(leaf, boundary, -1)).toBe(true)
    expect(hasScrollableDescendantInDirection(leaf, boundary, 1)).toBe(true)
    scrollable.scrollTop = 0
    expect(hasScrollableDescendantInDirection(leaf, boundary, -1)).toBe(false)
    scrollable.scrollTop = 100
    expect(hasScrollableDescendantInDirection(leaf, boundary, 1)).toBe(false)
    expect(hasScrollableDescendantInDirection(hidden, boundary, -1)).toBe(false)

    scrollable.style.overflowY = 'scroll'
    scrollable.scrollTop = 50
    expect(hasScrollableDescendantInDirection(leaf, boundary, -1)).toBe(true)
    scrollable.style.overflowY = 'overlay'
    expect(hasScrollableDescendantInDirection(leaf, boundary, -1)).toBe(true)
    scrollable.style.overflowY = 'hidden'
    expect(hasScrollableDescendantInDirection(leaf, boundary, -1)).toBe(false)

    const short = document.createElement('div')
    short.style.overflowY = 'auto'
    Object.defineProperty(short, 'scrollHeight', { value: 100, configurable: true })
    Object.defineProperty(short, 'clientHeight', { value: 100, configurable: true })
    boundary.appendChild(short)
    expect(hasScrollableDescendantInDirection(short, boundary, 1)).toBe(false)
    boundary.remove()
  })
})

describe('thinking-metrics remaining branches', () => {
  it('covers incremental estimation and animated number stepping', () => {
    const first = estimateTokensIncremental('你好ab', null)
    expect(first).toEqual({ text: '你好ab', cjk: 2, other: 2, tokens: 3 })
    expect(estimateTokensIncremental('你好ab', first)).toBe(first)
    const next = estimateTokensIncremental('你好abcd', first)
    expect(next).toEqual({ text: '你好abcd', cjk: 2, other: 4, tokens: 3 })
    // High surrogate boundary at the end of previous text forces full rescan.
    const emojiStart = estimateTokensIncremental('a\uD83D', null)
    const emojiComplete = estimateTokensIncremental('a\uD83D\uDE00', emojiStart)
    expect(emojiComplete.cjk).toBe(0)
    expect(emojiComplete.other).toBe(2)
    expect(estimateTokensIncremental('other', first).text).toBe('other')
    expect(estimateTokens('a b c d e')).toBe(Math.ceil(5 / 4))

    expect(easeOutCubic(-1)).toBe(0)
    expect(easeOutCubic(2)).toBe(1)
    expect(easeOutCubic(0.5)).toBeCloseTo(0.875)
    expect(tweenValue(0, 100, 0.5)).toBeCloseTo(87.5)
    expect(tweenDurationMs(0)).toBe(0)
    expect(tweenDurationMs(100)).toBe(280)
    expect(tweenDurationMs(1_000_000)).toBe(480)
    expect(easeScrollTop(0, 10)).toBeCloseTo(2.8)
    expect(easeScrollTop(9.9, 10)).toBe(10)
    expect(stepAnimatedNumber(10, NaN, 16)).toEqual({ value: 10, settled: true })
    expect(stepAnimatedNumber(NaN, NaN, 16)).toEqual({ value: 0, settled: true })
    expect(stepAnimatedNumber(NaN, 5, 16)).toEqual({ value: 5, settled: true })
    expect(stepAnimatedNumber(10, 10.2, 16)).toEqual({ value: 10.2, settled: true })
    expect(stepAnimatedNumber(10, 200, 501)).toEqual({ value: 200, settled: true })
    expect(stepAnimatedNumber(0, 1000, Number.NaN)).toEqual({
      value: stepAnimatedNumber(0, 1000, 16.67).value,
      settled: false,
    })
    expect(stepAnimatedNumber(0, 1000, 0).settled).toBe(false)
    expect(stepAnimatedNumber(0, 1000, 500).settled).toBe(false)
    expect(stepAnimatedNumber(0.4, 1.0, 100)).toEqual({ value: 1.0, settled: true })
    expect(stepAnimatedNumber(0, 100, 16).settled).toBe(false)
  })

  it('drives useAnimatedNumber through snap, reduced-motion, rAF follow-up and cleanup', () => {
    let rafCallbacks = new Map<number, FrameRequestCallback>()
    let rafId = 0
    const cancelled: number[] = []
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafId += 1
      rafCallbacks.set(rafId, cb)
      return rafId
    }) as typeof requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      cancelled.push(id)
      rafCallbacks.delete(id)
    }) as typeof cancelAnimationFrame

    function Probe({ target }: { target: number }) {
      const value = useAnimatedNumber(target)
      return <span data-testid="value">{value}</span>
    }

    window.matchMedia = makeReducedMotionMatchMedia(false)
    const { rerender, unmount } = render(<Probe target={5.2} />)
    expect(screen.getByTestId('value').textContent).toBe('5')

    // Start a rAF animation toward a far target.
    rerender(<Probe target={100} />)
    expect(rafCallbacks.size).toBe(1)
    const runFrame = (ts: number) => {
      const pending = [...rafCallbacks.entries()]
      expect(pending).toHaveLength(1)
      const [id, cb] = pending[0]!
      rafCallbacks.delete(id)
      act(() => {
        cb(ts)
      })
    }
    runFrame(1000)
    // First frame produced a partial value and scheduled the next frame.
    expect(screen.getByTestId('value').textContent).not.toBe('100')
    expect(rafCallbacks.size).toBe(1)

    // Retarget while the loop is running: no new rAF is scheduled.
    rerender(<Probe target={200} />)
    expect(rafCallbacks.size).toBe(1)
    runFrame(1016)
    expect(rafCallbacks.size).toBe(1)
    // A long frame gap snaps directly to target and settles.
    runFrame(3000)
    expect(screen.getByTestId('value').textContent).toBe('200')
    expect(rafCallbacks.size).toBe(0)

    // Reduced-motion path cancels an in-flight frame and snaps.
    rerender(<Probe target={500} />)
    expect(rafCallbacks.size).toBe(1)
    window.matchMedia = makeReducedMotionMatchMedia(true)
    rerender(<Probe target={777} />)
    expect(cancelled.length).toBeGreaterThan(0)
    expect(screen.getByTestId('value').textContent).toBe('777')
    expect(rafCallbacks.size).toBe(0)

    // Non-reduced motion, target close enough to snap without scheduling a frame.
    window.matchMedia = makeReducedMotionMatchMedia(false)
    rerender(<Probe target={777.2} />)
    expect(screen.getByTestId('value').textContent).toBe('777')
    expect(rafCallbacks.size).toBe(0)

    // Cleanup cancels an active frame on unmount.
    rerender(<Probe target={50} />)
    expect(rafCallbacks.size).toBe(1)
    unmount()
    expect(cancelled.length).toBeGreaterThan(0)
    expect(rafCallbacks.size).toBe(0)
  })
})

describe('animated icons', () => {
  it('maps thinking intensity across budget, string and fallback scales', () => {
    const budget = (tokens: number): ThinkingOption => ({
      id: `b${tokens}`,
      label: String(tokens),
      setting: { kind: 'budget', tokens },
    })
    const level = (id: string, value: string): ThinkingOption => ({
      id,
      label: value,
      setting: { kind: 'level', value },
    })
    expect(resolveThinkingIntensity([], 'x')).toBe(0)
    expect(resolveThinkingIntensity([budget(100)], null)).toBe(0)
    expect(resolveThinkingIntensity([budget(100)], 'missing')).toBe(0)
    expect(resolveThinkingIntensity([budget(0)], 'b0')).toBe(0)
    expect(resolveThinkingIntensity([budget(2048)], 'b2048')).toBe(1)
    expect(resolveThinkingIntensity([budget(4096)], 'b4096')).toBe(2)
    expect(resolveThinkingIntensity([budget(16384)], 'b16384')).toBe(3)
    expect(resolveThinkingIntensity([budget(16385)], 'b16385')).toBe(4)

    const word = (value: string) => [level('x', value)]
    expect(resolveThinkingIntensity(word(' OFF '), 'x')).toBe(0)
    expect(resolveThinkingIntensity(word('none'), 'x')).toBe(0)
    expect(resolveThinkingIntensity(word('disabled'), 'x')).toBe(0)
    expect(resolveThinkingIntensity(word('minimal'), 'x')).toBe(1)
    expect(resolveThinkingIntensity(word('min'), 'x')).toBe(1)
    expect(resolveThinkingIntensity(word('low'), 'x')).toBe(1)
    expect(resolveThinkingIntensity(word('medium'), 'x')).toBe(2)
    expect(resolveThinkingIntensity(word('med'), 'x')).toBe(2)
    expect(resolveThinkingIntensity(word('moderate'), 'x')).toBe(2)
    expect(resolveThinkingIntensity(word('balanced'), 'x')).toBe(2)
    expect(resolveThinkingIntensity(word('high'), 'x')).toBe(3)
    expect(resolveThinkingIntensity(word('xhigh'), 'x')).toBe(4)
    expect(resolveThinkingIntensity(word('max'), 'x')).toBe(4)
    expect(resolveThinkingIntensity(word('maximum'), 'x')).toBe(4)
    expect(resolveThinkingIntensity(word('very_high'), 'x')).toBe(4)
    expect(resolveThinkingIntensity(word('custom'), 'x')).toBe(2)

    const options = [0, 1, 2, 3, 4].map((i) => level(`o${i}`, 'custom'))
    expect(resolveThinkingIntensity(options, 'o0')).toBe(1)
    expect(resolveThinkingIntensity(options, 'o1')).toBe(1)
    expect(resolveThinkingIntensity(options, 'o2')).toBe(2)
    expect(resolveThinkingIntensity(options, 'o3')).toBe(3)
    expect(resolveThinkingIntensity(options, 'o4')).toBe(4)
  })

  it('renders thinking bulb states and globe icon states', () => {
    window.matchMedia = makeReducedMotionMatchMedia(false)
    const { rerender, container, unmount: unmountBulb } = render(<AnimatedThinkingBulb intensity={0} active={false} />)
    expect(container.querySelector('.text-muted-foreground')).toBeTruthy()

    rerender(<AnimatedThinkingBulb intensity={2} active={false} className="extra" size="sm" />)
    expect(container.querySelector('.text-warning')).toBeTruthy()
    rerender(<AnimatedThinkingBulb intensity={1} active={false} size="sm" />)
    expect(container.querySelector('.text-warning\\/80')).toBeTruthy()
    rerender(<AnimatedThinkingBulb intensity={0} active size="sm" />)
    expect(container.querySelector('.muse-thinking-active')).toBeTruthy()
    expect(container.querySelector('.text-warning')).toBeTruthy()
    rerender(<AnimatedThinkingBulb intensity={0} active={false} size="sm" />)
    expect(container.querySelector('.muse-thinking-active')).toBeNull()

    // Reduced motion suppresses pulse animation and active class (fresh mount reads the motion preference).
    unmountBulb()
    prefersReducedMotion.current = true
    const reduced = render(<AnimatedThinkingBulb intensity={3} active size="sm" />)
    expect(reduced.container.querySelector('.muse-thinking-active')).toBeNull()
    expect(reduced.container.querySelector('.text-warning')).toBeTruthy()
    reduced.unmount()
    prefersReducedMotion.current = false

    const globe = render(<AnimatedGlobeIcon spinCount={0} active={false} />)
    expect(globe.container.querySelector('.muse-searching')).toBeNull()
    expect(globe.container.querySelector('.muse-search-toggle')).toBeNull()
    globe.rerender(<AnimatedGlobeIcon spinCount={1} active searching size="xs" className="extra" />)
    expect(globe.container.querySelector('.muse-searching')).toBeTruthy()
    globe.rerender(<AnimatedGlobeIcon spinCount={2} active={false} searching={false} />)
    expect(globe.container.querySelector('.muse-search-toggle')).toBeTruthy()
  })
})

describe('model picker', () => {
  it('groups models with protocol meta and secondary remote ids, and selects', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string) => {})
    const openai: Provider = {
      id: 'p1',
      presetId: null,
      name: 'OpenAI',
      protocol: 'openai-chat',
      baseUrl: 'https://api.openai.com/v1',
      authMode: 'api-key',
      accountMeta: null,
      enabled: true,
      hasKey: true,
      createdAt: 1,
    }
    const anthropic: Provider = {
      ...openai,
      id: 'p2',
      name: 'Claude',
      protocol: 'anthropic',
    }
    const custom: Provider = {
      ...openai,
      id: 'p3',
      name: 'Custom',
      protocol: 'custom-proto' as Provider['protocol'],
    }
    const models = (pid: string): Model[] => [
      { id: `${pid}-m1`, providerId: pid, remoteId: 'm1', name: 'm1' },
      { id: `${pid}-m2`, providerId: pid, remoteId: 'remote-2', name: 'Friendly' },
    ]
    const { rerender } = render(
      <ModelPicker
        groups={[
          { provider: openai, models: models('p1') },
          { provider: anthropic, models: models('p2') },
          { provider: custom, models: models('p3') },
        ]}
        value="p1-m1"
        onChange={onChange}
      />,
    )
    const trigger = screen.getByRole('combobox', { name: '选择模型' })
    expect(trigger.textContent).toContain('m1')
    await user.click(trigger)
    expect(screen.getByText('OpenAI')).toBeTruthy()
    expect(screen.getByText('Claude')).toBeTruthy()
    expect(screen.getByText('Anthropic')).toBeTruthy()
    expect(screen.getByText('Custom')).toBeTruthy()
    expect(screen.getAllByText('custom-proto').length).toBeGreaterThan(0)
    const friendly = screen.getAllByRole('option', { name: /Friendly/ })[0]!
    expect(friendly.textContent).toContain('remote-2')
    await user.click(friendly)
    expect(onChange).toHaveBeenCalledWith('p1-m2')

    rerender(<ModelPicker groups={[]} value={null} onChange={onChange} />)
    expect(trigger).toBeTruthy()
  })
})

describe('PythonResultCard remaining branches', () => {
  function makeResult(overrides: Partial<ComputeResultDetail> = {}): ComputeResultDetail {
    return {
      code: 'print(1)',
      inputLabel: '销售表',
      inputSha256: 'abcdef0123456789',
      status: 'ok',
      stdout: '1\n',
      stderr: '',
      structuredResult: { answer: 1 },
      durationMs: 12,
      runtimeVersion: 'python 3.12',
      truncated: false,
      verified: true,
      ...overrides,
    }
  }

  it('renders verified cards collapsed by default, then expands details', async () => {
    const user = userEvent.setup()
    render(
      <PythonResultCard
        result={makeResult({
          stdout: '1\n',
          stderr: 'warn',
          truncated: true,
          structuredResult: { a: 1 },
        })}
        className="extra"
      />,
    )
    expect(screen.getByText('已通过代码验证')).toBeTruthy()
    expect(screen.queryByText('执行代码')).toBeNull()
    expect(screen.getByText(/销售表/)).toBeTruthy()
    expect(screen.getByTitle('销售表 (校验指纹: abcdef01)')).toBeTruthy()
    await user.click(screen.getByRole('button'))
    expect(screen.getByText('执行代码')).toBeTruthy()
    expect(screen.getByText('结构化结果 (JSON)')).toBeTruthy()
    expect(screen.getByText('标准输出')).toBeTruthy()
    expect(screen.getByText('错误输出')).toBeTruthy()
    expect(screen.getByText('输出已截断')).toBeTruthy()
    expect(screen.getByText('输入 #abcdef01')).toBeTruthy()
    expect(screen.getByText('python 3.12')).toBeTruthy()

    // Collapsing again hides details.
    await user.click(screen.getByRole('button'))
    expect(screen.queryByText('执行代码')).toBeNull()
  })

  it('renders every unverified status icon and handles missing optional fields', () => {
    const statuses: Array<[ComputeResultDetail['status'], string]> = [
      ['ok', '输出超限已截断'],
      ['syntaxError', '语法错误'],
      ['runtimeError', '运行错误'],
      ['timeout', '超时已终止'],
      ['memoryLimit', '超出内存限制'],
      ['outputLimit', '输出超限已截断'],
      ['cancelled', '已取消'],
    ]
    for (const [status, label] of statuses) {
      const view = render(
        <PythonResultCard
          result={makeResult({
            verified: false,
            status,
            inputLabel: null,
            inputSha256: null,
            stdout: '   ',
            stderr: ' ',
            structuredResult: undefined,
            truncated: false,
          })}
        />,
      )
      expect(view.getByText(label)).toBeTruthy()
      expect(view.queryByText('输入 #')).toBeNull()
      expect(view.queryByText('结构化结果 (JSON)')).toBeNull()
      view.unmount()
    }

    // Non-serializable structured result falls back to String().
    const cyclic: Record<string, unknown> = { a: 1 }
    cyclic.self = cyclic
    render(
      <PythonResultCard
        result={makeResult({
          verified: false,
          status: 'timeout',
          inputLabel: '明细',
          inputSha256: null,
          structuredResult: cyclic,
          stdout: '',
          stderr: '',
        })}
        defaultOpen
      />,
    )
    expect(screen.getByText('[object Object]')).toBeTruthy()
    expect(screen.getByTitle('明细')).toBeTruthy()
  })
})

describe('TaskProgressCard remaining branches', () => {
  function makeStep(overrides: Partial<TaskProgressStep> = {}): TaskProgressStep {
    return {
      id: 'step-1',
      seq: 1,
      title: '步骤',
      status: 'pending',
      detail: null,
      toolCallId: null,
      sideEffectCommitted: false,
      updatedAt: 1,
      ...overrides,
    }
  }

  function makeTask(overrides: Partial<ConversationTask> = {}): ConversationTask {
    return {
      id: 'task-1',
      conversationId: 'conv-1',
      title: '任务',
      status: 'pending',
      requestId: null,
      assistantMessageId: null,
      completedCount: 0,
      totalCount: 2,
      steps: [],
      createdAt: 1,
      updatedAt: 1,
      ...overrides,
    }
  }

  it('exposes status helpers, progress math and collapsed hints for every status', () => {
    const statuses: TaskStepStatus[] = ['pending', 'running', 'completed', 'failed', 'cancelled', 'interrupted']
    expect(statuses.map(taskStatusLabel)).toEqual(['待开始', '执行中', '已完成', '已失败', '已取消', '已中断'])
    expect(statuses.map(isTaskTerminal)).toEqual([false, false, true, true, true, false])
    expect(statuses.map(canResumeTask)).toEqual([false, false, false, true, true, true])
    expect(statuses.map(canCancelTask)).toEqual([false, true, false, false, false, false])
    expect(getTaskProgressPercent(1, 0)).toBe(0)
    expect(getTaskProgressPercent(3, 2)).toBe(100)
    expect(getTaskProgressPercent(-1, 2)).toBe(0)
    expect(getTaskProgressPercent(1, 3)).toBe(33)

    expect(getCollapsedStepHint(makeTask())).toBeNull()
    const running = makeStep({ id: 'r', status: 'running' })
    const pending = makeStep({ id: 'p', status: 'pending' })
    const interrupted = makeStep({ id: 'i', status: 'interrupted' })
    const failed = makeStep({ id: 'f', status: 'failed' })
    const completed = makeStep({ id: 'c', status: 'completed' })
    expect(getCollapsedStepHint(makeTask({ status: 'running', steps: [pending, running] }))).toEqual(running)
    expect(getCollapsedStepHint(makeTask({ status: 'running', steps: [pending] }))).toEqual(pending)
    expect(getCollapsedStepHint(makeTask({ status: 'running', steps: [completed] }))).toBeNull()
    expect(getCollapsedStepHint(makeTask({ status: 'pending', steps: [completed, pending] }))).toEqual(pending)
    expect(getCollapsedStepHint(makeTask({ status: 'pending', steps: [completed] }))).toBeNull()
    expect(getCollapsedStepHint(makeTask({ status: 'interrupted', steps: [pending, interrupted] }))).toEqual(interrupted)
    expect(getCollapsedStepHint(makeTask({ status: 'interrupted', steps: [pending] }))).toEqual(pending)
    expect(getCollapsedStepHint(makeTask({ status: 'interrupted', steps: [completed] }))).toBeNull()
    expect(getCollapsedStepHint(makeTask({ status: 'failed', steps: [completed, failed] }))).toEqual(failed)
    expect(getCollapsedStepHint(makeTask({ status: 'failed', steps: [completed] }))).toBeNull()
    expect(getCollapsedStepHint(makeTask({ status: 'completed', steps: [completed] }))).toBeNull()
    expect(getCollapsedStepHint(makeTask({ status: 'cancelled', steps: [pending] }))).toBeNull()
  })

  it('renders every step status icon, badge tone, progress color, hint and action', async () => {
    const user = userEvent.setup()
    const statuses: TaskStepStatus[] = ['pending', 'running', 'completed', 'failed', 'cancelled', 'interrupted']
    const steps = statuses.map((status, idx) =>
      makeStep({
        id: `s-${status}`,
        seq: idx + 1,
        title: `标题 ${status}`,
        status,
        detail: idx % 2 === 0 ? `详情 ${status}` : null,
        sideEffectCommitted: status === 'completed',
      }),
    )
    const first = render(
      <TaskProgressCard
        task={makeTask({ status: 'running', completedCount: 1, totalCount: 3, steps, title: '运行中' })}
        defaultExpanded
        onCancel={() => {}}
        onResume={() => {}}
        onDismiss={() => {}}
        busy
      />,
    )
    expect(screen.getByText('1. 标题 pending')).toBeTruthy()
    expect(screen.getByText('详情 pending')).toBeTruthy()
    expect(screen.getByText('已执行')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '关闭' })).toBeNull()
    expect((screen.getByRole('button', { name: '取消' }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.queryByRole('button', { name: '继续任务' })).toBeNull()
    first.unmount()

    // Collapsed hint uses the pending step and shows its detail.
    const hinted = render(
      <TaskProgressCard
        task={makeTask({
          status: 'running',
          completedCount: 0,
          totalCount: 2,
          steps: [makeStep({ id: 'p', seq: 2, title: '待办步骤', status: 'pending', detail: '提示详情' })],
        })}
      />,
    )
    expect(screen.getByText('2. 待办步骤')).toBeTruthy()
    expect(screen.getByText(/提示详情/)).toBeTruthy()
    expect(screen.queryByRole('button', { name: '取消' })).toBeNull()
    expect(screen.queryByRole('button', { name: '关闭' })).toBeNull()
    hinted.unmount()

    // Collapsed hint without detail (failed status hint) and terminal resume/dismiss actions.
    const failedView = render(
      <TaskProgressCard
        task={makeTask({
          status: 'failed',
          completedCount: 0,
          totalCount: 0,
          steps: [makeStep({ id: 'f', seq: 1, title: '失败步骤', status: 'failed', detail: '   ' })],
        })}
        onResume={() => {}}
        onDismiss={() => {}}
      />,
    )
    expect(screen.getByText(/1\. 失败步骤/)).toBeTruthy()
    expect(screen.getByRole('button', { name: '继续任务' })).toBeTruthy()
    expect(screen.getByRole('button', { name: '关闭' })).toBeTruthy()
    failedView.unmount()

    // Each task status yields the matching progress bar color and visible actions.
    for (const status of ['completed', 'interrupted', 'cancelled', 'failed', 'running', 'pending'] as TaskStepStatus[]) {
      const view = render(
        <TaskProgressCard
          task={makeTask({
            id: `task-${status}`,
            status,
            completedCount: 2,
            totalCount: 4,
            steps: [makeStep({ id: 's', status: 'cancelled', detail: 'd' })],
          })}
          onCancel={() => {}}
          onResume={() => {}}
          onDismiss={() => {}}
          defaultExpanded={false}
        />,
      )
      const region = screen.getByRole('region')
      expect(region.getAttribute('aria-label')).toContain('任务进度：')
      const bar = region.querySelector('.h-full') as HTMLElement | null
      expect(bar?.getAttribute('style')).toContain('width: 50%')
      if (status === 'interrupted' || status === 'cancelled' || status === 'failed') {
        expect(screen.getByRole('button', { name: '继续任务' })).toBeTruthy()
      } else {
        expect(screen.queryByRole('button', { name: '继续任务' })).toBeNull()
      }
      if (status === 'completed' || status === 'cancelled' || status === 'failed') {
        expect(screen.getByRole('button', { name: '关闭' })).toBeTruthy()
      } else {
        expect(screen.queryByRole('button', { name: '关闭' })).toBeNull()
      }
      view.unmount()
    }

    // Actions fire without busy state, header toggles expansion, and step details expand.
    const onCancel = mock(() => {})
    const onResume = mock(() => {})
    const onDismiss = mock(() => {})
    const actions = render(
      <TaskProgressCard
        task={makeTask({ status: 'failed', totalCount: 1, completedCount: 1, steps })}
        onCancel={onCancel}
        onResume={onResume}
        onDismiss={onDismiss}
        busy={false}
      />,
    )
    await user.click(screen.getByRole('button', { name: '继续任务' }))
    expect(onResume).toHaveBeenCalledWith('task-1')
    await user.click(screen.getByRole('button', { name: '关闭' }))
    expect(onDismiss).toHaveBeenCalledWith('task-1')
    const toggle = screen
      .getAllByRole('button')
      .find((button) => button.hasAttribute('aria-expanded'))!
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    await user.click(toggle)
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText('1. 标题 pending')).toBeTruthy()
    actions.unmount()

    const running = render(
      <TaskProgressCard
        task={makeTask({ status: 'running', totalCount: 1, steps })}
        onCancel={onCancel}
      />,
    )
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancel).toHaveBeenCalledWith('task-1')
    running.unmount()

    // Collapsed pending task hint without detail text.
    const pending = render(
      <TaskProgressCard
        task={makeTask({
          status: 'pending',
          steps: [makeStep({ id: 'p', seq: 1, title: '待开始步骤', status: 'pending', detail: '' })],
        })}
      />,
    )
    expect(screen.getByText(/待开始步骤/)).toBeTruthy()
    expect(screen.queryByText(/·/)).toBeNull()
    pending.unmount()
  })
})
