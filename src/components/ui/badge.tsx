import type { ReactNode } from 'react'
import { cn } from '@/lib/cn'

export type BadgeVariant = 'neutral' | 'success' | 'warning' | 'danger' | 'info' | 'accent'

const variantClass: Record<BadgeVariant, string> = {
  neutral: 'bg-neutral-soft text-neutral-status',
  success: 'bg-success-soft text-success border border-success-border',
  warning: 'bg-warning-soft text-warning border border-warning-border',
  danger: 'bg-danger-soft text-danger border border-danger-border',
  info: 'bg-info-soft text-info border border-info-border',
  accent: 'bg-accent-soft text-accent-strong',
}

export interface BadgeProps {
  variant?: BadgeVariant
  className?: string
  children: ReactNode
}

export function Badge({ variant = 'neutral', className, children }: BadgeProps) {
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 rounded-pill px-2 py-0.5 text-xs font-medium',
        variantClass[variant],
        className,
      )}
    >
      {children}
    </span>
  )
}
