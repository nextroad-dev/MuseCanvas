import { useEffect } from 'react'
import { motion } from 'motion/react'
import { ArrowSquareOutIcon, FileTextIcon, GlobeIcon, WarningIcon, XIcon } from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { drawerRightVariants, SPRING_SNAPPY } from '@/lib/motion'
import type { SourceBindingView } from '@/lib/contract'
import {
  formatLocatorSummary,
  isSafeHttpUrl,
  snippetBasisLabel,
  UNVERIFIED_LABEL_TEXT,
  verificationStatusLabel,
  warningLabel,
} from './citation-utils'

function formatPublishedDate(raw: string | null | undefined): string {
  if (!raw) return '日期未知'
  const trimmed = raw.trim()
  const isoMatch = /^(\d{4}-\d{2}-\d{2})/.exec(trimmed)
  if (isoMatch) return isoMatch[1]
  const parsed = Date.parse(trimmed)
  if (!Number.isNaN(parsed)) {
    const d = new Date(parsed)
    const y = d.getFullYear()
    const m = String(d.getMonth() + 1).padStart(2, '0')
    const day = String(d.getDate()).padStart(2, '0')
    return `${y}-${m}-${day}`
  }
  return trimmed
}

export interface SourcePanelProps {
  sources: readonly SourceBindingView[]
  selectedLabel?: string | null
  unresolvedLabels?: readonly string[]
  onSelectLabel?: (label: string) => void
  onOpenUrl?: (safeUrl: string) => void
  onClose?: () => void
  className?: string
}

/**
 * Displays immutable source snapshots for a chat reply or artifact version.
 * Never auto-fetches remote pages; opening an original URL requires an explicit user click.
 * All snippets are rendered strictly as untrusted plain text.
 */
export function SourcePanel({
  sources,
  selectedLabel = null,
  unresolvedLabels = [],
  onSelectLabel,
  onOpenUrl,
  onClose,
  className,
}: SourcePanelProps) {
  useEffect(() => {
    if (!onClose) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return
      e.preventDefault()
      onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const sorted = selectedLabel
    ? [
        ...sources.filter((s) => s.localLabel === selectedLabel),
        ...sources.filter((s) => s.localLabel !== selectedLabel),
      ]
    : [...sources]

  const hasWebBody = sources.some((s) => s.snapshot.snippetBasis === 'webPageBody')
  const hasSearchSnippet = sources.some((s) => s.snapshot.snippetBasis === 'searchSnippet')
  const hasLocalSource = sources.some(
    (s) => s.snapshot.kind === 'attachmentPage' || s.snapshot.kind === 'tableRow',
  )
  const basisSummary = hasWebBody && hasSearchSnippet
    ? '含已读取网页正文与搜索摘要'
    : hasWebBody
      ? '含已读取网页正文'
      : hasSearchSnippet
        ? '仅含搜索摘要，未读取网页全文'
        : hasLocalSource
          ? '来自已授权本地附件'
          : '来源快照'

  return (
    <motion.aside
      aria-label="来源详情"
      variants={drawerRightVariants}
      initial="initial"
      animate="animate"
      exit="exit"
      className={cn(
        'flex h-full flex-col border-l border-border bg-surface text-foreground',
        className,
      )}
    >
      <header className="flex items-center justify-between gap-2 border-b border-border px-4 py-3">
        <div className="min-w-0">
          <h2 className="text-module text-foreground">来源</h2>
          <p className="mt-0.5 text-xs text-muted-foreground">
            共 {sources.length} 条 · {basisSummary}
          </p>
        </div>
        {onClose && (
          <button
            type="button"
            aria-label="关闭来源面板"
            onClick={onClose}
            className={buttonClass('ghost', 'sm')}
          >
            <XIcon className={iconSize.sm} aria-hidden="true" />
          </button>
        )}
      </header>

      <div className="flex-1 overflow-y-auto px-4 py-3">
        {unresolvedLabels.length > 0 && (
          <div className="mb-3 rounded-control border border-danger-border bg-danger-soft px-3 py-2 text-xs text-danger">
            <div className="flex items-center gap-1.5 font-medium">
              <WarningIcon className={iconSize.xs} aria-hidden="true" />
              <span>{UNVERIFIED_LABEL_TEXT}</span>
            </div>
            <p className="mt-1">
              以下引用缺少对应来源：{unresolvedLabels.join('、')}
            </p>
          </div>
        )}

        {sorted.length === 0 ? (
          <p className="py-6 text-sm text-muted-foreground">暂无引用来源。</p>
        ) : (
          <ul className="flex flex-col gap-3">
            {sorted.map((item) => {
              const snap = item.snapshot
              const isSelected = selectedLabel === item.localLabel
              const isLocal = snap.kind === 'attachmentPage' || snap.kind === 'tableRow'
              const locatorText = formatLocatorSummary(snap.locator)
              const safeUrl = isSafeHttpUrl(snap.safeUrl) ? snap.safeUrl : null
              const basisText = snippetBasisLabel(snap.snippetBasis)

              return (
                <motion.li
                  key={item.bindingId}
                  layout
                  transition={SPRING_SNAPPY}
                  onClick={() => onSelectLabel?.(item.localLabel)}
                  className={cn(
                    'flex flex-col gap-2 rounded-card border p-3 transition-colors',
                    isSelected ? 'border-border bg-tonal-selected' : 'border-border bg-surface hover:bg-surface-hover',
                  )}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="rounded-pill bg-tonal px-1.5 py-0.5 font-mono text-overline text-foreground">
                          {item.localLabel}
                        </span>
                        <Badge
                          variant={
                            item.verificationStatus === 'verified'
                              ? 'neutral'
                              : item.verificationStatus === 'assetMissing'
                                ? 'danger'
                                : 'warning'
                          }
                        >
                          {basisText}
                        </Badge>
                        {item.verificationStatus !== 'verified' && (
                          <Badge variant={item.verificationStatus === 'assetMissing' ? 'danger' : 'warning'}>
                            {verificationStatusLabel(item.verificationStatus)}
                          </Badge>
                        )}
                      </div>
                      <h3 className="mt-1.5 flex items-center gap-1.5 text-sm font-medium text-foreground select-text">
                        {isLocal ? (
                          <FileTextIcon className={cn(iconSize.xs, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                        ) : (
                          <GlobeIcon className={cn(iconSize.xs, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                        )}
                        <span className="truncate">{snap.title}</span>
                      </h3>
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs text-muted-foreground select-text">
                    {[
                      snap.domain || null,
                      formatPublishedDate(snap.publishedAt),
                      snap.providerDisplayName ?? (isLocal ? '本地附件' : null),
                    ]
                      .filter(Boolean)
                      .map((meta, metaIdx) => (
                        <span key={`${item.bindingId}-meta-${metaIdx}`} className="inline-flex items-center gap-1.5">
                          {metaIdx > 0 && <span aria-hidden="true" className="opacity-40">·</span>}
                          <span>{meta}</span>
                        </span>
                      ))}
                  </div>

                  {(snap.assetName || locatorText) && (
                    <div className="rounded-control bg-tonal px-2.5 py-1.5 text-xs text-foreground select-text">
                      <span className="font-medium">{snap.assetName ?? '本地附件'}</span>
                      {locatorText && <span className="text-muted-foreground"> · {locatorText}</span>}
                    </div>
                  )}

                  {snap.snippet ? (
                    <blockquote className="m-0 border-l-2 border-border pl-2.5 text-xs leading-relaxed text-muted-foreground select-text">
                      {snap.snippet}
                    </blockquote>
                  ) : (
                    <p className="text-xs text-muted-foreground">暂无摘要，仅作链接参考。</p>
                  )}

                  {snap.warnings.length > 0 && (
                    <div className="flex flex-wrap gap-1">
                      {snap.warnings.map((w) => (
                        <Badge key={w} variant={w === 'promptInjectionDetected' || w === 'assetMissing' ? 'danger' : 'warning'}>
                          {warningLabel(w)}
                        </Badge>
                      ))}
                    </div>
                  )}

                  {safeUrl && onOpenUrl && (
                    <div className="flex justify-end pt-1">
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation()
                          onOpenUrl(safeUrl)
                        }}
                        className={buttonClass('ghost', 'sm')}
                      >
                        <ArrowSquareOutIcon className={iconSize.xs} aria-hidden="true" />
                        打开原文
                      </button>
                    </div>
                  )}
                </motion.li>
              )
            })}
          </ul>
        )}
      </div>
    </motion.aside>
  )
}
