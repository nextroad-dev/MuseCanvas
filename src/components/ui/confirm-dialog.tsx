import { useEffect, useRef } from 'react'
import { buttonClass } from './button'

interface ConfirmDialogProps {
  open: boolean
  title: string
  description?: string
  confirmLabel?: string
  onConfirm: () => void
  onCancel: () => void
}

/** Modal confirmation for destructive actions. Esc / scrim click cancels. */
export function ConfirmDialog({ open, title, description, confirmLabel = '删除', onConfirm, onCancel }: ConfirmDialogProps) {
  const cancelRef = useRef<HTMLButtonElement>(null)

  useEffect(() => {
    if (!open) return
    cancelRef.current?.focus()
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onCancel()
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, onCancel])

  if (!open) return null
  return (
    <div className="fixed inset-0 z-modal flex items-center justify-center p-6">
      <div
        aria-hidden="true"
        onClick={onCancel}
        className="motion-fade-in absolute inset-0 bg-overlay opacity-(--opacity-overlay)"
      />
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-title"
        className="motion-dialog-in relative w-full max-w-dialog-narrow rounded-panel bg-surface p-6 shadow-modal"
      >
        <h2 id="confirm-title" className="text-subtitle">
          {title}
        </h2>
        {description && <p className="mt-2 text-sm text-muted-foreground">{description}</p>}
        <div className="mt-6 flex justify-end gap-2">
          <button ref={cancelRef} type="button" onClick={onCancel} className={buttonClass('tonal')}>
            取消
          </button>
          <button type="button" onClick={onConfirm} className={buttonClass('danger')}>
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  )
}
