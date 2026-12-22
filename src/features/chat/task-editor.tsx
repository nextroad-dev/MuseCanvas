/**
 * Interactive task progress editor (D03): pause, resume, skip optional steps, retry failed steps,
 * edit upcoming steps, and inject mid-flight supplement instructions without replaying committed side effects.
 */
import { useState } from 'react'
import { ArrowClockwiseIcon, CheckIcon, PencilSimpleIcon, XIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ConversationTask } from '@/lib/contract'

export interface TaskEditorProps {
  task: ConversationTask
  onUpdated: (task: ConversationTask) => void
  onResumeExecute?: (taskId: string) => Promise<void> | void
  onOpenArtifactVersion?: (versionId: string) => void
}

export function TaskEditor({ task, onUpdated, onResumeExecute, onOpenArtifactVersion }: TaskEditorProps) {
  const [supplement, setSupplement] = useState('')
  const [editingStepId, setEditingStepId] = useState<string | null>(null)
  const [editingTitle, setEditingTitle] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const runAction = async (fn: () => Promise<ConversationTask>) => {
    setBusy(true)
    setError(null)
    try {
      const next = await fn()
      onUpdated(next)
    } catch (e) {
      setError(e instanceof Error ? e.message : '操作失败')
    } finally {
      setBusy(false)
    }
  }

  return (
    <section aria-label="任务步骤控制" className="flex flex-col gap-2.5 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium text-foreground">{task.title}</span>
        <div className="flex items-center gap-1.5">
          {task.status === 'running' ? (
            <button
              type="button"
              disabled={busy}
              onClick={() => void runAction(() => api.taskProgressPause(task.conversationId, task.id, 'user-pause', null))}
              className={buttonClass('tonal', 'sm')}
            >
              暂停任务
            </button>
          ) : (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                void (async () => {
                  setBusy(true)
                  setError(null)
                  try {
                    if (onResumeExecute) {
                      // prepare_resume + real runtime send handles the state transition itself.
                      await onResumeExecute(task.id)
                    } else {
                      const resumed = await api.taskProgressResume(task.conversationId, task.id)
                      onUpdated(resumed)
                    }
                  } catch (e) {
                    setError(e instanceof Error ? e.message : '恢复执行失败')
                  } finally {
                    setBusy(false)
                  }
                })()
              }}
              className={buttonClass('primary', 'sm')}
            >
              <CheckIcon className={iconSize.xs} aria-hidden="true" />
              恢复执行
            </button>
          )}
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {error}
        </div>
      )}

      <ol className="m-0 flex list-none flex-col gap-1.5 p-0">
        {task.steps.map((step) => (
          <li key={step.id} className="flex flex-wrap items-center justify-between gap-2 rounded-control border border-border/60 bg-tonal/40 px-2.5 py-1.5">
            <div className="min-w-0 flex-1">
              {editingStepId === step.id ? (
                <div className="flex items-center gap-1.5">
                  <input
                    type="text"
                    value={editingTitle}
                    onChange={(e) => setEditingTitle(e.target.value)}
                    className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-0.5 text-foreground"
                  />
                  <button
                    type="button"
                    disabled={busy || !editingTitle.trim()}
                    onClick={() => {
                      const nextTitle = editingTitle.trim()
                      setEditingStepId(null)
                      void runAction(() =>
                        api.taskProgressEditSteps(task.conversationId, task.id, [[step.id, nextTitle]]),
                      )
                    }}
                    className={buttonClass('primary', 'sm')}
                  >
                    保存
                  </button>
                </div>
              ) : (
                <>
                  <span className="font-medium text-foreground">
                    {step.seq}. {step.title}
                  </span>
                  <span className="ml-2 text-muted-foreground">
                    [{step.status} · r{step.revision ?? 1} · 第{step.attempt ?? 0}次]
                    {step.sideEffectCommitted ? ' · 已提交副作用（防重放）' : ''}
                  </span>
                </>
              )}
              {step.outputVersionId && (
                <button
                  type="button"
                  onClick={() => onOpenArtifactVersion?.(step.outputVersionId!)}
                  className="ml-2 font-mono text-accent-strong underline dark:text-accent"
                >
                  打开中间产物 {step.outputVersionId.slice(0, 8)}
                </button>
              )}
            </div>
            <div className="flex items-center gap-1">
              {step.status !== 'completed' && !step.sideEffectCommitted && editingStepId !== step.id && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    setEditingStepId(step.id)
                    setEditingTitle(step.title)
                  }}
                  className={buttonClass('ghost', 'sm')}
                >
                  编辑
                </button>
              )}
              {step.status !== 'completed' && !step.sideEffectCommitted && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void runAction(() => api.taskProgressSkipStep(task.conversationId, task.id, step.id))}
                  className={buttonClass('ghost', 'sm')}
                >
                  <XIcon className={iconSize.xs} aria-hidden="true" />
                  跳过
                </button>
              )}
              {(step.status === 'failed' || step.status === 'interrupted') && !step.sideEffectCommitted && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    void (async () => {
                      await runAction(() => api.taskProgressRetryStep(task.conversationId, task.id, step.id))
                      // Retry must restart real execution, not merely flip the step to running.
                      await onResumeExecute?.(task.id)
                    })()
                  }}
                  className={buttonClass('tonal', 'sm')}
                >
                  <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                  重试
                </button>
              )}
            </div>
          </li>
        ))}
      </ol>

      <div className="flex items-center gap-2">
        <input
          type="text"
          value={supplement}
          onChange={(e) => setSupplement(e.target.value)}
          placeholder="补充后续步骤要求（不重放已完成副作用）"
          className="min-w-0 flex-1 rounded-control border border-border bg-tonal/50 px-2.5 py-1 text-foreground"
        />
        <button
          type="button"
          disabled={busy || !supplement.trim()}
          onClick={() => {
            const note = supplement.trim()
            setSupplement('')
            void runAction(() => api.taskProgressSupplement(task.conversationId, task.id, note))
          }}
          className={buttonClass('tonal', 'sm')}
        >
          <PencilSimpleIcon className={iconSize.xs} aria-hidden="true" />
          补充要求
        </button>
      </div>
    </section>
  )
}
