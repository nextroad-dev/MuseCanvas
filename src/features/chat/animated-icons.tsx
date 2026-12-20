import { useEffect, useRef, useState } from 'react'
import { motion, useReducedMotion } from 'motion/react'
import { GlobeIcon, LightbulbIcon } from '@phosphor-icons/react'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { ThinkingOption } from '@/lib/contract'
import { EASE_OUT, SPRING_SNAPPY } from '@/lib/motion'

export type ThinkingIntensity = 0 | 1 | 2 | 3 | 4

/**
 * Maps any provider's ThinkingOption (effort / level / budget) onto a unified
 * 0–4 intensity scale so the bulb icon and pill styling react consistently.
 */
export function resolveThinkingIntensity(
  options: readonly ThinkingOption[],
  selectedId: string | null,
): ThinkingIntensity {
  if (!selectedId || options.length === 0) return 0
  const idx = options.findIndex((opt) => opt.id === selectedId)
  if (idx < 0) return 0
  const option = options[idx]
  const setting = option.setting

  if (setting.kind === 'budget') {
    if (setting.tokens <= 0) return 0
    if (setting.tokens <= 2048) return 1
    if (setting.tokens <= 8192) return 2
    if (setting.tokens <= 16384) return 3
    return 4
  }

  const normalized = setting.value.trim().toLowerCase()
  if (normalized === 'off' || normalized === 'none' || normalized === 'disabled') return 0
  if (normalized === 'minimal' || normalized === 'min' || normalized === 'low') return 1
  if (normalized === 'medium' || normalized === 'med' || normalized === 'moderate' || normalized === 'balanced') {
    return 2
  }
  if (normalized === 'high') return 3
  if (normalized === 'xhigh' || normalized === 'max' || normalized === 'maximum' || normalized === 'very_high') {
    return 4
  }

  // Fallback: map relative position in the option list onto 1..4
  if (options.length === 1) return 2
  const ratio = idx / (options.length - 1)
  if (ratio <= 0.25) return 1
  if (ratio <= 0.55) return 2
  if (ratio <= 0.85) return 3
  return 4
}

export interface AnimatedThinkingBulbProps {
  /** Unified intensity 0 (default/off) through 4 (max). */
  intensity: ThinkingIntensity
  /** Whether the model is actively thinking right now. */
  active?: boolean
  size?: 'xs' | 'sm'
  className?: string
}

/**
 * Lightbulb icon that lights up with a warm semantic halo during active thinking
 * and scales its luminance, weight, and glow with the selected thinking intensity.
 */
export function AnimatedThinkingBulb({
  intensity,
  active = false,
  size = 'xs',
  className,
}: AnimatedThinkingBulbProps) {
  const reducedMotion = useReducedMotion()
  const prevStateRef = useRef({ intensity, active })
  const [pulseSeq, setPulseSeq] = useState(0)
  const [pulseDirection, setPulseDirection] = useState<'up' | 'down' | null>(null)

  useEffect(() => {
    const prev = prevStateRef.current
    prevStateRef.current = { intensity, active }
    if (reducedMotion) return

    const activated = active && !prev.active
    const intensityUp = intensity > prev.intensity
    const intensityDown = intensity < prev.intensity

    if (activated || intensityUp) {
      setPulseDirection('up')
      setPulseSeq((n) => n + 1)
    } else if (intensityDown) {
      setPulseDirection('down')
      setPulseSeq((n) => n + 1)
    }
  }, [intensity, active, reducedMotion])

  const effectiveLevel: ThinkingIntensity = active
    ? (Math.max(intensity, 2) as ThinkingIntensity)
    : intensity

  const colorClass = active || effectiveLevel >= 2
    ? 'text-warning'
    : effectiveLevel === 1
      ? 'text-warning/80'
      : 'text-muted-foreground'

  const pulseAnimate = pulseSeq === 0 || reducedMotion
    ? { scale: 1 }
    : pulseDirection === 'up'
      ? { scale: [0.94, 1.12, 1] }
      : { scale: [1, 0.92, 1] }

  return (
    <span className={cn('relative inline-flex shrink-0 items-center justify-center', className)} aria-hidden="true">
      <motion.span
        key={pulseSeq}
        animate={pulseAnimate}
        transition={SPRING_SNAPPY}
        className="relative inline-flex items-center justify-center"
      >
        <span
          className={cn(
            'inline-flex items-center justify-center transition-colors',
            colorClass,
            active && !reducedMotion && 'animate-pulse',
          )}
        >
          <LightbulbIcon weight="regular" className={iconSize[size]} aria-hidden="true" />
        </span>
      </motion.span>
    </span>
  )
}

export interface AnimatedGlobeIconProps {
  /** Incremented on every click to spin the globe one full 360° revolution. */
  spinCount: number
  /** Whether web search is enabled and usable. */
  active: boolean
  /** Whether a web search / research query is actively running. */
  searching?: boolean
  size?: 'xs' | 'sm'
  className?: string
}

/**
 * Globe icon that spins 360° smoothly on every toggle click and gently orbits
 * while an active web search is in progress.
 */
export function AnimatedGlobeIcon({
  spinCount,
  active,
  searching = false,
  size = 'sm',
  className,
}: AnimatedGlobeIconProps) {
  const reducedMotion = useReducedMotion()

  return (
    <motion.span
      animate={{ rotate: reducedMotion ? 0 : spinCount * 360 }}
      transition={{ duration: 0.48, ease: EASE_OUT }}
      className={cn('inline-flex items-center justify-center', className)}
      aria-hidden="true"
    >
      <span className={cn('inline-flex items-center justify-center', searching && !reducedMotion && 'motion-globe-orbit')}>
        <GlobeIcon
          weight={active ? 'duotone' : 'regular'}
          className={iconSize[size]}
          aria-hidden="true"
        />
      </span>
    </motion.span>
  )
}
