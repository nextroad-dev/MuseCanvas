/**
 * Parameterized reusable creative workflows runner (F03):
 * stops on missing required parameters, re-verifies tool authorization on every run,
 * and supports checkpoint resume without duplicate writes.
 */
import { useEffect, useRef, useState } from 'react'
import { ArrowClockwiseIcon, CheckIcon, PlusIcon, TrashIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ProjectWorkflow,
  WorkflowParamDef,
  WorkflowRunState,
  WorkflowStepDef,
} from '@/lib/contract'

export interface WorkflowStepDraft {
  id: string
  title: string
  toolName: string
}

export interface WorkflowParamDraft {
  key: string
  label: string
  required: boolean
  defaultValue: string
}

export const WORKFLOW_TOOL_OPTIONS = ['', 'artifact.create', 'artifact.write'] as const

function defaultStepDrafts(): WorkflowStepDraft[] {
  return [{ id: 'step-1', title: '生成作品初稿', toolName: 'artifact.create' }]
}

function defaultParamDrafts(): WorkflowParamDraft[] {
  return [{ key: 'topic', label: '主题', required: true, defaultValue: '' }]
}

export function validateWorkflowDraft(
  name: string,
  steps: WorkflowStepDraft[],
  params: WorkflowParamDraft[],
): string | null {
  const trimmedName = name.trim()
  if (!trimmedName) return '流程名称不能为空'
  if (trimmedName.length > 160) return '流程名称超过 160 个字符'
  if (steps.length === 0) return '至少需要一个流程步骤'
  const seenStepIds = new Set<string>()
  for (const step of steps) {
    const id = step.id.trim()
    const title = step.title.trim()
    if (!id) return '步骤 ID 不能为空'
    if (id.length > 64) return `步骤 ID 超过 64 个字符：${id}`
    if (seenStepIds.has(id)) return `步骤 ID 重复：${id}`
    seenStepIds.add(id)
    if (!title) return `步骤 ${id} 的标题不能为空`
    const tool = step.toolName.trim()
    if (tool && !(WORKFLOW_TOOL_OPTIONS as readonly string[]).includes(tool)) {
      return `步骤 ${id} 引用了未受支持或未授权的工具：${tool}`
    }
  }
  const seenParamKeys = new Set<string>()
  for (const param of params) {
    const key = param.key.trim()
    if (!key) return '参数 key 不能为空'
    if (key.length > 64) return `参数 key 超过 64 个字符：${key}`
    if (/[\s\p{C}{}]/u.test(key)) return `参数 key「${key}」不能包含空白、控制字符或花括号`
    if (seenParamKeys.has(key)) return `参数 key 重复：${key}`
    seenParamKeys.add(key)
  }
  return null
}

export function serializeWorkflowSteps(steps: WorkflowStepDraft[]): WorkflowStepDef[] {
  return steps.map((step) => {
    const tool = step.toolName.trim()
    return {
      id: step.id.trim(),
      title: step.title.trim(),
      toolName: tool ? tool : null,
    }
  })
}

export function serializeWorkflowParams(params: WorkflowParamDraft[]): WorkflowParamDef[] {
  return params.map((param) => ({
    key: param.key.trim(),
    label: param.label.trim(),
    required: param.required,
    defaultValue: param.defaultValue.trim() ? param.defaultValue : null,
  }))
}

export function ProjectWorkflowPanel({
  projectId,
  conversationId = null,
}: {
  projectId: string | null
  conversationId?: string | null
}) {
  const [workflows, setWorkflows] = useState<ProjectWorkflow[]>([])
  const [newName, setNewName] = useState('')
  const [stepDrafts, setStepDrafts] = useState<WorkflowStepDraft[]>(() => defaultStepDrafts())
  const [paramDrafts, setParamDrafts] = useState<WorkflowParamDraft[]>(() => defaultParamDrafts())
  const [paramValues, setParamValues] = useState<Record<string, string>>({})
  const [toolAuthorized, setToolAuthorized] = useState(false)
  const [maxStepsBeforeCheckpoint, setMaxStepsBeforeCheckpoint] = useState('1')
  const [lastRun, setLastRun] = useState<WorkflowRunState | null>(null)
  const [saving, setSaving] = useState(false)
  const [busyRun, setBusyRun] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const projectIdRef = useRef(projectId)
  projectIdRef.current = projectId
  const loadSeqRef = useRef(0)
  const runSeqRef = useRef(0)

  useEffect(() => {
    const seq = ++loadSeqRef.current
    runSeqRef.current += 1
    setWorkflows([])
    setLastRun(null)
    setParamValues({})
    setToolAuthorized(false)
    setError(null)
    setNewName('')
    setStepDrafts(defaultStepDrafts())
    setParamDrafts(defaultParamDrafts())
    let cancelled = false
    void api
      .workflowList(projectId)
      .then((list) => {
        if (cancelled || seq !== loadSeqRef.current) return
        const scoped = projectId
          ? list.filter((wf) => wf.projectId === projectId)
          : list
        setWorkflows(scoped)
      })
      .catch((e) => {
        if (!cancelled && seq === loadSeqRef.current) {
          setError(e instanceof Error ? e.message : '加载创作流程失败')
        }
      })
    return () => {
      cancelled = true
    }
  }, [projectId])

  const handleSaveFromSession = async () => {
    if (saving) return
    const name = newName.trim() || `项目流程 ${workflows.length + 1}`
    const validationError = validateWorkflowDraft(name, stepDrafts, paramDrafts)
    if (validationError) {
      setError(validationError)
      return
    }
    const targetProjectId = projectId
    const seq = loadSeqRef.current
    setSaving(true)
    setError(null)
    try {
      const saved = await api.workflowSaveFromSession(
        targetProjectId,
        name,
        serializeWorkflowSteps(stepDrafts),
        serializeWorkflowParams(paramDrafts),
      )
      if (projectIdRef.current !== targetProjectId || seq !== loadSeqRef.current) return
      setWorkflows((prev) => [saved, ...prev])
      setNewName('')
    } catch (e) {
      if (projectIdRef.current === targetProjectId && seq === loadSeqRef.current) {
        setError(e instanceof Error ? e.message : '保存创作流程失败')
      }
    } finally {
      if (projectIdRef.current === targetProjectId) setSaving(false)
    }
  }

  const startRun = async (workflowId: string) => {
    if (busyRun) return
    const wf = workflows.find((item) => item.id === workflowId)
    if (!wf) {
      setError('流程不属于当前项目或已失效，请重新加载')
      return
    }
    if (projectId && wf.projectId !== projectId) {
      setError('所选流程不属于当前项目，已拒绝运行')
      return
    }
    const targetProjectId = projectId
    const runSeq = ++runSeqRef.current
    setBusyRun(true)
    setError(null)
    try {
      const parsedMax = Number(maxStepsBeforeCheckpoint)
      const scopedParams: Record<string, string> = {}
      for (const param of wf.params) {
        const value = paramValues[param.key]
        if (value !== undefined) scopedParams[param.key] = value
      }
      if (conversationId) scopedParams.conversationId = conversationId
      const state = await api.workflowRunStart({
        workflowId: wf.id,
        inputRefs: conversationId ? [`conversation:${conversationId}`] : [],
        paramValues: scopedParams,
        toolAuthorized,
        maxStepsBeforeCheckpoint:
          Number.isFinite(parsedMax) && parsedMax >= 1 ? Math.floor(parsedMax) : 1,
      })
      if (projectIdRef.current !== targetProjectId || runSeq !== runSeqRef.current) return
      setLastRun(state)
    } catch (e) {
      if (projectIdRef.current === targetProjectId && runSeq === runSeqRef.current) {
        setError(e instanceof Error ? e.message : '流程运行被拦截')
      }
    } finally {
      // Per-run consent is single-use: require re-checking before the next run/resume.
      setToolAuthorized(false)
      if (projectIdRef.current === targetProjectId) setBusyRun(false)
    }
  }

  const resumeRun = async (runId: string) => {
    if (busyRun || !lastRun) return
    const targetProjectId = projectId
    const wf = workflows.find((item) => item.id === lastRun.workflowId)
    if (!wf) {
      setError('断点流程不属于当前项目或已失效，已拒绝续跑')
      return
    }
    const runSeq = ++runSeqRef.current
    setBusyRun(true)
    setError(null)
    try {
      const state = await api.workflowRunResume(runId, toolAuthorized)
      if (projectIdRef.current !== targetProjectId || runSeq !== runSeqRef.current) return
      setLastRun(state)
    } catch (e) {
      if (projectIdRef.current === targetProjectId && runSeq === runSeqRef.current) {
        setError(e instanceof Error ? e.message : '断点续跑被拦截')
      }
    } finally {
      setToolAuthorized(false)
      if (projectIdRef.current === targetProjectId) setBusyRun(false)
    }
  }

  const updateStep = (index: number, patch: Partial<WorkflowStepDraft>) => {
    setStepDrafts((prev) => prev.map((step, i) => (i === index ? { ...step, ...patch } : step)))
  }

  const updateParam = (index: number, patch: Partial<WorkflowParamDraft>) => {
    setParamDrafts((prev) => prev.map((param, i) => (i === index ? { ...param, ...patch } : param)))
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

      <div className="flex flex-col gap-2 rounded-control border border-border/70 bg-tonal/30 p-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <input
            type="text"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder="新流程名称（从当前会话过程沉淀）"
            className="min-w-0 flex-1 rounded-control border border-border bg-tonal/50 px-2 py-1 text-foreground"
          />
          <button
            type="button"
            disabled={saving}
            onClick={() => void handleSaveFromSession()}
            className={buttonClass('tonal', 'sm')}
          >
            {saving ? '保存中…' : '保存当前流程'}
          </button>
        </div>
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between text-muted-foreground">
            <span>流程步骤（ID 唯一且非空，可绑定受支持工具）</span>
            <button
              type="button"
              onClick={() =>
                setStepDrafts((prev) => [
                  ...prev,
                  { id: `step-${prev.length + 1}`, title: '', toolName: '' },
                ])
              }
              className={buttonClass('ghost', 'sm')}
            >
              <PlusIcon className={iconSize.xs} aria-hidden="true" />
              添加步骤
            </button>
          </div>
          {stepDrafts.map((step, index) => (
            <div key={index} className="flex flex-wrap items-center gap-1.5">
              <input
                type="text"
                aria-label={`步骤 ${index + 1} ID`}
                value={step.id}
                onChange={(e) => updateStep(index, { id: e.target.value })}
                placeholder="步骤 ID"
                className="w-24 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
              />
              <input
                type="text"
                aria-label={`步骤 ${index + 1} 标题`}
                value={step.title}
                onChange={(e) => updateStep(index, { title: e.target.value })}
                placeholder="步骤标题（支持 {{参数}}）"
                className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
              />
              <select
                aria-label={`步骤 ${index + 1} 工具`}
                value={step.toolName}
                onChange={(e) => updateStep(index, { toolName: e.target.value })}
                className="rounded-control border border-border bg-surface px-2 py-1 text-foreground"
              >
                {WORKFLOW_TOOL_OPTIONS.map((tool) => (
                  <option key={tool || 'none'} value={tool}>
                    {tool || '仅文本步骤'}
                  </option>
                ))}
              </select>
              <button
                type="button"
                disabled={stepDrafts.length <= 1}
                onClick={() => setStepDrafts((prev) => prev.filter((_, i) => i !== index))}
                className={buttonClass('ghost', 'sm')}
              >
                <TrashIcon className={iconSize.xs} aria-hidden="true" />
                移除
              </button>
            </div>
          ))}
        </div>
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between text-muted-foreground">
            <span>流程参数（key 唯一且非空）</span>
            <button
              type="button"
              onClick={() =>
                setParamDrafts((prev) => [
                  ...prev,
                  { key: `param${prev.length + 1}`, label: '', required: false, defaultValue: '' },
                ])
              }
              className={buttonClass('ghost', 'sm')}
            >
              <PlusIcon className={iconSize.xs} aria-hidden="true" />
              添加参数
            </button>
          </div>
          {paramDrafts.map((param, index) => (
            <div key={index} className="flex flex-wrap items-center gap-1.5">
              <input
                type="text"
                aria-label={`参数 ${index + 1} key`}
                value={param.key}
                onChange={(e) => updateParam(index, { key: e.target.value })}
                placeholder="参数 key"
                className="w-28 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
              />
              <input
                type="text"
                aria-label={`参数 ${index + 1} 标签`}
                value={param.label}
                onChange={(e) => updateParam(index, { label: e.target.value })}
                placeholder="参数显示名称"
                className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
              />
              <input
                type="text"
                aria-label={`参数 ${index + 1} 默认值`}
                value={param.defaultValue}
                onChange={(e) => updateParam(index, { defaultValue: e.target.value })}
                placeholder="默认值（可选）"
                className="w-32 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
              />
              <label className="inline-flex items-center gap-1 text-muted-foreground">
                <input
                  type="checkbox"
                  checked={param.required}
                  onChange={(e) => updateParam(index, { required: e.target.checked })}
                />
                必填
              </label>
              <button
                type="button"
                onClick={() => setParamDrafts((prev) => prev.filter((_, i) => i !== index))}
                className={buttonClass('ghost', 'sm')}
              >
                <TrashIcon className={iconSize.xs} aria-hidden="true" />
                移除
              </button>
            </div>
          ))}
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {error}
        </div>
      )}

      {workflows.map((wf) => (
        <div key={wf.id} className="flex flex-col gap-2 rounded-control border border-border/70 bg-tonal/40 p-2.5">
          <div className="flex items-center justify-between gap-2">
            <div className="flex flex-col">
              <span className="font-medium text-foreground">{wf.name}</span>
              <span className="text-muted-foreground">
                {wf.steps.length} 步：{wf.steps.map((s) => `${s.id}${s.toolName ? `(${s.toolName})` : ''}`).join(' → ')}
              </span>
            </div>
            <button
              type="button"
              disabled={busyRun}
              onClick={() => void startRun(wf.id)}
              className={buttonClass('primary', 'sm')}
            >
              <CheckIcon className={iconSize.xs} aria-hidden="true" />
              运行流程
            </button>
          </div>
          {wf.params.map((p) => (
            <input
              key={p.key}
              type="text"
              placeholder={`${p.label}${p.required ? '（必填）' : ''}`}
              value={paramValues[p.key] ?? p.defaultValue ?? ''}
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
            disabled={busyRun}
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
