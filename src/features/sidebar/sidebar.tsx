import { useEffect, useRef, useState } from 'react'
import { ChatCircleIcon, GearSixIcon, PencilSimpleIcon, PlusIcon, SidebarSimpleIcon, TrashIcon } from '@phosphor-icons/react'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { controlSquare, iconSize } from '@/components/ui/size'
import { ThemeToggle } from '@/components/ui/theme-toggle'
import { cn } from '@/lib/cn'
import type { Conversation } from '@/lib/contract'
import {
  deleteConversation,
  isStreaming,
  newConversation,
  openSettings,
  renameConversation,
  selectConversation,
  useStore,
} from '@/state/store'

interface SidebarProps {
  collapsed: boolean
  onToggleCollapse: () => void
}

const sidebarIconButton = cn(
  'inline-flex items-center justify-center rounded-control text-muted-foreground',
  'hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active motion-press',
  controlSquare.sm,
)

const rowAction = cn(
  'inline-flex items-center justify-center rounded-control text-muted-foreground',
  'hover:bg-tonal-active hover:text-foreground motion-press',
  controlSquare.xs,
)

export function Sidebar({ collapsed, onToggleCollapse }: SidebarProps) {
  const conversations = useStore((s) => s.conversations)
  const activeId = useStore((s) => s.activeId)
  const settingsOpen = useStore((s) => s.settingsOpen)
  const loadError = useStore((s) => s.loadError)
  const loaded = useStore((s) => s.conversationsLoaded)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [deleting, setDeleting] = useState<Conversation | null>(null)

  return (
    <aside
      className={cn(
        'flex h-full shrink-0 flex-col border-r border-border bg-tonal transition-[width] duration-(--motion-base)',
        collapsed ? 'w-(--layout-sidebar-collapsed)' : 'w-(--layout-sidebar)',
      )}
    >
      {collapsed ? (
        <div className="flex flex-col items-center gap-1.5 px-2 pt-2.5 pb-1">
          <img
            src="/logo-mark.png"
            alt="MuseCanvas"
            title="MuseCanvas"
            className="h-(--icon-lg) w-(--icon-lg) shrink-0 object-contain"
          />
          <button
            type="button"
            onClick={onToggleCollapse}
            aria-label="展开边栏"
            title="展开边栏 (Ctrl+B)"
            className={sidebarIconButton}
          >
            <SidebarSimpleIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
          </button>
        </div>
      ) : (
        <div className="flex items-center justify-between gap-2 px-3 pt-2.5 pb-1">
          <div className="flex min-w-0 items-center gap-2">
            <img
              src="/logo-mark.png"
              alt=""
              aria-hidden="true"
              className="h-(--icon-lg) w-(--icon-lg) shrink-0 object-contain"
            />
            <span className="truncate text-base font-medium tracking-tight text-foreground">MuseCanvas</span>
          </div>
          <button
            type="button"
            onClick={onToggleCollapse}
            aria-label="折叠边栏"
            title="折叠边栏 (Ctrl+B)"
            className={sidebarIconButton}
          >
            <SidebarSimpleIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
          </button>
        </div>
      )}

      <div className={cn('p-2', collapsed && 'flex justify-center')}>
        <button
          type="button"
          onClick={() => void newConversation()}
          aria-label="新建会话"
          title="新建会话 (Ctrl+N)"
          className={cn(
            'inline-flex items-center rounded-control border border-border bg-surface text-sm font-medium text-foreground',
            'hover:bg-surface-hover active:bg-tonal-active motion-press',
            collapsed ? cn('justify-center', controlSquare.md) : 'h-(--control-md) w-full justify-between px-3',
          )}
        >
          <span className="inline-flex items-center gap-2">
            <PlusIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
            {!collapsed && '新建会话'}
          </span>
          {!collapsed && <span className="font-mono text-xs text-muted-foreground">Ctrl+N</span>}
        </button>
      </div>

      <nav aria-label="会话列表" className="min-h-0 flex-1 overflow-y-auto px-2 py-1">
        {!collapsed && loaded && conversations.length === 0 && (
          <p className="px-2.5 py-2 text-xs text-muted-foreground">暂无会话</p>
        )}
        {!collapsed && loadError && (
          <p role="alert" className="px-2.5 py-2 text-xs break-words text-danger">
            {loadError.message}
          </p>
        )}
        <ul className="flex flex-col gap-0.5">
          {conversations.map((c) => (
            <ConversationRow
              key={c.id}
              conversation={c}
              active={c.id === activeId}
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

      <div className={cn('flex items-center gap-1 border-t border-border p-2', collapsed ? 'flex-col' : 'justify-between')}>
        <button
          type="button"
          onClick={openSettings}
          aria-label="设置"
          title="设置 (Ctrl+,)"
          aria-expanded={settingsOpen}
          className={cn(
            'inline-flex h-(--control-sm) items-center gap-2 rounded-control text-sm font-medium motion-press',
            'text-muted-foreground hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active',
            collapsed ? cn('justify-center', controlSquare.sm) : 'flex-1 justify-between px-2.5',
          )}
        >
          <span className="inline-flex items-center gap-2">
            <GearSixIcon className={iconSize.sm} aria-hidden="true" />
            {!collapsed && '设置'}
          </span>
          {!collapsed && <span className="font-mono text-xs text-muted-foreground">Ctrl+,</span>}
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
            'relative flex h-(--control-md) w-full items-center gap-2 rounded-control border px-2.5 text-left text-sm transition-colors',
            active
              ? 'border-selected-border bg-selected-surface font-medium text-foreground shadow-soft'
              : 'border-transparent text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
            collapsed ? 'justify-center px-0' : 'pr-14',
          )}
        >
          <ChatCircleIcon
            weight={streaming ? 'fill' : 'regular'}
            className={cn(iconSize.sm, 'shrink-0', streaming && 'animate-pulse')}
            aria-hidden="true"
          />
          {!collapsed && <span className="truncate">{c.title}</span>}
        </button>
      )}
      {!collapsed && !editing && (
        <div className="motion-hover-fade absolute inset-y-0 right-1.5 flex items-center gap-0.5 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100">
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
      className="h-(--control-md) w-full rounded-control border border-border-focus bg-surface px-2.5 text-sm text-foreground outline-none"
    />
  )
}
