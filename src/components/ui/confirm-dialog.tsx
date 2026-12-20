import { useEffect, useId, useRef, type ReactNode } from 'react'
import { motion } from 'motion/react'
import { dialogPanelVariants } from '@/lib/motion'
import { buttonClass, type ButtonVariant } from './button'
import { AnimatedModalShell } from './motion-primitives'

interface ConfirmDialogProps {
  open: boolean
  title: string
  description?: string
  children?: ReactNode
  confirmLabel?: string
  secondaryLabel?: string
  cancelLabel?: string
  confirmVariant?: ButtonVariant
  confirmDisabled?: boolean
  onConfirm: () => void
  onSecondary?: () => void
  onCancel: () => void
}

function getDialogFocusables(root: HTMLElement): HTMLElement[] {
  const selector = [
    'button:not([disabled])',
    'a[href]',
    'input:not([disabled]):not([type="hidden"])',
    'select:not([disabled])',
    'textarea:not([disabled])',
    '[tabindex]:not([tabindex="-1"])',
  ].join(',')
  return Array.from(root.querySelectorAll<HTMLElement>(selector)).filter(
    (el) => el.offsetParent !== null || el === document.activeElement,
  )
}

/** Modal confirmation for destructive or draft-discard actions. Esc / scrim click cancels without closing underlying modals. */
export function ConfirmDialog({
  open,
  title,
  description,
  children,
  confirmLabel = '删除',
  secondaryLabel,
  cancelLabel = '取消',
  confirmVariant = 'danger',
  confirmDisabled = false,
  onConfirm,
  onSecondary,
  onCancel,
}: ConfirmDialogProps) {
  const titleId = useId()
  const dialogRef = useRef<HTMLDivElement>(null)
  const cancelRef = useRef<HTMLButtonElement>(null)
  const openerRef = useRef<HTMLElement | null>(null)

  useEffect(() => {
    if (!open) return
    openerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onCancel()
        return
      }
      if (e.key === 'Tab' && dialogRef.current) {
        const focusables = getDialogFocusables(dialogRef.current)
        if (focusables.length === 0) return
        const first = focusables[0]
        const last = focusables[focusables.length - 1]
        const active = document.activeElement
        if (e.shiftKey) {
          if (active === first || !dialogRef.current.contains(active)) {
            e.preventDefault()
            last?.focus()
          }
        } else if (active === last || !dialogRef.current.contains(active)) {
          e.preventDefault()
          first?.focus()
        }
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => {
      window.removeEventListener('keydown', onKey, true)
      const opener = openerRef.current
      if (opener && opener.isConnected) opener.focus()
    }
  }, [open, onCancel])

  // Focus Cancel when the dialog opens.
  useEffect(() => {
    if (!open) return
    const raf = window.requestAnimationFrame(() => {
      cancelRef.current?.focus()
    })
    return () => window.cancelAnimationFrame(raf)
  }, [open])

  return (
    <AnimatedModalShell open={open} onBackdropClick={onCancel} zIndexClass="z-command">
      <motion.div
        ref={dialogRef}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        variants={dialogPanelVariants}
        className="relative w-full max-w-dialog-narrow rounded-panel border border-border bg-surface p-5 shadow-modal"
      >
        <h2 id={titleId} className="text-subtitle">
          {title}
        </h2>
        {description && <p className="mt-2 text-sm text-muted-foreground">{description}</p>}
        {children && <div className="mt-3">{children}</div>}
        <div className="mt-5 flex justify-end gap-2">
          <button ref={cancelRef} type="button" onClick={onCancel} className={buttonClass('tonal')}>
            {cancelLabel}
          </button>
          {secondaryLabel && onSecondary && (
            <button type="button" onClick={onSecondary} className={buttonClass('ghost')}>
              {secondaryLabel}
            </button>
          )}
          <button type="button" disabled={confirmDisabled} onClick={onConfirm} className={buttonClass(confirmVariant)}>
            {confirmLabel}
          </button>
        </div>
      </motion.div>
    </AnimatedModalShell>
  )
}
