import type { BoardNode, Conversation } from '@/lib/contract'
import { createConversation, refreshProjects, updateDraftText } from '@/state/store'

export type BoardSelectionItem = Pick<BoardNode, 'id' | 'kind' | 'label'>

export function boardSelectionConversationTitle(itemCount: number): string {
  return `画布框选交 AI (${itemCount} 项)`
}

export function summarizeBoardSelection(items: readonly BoardSelectionItem[]): string {
  return items.map((it) => `- [${it.kind}] ${it.label} (${it.id})`).join('\n')
}

export function buildBoardSelectionDraft(
  projectName: string,
  items: readonly BoardSelectionItem[],
): string {
  return `基于项目「${projectName}」自由画布框选的 ${items.length} 项元素继续创作：\n${summarizeBoardSelection(items)}\n\n`
}

export interface CreateBoardSelectionConversationInput {
  projectId: string
  projectName: string
  items: readonly BoardSelectionItem[]
}

/**
 * F01: hands a consented board selection to the AI through the shared store
 * (create + sidebar registration + project refresh) instead of bypassing it
 * with a raw `api.conversationCreate` call.
 */
export async function createBoardSelectionConversation(
  input: CreateBoardSelectionConversationInput,
): Promise<{ conversation: Conversation; draftText: string } | null> {
  if (input.items.length === 0) return null
  const title = boardSelectionConversationTitle(input.items.length)
  const conversation = await createConversation(title, input.projectId)
  if (!conversation) return null
  const draftText = buildBoardSelectionDraft(input.projectName, input.items)
  updateDraftText(conversation.id, draftText)
  await refreshProjects()
  return { conversation, draftText }
}
