/**
 * Source evidence verifier & refresh diff/rebind panel (D04 & D05).
 * Highlights conflicting dates, staleness, unverified claims, and confirms rebinds explicitly.
 */
import { useState } from 'react'
import { ArrowClockwiseIcon, CheckIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  EvidenceClaimCheck,
  EvidenceLocateScope,
  EvidenceSnapshotRef,
  SourceRefreshPreview,
} from '@/lib/contract'

export interface EvidencePanelProps {
  checks: EvidenceClaimCheck[]
  /** Current conversation/project/binding scope required by the backend locate command. */
  scope?: EvidenceLocateScope | null
  refreshPreview?: SourceRefreshPreview | null
  onJumpToSnapshot?: (snapshotId: string, start?: number, end?: number) => void
  onRefreshUpdated?: (preview: SourceRefreshPreview) => void
}

/**
 * D04: build an unambiguous locate scope. `bindingId` is authoritative when present;
 * message/artifact/version selectors are intentionally never mixed into the same request.
 */
export function buildEvidenceLocateScope(
  scope: EvidenceLocateScope | null | undefined,
  bindingId?: string | null,
): EvidenceLocateScope {
  return {
    conversationId: scope?.conversationId ?? null,
    projectId: scope?.projectId ?? null,
    bindingId: bindingId ?? scope?.bindingId ?? null,
    messageId: null,
    artifactId: null,
    versionId: null,
  }
}

export function EvidencePanel({
  checks,
  scope,
  refreshPreview,
  onJumpToSnapshot,
  onRefreshUpdated,
}: EvidencePanelProps) {
  const [busy, setBusy] = useState(false)
  const [locatedQuote, setLocatedQuote] = useState<{ snapshotId: string; excerpt: string } | null>(null)

  const handleLocateQuote = async (
    snapshotId: string,
    query: string,
    fallbackStart?: number,
    fallbackEnd?: number,
    bindingId?: string | null,
  ) => {
    setBusy(true)
    try {
      const range = await api.evidenceLocateQuote(
        snapshotId,
        query,
        buildEvidenceLocateScope(scope, bindingId),
      )
      setLocatedQuote({ snapshotId, excerpt: range?.quote ?? query })
      onJumpToSnapshot?.(snapshotId, range?.start ?? fallbackStart, range?.end ?? fallbackEnd)
    } catch (e) {
      setLocatedQuote({
        snapshotId,
        excerpt: e instanceof Error ? e.message : '无法定位原文（缺少会话或绑定作用域）',
      })
      onJumpToSnapshot?.(snapshotId, fallbackStart, fallbackEnd)
    } finally {
      setBusy(false)
    }
  }

  const handleRefreshSnapshot = async (bindingId: string, oldSnapshotId: string) => {
    setBusy(true)
    try {
      const next = await api.sourceSnapshotRefresh(
        bindingId,
        oldSnapshotId,
        null,
        scope?.conversationId ?? null,
      )
      onRefreshUpdated?.(next)
    } catch (e) {
      setLocatedQuote({
        snapshotId: oldSnapshotId,
        excerpt: e instanceof Error ? e.message : '刷新抓取失败',
      })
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
    } catch (e) {
      setLocatedQuote({
        snapshotId: refreshPreview.oldSnapshotId,
        excerpt: e instanceof Error ? e.message : '确认换绑失败',
      })
    } finally {
      setBusy(false)
    }
  }

  const resolveBindingId = (ref: EvidenceSnapshotRef): string | null => {
    if (ref.bindingId) return ref.bindingId
    if (refreshPreview && refreshPreview.oldSnapshotId === ref.snapshotId) {
      return refreshPreview.bindingId
    }
    return null
  }

  const renderSnapshotActions = (ref: EvidenceSnapshotRef, claimId: string) => (
    <div key={ref.snapshotId} className="flex w-full flex-wrap items-center justify-between gap-2 rounded-control border border-border/60 bg-tonal/30 px-2 py-1">
      <span className="min-w-0 flex-1 truncate text-muted-foreground">
        {ref.supportsClaim ? '支持主张' : '未命中原文'} · {ref.snapshotId.slice(0, 8)}
        {ref.publishedAt ? ` · 发布于 ${ref.publishedAt}` : ''}
      </span>
      <div className="flex items-center gap-1.5">
        <button
          type="button"
          disabled={busy}
          onClick={() =>
            void handleLocateQuote(
              ref.snapshotId,
              ref.range?.quote?.trim() || claimId,
              ref.range?.start,
              ref.range?.end,
              ref.bindingId ?? null,
            )
          }
          className={buttonClass('tonal', 'sm')}
        >
          定位原文
        </button>
        <button
          type="button"
          disabled={busy || !resolveBindingId(ref)}
          title={resolveBindingId(ref) ? undefined : '该来源尚未绑定到消息或作品'}
          onClick={() => {
            const bindingId = resolveBindingId(ref)
            if (bindingId) void handleRefreshSnapshot(bindingId, ref.snapshotId)
          }}
          className={buttonClass('ghost', 'sm')}
        >
          重新抓取
        </button>
      </div>
    </div>
  )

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
              <div className="flex w-full flex-col gap-1">
                {(item.snapshotRefs && item.snapshotRefs.length > 0
                  ? item.snapshotRefs
                  : [
                      {
                        snapshotId: item.snapshotId,
                        bindingId: item.bindingId ?? null,
                        range: item.range ?? null,
                        fetchedAt: item.fetchedAt ?? null,
                        publishedAt: item.publishedAt ?? null,
                        supportsClaim: item.verdict === 'verified',
                      },
                    ]
                ).map((ref) => renderSnapshotActions(ref, item.claimId))}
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
