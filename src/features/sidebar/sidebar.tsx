import { useEffect, useRef, useState } from 'react'
import { ChatCircleIcon, GearSixIcon, PencilSimpleIcon, PlusIcon, SidebarSimpleIcon, TrashIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { controlSquare, iconSize } from '@/components/ui/size'
import { ThemeToggle } from '@/components/ui/theme-toggle'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import type { Conversation } from '@/lib/contract'
import {
  deleteConversation,
  isStreaming,
  newConversation,
  renameConversation,
  selectConversation,
  setView,
  useStore,
} from '@/state/store'

interface SidebarProps {
  collapsed: boolean
  onToggle: () => void
}

const iconButton = cn(
  'inline-flex items-center justify-center rounded-control text-muted-foreground',
  'hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active motion-press',
  controlSquare.md,
)

const rowAction = cn(
  'inline-flex items-center justify-center rounded-control text-muted-foreground',
  'hover:bg-tonal-active hover:text-foreground motion-press',
  controlSquare.xs,
)

export function Sidebar({ collapsed, onToggle }: SidebarProps) {
  const conversations = useStore((s) => s.conversations)
  const activeId = useStore((s) => s.activeId)
  const view = useStore((s) => s.view)
  const loadError = useStore((s) => s.loadError)
  const loaded = useStore((s) => s.conversationsLoaded)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [deleting, setDeleting] = useState<Conversation | null>(null)

  return (
    <aside
      className={cn(
        'flex h-full shrink-0 flex-col bg-tonal transition-[width] duration-(--motion-base)',
        collapsed ? 'w-(--layout-sidebar-collapsed)' : 'w-(--layout-sidebar)',
      )}
    >
      <div className={cn('flex h-(--layout-header) items-center gap-2 px-3', collapsed && 'justify-center')}>
        {!collapsed && (
          <img
            src="/brand/musecanvas_flow_ribbon_final_pack/03_transparent_trimmed_png/03_wordmark_transparent_trimmed.png"
            alt="MuseCanvas"
            className="h-6 min-w-0 flex-1 object-contain object-left dark:invert"
          />
        )}
        <button type="button" onClick={onToggle} className={iconButton} aria-label={collapsed ? '展开边栏' : '折叠边栏'}>
          <SidebarSimpleIcon weight="bold" className={iconSize.md} aria-hidden="true" />
        </button>
      </div>

      <div className={cn('px-3 pb-2', collapsed && 'flex justify-center')}>
        <button
          type="button"
          onClick={() => void newConversation()}
          aria-label="新建会话"
          className={cn(
            'inline-flex items-center justify-center gap-2 rounded-control bg-primary text-sm font-medium text-on-primary',
            'hover:bg-primary-hover active:bg-primary-active motion-press',
            collapsed ? controlSquare.md : 'h-(--control-md) w-full',
          )}
        >
          <PlusIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
          {!collapsed && '新建会话'}
        </button>
      </div>

      <nav aria-label="会话列表" className="min-h-0 flex-1 overflow-y-auto px-2 py-1">
        {!collapsed && loaded && conversations.length === 0 && (
          <p className="px-3 py-2 text-sm text-muted-foreground">暂无会话</p>
        )}
        {!collapsed && loadError && (
          <p role="alert" className="px-3 py-2 text-xs break-words text-danger">
            {loadError.message}
          </p>
        )}
        <ul className="flex flex-col gap-0.5">
          {conversations.map((c) => (
            <ConversationRow
              key={c.id}
              conversation={c}
              active={view === 'chat' && c.id === activeId}
              collapsed={collapsed}
              editing={editingId === c.id}
              onEdit={() => setEditingId(c.id)}
              onEditDone={(title) => {
                setEditingId(null)
                if (title !== null && title.trim() && title.trim() !== c.title) void renameConversation(c.id, title)
              }}
              onDelete={() => setDeleting(c)}
            />
          ))}
        </ul>
      </nav>

      <div className={cn('flex items-center gap-1 p-3', collapsed ? 'flex-col' : 'justify-between')}>
        <button
          type="button"
          onClick={() => setView(view === 'settings' ? 'chat' : 'settings')}
          aria-label="设置"
          aria-current={view === 'settings' ? 'page' : undefined}
          className={cn(
            'relative inline-flex h-(--control-md) items-center gap-2 rounded-control text-sm motion-press',
            view === 'settings'
              ? 'bg-tonal-selected text-foreground'
              : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active',
            collapsed ? 'w-(--control-md) justify-center' : 'px-3',
          )}
        >
          {view === 'settings' && <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />}
          <GearSixIcon className={iconSize.md} aria-hidden="true" />
          {!collapsed && '设置'}
        </button>
        <ThemeToggle />
      </div>

      <ConfirmDialog
        open={!!deleting}
        title="删除会话？"
        description={deleting ? `「${deleting.title}」及其全部消息将被永久删除，无法恢复。` : undefined}
        onCancel={() => setDeleting(null)}
        onConfirm={() => {
          if (deleting) void deleteConversation(deleting.id)
          setDeleting(null)
        }}
      />
    </aside>
  )
}

interface RowProps {
  conversation: Conversation
  active: boolean
  collapsed: boolean
  editing: boolean
  onEdit: () => void
  onEditDone: (title: string | null) => void
  onDelete: () => void
}

function ConversationRow({ conversation: c, active, collapsed, editing, onEdit, onEditDone, onDelete }: RowProps) {
  const streaming = useStore((s) => isStreaming(s, c.id))

  return (
    <li className="group relative">
      {editing && !collapsed ? (
        <RenameInput initial={c.title} onDone={onEditDone} />
      ) : (
        <button
          type="button"
          onClick={() => selectConversation(c.id)}
          onDoubleClick={() => !collapsed && onEdit()}
          title={c.title}
          aria-current={active ? 'page' : undefined}
          className={cn(
            'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-3 text-left text-sm transition-colors',
            active ? 'bg-tonal-selected text-foreground' : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
            collapsed ? 'justify-center px-0' : 'pr-16',
          )}
        >
          {active && <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />}
          <ChatCircleIcon
            weight={streaming ? 'fill' : 'regular'}
            className={cn(iconSize.sm, 'shrink-0', streaming && 'animate-pulse')}
            aria-hidden="true"
          />
          {!collapsed && <span className="truncate">{c.title}</span>}
        </button>
      )}
      {!collapsed && !editing && (
        <div className="motion-hover-fade absolute inset-y-0 right-2 flex items-center gap-0.5 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100">
          <button type="button" onClick={onEdit} aria-label={`重命名「${c.title}」`} title="重命名" className={rowAction}>
            <PencilSimpleIcon className={iconSize.xs} aria-hidden="true" />
          </button>
          <button type="button" onClick={onDelete} aria-label={`删除「${c.title}」`} title="删除" className={rowAction}>
            <TrashIcon className={iconSize.xs} aria-hidden="true" />
          </button>
        </div>
      )}
    </li>
  )
}

function RenameInput({ initial, onDone }: { initial: string; onDone: (title: string | null) => void }) {
  const [value, setValue] = useState(initial)
  const ref = useRef<HTMLInputElement>(null)
  const doneRef = useRef(false)

  useEffect(() => {
    ref.current?.focus()
    ref.current?.select()
  }, [])

  const finish = (title: string | null) => {
    if (doneRef.current) return
    doneRef.current = true
    onDone(title)
  }

  return (
    <input
      ref={ref}
      value={value}
      aria-label="会话名称"
      maxLength={100}
      onChange={(e) => setValue(e.target.value)}
      onBlur={() => finish(value)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && !e.nativeEvent.isComposing) finish(value)
        if (e.key === 'Escape') finish(null)
      }}
      className="h-(--control-md) w-full rounded-control border border-border-focus bg-surface px-3 text-sm text-foreground outline-none"
    />
  )
}
