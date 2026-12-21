/**
 * Parameterized reusable creative workflows runner (F03):
 * stops on missing required parameters, re-verifies tool authorization on every run,
 * and supports checkpoint resume without duplicate writes.
 */
import { useEffect, useState } from 'react'
import { ArrowClockwiseIcon, CheckIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ProjectWorkflow, WorkflowRunState } from '@/lib/contract'

export function ProjectWorkflowPanel({ projectId }: { projectId: string | null }) {
  const [workflows, setWorkflows] = useState<ProjectWorkflow[]>([])
  const [paramValues, setParamValues] = useState<Record<string, string>>({})
  const [toolAuthorized, setToolAuthorized] = useState(false)
  const [lastRun, setLastRun] = useState<WorkflowRunState | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    void api.workflowList(projectId).then(setWorkflows)
  }, [projectId])

  const startRun = async (workflowId: string) => {
    setError(null)
    try {
      const state = await api.workflowRunStart({
        workflowId,
        inputRefs: [],
        paramValues,
        toolAuthorized,
      })
      setLastRun(state)
    } catch (e) {
      setError(e instanceof Error ? e.message : '流程运行被拦截')
    }
  }

  return (
    <section aria-label="参数化创作流程" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium text-foreground">可重复创作流程 ({workflows.length})</span>
        <label className="inline-flex items-center gap-1.5 text-muted-foreground">
          <input
            type="checkbox"
            checked={toolAuthorized}
            onChange={(e) => setToolAuthorized(e.target.checked)}
          />
          本次运行重新确认工具授权
        </label>
      </div>

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {error}
        </div>
      )}

      {workflows.map((wf) => (
        <div key={wf.id} className="flex flex-col gap-2 rounded-control border border-border/70 bg-tonal/40 p-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium text-foreground">{wf.name}</span>
            <button type="button" onClick={() => void startRun(wf.id)} className={buttonClass('primary', 'sm')}>
              <CheckIcon className={iconSize.xs} aria-hidden="true" />
              运行流程
            </button>
          </div>
          {wf.params.map((p) => (
            <input
              key={p.key}
              type="text"
              placeholder={`${p.label}${p.required ? '（必填）' : ''}`}
              value={paramValues[p.key] ?? ''}
              onChange={(e) => setParamValues((prev) => ({ ...prev, [p.key]: e.target.value }))}
              className="rounded-control border border-border bg-surface px-2 py-1 text-foreground"
            />
          ))}
        </div>
      ))}

      {lastRun && (
        <div className="flex items-center justify-between rounded-control bg-accent-soft px-2.5 py-1.5 text-accent-strong dark:text-accent">
          <span>
            最近运行 {lastRun.runId} · {lastRun.status} · 已完成 {lastRun.completedStepIds.length} 步
          </span>
          <button
            type="button"
            onClick={() => void api.workflowRunResume(lastRun.runId, toolAuthorized).then(setLastRun)}
            className={buttonClass('ghost', 'sm')}
          >
            <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
            断点续跑
          </button>
        </div>
      )}
    </section>
  )
}
