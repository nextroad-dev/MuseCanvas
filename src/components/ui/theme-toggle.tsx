import { useCallback } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import { MoonIcon as Moon, SunIcon as Sun } from '@/components/icons/muse'
import { resolveEffectiveTheme, updateAppearance, useAppearance } from '@/lib/appearance'
import { cn } from '@/lib/cn'
import { TRANSITION_FAST } from '@/lib/motion'
import { controlSquare, iconSize } from './size'

/**
 * Sun/Moon control backed by `appearance.ts`.
 * `initial={false}` ensures the first paint matches immediately with no flash,
 * while subsequent toggles smoothly rotate and crossfade between Sun and Moon.
 */
export function ThemeToggle({ className }: { className?: string }) {
  const appearance = useAppearance()
  const effectiveTheme = resolveEffectiveTheme(appearance.theme)
  const isDark = effectiveTheme === 'dark'

  const toggle = useCallback(() => {
    void updateAppearance({ theme: isDark ? 'light' : 'dark' })
  }, [isDark])

  return (
    <button
      type="button"
      onClick={toggle}
      aria-label={isDark ? '切换到浅色模式' : '切换到深色模式'}
      aria-pressed={isDark}
      className={cn(
        'inline-flex items-center justify-center rounded-control',
        controlSquare.sm,
        'text-muted-foreground hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active motion-press',
        className,
      )}
    >
      <AnimatePresence mode="wait" initial={false}>
        <motion.span
          key={isDark ? 'moon' : 'sun'}
          initial={{ rotate: -30, scale: 0.85, opacity: 0 }}
          animate={{ rotate: 0, scale: 1, opacity: 1 }}
          exit={{ rotate: 30, scale: 0.85, opacity: 0 }}
          transition={TRANSITION_FAST}
          className="inline-flex items-center justify-center"
        >
          {isDark ? (
            <Moon weight="bold" aria-hidden="true" className={iconSize.sm} />
          ) : (
            <Sun weight="bold" aria-hidden="true" className={iconSize.sm} />
          )}
        </motion.span>
      </AnimatePresence>
    </button>
  )
}
