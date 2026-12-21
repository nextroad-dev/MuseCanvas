import { useState } from 'react'
import {
  CaretRightIcon,
  CheckCircleIcon,
  CircleIcon,
  PauseCircleIcon,
  XCircleIcon,
  XIcon,
} from '@/components/icons/muse'
import { AnimatedDisclosure } from '@/components/ui/motion-primitives'
import { cn } from '@/lib/cn'
import type { ConversationTask, TaskProgressStep, TaskStepStatus } from '@/lib/contract'

export interface TaskProgressCardProps {
  task: ConversationTask
  onCancel?: (taskId: string) => void
  onResume?: (taskId: string) => void
  onDismiss?: (taskId: string) => void
  defaultExpanded?: boolean
  busy?: boolean
  className?: string
}

const STATUS_LABELS: Record<TaskStepStatus, string> = {
  pending: '待开始',
  running: '执行中',
  completed: '已完成',
  failed: '已失败',
  cancelled: '已取消',
  interrupted: '已中断',
}

export function taskStatusLabel(status: TaskStepStatus): string {
  return STATUS_LABELS[status]
}

export function isTaskTerminal(status: TaskStepStatus): boolean {
  return status === 'completed' || status === 'failed' || status === 'cancelled'
}

export function canResumeTask(status: TaskStepStatus): boolean {
  return status === 'interrupted' || status === 'cancelled' || status === 'failed'
}

export function canCancelTask(status: TaskStepStatus): boolean {
  return status === 'running'
}

export function getTaskProgressPercent(completedCount: number, totalCount: number): number {
  if (totalCount <= 0) return 0
  const clamped = Math.max(0, Math.min(completedCount, totalCount))
  return Math.round((clamped / totalCount) * 100)
}

export function getCollapsedStepHint(task: ConversationTask): TaskProgressStep | null {
  if (task.steps.length === 0) return null
  switch (task.status) {
    case 'running':
      return (
        task.steps.find((step) => step.status === 'running') ??
        task.steps.find((step) => step.status === 'pending') ??
        null
      )
    case 'pending':
      return task.steps.find((step) => step.status === 'pending') ?? null
    case 'interrupted':
      return (
        task.steps.find((step) => step.status === 'interrupted') ??
        task.steps.find((step) => step.status === 'pending') ??
        null
      )
    case 'failed':
      return task.steps.find((step) => step.status === 'failed') ?? null
    case 'completed':
    case 'cancelled':
    default:
      return null
  }
}

function StepStatusIcon({ status, compact = false }: { status: TaskStepStatus; compact?: boolean }) {
  const iconPx = compact ? 13 : 15
  switch (status) {
    case 'completed':
      return (
        <CheckCircleIcon
          size={iconPx}
          weight="fill"
          className="shrink-0 text-success"
          aria-hidden="true"
        />
      )
    case 'running':
      return (
        <span
          className={cn(
            'inline-flex shrink-0 items-center justify-center',
            compact ? 'h-[13px] w-[13px]' : 'h-[15px] w-[15px]',
          )}
          aria-hidden="true"
        >
          <span
            className={cn(
              'motion-typing-dot rounded-full bg-info',
              compact ? 'size-[7px]' : 'size-[8px]',
            )}
          />
        </span>
      )
    case 'failed':
      return (
        <XCircleIcon
          size={iconPx}
          weight="fill"
          className="shrink-0 text-danger"
          aria-hidden="true"
        />
      )
    case 'cancelled':
      return (
        <XCircleIcon
          size={iconPx}
          weight="regular"
          className="shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
      )
    case 'interrupted':
      return (
        <PauseCircleIcon
          size={iconPx}
          weight="fill"
          className="shrink-0 text-warning"
          aria-hidden="true"
        />
      )
    case 'pending':
    default:
      return (
        <CircleIcon
          size={iconPx}
          weight="regular"
          className="shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
      )
  }
}

function statusBadgeTone(status: TaskStepStatus): string {
  switch (status) {
    case 'completed':
      return 'bg-success-soft text-success'
    case 'running':
      return 'bg-info-soft text-info'
    case 'failed':
      return 'bg-danger-soft text-danger'
    case 'interrupted':
      return 'bg-warning-soft text-warning'
    case 'cancelled':
    case 'pending':
    default:
      return 'bg-tonal text-muted-foreground'
  }
}

function TaskStepRow({ step }: { step: TaskProgressStep }) {
  return (
    <li className="flex items-start gap-2 rounded-control px-2 py-1.5 text-sm">
      <span className="mt-0.5 flex items-center">
        <StepStatusIcon status={step.status} />
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-1.5">
          <span
            className={cn(
              'min-w-0 break-words leading-snug',
              step.status === 'completed'
                ? 'text-muted-foreground'
                : step.status === 'cancelled'
                  ? 'text-muted-foreground line-through'
                  : 'text-foreground',
            )}
          >
            {step.seq}. {step.title}
          </span>
          {step.sideEffectCommitted ? (
            <span className="inline-flex shrink-0 items-center rounded-pill bg-warning-soft px-1.5 py-0.5 text-[11px] font-medium leading-none text-warning">
              已执行
            </span>
          ) : null}
        </div>
        {step.detail ? (
          <p className="mt-0.5 break-words text-xs text-muted-foreground">{step.detail}</p>
        ) : null}
      </div>
    </li>
  )
}

export function TaskProgressCard({
  task,
  onCancel,
  onResume,
  onDismiss,
  defaultExpanded = false,
  busy = false,
  className,
}: TaskProgressCardProps) {
  const [expanded, setExpanded] = useState(defaultExpanded)
  const terminal = isTaskTerminal(task.status)
  const showCancel = canCancelTask(task.status) && Boolean(onCancel)
  const showResume = canResumeTask(task.status) && Boolean(onResume)
  const showDismiss = terminal && Boolean(onDismiss)
  const progressPercent = getTaskProgressPercent(task.completedCount, task.totalCount)
  const collapsedStepHint = getCollapsedStepHint(task)
  const collapsedHintDetail = collapsedStepHint?.detail?.trim() || null
  const showCollapsedHint = !expanded && collapsedStepHint !== null

  return (
    <section
      aria-label={`任务进度：${task.title}`}
      className={cn(
        'rounded-card bg-surface pb-2 shadow-soft',
        className,
      )}
    >
      <div className={cn('flex items-start gap-2 px-3 pt-2', task.totalCount > 0 && 'pb-1.5')}>
        <button
          type="button"
          onClick={() => setExpanded((prev) => !prev)}
          aria-expanded={expanded}
          className="flex min-w-0 flex-1 flex-col gap-1 rounded-control py-0.5 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-border-focus"
        >
          <span className="flex min-w-0 w-full items-center gap-2">
            <CaretRightIcon
              size={14}
              weight="bold"
              className={cn(
                'shrink-0 text-muted-foreground transition-transform',
                expanded && 'rotate-90',
              )}
              aria-hidden="true"
            />
            <span className="min-w-0 truncate text-sm font-medium text-foreground">
              {task.title}
            </span>
            <span className="shrink-0 font-mono text-xs text-muted-foreground">
              {task.completedCount} / {task.totalCount}
            </span>
            <span
              className={cn(
                'inline-flex shrink-0 items-center rounded-pill px-2 py-0.5 text-xs font-medium leading-none',
                statusBadgeTone(task.status),
              )}
            >
              {taskStatusLabel(task.status)}
            </span>
          </span>

          {showCollapsedHint ? (
            <span className="flex min-w-0 w-full items-center gap-1.5 pl-[22px] text-xs text-muted-foreground">
              <StepStatusIcon status={collapsedStepHint.status} compact />
              <span className="min-w-0 truncate">
                <span className="text-foreground/85">
                  {collapsedStepHint.seq}. {collapsedStepHint.title}
                </span>
                {collapsedHintDetail ? (
                  <span className="text-muted-foreground"> · {collapsedHintDetail}</span>
                ) : null}
              </span>
            </span>
          ) : null}
        </button>

        {showCancel ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onCancel?.(task.id)}
            className="shrink-0 rounded-control px-2.5 py-1 text-xs font-medium text-muted-foreground transition-colors hover:bg-tonal-hover hover:text-foreground disabled:opacity-50"
          >
            取消
          </button>
        ) : null}

        {showResume ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onResume?.(task.id)}
            className="shrink-0 rounded-control bg-primary px-2.5 py-1 text-xs font-medium text-on-primary transition-colors hover:bg-primary-hover disabled:opacity-50"
          >
            继续任务
          </button>
        ) : null}

        {showDismiss ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onDismiss?.(task.id)}
            aria-label="关闭"
            className="inline-flex h-[24px] w-[24px] shrink-0 items-center justify-center rounded-control text-muted-foreground transition-colors hover:bg-tonal-hover hover:text-foreground disabled:opacity-50"
          >
            <XIcon size={14} aria-hidden="true" />
          </button>
        ) : null}
      </div>

      {task.totalCount > 0 ? (
        <div className="mx-3 h-1 overflow-hidden rounded-pill bg-tonal">
          <div
            className={cn(
              'h-full rounded-pill transition-all',
              task.status === 'completed'
                ? 'bg-success'
                : task.status === 'failed'
                  ? 'bg-danger'
                  : task.status === 'interrupted'
                    ? 'bg-warning'
                    : 'bg-info',
            )}
            style={{ width: `${progressPercent}%` }}
          />
        </div>
      ) : null}

      <AnimatedDisclosure open={expanded}>
        <ol className="max-h-60 space-y-0.5 overflow-y-auto px-2 pt-2">
          {task.steps.map((step) => (
            <TaskStepRow key={step.id} step={step} />
          ))}
        </ol>
      </AnimatedDisclosure>
    </section>
  )
}
