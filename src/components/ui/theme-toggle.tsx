import { useCallback } from 'react'
import { MoonIcon as Moon, SunIcon as Sun } from '@phosphor-icons/react'
import { resolveEffectiveTheme, updateAppearance, useAppearance } from '@/lib/appearance'
import { cn } from '@/lib/cn'
import { controlSquare, iconSize } from './size'

/**
 * Sun/Moon control backed by `appearance.ts`.
 *
 * Both glyphs ship in the markup and CSS picks one through the `dark:` variant, so
 * the icon shown on the very first paint is already the right one: no wrong-icon
 * flash, and the server HTML matches the client's hydration output. `aria-pressed`
 * and `aria-label` carry the current state and the action, and the hit target is a
 * `--control-md` control.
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
        controlSquare.md,
        'text-muted-foreground hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active motion-press',
        className,
      )}
    >
      <Sun weight="bold" aria-hidden="true" className={`block ${iconSize.md} dark:hidden`} />
      <Moon weight="bold" aria-hidden="true" className={`hidden ${iconSize.md} dark:block`} />
    </button>
  )
}
