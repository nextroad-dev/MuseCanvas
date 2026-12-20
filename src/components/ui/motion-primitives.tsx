import { type CSSProperties, type HTMLAttributes, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { AnimatePresence, motion, type HTMLMotionProps } from 'motion/react'
import { cn } from '@/lib/cn'
import {
  DURATION_BASE,
  DURATION_FAST,
  EASE_IN,
  EASE_STANDARD,
  menuPanelVariants,
  overlayScrimVariants,
} from '@/lib/motion'

export interface AnimatedDisclosureProps {
  open: boolean
  children: ReactNode
  className?: string
}

/** Smooth height + opacity disclosure container for collapsible details and filter panels. */
export function AnimatedDisclosure({ open, children, className }: AnimatedDisclosureProps) {
  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div
          key="disclosure"
          initial={{ height: 0, opacity: 0 }}
          animate={{
            height: 'auto',
            opacity: 1,
            transition: { duration: DURATION_BASE, ease: EASE_STANDARD },
          }}
          exit={{
            height: 0,
            opacity: 0,
            transition: { duration: DURATION_FAST, ease: EASE_IN },
          }}
          className={cn('overflow-hidden', className)}
        >
          {children}
        </motion.div>
      )}
    </AnimatePresence>
  )
}

export interface AnimatedPopoverMenuProps
  extends Omit<HTMLAttributes<HTMLDivElement>, 'onAnimationStart' | 'onDragStart' | 'onDragEnd' | 'onDrag'> {
  open: boolean
  placement?: 'top' | 'bottom'
  portalTarget?: HTMLElement | null
  style?: CSSProperties
  children: ReactNode
}

/** Direction-aware floating menu panel with AnimatePresence exit protection. */
export function AnimatedPopoverMenu({
  open,
  placement = 'bottom',
  portalTarget,
  className,
  style,
  children,
  ...rest
}: AnimatedPopoverMenuProps) {
  const variants = menuPanelVariants(placement)
  const content = (
    <AnimatePresence>
      {open && (
        <motion.div
          key="popover-menu"
          variants={variants}
          initial="initial"
          animate="animate"
          exit="exit"
          style={style}
          className={className}
          {...(rest as HTMLMotionProps<'div'>)}
        >
          {children}
        </motion.div>
      )}
    </AnimatePresence>
  )

  if (portalTarget) {
    return createPortal(content, portalTarget)
  }
  return content
}

export interface AnimatedModalShellProps {
  open: boolean
  onBackdropClick?: () => void
  zIndexClass?: string
  containerClassName?: string
  children: ReactNode
}

/**
 * Portal-backed modal overlay shell with synchronized scrim fade and AnimatePresence exit.
 * Children should render the dialog panel itself (e.g. `<motion.div variants={dialogPanelVariants} ... />`).
 */
export function AnimatedModalShell({
  open,
  onBackdropClick,
  zIndexClass = 'z-modal',
  containerClassName,
  children,
}: AnimatedModalShellProps) {
  if (typeof document === 'undefined') return null

  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div
          key="modal-shell"
          initial="initial"
          animate="animate"
          exit="exit"
          className={cn(
            'fixed inset-0 flex items-center justify-center p-6 select-none',
            zIndexClass,
            containerClassName,
          )}
        >
          <motion.div
            aria-hidden="true"
            variants={overlayScrimVariants}
            onClick={onBackdropClick}
            className="absolute inset-0"
          >
            <div className="h-full w-full bg-overlay opacity-(--opacity-overlay)" />
          </motion.div>
          {children}
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  )
}
