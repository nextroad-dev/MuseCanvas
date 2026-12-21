import { useMemo, useState } from 'react'
import {
  ArchiveBoxIcon,
  ArrowCounterClockwiseIcon,
  ChatCircleIcon,
  MagnifyingGlassIcon,
  TrashIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { iconSize } from '@/components/ui/size'
import { formatShortTimestamp } from '@/features/library/search-helpers'
import { cn } from '@/lib/cn'
import type { Conversation, ProjectSummary } from '@/lib/contract'

export interface ArchivedViewProps {
  conversations: readonly Conversation[]
  projects: readonly ProjectSummary[]
  onOpenConversation: (conversationId: string) => void
  onUnarchive: (conversationId: string) => Promise<void>
  onDelete: (conversationId: string) => Promise<void>
}

export function ArchivedView({
  conversations,
  projects,
  onOpenConversation,
  onUnarchive,
  onDelete,
}: ArchivedViewProps) {
  const [query, setQuery] = useState('')
  const [busyId, setBusyId] = useState<string | null>(null)
  const [deleting, setDeleting] = useState<Conversation | null>(null)
  const [statusNote, setStatusNote] = useState<string | null>(null)

  const projectNames = useMemo(
    () => new Map(projects.map((p) => [p.project.id, p.project.name])),
    [projects],
  )

  const archivedConversations = useMemo(
    () =>
      conversations
        .filter((c) => c.archived)
        .sort((a, b) => (b.archivedAt ?? b.updatedAt) - (a.archivedAt ?? a.updatedAt)),
    [conversations],
  )

  const trimmedQuery = query.trim().toLowerCase()
  const filtered = useMemo(() => {
    if (!trimmedQuery) return archivedConversations
    return archivedConversations.filter((c) => {
      const projectName = c.projectId ? (projectNames.get(c.projectId) ?? '') : ''
      return (
        c.title.toLowerCase().includes(trimmedQuery) ||
        projectName.toLowerCase().includes(trimmedQuery)
      )
    })
  }, [archivedConversations, projectNames, trimmedQuery])

  const handleUnarchive = async (conv: Conversation) => {
    if (busyId) return
    setBusyId(conv.id)
    setStatusNote(null)
    try {
      await onUnarchive(conv.id)
      setStatusNote(`已取消归档「${conv.title}」`)
    } finally {
      setBusyId(null)
    }
  }

  return (
    <section
      aria-label="已归档会话"
      className="flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-y-auto bg-workspace-panel"
    >
      <div className="mx-auto flex min-h-full w-full max-w-workspace-wide flex-col gap-5 px-7 py-8">
        <header className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <h1 className="text-section font-semibold text-foreground">已归档</h1>
              {archivedConversations.length > 0 && (
                <Badge variant="neutral">{archivedConversations.length}</Badge>
              )}
            </div>
            {archivedConversations.length > 0 && (
              <div className="relative w-full max-w-xs min-w-48 sm:w-72">
                <MagnifyingGlassIcon
                  className={cn(
                    iconSize.sm,
                    'pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted-foreground',
                  )}
                  aria-hidden="true"
                />
                <input
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="按标题或项目筛选已归档会话…"
                  aria-label="筛选已归档会话"
                  className={cn(
                    inputClass,
                    'h-(--control-toolbar) w-full rounded-popover border-border/80 bg-surface pr-3 pl-9 text-sm focus:border-border-focus',
                  )}
                />
              </div>
            )}
          </div>
          {statusNote && (
            <p role="status" className="text-xs text-success">
              {statusNote}
            </p>
          )}
        </header>

        <div className="flex min-h-0 flex-1 flex-col">
          {filtered.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 py-16 text-center">
              <span className="inline-flex rounded-panel bg-tonal/70 p-3.5 text-muted-foreground">
                <ArchiveBoxIcon className={iconSize.lg} aria-hidden="true" />
              </span>
              <div className="flex flex-col gap-1">
                <h2 className="text-subtitle text-foreground">
                  {trimmedQuery ? '没有匹配的已归档会话' : '暂无已归档会话'}
                </h2>
                <p className="max-w-sm text-xs text-muted-foreground">
                  {trimmedQuery
                    ? '尝试换个关键词，或清空筛选查看全部已归档会话。'
                    : '在左侧会话菜单中选择「归档」即可收纳旧对话，随时可打开继续聊或由助手检索。'}
                </p>
              </div>
              {trimmedQuery && (
                <button
                  type="button"
                  onClick={() => setQuery('')}
                  className={buttonClass('tonal', 'sm')}
                >
                  清空筛选
                </button>
              )}
            </div>
          ) : (
            <ul className="flex flex-col gap-1">
              {filtered.map((conv) => {
                const projectName = conv.projectId ? (projectNames.get(conv.projectId) ?? null) : null
                const ts = conv.archivedAt ?? conv.updatedAt
                return (
                  <li
                    key={conv.id}
                    className="group relative flex items-center justify-between gap-3 rounded-card px-3.5 py-3 transition-colors hover:bg-tonal/65 focus-within:bg-tonal/65"
                  >
                    <button
                      type="button"
                      onClick={() => onOpenConversation(conv.id)}
                      className="flex min-w-0 flex-1 items-center gap-3 text-left outline-none after:absolute after:inset-0 after:rounded-card"
                    >
                      <span className="artifact-card-badge flex shrink-0 items-center justify-center rounded-popover bg-tonal text-muted-foreground transition-colors group-hover:bg-surface group-hover:text-foreground">
                        <ChatCircleIcon className={iconSize.sm} aria-hidden="true" />
                      </span>
                      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <span className="flex min-w-0 items-center gap-2">
                          <span className="truncate text-sm font-medium text-foreground select-text">
                            {conv.title}
                          </span>
                          {projectName && (
                            <Badge variant="neutral" className="shrink-0">
                              {projectName}
                            </Badge>
                          )}
                        </span>
                        <span className="text-xs text-muted-foreground tabular-nums">
                          归档于 {formatShortTimestamp(ts)} · 点击打开，发消息将自动取消归档
                        </span>
                      </span>
                    </button>
                    <div className="row-hover-actions relative z-10 flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        disabled={busyId === conv.id}
                        onClick={() => void handleUnarchive(conv)}
                        className={cn(buttonClass('ghost', 'sm'), 'hover:bg-surface')}
                      >
                        <ArrowCounterClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                        <span>取消归档</span>
                      </button>
                      <button
                        type="button"
                        disabled={busyId === conv.id}
                        onClick={() => setDeleting(conv)}
                        aria-label={`删除已归档会话「${conv.title}」`}
                        className={cn(buttonClass('ghost', 'sm'), 'text-danger hover:bg-danger-soft')}
                      >
                        <TrashIcon className={iconSize.xs} aria-hidden="true" />
                        <span>删除</span>
                      </button>
                    </div>
                  </li>
                )
              })}
            </ul>
          )}
        </div>
      </div>

      <ConfirmDialog
        open={deleting !== null}
        title="删除已归档会话？"
        description={
          deleting
            ? `「${deleting.title}」及其全部消息与作品将被永久删除，无法恢复。`
            : undefined
        }
        onCancel={() => setDeleting(null)}
        onConfirm={() => {
          if (deleting) {
            const target = deleting
            setDeleting(null)
            setBusyId(target.id)
            void onDelete(target.id).finally(() => setBusyId(null))
          }
        }}
      />
    </section>
  )
}
