import { type ReactNode, useId, useRef } from 'react'
import { motion } from 'motion/react'
import { cn } from '@/lib/cn'
import { SPRING_SNAPPY } from '@/lib/motion'

export interface SegmentedOption<T extends string> {
  value: T
  label: string
  icon?: ReactNode
}

export interface SegmentedControlProps<T extends string> {
  value: T
  onChange: (value: T) => void
  options: readonly SegmentedOption<T>[]
  'aria-label': string
  size?: 'sm' | 'md' | 'toolbar'
  className?: string
}

export function SegmentedControl<T extends string>({
  value,
  onChange,
  options,
  'aria-label': ariaLabel,
  size = 'sm',
  className,
}: SegmentedControlProps<T>) {
  const indicatorId = useId()
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([])

  const handleKeyDown = (e: React.KeyboardEvent<HTMLButtonElement>, index: number) => {
    let nextIndex = -1
    if (e.key === 'ArrowRight' || e.key === 'ArrowDown') {
      nextIndex = (index + 1) % options.length
    } else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp') {
      nextIndex = (index - 1 + options.length) % options.length
    } else if (e.key === 'Home') {
      nextIndex = 0
    } else if (e.key === 'End') {
      nextIndex = options.length - 1
    }
    if (nextIndex < 0) return
    e.preventDefault()
    const next = options[nextIndex]
    if (!next) return
    onChange(next.value)
    buttonRefs.current[nextIndex]?.focus()
  }

  return (
    <div
      role="radiogroup"
      aria-label={ariaLabel}
      className={cn(
        'inline-flex items-center gap-0.5 p-0.5',
        size === 'toolbar'
          ? 'h-(--control-toolbar) rounded-popover border border-border/80 bg-tonal/75'
          : 'rounded-control bg-tonal',
        className,
      )}
    >
      {options.map((opt, idx) => {
        const selected = opt.value === value
        return (
          <button
            key={opt.value}
            ref={(el) => {
              buttonRefs.current[idx] = el
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            onClick={() => onChange(opt.value)}
            onKeyDown={(e) => handleKeyDown(e, idx)}
            className={cn(
              'relative inline-flex items-center justify-center rounded-control font-medium motion-press',
              size === 'toolbar'
                ? 'h-full px-3 text-xs'
                : size === 'sm'
                  ? 'h-(--control-xs) px-3 text-xs'
                  : 'h-(--control-sm) px-3.5 text-sm',
              selected ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
            )}
          >
            {selected && (
              <motion.span
                layoutId={indicatorId}
                transition={SPRING_SNAPPY}
                aria-hidden="true"
                className="pointer-events-none absolute inset-0 rounded-control bg-selected-surface shadow-soft"
              />
            )}
            <span className="relative z-10 inline-flex items-center gap-1.5">
              {opt.icon}
              <span>{opt.label}</span>
            </span>
          </button>
        )
      })}
    </div>
  )
}
