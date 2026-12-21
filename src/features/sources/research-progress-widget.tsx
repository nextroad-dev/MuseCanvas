import { CaretRightIcon, CheckIcon, TelescopeIcon } from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { ResearchRun, ResearchStage } from '@/lib/contract'

const STAGE_LABEL: Record<ResearchStage, string> = {
  draft: '草案',
  awaitingConfirm: '待确认',
  searching: '检索中',
  synthesizing: '整理来源',
  generating: '生成中',
  completed: '已完成',
  rejected: '已拒绝',
  cancelled: '已取消',
  partial: '部分完成',
  failed: '失败',
}

const ORDERED_STAGES: readonly ResearchStage[] = [
  'draft',
  'awaitingConfirm',
  'searching',
  'synthesizing',
  'generating',
  'completed',
]

export interface ResearchProgressWidgetProps {
  run: ResearchRun
  onConfirm?: (runId: string) => void
  onResumeConfirm?: (runId: string) => void
  onRaiseBudget?: (runId: string, nextLimit: number) => void
  onReject?: (runId: string) => void
  onCancel?: (runId: string) => void
  /** While the run is dispatching, mutating confirm/reject/budget buttons are disabled. */
  running?: boolean
  className?: string
}

/**
 * Staged research progress and request-count budget indicator.
 * Shows request counts ONLY (never fabricated billing estimates) and hides raw model thoughts.
 */
export function ResearchProgressWidget({
  run,
  onConfirm,
  onResumeConfirm,
  onRaiseBudget,
  onReject,
  onCancel,
  running = false,
  className,
}: ResearchProgressWidgetProps) {
  const isTerminal =
    run.stage === 'completed' ||
    run.stage === 'rejected' ||
    run.stage === 'cancelled' ||
    run.stage === 'partial' ||
    run.stage === 'failed'
  const activeStepIdx = ORDERED_STAGES.indexOf(run.stage)

  return (
    <section
      aria-label="研究进度与预算"
      className={cn('flex flex-col gap-2.5 rounded-card border border-border bg-surface p-3 text-xs', className)}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <TelescopeIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
          <span className="font-medium text-foreground">专题研究</span>
          <Badge
            variant={
              run.stage === 'completed'
                ? 'success'
                : run.stage === 'failed' || run.stage === 'rejected'
                  ? 'danger'
                  : run.reconfirmRequired || run.stage === 'awaitingConfirm' || run.stage === 'partial'
                    ? 'warning'
                    : 'neutral'
            }
          >
            {STAGE_LABEL[run.stage]}
          </Badge>
        </div>
        <span className="font-mono text-muted-foreground">
          已用 {run.budgetUsed} / {run.budgetLimit} 次检索
        </span>
      </div>

      <p className="text-sm text-foreground select-text">{run.goal}</p>

      {run.subquestions.length > 0 && (
        <ul className="list-disc space-y-0.5 pl-4 text-muted-foreground select-text">
          {run.subquestions.map((q) => (
            <li key={q}>{q}</li>
          ))}
        </ul>
      )}

      <ol className="flex flex-wrap items-center gap-x-1 gap-y-1 text-xs" aria-label="研究阶段">
        {ORDERED_STAGES.map((stage, idx) => {
          const done = activeStepIdx > idx || (run.stage === 'completed' && stage !== 'completed')
          const current = run.stage === stage
          const activeProgress = current && (stage === 'searching' || stage === 'synthesizing' || stage === 'generating')
          return (
            <li key={stage} className="inline-flex items-center gap-1">
              {idx > 0 && (
                <CaretRightIcon className={cn(iconSize.xs, 'shrink-0 opacity-40')} aria-hidden="true" />
              )}
              <span
                className={cn(
                  'inline-flex items-center gap-1 transition-colors',
                  current && 'rounded-pill bg-tonal-selected px-2 py-0.5 font-medium text-foreground',
                  !current && done && 'text-muted-foreground/80',
                  !current && !done && 'text-muted-foreground/50',
                )}
              >
                {activeProgress && (
                  <span className="motion-typing-dot h-1.5 w-1.5 rounded-pill bg-accent" aria-hidden="true" />
                )}
                {!current && done && (
                  <CheckIcon className={cn(iconSize.xs, 'shrink-0 text-accent/70')} aria-hidden="true" />
                )}
                {current && stage === 'completed' && (
                  <CheckIcon className={cn(iconSize.xs, 'shrink-0 text-accent')} aria-hidden="true" />
                )}
                <span>{STAGE_LABEL[stage]}</span>
              </span>
            </li>
          )
        })}
      </ol>

      {run.reconfirmRequired ? (
        <div role="alert" className="rounded-control border border-warning-border bg-warning-soft px-2.5 py-2 text-warning">
          任务已中断，请确认后继续。
        </div>
      ) : (
        run.stage === 'awaitingConfirm' && (
          <div className="rounded-control border border-warning-border bg-warning-soft px-2.5 py-2 text-warning">
            每次检索将调用外部搜索服务，可能产生相应费用。
          </div>
        )
      )}

      {run.errorMessage && (
        <p role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {run.errorMessage}
        </p>
      )}

      {!isTerminal && (
        <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
          {run.budgetLimit < 6 && onRaiseBudget && (
            <button
              type="button"
              disabled={running}
              onClick={() => onRaiseBudget(run.id, Math.min(6, run.budgetLimit + 2))}
              className={buttonClass('ghost', 'sm')}
            >
              上调预算至 {Math.min(6, run.budgetLimit + 2)} 次
            </button>
          )}
          {onReject && run.stage === 'awaitingConfirm' && (
            <button
              type="button"
              disabled={running}
              onClick={() => onReject(run.id)}
              className={buttonClass('ghost', 'sm')}
            >
              拒绝
            </button>
          )}
          {onCancel && (
            <button type="button" onClick={() => onCancel(run.id)} className={buttonClass('tonal', 'sm')}>
              取消任务
            </button>
          )}
          {run.reconfirmRequired && onResumeConfirm ? (
            <button
              type="button"
              disabled={running}
              onClick={() => onResumeConfirm(run.id)}
              className={buttonClass('primary', 'sm')}
            >
              重新确认继续
            </button>
          ) : (
            onConfirm &&
            (run.stage === 'draft' || run.stage === 'awaitingConfirm') && (
              <button
                type="button"
                disabled={running}
                onClick={() => onConfirm(run.id)}
                className={buttonClass('primary', 'sm')}
              >
                {run.stage === 'draft' ? '提交确认' : '开始本阶段'}
              </button>
            )
          )}
        </div>
      )}
    </section>
  )
}
