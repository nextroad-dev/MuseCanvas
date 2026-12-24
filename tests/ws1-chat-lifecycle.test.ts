import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { ArtifactEditTargetRef, Message } from '@/lib/contract'
import {
  activeInstructionScopes,
  isInterruptedAssistantMessage,
  isRetryableAssistantStatus,
  scopedPendingTarget,
} from '@/features/chat/chat-state'

function makeTarget(conversationId: string): ArtifactEditTargetRef {
  return {
    conversationId,
    artifactId: 'art-1',
    versionId: 'ver-1',
    artifactTitle: '季度报告',
    artifactType: 'markdown',
    target: {
      kind: 'paragraph',
      nodeId: null,
      startLine: null,
      endLine: null,
      paragraphIndex: 1,
      occurrence: null,
      headingPath: [],
      previewText: '第二段',
    },
    originalHash: 'hash-1',
    originalFragment: '第二段的原文',
  } as ArtifactEditTargetRef
}

function statusMessage(
  status: Message['status'],
  role: Message['role'] = 'assistant',
): Pick<Message, 'role' | 'status'> {
  return { role, status }
}

describe('WS-1 chat lifecycle state helpers', () => {
  it('treats only non-live assistant replies stuck in pending/streaming as interrupted', () => {
    expect(isInterruptedAssistantMessage(statusMessage('streaming'), false)).toBe(true)
    expect(isInterruptedAssistantMessage(statusMessage('pending'), false)).toBe(true)
    // Live streams are not "interrupted"; terminal statuses never are.
    expect(isInterruptedAssistantMessage(statusMessage('streaming'), true)).toBe(false)
    expect(isInterruptedAssistantMessage(statusMessage('pending'), true)).toBe(false)
    expect(isInterruptedAssistantMessage(statusMessage('done'), false)).toBe(false)
    expect(isInterruptedAssistantMessage(statusMessage('error'), false)).toBe(false)
    expect(isInterruptedAssistantMessage(statusMessage('cancelled'), false)).toBe(false)
    // Only assistant messages can be interrupted.
    expect(isInterruptedAssistantMessage(statusMessage('streaming', 'user'), false)).toBe(false)
  })

  it('offers retry only for error and cancelled assistant statuses', () => {
    expect(isRetryableAssistantStatus('error')).toBe(true)
    expect(isRetryableAssistantStatus('cancelled')).toBe(true)
    expect(isRetryableAssistantStatus('streaming')).toBe(false)
    expect(isRetryableAssistantStatus('pending')).toBe(false)
    expect(isRetryableAssistantStatus('done')).toBe(false)
  })

  it('scopes the pending targeted-edit chip to the conversation it was selected in', () => {
    const target = makeTarget('conv-a')
    expect(scopedPendingTarget(target, 'conv-a')).toBe(target)
    // Switching to another conversation must hide the chip instead of leaking the target.
    expect(scopedPendingTarget(target, 'conv-b')).toBeNull()
    // A brand new conversation (no active id) has no valid target either.
    expect(scopedPendingTarget(target, null)).toBeNull()
    expect(scopedPendingTarget(null, 'conv-a')).toBeNull()
  })
})

describe('WS-1 active instruction scopes (PC-003 pre-flight)', () => {
  const base = {
    override: null as string | null,
    globalInstructions: '始终使用简体中文',
    projectName: '年度复盘专项',
    projectHasInstructions: true,
  }

  it('inherit shows global + project and ignores any stale override', () => {
    expect(
      activeInstructionScopes({ ...base, mode: 'inherit', override: '被忽略的旧覆盖' }),
    ).toEqual(['全局指令', '项目「年度复盘专项」指令'])
    expect(
      activeInstructionScopes({
        ...base,
        mode: 'inherit',
        globalInstructions: '   ',
        projectHasInstructions: false,
      }),
    ).toEqual([])
    // A project without instructions contributes nothing even if it has a name.
    expect(
      activeInstructionScopes({ ...base, mode: 'inherit', globalInstructions: '' }),
    ).toEqual(['项目「年度复盘专项」指令'])
    // Unnamed project falls back to a generic label.
    expect(
      activeInstructionScopes({
        ...base,
        mode: 'inherit',
        globalInstructions: '',
        projectName: null,
      }),
    ).toEqual(['项目指令'])
  })

  it('append shows global + project + conversation override in order', () => {
    expect(
      activeInstructionScopes({ ...base, mode: 'append', override: '只改结论' }),
    ).toEqual(['全局指令', '项目「年度复盘专项」指令', '会话指令'])
    expect(
      activeInstructionScopes({ ...base, mode: 'append', override: '   ' }),
    ).toEqual(['全局指令', '项目「年度复盘专项」指令'])
    expect(
      activeInstructionScopes({
        ...base,
        mode: 'append',
        globalInstructions: '',
        projectHasInstructions: false,
        override: '只改结论',
      }),
    ).toEqual(['会话指令'])
  })

  it('replace keeps only the conversation override', () => {
    expect(
      activeInstructionScopes({ ...base, mode: 'replace', override: '只改结论' }),
    ).toEqual(['会话指令'])
    expect(
      activeInstructionScopes({ ...base, mode: 'replace', override: '  ' }),
    ).toEqual([])
    expect(
      activeInstructionScopes({ ...base, mode: 'replace', override: null }),
    ).toEqual([])
  })

  it('empty suppresses every layer (one-click recovery hides the banner)', () => {
    expect(
      activeInstructionScopes({
        ...base,
        mode: 'empty',
        override: '只改结论',
        globalInstructions: '全局指令',
        projectHasInstructions: true,
      }),
    ).toEqual([])
    expect(
      activeInstructionScopes({
        mode: 'empty',
        override: null,
        globalInstructions: '',
        projectName: null,
        projectHasInstructions: false,
      }),
    ).toEqual([])
  })
})

describe('WS-1 chat-pane invariants (source guards)', () => {
  const chatPane = readFileSync(
    join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'),
    'utf8',
  )

  it('sends the scoped edit target and clears the chip after a successful send', () => {
    expect(chatPane).toContain('const sendTarget = scopedTarget')
    expect(chatPane).toContain('if (sendTarget) setPendingArtifactTarget(null)')
    expect(chatPane).toContain('pendingTarget={scopedTarget}')
    expect(chatPane).toContain('scopedPendingTarget(pendingArtifactTarget, activeId)')
  })

  it('guards the new-conversation send window against double submit', () => {
    expect(chatPane).toContain('submittingRef.current = true')
    expect(chatPane).toContain('submittingRef.current = false')
    expect(chatPane).toContain('sending={submitting}')
    expect(chatPane).toContain('!sending && (draft.trim().length > 0 || hasAttachment)')
  })

  it('never sends the message on the Enter that commits an IME composition', () => {
    expect(chatPane).toContain('!e.nativeEvent.isComposing')
    expect(chatPane).toContain('e.nativeEvent.keyCode !== 229')
  })

  it('renders interrupted replies with a regenerate affordance', () => {
    expect(chatPane).toContain('isInterruptedAssistantMessage(m, live)')
    expect(chatPane).toContain('上次生成被中断，未完成')
  })

  it('opens the add model page from the no-model empty state', () => {
    expect(chatPane).toContain("openSettings('models')")
    const noModelSection = chatPane.slice(chatPane.indexOf('function NoModelState'))
    expect(noModelSection.slice(0, 600)).toContain("openSettings('models:add')")
  })

  it('shows a system-instruction pre-flight banner above sendError with one-click recovery', () => {
    // Capability gate mirrors the backend: only when systemInstruction is known and not supported.
    expect(chatPane).toContain('capabilities.systemInstruction !== \'supported\'')
    expect(chatPane).toContain('activeInstructionScopes({')
    expect(chatPane).toContain('currentInstructionRevisionId != null')
    expect(chatPane).toContain('preferences.globalInstructions')
    // Recovery actions: clear the conversation-level instruction, or open the model settings.
    expect(chatPane).toContain("configureConversation(activeId, 'empty', null)")
    expect(chatPane).toContain('清空本会话指令')
    expect(chatPane).toContain('打开模型设置')
    // The banner sits above the send error block and must not disable the send button.
    const bannerIndex = chatPane.indexOf('{instructionBlocked && (')
    const sendErrorIndex = chatPane.indexOf('{sendError && (')
    expect(bannerIndex).toBeGreaterThan(-1)
    expect(sendErrorIndex).toBeGreaterThan(bannerIndex)
    expect(chatPane).not.toContain('instructionBlocked && !canSend')
  })
})