import type { ArtifactEditTargetRef, Message, SystemPromptMode } from '@/lib/contract'

/**
 * A persisted assistant message is "interrupted" when it is still marked
 * `pending`/`streaming` but no live stream is attached — for example the app was closed
 * or crashed while generating. Startup recovery marks such rows `cancelled`; this helper
 * additionally keeps the UI honest for any row that slips through, so a message can never
 * look permanently "generating".
 */
export function isInterruptedAssistantMessage(
  message: Pick<Message, 'role' | 'status'>,
  live: boolean,
): boolean {
  return (
    !live &&
    message.role === 'assistant' &&
    (message.status === 'streaming' || message.status === 'pending')
  )
}

/** Assistant message statuses that offer a retry / regenerate action. */
export function isRetryableAssistantStatus(status: Message['status']): boolean {
  return status === 'error' || status === 'cancelled'
}

/**
 * The "让 AI 修改" target chosen in the artifact workspace belongs to exactly one
 * conversation. Switching conversations must hide it (and never send it) rather than
 * leaving a stale target chip that points at another conversation's artifact.
 */
export function scopedPendingTarget(
  target: ArtifactEditTargetRef | null,
  activeConversationId: string | null,
): ArtifactEditTargetRef | null {
  if (!target || !activeConversationId) return null
  return target.conversationId === activeConversationId ? target : null
}

export interface InstructionScopeInput {
  /** Conversation-level instruction mode (`inherit` / `append` / `replace` / `empty`). */
  mode: SystemPromptMode
  /** Conversation-level override text (used by `append` / `replace`; ignored for `inherit`). */
  override: string | null
  /** Global runtime instructions from preferences. */
  globalInstructions: string
  /** Display name of the conversation's project, when it belongs to one. */
  projectName: string | null
  /** Whether the project currently has a non-removed instruction revision. */
  projectHasInstructions: boolean
}

/**
 * Names of the instruction layers that currently contribute text for a conversation.
 * Mirrors `src-tauri/src/projects/prompt.rs::compose_user_instructions` (and the backend
 * gate's `runtime.rs::active_instruction_layer_labels`) exactly:
 * - `empty`: no layer (suppresses global, project and conversation instructions);
 * - `replace`: only the conversation override (global and project are suppressed);
 * - `inherit`: global + project (blank parts omitted; the conversation override is ignored);
 * - `append`: global + project + conversation override (blank parts omitted).
 *
 * Used by the chat pre-flight banner shown when the selected model's system-instruction
 * capability is not `supported` (the backend gate stays in force; instructions are never
 * silently merged into the user message — see specs/archive/009-model-agent-compatibility).
 */
export function activeInstructionScopes(input: InstructionScopeInput): string[] {
  const { mode, override, globalInstructions, projectName, projectHasInstructions } = input
  if (mode === 'empty') return []
  const hasGlobal = globalInstructions.trim().length > 0
  const hasOverride = override !== null && override.trim().length > 0
  const trimmedProjectName = projectName?.trim() ?? ''
  const projectLabel =
    trimmedProjectName.length > 0 ? `项目「${trimmedProjectName}」指令` : '项目指令'
  const scopes: string[] = []
  if (mode === 'replace') {
    if (hasOverride) scopes.push('会话指令')
    return scopes
  }
  if (hasGlobal) scopes.push('全局指令')
  if (projectHasInstructions) scopes.push(projectLabel)
  if (mode === 'append' && hasOverride) scopes.push('会话指令')
  return scopes
}

export interface UserMessageTruncationImpact {
  /** Number of messages strictly after the target user message. */
  afterCount: number
  /** Number of subsequent user turns strictly after the target user message. */
  subsequentUserCount: number
  /** Distinct titles of artifacts written/updated in truncated assistant replies. */
  committedArtifactTitles: string[]
  /** Number of truncated assistant replies that committed at least one artifact write. */
  committedArtifactWriteCount: number
  /** Whether edit-and-resend crosses beyond the immediate single reply and needs modal confirmation. */
  needsEditConfirm: boolean
}

/**
 * Computes the truncation impact of rolling back or edit-resending a given user message.
 * Pure helper shared between `ChatPane` confirmation dialogs and unit tests.
 */
export function computeUserMessageTruncationImpact(
  messages: readonly Message[],
  userMessageId: string,
  hasUnloadedNewer = false,
): UserMessageTruncationImpact {
  const pos = messages.findIndex((m) => m.id === userMessageId)
  if (pos === -1) {
    return {
      afterCount: 0,
      subsequentUserCount: 0,
      committedArtifactTitles: [],
      committedArtifactWriteCount: 0,
      needsEditConfirm: false,
    }
  }
  const tail = messages.slice(pos + 1)
  let subsequentUserCount = 0
  let committedArtifactWriteCount = 0
  const seenTitles = new Set<string>()
  const committedArtifactTitles: string[] = []
  for (const msg of tail) {
    if (msg.role === 'user') {
      subsequentUserCount += 1
      continue
    }
    if (msg.role !== 'assistant') continue
    const calls = Array.isArray(msg.toolCalls) ? msg.toolCalls : []
    const artifactWrites = calls.filter(
      (call) =>
        call.status === 'completed' &&
        call.sideEffectCommitted &&
        !call.outcomeUncertain &&
        (call.artifactOperation === 'create' || call.artifactOperation === 'update'),
    )
    if (artifactWrites.length > 0) {
      committedArtifactWriteCount += 1
      for (const call of artifactWrites) {
        const title = call.artifactTitle?.trim()
        if (title && !seenTitles.has(title)) {
          seenTitles.add(title)
          committedArtifactTitles.push(title)
        }
      }
    }
  }
  return {
    afterCount: tail.length,
    subsequentUserCount,
    committedArtifactTitles,
    committedArtifactWriteCount,
    needsEditConfirm: hasUnloadedNewer || subsequentUserCount > 0 || tail.length > 1,
  }
}

/** Rollback removes messages and overwrites the composer draft; confirm when either has content. */
export function needsRollbackConfirm(
  impact: Pick<UserMessageTruncationImpact, 'afterCount'>,
  hasComposerDraft: boolean,
): boolean {
  return impact.afterCount > 0 || hasComposerDraft
}

/** Allows submitting an edited user message when text is non-empty or persisted attachments exist. */
export function canSubmitEditedUserMessage(
  draftText: string,
  message: Pick<Message, 'attachments'>,
): boolean {
  if (draftText.trim().length > 0) return true
  return Array.isArray(message.attachments) && message.attachments.length > 0
}