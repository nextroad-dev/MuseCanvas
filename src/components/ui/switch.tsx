import { motion } from 'motion/react'
import { cn } from '@/lib/cn'
import { SPRING_SNAPPY } from '@/lib/motion'

export interface SwitchProps {
  id?: string
  checked: boolean
  onCheckedChange: (checked: boolean) => void
  disabled?: boolean
  loading?: boolean
  'aria-label'?: string
  'aria-labelledby'?: string
  'aria-describedby'?: string
  'data-focus-key'?: string
  className?: string
}

/**
 * Shared native-style pill switch for binary feature toggles.
 * Uses `role="switch"`, `aria-checked`, design-system tokens, and respects `prefers-reduced-motion`.
 * Associate with `<label htmlFor={id}>` so clicking the label toggles the button exactly once.
 */
export function Switch({
  id,
  checked,
  onCheckedChange,
  disabled = false,
  loading = false,
  className,
  ...rest
}: SwitchProps) {
  const isDisabled = disabled || loading

  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-busy={loading || undefined}
      disabled={isDisabled}
      onClick={() => {
        if (isDisabled) return
        onCheckedChange(!checked)
      }}
      data-focus-key={rest['data-focus-key']}
      aria-label={rest['aria-label']}
      aria-labelledby={rest['aria-labelledby']}
      aria-describedby={rest['aria-describedby']}
      className={cn(
        'relative inline-flex shrink-0 cursor-pointer items-center rounded-pill border px-(--switch-pad)',
        'h-(--switch-height) w-(--switch-width)',
        'transition-colors motion-reduce:transition-none',
        'focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-border-focus',
        'disabled:cursor-not-allowed disabled:opacity-(--opacity-disabled)',
        checked
          ? 'justify-end border-primary bg-primary hover:bg-primary-hover'
          : 'justify-start border-border-control bg-tonal hover:bg-tonal-hover',
        className,
      )}
    >
      <motion.span
        layout
        transition={SPRING_SNAPPY}
        aria-hidden="true"
        className={cn(
          'pointer-events-none block rounded-pill shadow-soft',
          'h-(--switch-thumb) w-(--switch-thumb)',
          checked ? 'bg-on-primary' : 'bg-surface',
        )}
      />
    </button>
  )
}
