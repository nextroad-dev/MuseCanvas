import type { Message, MessageBlock, ToolCallSummary } from '@/lib/contract'

export function safeString(value: unknown): string {
  return typeof value === 'string' ? value : ''
}

export function safeToolCalls(toolCalls: readonly ToolCallSummary[] | null | undefined): ToolCallSummary[] {
  return Array.isArray(toolCalls) ? toolCalls.filter((call): call is ToolCallSummary => Boolean(call && typeof call.callId === 'string')) : []
}

export function isArtifactToolName(toolName: string | null | undefined): boolean {
  return typeof toolName === 'string' && toolName.startsWith('artifact.')
}

export function resolveMessageBlocks(m: Message): MessageBlock[] {
  const toolCalls = safeToolCalls(m.toolCalls)
  if (Array.isArray(m.blocks) && m.blocks.length > 0) {
    const normalized: MessageBlock[] = []
    const seenCalls = new Set<string>()
    for (const block of m.blocks) {
      if (!block || typeof block !== 'object') continue
      if (block.type === 'thinking') {
        normalized.push({ type: 'thinking', text: safeString(block.text) })
      } else if (block.type === 'text') {
        normalized.push({ type: 'text', text: safeString(block.text) })
      } else if (block.type === 'toolCall' && typeof block.callId === 'string' && block.callId.length > 0) {
        seenCalls.add(block.callId)
        normalized.push({ type: 'toolCall', callId: block.callId })
      }
    }
    for (const call of toolCalls) {
      if (!seenCalls.has(call.callId)) {
        seenCalls.add(call.callId)
        normalized.push({ type: 'toolCall', callId: call.callId })
      }
    }
    const reasoning = safeString(m.reasoningContent)
    if (reasoning.trim().length > 0 && !normalized.some((b) => b.type === 'thinking' && b.text.trim().length > 0)) {
      normalized.unshift({ type: 'thinking', text: reasoning })
    }
    const content = safeString(m.content)
    if (content.length > 0 && !normalized.some((b) => b.type === 'text' && b.text.length > 0)) {
      normalized.push({ type: 'text', text: content })
    }
    if (normalized.length > 0) return normalized
  }
  const derived: MessageBlock[] = []
  const reasoning = safeString(m.reasoningContent)
  if (reasoning.trim().length > 0) {
    derived.push({ type: 'thinking', text: reasoning })
  }
  const content = safeString(m.content)
  if (content) {
    derived.push({ type: 'text', text: content })
  }
  for (const call of toolCalls) {
    derived.push({ type: 'toolCall', callId: call.callId })
  }
  return derived
}

export function isBetweenThinkingBlocks(blocks: readonly MessageBlock[], idx: number): boolean {
  let hasThinkingBefore = false
  for (let i = idx - 1; i >= 0; i -= 1) {
    const block = blocks[i]
    if (block.type === 'thinking' && safeString(block.text).trim().length > 0) {
      hasThinkingBefore = true
      break
    }
    if (block.type === 'text' && safeString(block.text).length > 0) break
  }
  if (!hasThinkingBefore) return false
  for (let i = idx + 1; i < blocks.length; i += 1) {
    const block = blocks[i]
    if (block.type === 'thinking' && safeString(block.text).trim().length > 0) return true
    if (block.type === 'text' && safeString(block.text).length > 0) return false
  }
  return false
}

export function isSupersededArtifactFailure(
  call: ToolCallSummary,
  toolCalls: readonly ToolCallSummary[],
): boolean {
  if (!isArtifactToolName(call.toolName) || call.status !== 'failed' || call.outcomeUncertain) {
    return false
  }
  const idx = toolCalls.indexOf(call)
  if (idx < 0) return false
  return toolCalls
    .slice(idx + 1)
    .some(
      (next) =>
        next.toolName === call.toolName &&
        next.status === 'completed' &&
        next.sideEffectCommitted,
    )
}

/**
 * Returns true only for an in-flight, latest completed draft step of an artifact that has not
 * yet been superseded by a later completed draft revision or final committed save.
 * Historical/reloaded drafts, superseded intermediate drafts, and rejected/failed drafts return false.
 */
export function isActiveArtifactDraft(
  call: ToolCallSummary,
  toolCalls: readonly ToolCallSummary[],
  live: boolean,
): boolean {
  if (
    !live ||
    call.status !== 'completed' ||
    call.outcomeUncertain ||
    call.artifactOperation !== 'draft'
  ) {
    return false
  }
  const idx = toolCalls.findIndex((item) => item === call || item.callId === call.callId)
  if (idx < 0) return true
  const rest = toolCalls.slice(idx + 1)
  if (call.artifactId) {
    return !rest.some(
      (next) => next.status === 'completed' && next.artifactId === call.artifactId,
    )
  }
  return !rest.some(
    (next) =>
      next.status === 'completed' &&
      isArtifactToolName(next.toolName) &&
      (next.artifactOperation === 'draft' ||
        next.artifactOperation === 'create' ||
        next.artifactOperation === 'update'),
  )
}

export function isProminentToolCall(call: ToolCallSummary): boolean {
  return (
    call.outcomeUncertain ||
    call.status === 'awaitingApproval' ||
    call.status === 'running' ||
    call.status === 'failed' ||
    call.status === 'cancelled' ||
    call.status === 'rejected' ||
    Boolean(call.computeResult) ||
    (call.status === 'completed' &&
      call.sideEffectCommitted &&
      (call.artifactOperation === 'create' || call.artifactOperation === 'update'))
  )
}

export function toolSummaryText(call: ToolCallSummary, isActiveDraft = false): string {
  if (isActiveDraft) return '正在整理作品，尚未保存。'
  if (isArtifactToolName(call.toolName) && call.outcomeUncertain) {
    return call.toolName === 'artifact.read' || call.toolName === 'artifact.list'
      ? '暂时无法查看作品，请稍后重试。'
      : '暂时无法确认是否已保存，请先查看作品列表。'
  }
  return safeString(call.summary)
}

export function toolStatusLabel(call: ToolCallSummary, isActiveDraft = false): string {
  if (isArtifactToolName(call.toolName)) {
    if (isActiveDraft) return '编排中'
    if (call.outcomeUncertain) return '待确认'
    if (call.status === 'failed') return '未完成'
  }
  if (call.outcomeUncertain) return '结果不确定'
  switch (call.status) {
    case 'awaitingApproval': return '等待授权'
    case 'running': return '执行中'
    case 'completed': return '已完成'
    case 'rejected': return '已拒绝'
    case 'failed': return '失败'
    case 'cancelled': return '已取消'
    default: return '处理中'
  }
}

export function shouldRenderToolCallBlock(
  call: ToolCallSummary | undefined,
  blocks: readonly MessageBlock[],
  blockIdx: number,
  toolCalls: readonly ToolCallSummary[],
  hasPendingApproval: boolean,
): boolean {
  if (hasPendingApproval) return true
  if (!call) return false
  if (isSupersededArtifactFailure(call, toolCalls)) return false
  return (
    call.status === 'completed' ||
    isProminentToolCall(call) ||
    isBetweenThinkingBlocks(blocks, blockIdx)
  )
}

export function hasVisibleMessageContent(
  blocks: readonly MessageBlock[],
  toolCallById: ReadonlyMap<string, ToolCallSummary>,
  toolCalls: readonly ToolCallSummary[],
  approvalCallIds: ReadonlySet<string>,
): boolean {
  return blocks.some((block, idx) => {
    if (block.type === 'thinking') return safeString(block.text).trim().length > 0
    if (block.type === 'text') return safeString(block.text).length > 0
    if (block.type === 'toolCall') {
      return shouldRenderToolCallBlock(
        toolCallById.get(block.callId),
        blocks,
        idx,
        toolCalls,
        approvalCallIds.has(block.callId),
      )
    }
    return false
  })
}
