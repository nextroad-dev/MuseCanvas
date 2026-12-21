import type { Conversation } from '@/lib/contract'

export type SidebarScrollTarget = 'wait' | 'top' | 'row'

/**
 * Decides how the sidebar conversation list should scroll to reveal `activeId`:
 * - `'wait'` when no active conversation is selected or the list has not hydrated it yet;
 * - `'top'` when the active conversation is the first row (so section headers stay visible too);
 * - `'row'` when the active conversation sits further down the list.
 */
export function resolveSidebarScrollTarget(
  conversations: readonly Pick<Conversation, 'id'>[],
  activeId: string | null,
): SidebarScrollTarget {
  if (!activeId) return 'wait'
  const index = conversations.findIndex((c) => c.id === activeId)
  if (index === -1) return 'wait'
  return index === 0 ? 'top' : 'row'
}
