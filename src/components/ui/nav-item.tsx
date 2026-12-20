import type { ReactNode } from 'react'
import { cn } from '@/lib/cn'
import { NAV_ITEM_BASE, NAV_ITEM_IDLE, NAV_ITEM_SELECTED } from './selection-classes'

export interface NavItemProps {
  /** Primary label rendered with single-line truncation. */
  label: ReactNode
  /** Optional leading icon slot (fixed alignment). */
  icon?: ReactNode
  /** Optional secondary line or subtitle below the label. */
  description?: ReactNode
  /** Optional trailing metadata (e.g. count or status dot) shown inside the main button. */
  trailing?: ReactNode
  /** Optional sibling action buttons (e.g. Rename / Delete). Never nested inside the main button. */
  actions?: ReactNode
  /** Whether this item represents the active view/entity. */
  selected?: boolean
  /** Accessible active semantics. Defaults to 'page' when selected, undefined otherwise. */
  ariaCurrent?: 'page' | 'true' | 'false'
  /** Uses listbox/option semantics instead of nav button when inside a sidebar entity list. */
  size?: 'sm' | 'md'
  disabled?: boolean
  title?: string
  className?: string
  onClick?: () => void
  onDoubleClick?: () => void
}

/**
 * Shared tonal navigation / entity row used in Sidebar conversations,
 * Settings navigation, Agents list, MCP servers list, and Provider list.
 */
export function NavItem({
  label,
  icon,
  description,
  trailing,
  actions,
  selected = false,
  ariaCurrent,
  size = 'sm',
  disabled = false,
  title,
  className,
  onClick,
  onDoubleClick,
}: NavItemProps) {
  const heightClass = description ? 'min-h-(--control-md) py-1.5' : size === 'md' ? 'h-(--control-md)' : 'h-(--control-sm)'

  if (!actions) {
    return (
      <button
        type="button"
        disabled={disabled}
        title={title}
        aria-current={ariaCurrent ?? (selected ? 'page' : undefined)}
        onClick={onClick}
        onDoubleClick={onDoubleClick}
        className={cn(
          NAV_ITEM_BASE,
          heightClass,
          selected ? NAV_ITEM_SELECTED : NAV_ITEM_IDLE,
          disabled && 'is-disabled',
          className,
        )}
      >
        {icon && <span className="flex shrink-0 items-center justify-center">{icon}</span>}
        <span className="min-w-0 flex-1">
          <span className="block truncate">{label}</span>
          {description && <span className="block truncate text-xs font-normal text-muted-foreground">{description}</span>}
        </span>
        {trailing && <span className="shrink-0">{trailing}</span>}
      </button>
    )
  }

  return (
    <div
      className={cn(
        'group relative flex min-w-0 items-center rounded-control motion-press',
        selected ? NAV_ITEM_SELECTED : NAV_ITEM_IDLE,
        disabled && 'is-disabled',
        className,
      )}
    >
      <button
        type="button"
        disabled={disabled}
        title={title}
        aria-current={ariaCurrent ?? (selected ? 'page' : undefined)}
        onClick={onClick}
        onDoubleClick={onDoubleClick}
        className={cn(
          'flex min-w-0 flex-1 items-center gap-2 rounded-control px-2.5 text-left text-sm motion-press',
          heightClass,
        )}
      >
        {icon && <span className="flex shrink-0 items-center justify-center">{icon}</span>}
        <span className="min-w-0 flex-1">
          <span className="block truncate">{label}</span>
          {description && <span className="block truncate text-xs font-normal text-muted-foreground">{description}</span>}
        </span>
        {trailing && <span className="shrink-0">{trailing}</span>}
      </button>
      <div className="flex shrink-0 items-center gap-(--item-action-gap) pr-1">{actions}</div>
    </div>
  )
}
