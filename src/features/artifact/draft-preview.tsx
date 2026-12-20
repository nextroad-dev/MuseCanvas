import type { ChatEvent } from '@/lib/contract'
import { parseCompositionSpec } from './spec'
import { CompositionRenderer } from './composition-renderer'

export function DraftPreview({ draft }: { draft: Extract<ChatEvent, { type: 'artifactDraft' }> }) {
  const parsed = parseCompositionSpec(draft.content)
  return (
    <aside className="absolute inset-0 z-10 overflow-y-auto bg-surface text-foreground">
      <header
        role="status"
        className="sticky top-0 z-10 flex justify-between border-b border-workspace-divider bg-workspace-panel p-4"
      >
        <strong>{draft.title}</strong>
        <span className="text-sm text-muted-foreground">编排中 · 草稿 {draft.seq}</span>
      </header>
      {parsed.ok ? <CompositionRenderer spec={parsed.value} /> : <p>{parsed.error}</p>}
    </aside>
  )
}
