/**
 * Parallel multi-model comparison & synthesis with atomic budget tracking (D02).
 */
import { useState } from 'react'
import { CheckIcon, XIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ParallelCompareRun } from '@/lib/contract'

export interface ParallelComparePanelProps {
  run: ParallelCompareRun
  onUpdate: (next: ParallelCompareRun) => void
}

export function ParallelComparePanel({ run, onUpdate }: ParallelComparePanelProps) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const handleSynthesize = async () => {
    setBusy(true)
    setError(null)
    try {
      const next = await api.compareRunSynthesize(run.id, run.branches, 500)
      onUpdate(next)
    } catch (e) {
      setError(e instanceof Error ? e.message : '综合失败')
    } finally {
      setBusy(false)
    }
  }

  const handleCancel = async () => {
    setBusy(true)
    setError(null)
    try {
      const next = await api.compareRunCancel(run.id)
      onUpdate(next)
    } finally {
      setBusy(false)
    }
  }

  return (
    <section aria-label="多模型并行比较" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-muted-foreground">
          <span className="font-medium text-foreground">并行比较 ({run.runIds.length} 路)</span>
          <span>预算 {run.budget}</span>
          <span>预留 {run.reserved}</span>
          <span>已用 {run.usage}</span>
        </div>
        <div className="flex items-center gap-1.5">
          {run.status === 'running' && (
            <>
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleSynthesize()}
                className={buttonClass('primary', 'sm')}
              >
                <CheckIcon className={iconSize.xs} aria-hidden="true" />
                综合可用结果
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleCancel()}
                className={buttonClass('tonal', 'sm')}
              >
                <XIcon className={iconSize.xs} aria-hidden="true" />
                取消并释放预算
              </button>
            </>
          )}
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {error}
        </div>
      )}

      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        {run.branches.map((branch) => (
          <div key={branch.runId} className="rounded-control border border-border/70 bg-tonal/40 p-2.5">
            <div className="mb-1 flex items-center justify-between text-muted-foreground">
              <span className="font-mono text-foreground">{branch.modelId}</span>
              <span>{branch.status}</span>
            </div>
            {branch.error ? (
              <p className="m-0 text-danger">{branch.error}</p>
            ) : (
              <p className="m-0 whitespace-pre-wrap text-foreground">
                {branch.content ?? '生成中…'}
              </p>
            )}
          </div>
        ))}
      </div>
    </section>
  )
}
