import type { ReactNode } from 'react'
import { CaretRightIcon } from '@/components/icons/muse'
import { cn } from '@/lib/cn'
import { iconSize } from '@/components/ui/size'

export interface SettingsDrillRowProps {
  id?: string
  title: string
  description?: string
  status?: ReactNode
  icon?: ReactNode
  onClick: () => void
  className?: string
  'data-focus-key'?: string
}

/**
 * Flat drill-down row for hierarchical Settings overview and list pages.
 * Always shows a right caret indicating navigation into a child page.
 */
export function SettingsDrillRow({
  id,
  title,
  description,
  status,
  icon,
  onClick,
  className,
  'data-focus-key': focusKey,
}: SettingsDrillRowProps) {
  return (
    <button
      id={id}
      type="button"
      data-focus-key={focusKey}
      onClick={onClick}
      className={cn(
        'group -mx-2 flex min-h-(--control-lg) w-[calc(100%+1rem)] items-center justify-between gap-3 rounded-control border-b border-border/60 px-2 py-2.5 text-left transition-colors motion-press last:border-b-0 hover:bg-tonal/65 active:bg-tonal-active',
        className,
      )}
    >
      <div className="flex min-w-0 flex-1 items-center gap-3">
        {icon && <span className="flex shrink-0 items-center justify-center text-muted-foreground">{icon}</span>}
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-medium text-foreground">{title}</div>
          {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
        {status !== undefined && <span>{status}</span>}
        <CaretRightIcon className={cn(iconSize.xs, 'transition-transform group-hover:translate-x-0.5')} aria-hidden="true" />
      </div>
    </button>
  )
}
