import { ChatCircleIcon, PlusIcon, SidebarSimpleIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { controlSquare, iconSize } from '@/components/ui/size'
import { ThemeToggle } from '@/components/ui/theme-toggle'
import type { Conversation } from '@/types'

interface SidebarProps {
  conversations: Conversation[]
  activeId: string
  collapsed: boolean
  onSelect: (id: string) => void
  onToggle: () => void
  onNew: () => void
}

const iconButton = cn(
  'inline-flex items-center justify-center rounded-control text-muted-foreground',
  'hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active motion-press',
  controlSquare.md,
)

export function Sidebar({ conversations, activeId, collapsed, onSelect, onToggle, onNew }: SidebarProps) {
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
          onClick={onNew}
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
        <ul className="flex flex-col gap-0.5">
          {conversations.map((c) => {
            const active = c.id === activeId
            return (
              <li key={c.id}>
                <button
                  type="button"
                  onClick={() => onSelect(c.id)}
                  title={c.title}
                  aria-current={active ? 'page' : undefined}
                  className={cn(
                    'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-3 text-left text-sm transition-colors',
                    active
                      ? 'bg-tonal-selected text-foreground'
                      : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                    collapsed && 'justify-center px-0',
                  )}
                >
                  {active && <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />}
                  <ChatCircleIcon className={cn(iconSize.sm, 'shrink-0')} aria-hidden="true" />
                  {!collapsed && <span className="truncate">{c.title}</span>}
                </button>
              </li>
            )
          })}
        </ul>
      </nav>

      <div className={cn('flex items-center p-3', collapsed ? 'justify-center' : 'justify-end')}>
        <ThemeToggle />
      </div>
    </aside>
  )
}
