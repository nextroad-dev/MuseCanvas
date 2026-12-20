import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { Message, ToolCallSummary } from '@/lib/contract'
import {
  canSubmitEditedUserMessage,
  computeUserMessageTruncationImpact,
  needsRollbackConfirm,
} from '@/features/chat/chat-state'

function makeMessage(
  id: string,
  role: Message['role'],
  overrides: Partial<Message> = {},
): Message {
  return {
    id,
    conversationId: 'conv-1',
    role,
    content: role === 'user' ? `提问 ${id}` : `回复 ${id}`,
    reasoningContent: null,
    status: 'done',
    modelId: role === 'assistant' ? 'm-1' : null,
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

function makeArtifactCall(title: string, operation: 'create' | 'update' = 'create'): ToolCallSummary {
  return {
    callId: `call-${title}`,
    toolName: operation === 'create' ? 'artifact.create' : 'artifact.update',
    status: 'completed',
    summary: `已写入 ${title}`,
    sideEffectCommitted: true,
    outcomeUncertain: false,
    artifactId: `art-${title}`,
    artifactVersionId: `ver-${title}`,
    artifactTitle: title,
    artifactType: 'markdown',
    artifactOperation: operation,
  }
}

describe('user message rollback & edit-resend helpers', () => {
  const history: Message[] = [
    makeMessage('u1', 'user'),
    makeMessage('a1', 'assistant', {
      toolCalls: [makeArtifactCall('首版方案', 'create')],
    }),
    makeMessage('u2', 'user'),
    makeMessage('a2', 'assistant', {
      toolCalls: [
        makeArtifactCall('首版方案', 'update'),
        makeArtifactCall('补充图表', 'create'),
      ],
    }),
    makeMessage('u3', 'user'),
    makeMessage('a3', 'assistant'),
  ]

  it('computes multi-turn impact and deduplicates committed artifact titles', () => {
    const impact = computeUserMessageTruncationImpact(history, 'u1')
    expect(impact.afterCount).toBe(5)
    expect(impact.subsequentUserCount).toBe(2)
    expect(impact.committedArtifactWriteCount).toBe(2)
    expect(impact.committedArtifactTitles).toEqual(['首版方案', '补充图表'])
    expect(impact.needsEditConfirm).toBe(true)
  })

  it('does not require modal edit confirm when only overwriting the immediate single reply', () => {
    const impact = computeUserMessageTruncationImpact(history, 'u3')
    expect(impact.afterCount).toBe(1)
    expect(impact.subsequentUserCount).toBe(0)
    expect(impact.committedArtifactWriteCount).toBe(0)
    expect(impact.committedArtifactTitles).toEqual([])
    expect(impact.needsEditConfirm).toBe(false)
  })

  it('returns zero impact when target is the trailing message or missing', () => {
    const loneHistory = [makeMessage('u1', 'user')]
    const lone = computeUserMessageTruncationImpact(loneHistory, 'u1')
    expect(lone.afterCount).toBe(0)
    expect(lone.needsEditConfirm).toBe(false)
    expect(needsRollbackConfirm(lone, false)).toBe(false)
    expect(needsRollbackConfirm(lone, true)).toBe(true)

    const missing = computeUserMessageTruncationImpact(history, 'missing')
    expect(missing.afterCount).toBe(0)
    expect(missing.needsEditConfirm).toBe(false)
  })

  it('requires rollback confirmation whenever subsequent messages or composer draft exist', () => {
    expect(needsRollbackConfirm({ afterCount: 1 }, false)).toBe(true)
    expect(needsRollbackConfirm({ afterCount: 0 }, true)).toBe(true)
    expect(needsRollbackConfirm({ afterCount: 0 }, false)).toBe(false)
  })

  it('validates edited user message submission for text-only and attachment-backed turns', () => {
    expect(canSubmitEditedUserMessage('  修改后的问题  ', { attachments: [] })).toBe(true)
    expect(canSubmitEditedUserMessage('   ', { attachments: [] })).toBe(false)
    expect(
      canSubmitEditedUserMessage('   ', {
        attachments: [
          {
            assetId: 'asset-1',
            originalName: 'demo.png',
            kind: 'image',
            mime: 'image/png',
            sizeBytes: 128,
            selectedForSend: true,
          },
        ],
      }),
    ).toBe(true)
  })

  it('wires both edit and rollback actions onto every user message with ConfirmDialog and Phosphor icons', () => {
    const chatPane = readFileSync(join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'), 'utf8')
    expect(chatPane).toContain('ArrowUUpLeftIcon')
    expect(chatPane).toContain('PencilSimpleIcon')
    expect(chatPane).toContain('rollbackUserMessage')
    expect(chatPane).toContain('editAndResendUserMessage')
    expect(chatPane).toContain('aria-label="编辑并重新发送"')
    expect(chatPane).toContain('aria-label="回退到此消息前"')
    expect(chatPane).toContain('aria-label="编辑用户消息"')
    expect(chatPane).toContain('回退到此消息前？')
    expect(chatPane).toContain('编辑并重新发送此消息？')
  })
})
