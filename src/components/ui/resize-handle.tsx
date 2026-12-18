import { useCallback, useRef } from 'react'
import { cn } from '@/lib/cn'

interface ResizeHandleProps {
  /** Called with the pointer's x position relative to the container's left edge. */
  onResize: (x: number, containerWidth: number) => void
  containerRef: React.RefObject<HTMLElement | null>
  className?: string
}

/** Vertical splitter between the chat pane and the artifact panel. */
export function ResizeHandle({ onResize, containerRef, className }: ResizeHandleProps) {
  const dragging = useRef(false)

  const onPointerDown = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    dragging.current = true
    e.currentTarget.setPointerCapture(e.pointerId)
  }, [])

  const onPointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!dragging.current || !containerRef.current) return
      const rect = containerRef.current.getBoundingClientRect()
      onResize(e.clientX - rect.left, rect.width)
    },
    [containerRef, onResize],
  )

  const stop = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    dragging.current = false
    e.currentTarget.releasePointerCapture(e.pointerId)
  }, [])

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label="调整面板宽度"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={stop}
      onPointerCancel={stop}
      className={cn(
        'group relative w-2 shrink-0 cursor-col-resize touch-none select-none',
        className,
      )}
    >
      <div className="absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-border transition-colors group-hover:bg-border-strong" />
    </div>
  )
}
