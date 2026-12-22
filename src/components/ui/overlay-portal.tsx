import { createContext, useContext, useEffect, useRef, useState } from 'react'

const OverlayPortalContext = createContext<HTMLElement | null>(null)

export interface OverlayPortalProviderProps {
  container: HTMLElement | null
  children: React.ReactNode
}

/**
 * Provides a modal-scoped portal target so floating menus opened inside a dialog
 * escape `overflow` clipping while remaining inside the dialog's focus/DOM scope.
 */
export function OverlayPortalProvider({ container, children }: OverlayPortalProviderProps) {
  return <OverlayPortalContext.Provider value={container}>{children}</OverlayPortalContext.Provider>
}

export function useOverlayContainer(): HTMLElement | null {
  const scoped = useContext(OverlayPortalContext)
  return scoped ?? (typeof document !== 'undefined' ? document.body : null)
}

/** Check if the user prefers reduced motion right now. */
export function prefersReducedMotion(): boolean {
  if (typeof window === 'undefined' || !window.matchMedia) return false
  return window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

/**
 * Safe mount/exit state for animated overlays (menus, dialogs).
 * Guarantees rapid open/close never leaks timers or leaves an unfocusable exit copy on screen.
 */
export function useOverlayExit(open: boolean, exitDurationMs: number): { mounted: boolean; closing: boolean } {
  const [mounted, setMounted] = useState(open)
  const [closing, setClosing] = useState(false)
  const timerRef = useRef<number | null>(null)

  useEffect(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current)
      timerRef.current = null
    }

    if (open) {
      setMounted(true)
      setClosing(false)
      return
    }

    if (!mounted) return

    if (prefersReducedMotion() || exitDurationMs <= 0) {
      setClosing(false)
      setMounted(false)
      return
    }

    setClosing(true)
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null
      setClosing(false)
      setMounted(false)
    }, exitDurationMs)

    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current)
        timerRef.current = null
      }
    }
  }, [open, mounted, exitDurationMs])

  return { mounted, closing }
}
