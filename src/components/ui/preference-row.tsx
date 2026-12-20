import type { ReactNode } from 'react'
import { cn } from '@/lib/cn'
import { PREFERENCE_ROW_CLASS } from './selection-classes'

export interface PreferenceRowProps {
  title: ReactNode
  description?: string
  children: ReactNode
  className?: string
  align?: 'center' | 'start'
}

/**
 * Native-style flat preference row used across Settings pages.
 * Keeps a single bottom divider with no nested card border.
 */
export function PreferenceRow({ title, description, children, className, align = 'center' }: PreferenceRowProps) {
  return (
    <div className={cn(PREFERENCE_ROW_CLASS, align === 'start' && 'items-start', className)}>
      <div className="min-w-0 flex-1">
        <div className="text-sm font-medium text-foreground">{title}</div>
        {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  )
}
