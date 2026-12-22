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

export function ProjectWorkflowPanel({
  projectId,
  conversationId = null,
}: {
  projectId: string | null
  conversationId?: string | null
}) {
  const [workflows, setWorkflows] = useState<ProjectWorkflow[]>([])
  const [newName, setNewName] = useState('')
  const [paramValues, setParamValues] = useState<Record<string, string>>({})
  const [toolAuthorized, setToolAuthorized] = useState(false)
  const [maxStepsBeforeCheckpoint, setMaxStepsBeforeCheckpoint] = useState('1')
  const [lastRun, setLastRun] = useState<WorkflowRunState | null>(null)
  const [error, setError] = useState<string | null>(null)

  const handleSaveFromSession = async () => {
    const name = newName.trim() || `项目流程 ${workflows.length + 1}`
    setError(null)
    try {
      const saved = await api.workflowSaveFromSession(
        projectId,
        name,
        [{ id: 'step-1', title: '生成作品初稿', toolName: 'artifact.create' }],
        [{ key: 'topic', label: '主题', required: true, defaultValue: null }],
      )
      setWorkflows((prev) => [saved, ...prev])
      setNewName('')
    } catch (e) {
      setError(e instanceof Error ? e.message : '保存创作流程失败')
    }
  }

  useEffect(() => {
    void api.workflowList(projectId).then(setWorkflows)
  }, [projectId])

  const startRun = async (workflowId: string) => {
    setError(null)
    try {
      const parsedMax = Number(maxStepsBeforeCheckpoint)
      const state = await api.workflowRunStart({
        workflowId,
        inputRefs: conversationId ? [`conversation:${conversationId}`] : [],
        paramValues: conversationId
          ? { conversationId, ...paramValues }
          : { ...paramValues },
        toolAuthorized,
        maxStepsBeforeCheckpoint:
          Number.isFinite(parsedMax) && parsedMax >= 1 ? Math.floor(parsedMax) : 1,
      })
      setLastRun(state)
    } catch (e) {
      setError(e instanceof Error ? e.message : '流程运行被拦截')
    } finally {
      // Per-run consent is single-use: require re-checking before the next run/resume.
      setToolAuthorized(false)
    }
  }

  const resumeRun = async (runId: string) => {
    setError(null)
    try {
      const state = await api.workflowRunResume(runId, toolAuthorized)
      setLastRun(state)
    } catch (e) {
      setError(e instanceof Error ? e.message : '断点续跑被拦截')
    } finally {
      setToolAuthorized(false)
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

      <div className="flex flex-wrap items-center justify-between gap-2 text-muted-foreground">
        <span>{conversationId ? `目标会话：${conversationId.slice(0, 12)}` : '当前项目暂无可用目标会话（需先创建会话）'}</span>
        <label className="inline-flex items-center gap-1">
          每批步骤数（检查点）
          <input
            type="number"
            min={1}
            max={20}
            value={maxStepsBeforeCheckpoint}
            onChange={(e) => setMaxStepsBeforeCheckpoint(e.target.value)}
            aria-label="每批执行步骤数"
            className="w-14 rounded-control border border-border bg-surface px-1.5 py-0.5 text-foreground"
          />
        </label>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <input
          type="text"
          value={newName}
          onChange={(e) => setNewName(e.target.value)}
          placeholder="新流程名称（从当前会话过程沉淀）"
          className="min-w-0 flex-1 rounded-control border border-border bg-tonal/50 px-2 py-1 text-foreground"
        />
        <button type="button" onClick={() => void handleSaveFromSession()} className={buttonClass('tonal', 'sm')}>
          保存当前流程
        </button>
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
            onClick={() => void resumeRun(lastRun.runId)}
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
