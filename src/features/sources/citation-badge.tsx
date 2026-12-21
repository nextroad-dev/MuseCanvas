import { WarningIcon } from '@/components/icons/muse'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { SourceBindingView } from '@/lib/contract'
import { UNVERIFIED_LABEL_TEXT } from './citation-utils'

export interface CitationBadgeProps {
  label: string
  binding?: SourceBindingView | null
  active?: boolean
  onSelect?: (label: string, binding: SourceBindingView | null) => void
  className?: string
}

/**
 * Inline sentence-end citation badge (`[A1]`, `[B1]`, `[F1]`).
 * Unknown labels render explicitly as "来源待核实" with zero fabricated link.
 */
export function CitationBadge({
  label,
  binding = null,
  active = false,
  onSelect,
  className,
}: CitationBadgeProps) {
  const status = binding?.verificationStatus ?? 'unverified'
  const isUnverified = !binding || status === 'unverified'
  const isWarning = status === 'linkLeadOnly' || status === 'assetMissing'
  const display = isUnverified ? UNVERIFIED_LABEL_TEXT : label

  const titleText = binding
    ? `${binding.localLabel} · ${binding.snapshot.title}${binding.snapshot.domain ? ` (${binding.snapshot.domain})` : ''}`
    : `${label} · ${UNVERIFIED_LABEL_TEXT}（未找到对应来源）`

  return (
    <button
      type="button"
      title={titleText}
      aria-label={titleText}
      aria-pressed={active || undefined}
      onClick={() => onSelect?.(label, binding)}
      className={cn(
        'inline-flex items-center gap-0.5 rounded-pill border px-1.5 py-0.5 align-baseline font-mono text-overline transition-colors',
        'focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-border-focus',
        isUnverified && 'border-danger-border bg-danger-soft text-danger',
        !isUnverified && isWarning && 'border-warning-border bg-warning-soft text-warning',
        !isUnverified && !isWarning && active && 'border-border bg-tonal-selected font-medium text-foreground',
        !isUnverified && !isWarning && !active && 'border-border bg-tonal text-foreground hover:bg-tonal-hover',
        className,
      )}
    >
      {isUnverified && <WarningIcon className={iconSize.xs} aria-hidden="true" />}
      <span>{display}</span>
    </button>
  )
}
