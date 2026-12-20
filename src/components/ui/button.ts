import { cn } from '@/lib/cn'

/** Button looks bound to the design tokens. Primary = ink solid (never green). */
export const button = {
  base: 'inline-flex shrink-0 items-center justify-center gap-1.5 rounded-control font-medium motion-press disabled:opacity-(--opacity-disabled) disabled:cursor-not-allowed',
  primary: 'bg-primary text-on-primary hover:bg-primary-hover active:bg-primary-active',
  tonal: 'border border-border/90 bg-tonal/75 text-foreground hover:bg-tonal hover:border-border-control/50 active:bg-tonal-active',
  ghost: 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active',
  danger: 'bg-danger text-on-danger hover:bg-danger-hover active:bg-danger-active',
  dangerGhost: 'text-danger hover:bg-danger-soft',
  md: 'h-(--control-md) px-3.5 text-sm',
  sm: 'h-(--control-sm) px-3 text-sm',
} as const

export type ButtonVariant = 'primary' | 'tonal' | 'ghost' | 'danger' | 'dangerGhost'

export function buttonClass(variant: ButtonVariant = 'tonal', size: 'md' | 'sm' = 'md', extra?: string) {
  return cn(button.base, button[variant], button[size], extra)
}

/** Text inputs and selects: control outline, focus ring from the global rule. */
export const inputClass = cn(
  'h-(--control-md) w-full rounded-control border border-border-control bg-surface px-3 text-sm text-foreground',
  'placeholder:text-muted-foreground focus:border-border-focus outline-none',
)
