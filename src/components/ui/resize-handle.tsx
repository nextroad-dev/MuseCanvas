import { useCallback, useRef, useState } from 'react'
import { cn } from '@/lib/cn'

interface ResizeHandleProps {
  /** Called with the splitter's left x position relative to the container's left edge. */
  onResize: (x: number, containerWidth: number) => void
  containerRef: React.RefObject<HTMLElement | null>
  onDraggingChange?: (dragging: boolean) => void
  /** Current right-panel width percentage (0-100) for assistive tech. */
  valueNow?: number
  className?: string
}

const KEYBOARD_STEP_PX = 24
const KEYBOARD_LARGE_STEP_PX = 64

/** Vertical splitter between the chat pane and the artifact panel. */
export function ResizeHandle({
  onResize,
  containerRef,
  onDraggingChange,
  valueNow,
  className,
}: ResizeHandleProps) {
  const dragging = useRef(false)
  const pointerOffset = useRef(0)
  const [isDragging, setIsDragging] = useState(false)

  const onPointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      dragging.current = true
      pointerOffset.current = e.clientX - e.currentTarget.getBoundingClientRect().left
      setIsDragging(true)
      onDraggingChange?.(true)
      e.currentTarget.setPointerCapture(e.pointerId)
    },
    [onDraggingChange],
  )

  const onPointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!dragging.current || !containerRef.current) return
      const rect = containerRef.current.getBoundingClientRect()
      onResize(e.clientX - rect.left - pointerOffset.current, rect.width)
    },
    [containerRef, onResize],
  )

  const stop = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!dragging.current) return
      dragging.current = false
      setIsDragging(false)
      onDraggingChange?.(false)
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId)
      }
    },
    [onDraggingChange],
  )

  const onKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      if (!containerRef.current) return
      const rect = containerRef.current.getBoundingClientRect()
      if (rect.width <= 0) return
      const handleRect = e.currentTarget.getBoundingClientRect()
      const currentX = handleRect.left - rect.left
      const step = e.shiftKey ? KEYBOARD_LARGE_STEP_PX : KEYBOARD_STEP_PX

      if (e.key === 'ArrowLeft') {
        e.preventDefault()
        onResize(currentX - step, rect.width)
      } else if (e.key === 'ArrowRight') {
        e.preventDefault()
        onResize(currentX + step, rect.width)
      } else if (e.key === 'Home') {
        e.preventDefault()
        onResize(0, rect.width)
      } else if (e.key === 'End') {
        e.preventDefault()
        onResize(rect.width, rect.width)
      }
    },
    [containerRef, onResize],
  )

  return (
    <div
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label="调整面板宽度"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={valueNow}
      data-dragging={isDragging ? 'true' : undefined}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={stop}
      onPointerCancel={stop}
      onKeyDown={onKeyDown}
      className={cn(
        'resize-handle focus-ring-delegated group relative flex w-2 shrink-0 cursor-col-resize items-center justify-center touch-none select-none',
        className,
      )}
    >
      <div className="resize-handle-pill pointer-events-none" aria-hidden="true" />
    </div>
  )
}
