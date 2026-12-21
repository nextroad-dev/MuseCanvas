/**
 * Source evidence verifier & refresh diff/rebind panel (D04 & D05).
 * Highlights conflicting dates, staleness, unverified claims, and confirms rebinds explicitly.
 */
import { useState } from 'react'
import { ArrowClockwiseIcon, CheckIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { EvidenceClaimCheck, SourceRefreshPreview } from '@/lib/contract'

export interface EvidencePanelProps {
  checks: EvidenceClaimCheck[]
  refreshPreview?: SourceRefreshPreview | null
  onJumpToSnapshot?: (snapshotId: string, start?: number, end?: number) => void
  onRefreshUpdated?: (preview: SourceRefreshPreview) => void
}

export function EvidencePanel({
  checks,
  refreshPreview,
  onJumpToSnapshot,
  onRefreshUpdated,
}: EvidencePanelProps) {
  const [busy, setBusy] = useState(false)
  const [locatedQuote, setLocatedQuote] = useState<{ snapshotId: string; excerpt: string } | null>(null)

  const handleLocateQuote = async (snapshotId: string, query: string, fallbackStart?: number, fallbackEnd?: number) => {
    setBusy(true)
    try {
      const range = await api.evidenceLocateQuote(snapshotId, query)
      setLocatedQuote({ snapshotId, excerpt: range?.quote ?? query })
      onJumpToSnapshot?.(snapshotId, range?.start ?? fallbackStart, range?.end ?? fallbackEnd)
    } catch {
      onJumpToSnapshot?.(snapshotId, fallbackStart, fallbackEnd)
    } finally {
      setBusy(false)
    }
  }

  const handleRefreshSnapshot = async (bindingId: string, oldSnapshotId: string) => {
    setBusy(true)
    try {
      const next = await api.sourceSnapshotRefresh(bindingId, oldSnapshotId, null)
      onRefreshUpdated?.(next)
    } finally {
      setBusy(false)
    }
  }

  const handleConfirmRebind = async (confirm: boolean) => {
    if (!refreshPreview) return
    setBusy(true)
    try {
      const updated = await api.sourceBindingConfirmUpdate(refreshPreview.id, confirm)
      onRefreshUpdated?.(updated)
    } finally {
      setBusy(false)
    }
  }

  return (
    <section aria-label="来源证据核查与更新" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="flex flex-col gap-1.5">
        {checks.map((item) => (
          <div key={item.claimId} className="flex flex-wrap items-center justify-between gap-2 rounded-control border border-border/70 bg-tonal/40 px-2.5 py-2">
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-1.5 font-medium text-foreground">
                <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
                <span>{item.verdict}</span>
                {item.publishedAt && (
                  <span className="text-muted-foreground">发布：{item.publishedAt}</span>
                )}
              </div>
              <p className="m-0 mt-0.5 text-muted-foreground">{item.detail}</p>
            </div>
            {item.snapshotId && (
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    void handleLocateQuote(
                      item.snapshotId!,
                      item.range?.quote?.trim() || item.claimId,
                      item.range?.start,
                      item.range?.end,
                    )
                  }
                  className={buttonClass('tonal', 'sm')}
                >
                  定位原文
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleRefreshSnapshot(item.claimId, item.snapshotId!)}
                  className={buttonClass('ghost', 'sm')}
                >
                  重新抓取
                </button>
              </div>
            )}
          </div>
        ))}
      </div>

      {locatedQuote && (
        <div role="status" className="rounded-control border border-border/70 bg-tonal/50 px-2.5 py-1.5 text-muted-foreground">
          已定位原文 ({locatedQuote.snapshotId})：{locatedQuote.excerpt}
        </div>
      )}

      {refreshPreview && (
        <div className="flex flex-col gap-2 rounded-control border border-border bg-tonal/50 p-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1 font-medium text-foreground">
              <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
              {refreshPreview.offlineFallback
                ? '当前离线或抓取失败，继续保留旧快照可读'
                : refreshPreview.changed
                  ? '来源内容有更新，请确认是否替换引用绑定'
                  : '内容哈希一致，已去重'}
            </span>
            {refreshPreview.changed && !refreshPreview.confirmed && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleConfirmRebind(true)}
                className={buttonClass('primary', 'sm')}
              >
                <CheckIcon className={iconSize.xs} aria-hidden="true" />
                确认换绑
              </button>
            )}
          </div>
          {refreshPreview.diff.length > 0 && (
            <div className="max-h-32 overflow-auto rounded-sm border border-border bg-surface p-2 font-mono">
              {refreshPreview.diff.map((line, idx) => (
                <div
                  key={idx}
                  className={line.kind === 'added' ? 'text-success' : 'text-danger'}
                >
                  {line.kind === 'added' ? '+' : '-'} {line.text}
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </section>
  )
}
