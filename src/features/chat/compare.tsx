/**
 * Parallel multi-model comparison & synthesis with atomic budget tracking (D02).
 * Polls `compare_run_get` while background branches are still running so results from the
 * background task remain visible after the initial `compare_run_start` response.
 */
import { useEffect, useState } from 'react'
import { CheckIcon, XIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ParallelCompareBranch, ParallelCompareRun } from '@/lib/contract'

export const COMPARE_POLL_INTERVAL_MS = 700

export function shouldPollCompareRun(run: ParallelCompareRun | null | undefined): boolean {
  if (!run) return false
  if (run.status !== 'running') return false
  return run.branches.some((branch) => branch.status === 'running')
}

export function compareRunStatusText(run: ParallelCompareRun): string {
  if (run.status === 'completed') return '综合已完成'
  if (run.status === 'cancelled') return '已取消并释放预留预算'
  if (run.status === 'failed') return '全部分支失败，已释放预留预算'
  if (run.branches.length === 0) return '未返回候选分支'
  const succeeded = run.branches.filter((b) => b.status === 'done' && (b.content ?? '').trim().length > 0)
  if (run.status === 'awaiting_synthesis') {
    return succeeded.length > 0 ? '分支已结束，可综合可用结果' : '没有可用候选结果'
  }
  if (shouldPollCompareRun(run)) return '分支生成中…'
  if (succeeded.length === 0) return '没有可用候选结果'
  return '分支已结束，可综合可用结果'
}

export function canSynthesizeCompareRun(run: ParallelCompareRun): boolean {
  if (run.status !== 'running' && run.status !== 'awaiting_synthesis') return false
  return run.branches.some((branch) => branch.status === 'done' && Boolean(branch.content?.trim()))
}

export function canCancelCompareRun(run: ParallelCompareRun): boolean {
  return run.status === 'running' || run.status === 'awaiting_synthesis'
}

export function compareErrorText(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message
  if (error && typeof error === 'object' && 'message' in error) {
    const message = (error as { message?: unknown }).message
    if (typeof message === 'string' && message.trim()) return message
  }
  return fallback
}

function branchStatusLabel(status: ParallelCompareBranch['status']): string {
  if (status === 'running') return '生成中'
  if (status === 'done') return '完成'
  if (status === 'failed') return '失败'
  return '已取消'
}

export interface ParallelComparePanelProps {
  run: ParallelCompareRun
  projectId?: string | null
  onUpdate: (next: ParallelCompareRun) => void
}

export function ParallelComparePanel({ run, projectId = null, onUpdate }: ParallelComparePanelProps) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const polling = shouldPollCompareRun(run)

  useEffect(() => {
    setError(null)
  }, [run.id])

  useEffect(() => {
    if (!polling) return
    let cancelled = false
    let inflight = false
    const poll = async () => {
      if (cancelled || inflight) return
      inflight = true
      try {
        const next = await api.compareRunGet(run.id, run.conversationId, projectId)
        if (!cancelled) {
          if (next.conversationId === run.conversationId) onUpdate(next)
        }
      } catch (e) {
        if (!cancelled) {
          // Keep the last rendered branches; surface the budget/scope/transport error.
          setError(compareErrorText(e, '刷新并行比较状态失败'))
        }
      } finally {
        inflight = false
      }
    }
    const timer = setInterval(() => void poll(), COMPARE_POLL_INTERVAL_MS)
    void poll()
    return () => {
      cancelled = true
      clearInterval(timer)
    }
  }, [polling, run.id, run.conversationId, projectId, onUpdate])

  const handleSynthesize = async () => {
    setBusy(true)
    setError(null)
    try {
      const next = await api.compareRunSynthesize(
        run.id,
        run.branches,
        500,
        run.conversationId,
        projectId,
      )
      onUpdate(next)
    } catch (e) {
      setError(compareErrorText(e, '综合失败'))
    } finally {
      setBusy(false)
    }
  }

  const handleCancel = async () => {
    setBusy(true)
    setError(null)
    try {
      const next = await api.compareRunCancel(run.id, run.conversationId, projectId)
      onUpdate(next)
    } catch (e) {
      setError(compareErrorText(e, '取消并行比较失败'))
    } finally {
      setBusy(false)
    }
  }

  const canSynthesize = canSynthesizeCompareRun(run)
  const canCancel = canCancelCompareRun(run)

  return (
    <section aria-label="多模型并行比较" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2 text-muted-foreground">
          <span className="font-medium text-foreground">并行比较 ({run.runIds.length} 路)</span>
          <span>预算 {run.budget}</span>
          <span>预留 {run.reserved}</span>
          <span>已用 {run.usage}</span>
          <span>{compareRunStatusText(run)}</span>
        </div>
        <div className="flex items-center gap-1.5">
          {(run.status === 'running' || run.status === 'awaiting_synthesis') && (
            <>
              <button
                type="button"
                disabled={busy || !canSynthesize}
                title={canSynthesize ? undefined : '至少需要一个成功的候选结果'}
                onClick={() => void handleSynthesize()}
                className={buttonClass('primary', 'sm')}
              >
                <CheckIcon className={iconSize.xs} aria-hidden="true" />
                {polling ? '等待分支完成…' : '综合可用结果'}
              </button>
              {canCancel && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleCancel()}
                  className={buttonClass('tonal', 'sm')}
                >
                  <XIcon className={iconSize.xs} aria-hidden="true" />
                  取消并释放预算
                </button>
              )}
            </>
          )}
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {error}
        </div>
      )}

      {run.status === 'failed' && (
        <div role="status" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          全部分支失败，未产生可用结果，预留预算已释放。
        </div>
      )}
      {run.status === 'cancelled' && (
        <div role="status" className="rounded-control bg-tonal/60 px-2.5 py-1.5 text-muted-foreground">
          并行比较已取消，预留预算已释放；已完成的分支结果保留供查看。
        </div>
      )}
      {run.status === 'completed' && run.synthesisId && (
        <div role="status" className="rounded-control bg-success-soft px-2.5 py-1.5 text-success">
          已综合可用候选结果（综合记录 {run.synthesisId}）。
        </div>
      )}

      {run.branches.length === 0 ? (
        <div role="status" className="rounded-control bg-tonal/50 px-2.5 py-1.5 text-muted-foreground">
          本次比较未返回候选分支。
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
          {run.branches.map((branch) => (
            <div key={branch.runId} className="rounded-control border border-border/70 bg-tonal/40 p-2.5">
              <div className="mb-1 flex items-center justify-between text-muted-foreground">
                <span className="font-mono text-foreground">{branch.modelId}</span>
                <span>
                  {branchStatusLabel(branch.status)}
                  {branch.usageTokens > 0 ? ` · ${branch.usageTokens} tokens` : ''}
                </span>
              </div>
              {branch.error ? (
                <p className="m-0 text-danger">{branch.error}</p>
              ) : (
                <p className="m-0 whitespace-pre-wrap text-foreground">
                  {branch.content ?? (branch.status === 'running' ? '生成中…' : '（空结果）')}
                </p>
              )}
            </div>
          ))}
        </div>
      )}
    </section>
  )
}
