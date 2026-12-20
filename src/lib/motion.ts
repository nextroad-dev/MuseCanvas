import type { Transition, Variants } from 'motion/react'

/**
 * Motion presets aligned with `src/styles/globals.css` tokens.
 * Tactile, high-damping desktop physics: crisp settling with zero bouncy overshoot.
 */

export const EASE_STANDARD = [0.2, 0, 0, 1] as const
export const EASE_OUT = [0, 0, 0.2, 1] as const
export const EASE_IN = [0.4, 0, 1, 1] as const

export const DURATION_PRESS = 0.08
export const DURATION_FAST = 0.12
export const DURATION_BASE = 0.18
export const DURATION_OVERLAY = 0.24
export const DURATION_EXIT = 0.16

export const SPRING_SNAPPY: Transition = {
  type: 'spring',
  stiffness: 520,
  damping: 38,
  mass: 0.7,
}

export const SPRING_PANEL: Transition = {
  type: 'spring',
  stiffness: 380,
  damping: 36,
  mass: 0.85,
}

export const SPRING_DIALOG: Transition = {
  type: 'spring',
  stiffness: 440,
  damping: 34,
  mass: 0.8,
}

export const TRANSITION_FAST: Transition = {
  duration: DURATION_FAST,
  ease: EASE_OUT,
}

export const TRANSITION_BASE: Transition = {
  duration: DURATION_BASE,
  ease: EASE_OUT,
}

export const TRANSITION_EXIT: Transition = {
  duration: DURATION_EXIT,
  ease: EASE_IN,
}

/** Scrim container opacity fade (pair with an inner layer using `bg-overlay opacity-(--opacity-overlay)`). */
export const overlayScrimVariants: Variants = {
  initial: { opacity: 0 },
  animate: {
    opacity: 1,
    transition: { duration: DURATION_BASE, ease: EASE_OUT },
  },
  exit: {
    opacity: 0,
    transition: { duration: DURATION_EXIT, ease: EASE_IN },
  },
}

/** Centered modal dialog entrance and exit. */
export const dialogPanelVariants: Variants = {
  initial: { opacity: 0, scale: 0.97, y: 6 },
  animate: {
    opacity: 1,
    scale: 1,
    y: 0,
    transition: SPRING_DIALOG,
  },
  exit: {
    opacity: 0,
    scale: 0.97,
    y: 4,
    transition: { duration: DURATION_EXIT, ease: EASE_IN },
  },
}

/** Direction-aware floating menu / popover variants. */
export function menuPanelVariants(placement: 'top' | 'bottom' = 'bottom'): Variants {
  const offset = placement === 'top' ? 4 : -4
  const exitOffset = placement === 'top' ? 2 : -2
  return {
    initial: { opacity: 0, scale: 0.97, y: offset },
    animate: {
      opacity: 1,
      scale: 1,
      y: 0,
      transition: { duration: DURATION_BASE, ease: EASE_OUT },
    },
    exit: {
      opacity: 0,
      scale: 0.98,
      y: exitOffset,
      transition: { duration: DURATION_FAST, ease: EASE_IN },
    },
  }
}

/** Right-side drawer entrance and exit. */
export const drawerRightVariants: Variants = {
  initial: { opacity: 0, x: 24 },
  animate: {
    opacity: 1,
    x: 0,
    transition: SPRING_PANEL,
  },
  exit: {
    opacity: 0,
    x: 20,
    transition: TRANSITION_EXIT,
  },
}

/** Primary workspace view crossfade. */
export const viewFadeVariants: Variants = {
  initial: { opacity: 0, y: 4 },
  animate: {
    opacity: 1,
    y: 0,
    transition: TRANSITION_FAST,
  },
  exit: {
    opacity: 0,
    transition: { duration: 0.1, ease: EASE_IN },
  },
}

/** Chat message / empty-state subtle rise. */
export const messageEnterVariants: Variants = {
  initial: { opacity: 0, y: 8 },
  animate: {
    opacity: 1,
    y: 0,
    transition: TRANSITION_BASE,
  },
  exit: {
    opacity: 0,
    y: -4,
    transition: { duration: DURATION_FAST, ease: EASE_IN },
  },
}

/** Composer chips / staged attachment pills. */
export const pillChipVariants: Variants = {
  initial: { opacity: 0, scale: 0.9 },
  animate: {
    opacity: 1,
    scale: 1,
    transition: SPRING_SNAPPY,
  },
  exit: {
    opacity: 0,
    scale: 0.9,
    transition: { duration: DURATION_FAST, ease: EASE_IN },
  },
}

/** Settings drill-down navigation stack (`custom`: 1 = push, -1 = back, 0 = top-tab switch). */
export const settingsDrillVariants: Variants = {
  initial: (dir: number) => ({
    opacity: 0,
    x: dir === 0 ? 0 : dir * 16,
  }),
  animate: {
    opacity: 1,
    x: 0,
    transition: { duration: DURATION_BASE, ease: EASE_OUT },
  },
  exit: (dir: number) => ({
    opacity: 0,
    x: dir === 0 ? 0 : dir * -10,
    transition: { duration: DURATION_FAST, ease: EASE_IN },
  }),
}
