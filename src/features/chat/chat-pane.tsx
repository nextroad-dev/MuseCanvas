import { useState } from 'react'
import { ArrowUpIcon, FileTextIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { controlSquare, iconSize } from '@/components/ui/size'
import type { Artifact, Conversation } from '@/types'

interface ChatPaneProps {
  conversation: Conversation
  onOpenArtifact: (id: string) => void
}

export function ChatPane({ conversation, onOpenArtifact }: ChatPaneProps) {
  const [draft, setDraft] = useState('')
  const byId = new Map<string, Artifact>(conversation.artifacts.map((a) => [a.id, a]))

  return (
    <section aria-label="对话" className="flex h-full min-w-0 flex-1 flex-col bg-canvas">
      <header className="flex h-(--layout-header) shrink-0 items-center px-6">
        <h1 className="truncate text-base">{conversation.title}</h1>
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto">
        <ol className="mx-auto flex max-w-reading flex-col gap-6 px-6 py-6">
          {conversation.messages.map((m) => (
            <li key={m.id} className={cn('flex flex-col gap-2', m.role === 'user' && 'items-end')}>
              <div
                className={cn(
                  'max-w-full whitespace-pre-wrap text-base',
                  m.role === 'user' && 'rounded-card bg-tonal px-4 py-2',
                )}
              >
                {m.content}
              </div>
              {m.artifactIds?.map((id) => {
                const a = byId.get(id)
                if (!a) return null
                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() => onOpenArtifact(id)}
                    className="flex w-72 items-center gap-3 rounded-card bg-surface px-4 py-3 text-left shadow-soft transition-colors hover:bg-surface-hover"
                  >
                    <FileTextIcon className={cn(iconSize.md, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                    <span className="flex min-w-0 flex-col">
                      <span className="truncate text-sm font-medium">{a.title}</span>
                      <span className="text-xs text-muted-foreground">{a.type}</span>
                    </span>
                  </button>
                )
              })}
            </li>
          ))}
        </ol>
      </div>

      <form
        className="mx-auto w-full max-w-reading px-6 pb-6"
        onSubmit={(e) => {
          e.preventDefault()
          setDraft('')
        }}
      >
        <div className="flex items-end gap-2 rounded-panel bg-surface p-2 shadow-soft">
          <textarea
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            rows={1}
            placeholder="给 Agent 发消息…"
            aria-label="消息输入框"
            className="max-h-48 min-h-(--control-md) flex-1 resize-none bg-transparent px-3 py-2 text-base outline-none placeholder:text-muted-foreground"
          />
          <button
            type="submit"
            disabled={!draft.trim()}
            aria-label="发送"
            className={cn(
              'inline-flex shrink-0 items-center justify-center rounded-control bg-primary text-on-primary',
              'hover:bg-primary-hover active:bg-primary-active motion-press disabled:is-disabled',
              controlSquare.md,
            )}
          >
            <ArrowUpIcon weight="bold" className={iconSize.md} aria-hidden="true" />
          </button>
        </div>
      </form>
    </section>
  )
}
