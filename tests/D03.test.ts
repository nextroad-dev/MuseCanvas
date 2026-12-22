/**
 * RD03 · 暂停恢复、跳过重试、补充、编辑步骤与保存中间产物（真实前端行为测试）
 * 覆盖规格 D03：暂停检查点/中间产物、防副作用重放、可跳过/重试/恢复状态与补充要求入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { TaskEditor } from '@/features/chat/task-editor'
import {
  canCancelTask,
  canResumeTask,
  getCollapsedStepHint,
  getTaskProgressPercent,
  isTaskTerminal,
  TaskProgressCard,
  taskStatusLabel,
} from '@/features/chat/task-progress-card'
import type { ConversationTask, TaskProgressStep } from '@/lib/contract'

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

function makeStep(overrides: Partial<TaskProgressStep> = {}): TaskProgressStep {
  return {
    id: 'step-1',
    seq: 1,
    title: '收集资料',
    status: 'completed',
    detail: null,
    toolCallId: null,
    sideEffectCommitted: false,
    revision: 1,
    checkpoint: null,
    attempt: 0,
    outputVersionId: null,
    updatedAt: 1_766_000_000_000,
    ...overrides,
  }
}

function makeTask(overrides: Partial<ConversationTask> = {}): ConversationTask {
  return {
    id: 'task-d03',
    conversationId: 'conv-d03',
    title: '生成季度报告',
    status: 'running',
    requestId: null,
    assistantMessageId: null,
    completedCount: 1,
    totalCount: 3,
    createdAt: 1_766_000_000_000,
    updatedAt: 1_766_000_000_000,
    steps: [
      makeStep({ id: 'step-1', seq: 1, title: '收集资料', status: 'completed', sideEffectCommitted: true, detail: '已读取三份来源' }),
      makeStep({
        id: 'step-2',
        seq: 2,
        title: '撰写正文',
        status: 'running',
        detail: '正在生成正文',
        checkpoint: 'ckpt-step-1',
        outputVersionId: 'ver-intermediate-1',
        attempt: 1,
        revision: 2,
      }),
      makeStep({ id: 'step-3', seq: 3, title: '校对', status: 'pending' }),
    ],
    ...overrides,
  }
}

describe('RD03 · 任务进度暂停恢复、跳过重试与步骤编辑（真实前端行为）', () => {
  test('任务状态辅助判断与进度卡片按运行/中断/失败状态展示取消、继续与关闭入口', () => {
    expect(taskStatusLabel('pending')).toBe('待开始')
    expect(taskStatusLabel('running')).toBe('执行中')
    expect(taskStatusLabel('completed')).toBe('已完成')
    expect(taskStatusLabel('failed')).toBe('已失败')
    expect(taskStatusLabel('cancelled')).toBe('已取消')
    expect(taskStatusLabel('interrupted')).toBe('已中断')
    expect(isTaskTerminal('completed')).toBe(true)
    expect(isTaskTerminal('failed')).toBe(true)
    expect(isTaskTerminal('interrupted')).toBe(false)
    expect(canCancelTask('running')).toBe(true)
    expect(canCancelTask('interrupted')).toBe(false)
    expect(canResumeTask('interrupted')).toBe(true)
    expect(canResumeTask('cancelled')).toBe(true)
    expect(canResumeTask('running')).toBe(false)
    expect(getTaskProgressPercent(1, 3)).toBe(33)
    expect(getTaskProgressPercent(5, 4)).toBe(100)
    expect(getTaskProgressPercent(0, 0)).toBe(0)
    expect(getCollapsedStepHint(makeTask({ status: 'interrupted', steps: [
      makeStep({ id: 's1', seq: 1, status: 'completed' }),
      makeStep({ id: 's2', seq: 2, status: 'interrupted', detail: '检查点已保存' }),
    ] }))?.id).toBe('s2')
    expect(getCollapsedStepHint(makeTask({ status: 'failed', steps: [
      makeStep({ id: 's1', seq: 1, status: 'failed' }),
    ] }))?.id).toBe('s1')
    expect(getCollapsedStepHint(makeTask({ status: 'completed' }))).toBeNull()

    const runningHtml = renderToStaticMarkup(
      createElement(TaskProgressCard, {
        task: makeTask(),
        onCancel: () => {},
        onResume: () => {},
        onDismiss: () => {},
      }),
    )
    expect(runningHtml).toContain('aria-label="任务进度：生成季度报告"')
    expect(runningHtml).toContain('执行中')
    expect(runningHtml).toContain('1 / 3')
    expect(runningHtml).toContain('width:33%')
    expect(runningHtml).toContain('2. 撰写正文')
    expect(runningHtml).toContain('· 正在生成正文')
    expect(buttonAttrs(runningHtml, '取消')).not.toContain('disabled=""')
    expect(runningHtml).not.toContain('继续任务')
    expect(runningHtml).not.toContain('aria-label="关闭"')

    const interruptedHtml = renderToStaticMarkup(
      createElement(TaskProgressCard, {
        task: makeTask({
          status: 'interrupted',
          completedCount: 1,
          totalCount: 3,
          steps: [
            makeStep({ id: 'step-1', seq: 1, status: 'completed', sideEffectCommitted: true, detail: '已读取三份来源' }),
            makeStep({ id: 'step-2', seq: 2, title: '撰写正文', status: 'interrupted', detail: '检查点已保存', checkpoint: 'ckpt-1' }),
            makeStep({ id: 'step-3', seq: 3, title: '校对', status: 'pending' }),
          ],
        }),
        defaultExpanded: true,
        onCancel: () => {},
        onResume: () => {},
        onDismiss: () => {},
      }),
    )
    expect(interruptedHtml).toContain('已中断')
    expect(interruptedHtml).toContain('继续任务')
    expect(buttonAttrs(interruptedHtml, '继续任务')).not.toContain('disabled=""')
    expect(interruptedHtml).not.toContain('取消')
    expect(interruptedHtml).toContain('1. 收集资料')
    expect(interruptedHtml).toContain('已执行')
    expect(interruptedHtml).toContain('已读取三份来源')
    expect(interruptedHtml).toContain('2. 撰写正文')
    expect(interruptedHtml).toContain('检查点已保存')
    expect(interruptedHtml).toContain('3. 校对')

    const failedHtml = renderToStaticMarkup(
      createElement(TaskProgressCard, {
        task: makeTask({ status: 'failed', steps: [makeStep({ id: 's1', seq: 1, status: 'failed' })] }),
        onResume: () => {},
        onDismiss: () => {},
      }),
    )
    expect(failedHtml).toContain('已失败')
    expect(failedHtml).toContain('继续任务')
    expect(failedHtml).toContain('aria-label="关闭"')
  })

  test('任务编辑器按状态提供暂停/恢复、跳过、重试、补充与中间产物入口，并保护已提交副作用步骤', () => {
    const runningHtml = renderToStaticMarkup(
      createElement(TaskEditor, {
        task: makeTask(),
        onUpdated: () => {},
        onResumeExecute: async () => {},
      }),
    )
    expect(runningHtml).toContain('生成季度报告')
    expect(runningHtml).toContain('暂停任务')
    expect(runningHtml).not.toContain('恢复执行')
    expect(runningHtml).toContain('1. 收集资料')
    expect(runningHtml).toContain('已提交副作用（防重放）')
    expect(runningHtml).toContain('打开中间产物 ver-inte')
    expect(runningHtml).toContain('2. 撰写正文')
    expect(runningHtml).toContain('3. 校对')
    expect(runningHtml).toContain('补充后续步骤要求（不重放已完成副作用）')
    expect(buttonAttrs(runningHtml, '补充要求')).toContain('disabled=""')
    // 已完成且提交副作用的步骤不提供编辑/跳过/重试；其余未完成步骤可编辑/跳过，仅失败或中断步骤才提供重试。
    expect((runningHtml.match(/编辑<\/button>/g) ?? []).length).toBe(2)
    expect((runningHtml.match(/跳过<\/button>/g) ?? []).length).toBe(2)
    expect((runningHtml.match(/重试<\/button>/g) ?? []).length).toBe(0)

    const pausedHtml = renderToStaticMarkup(
      createElement(TaskEditor, {
        task: makeTask({
          status: 'interrupted',
          steps: [
            makeStep({ id: 'step-1', seq: 1, status: 'completed', sideEffectCommitted: true, revision: 1, attempt: 0 }),
            makeStep({
              id: 'step-2',
              seq: 2,
              title: '撰写正文',
              status: 'interrupted',
              checkpoint: 'ckpt-step-1',
              outputVersionId: 'ver-intermediate-1',
              revision: 2,
              attempt: 1,
            }),
            makeStep({ id: 'step-3', seq: 3, title: '校对', status: 'pending' }),
          ],
        }),
        onUpdated: () => {},
      }),
    )
    expect(pausedHtml).toContain('恢复执行')
    expect(pausedHtml).not.toContain('暂停任务')
    expect(pausedHtml).toContain('[completed · r1 · 第0次] · 已提交副作用（防重放）')
    expect(pausedHtml).toContain('[interrupted · r2 · 第1次]')
    expect(pausedHtml).toContain('打开中间产物 ver-inte')
    expect((pausedHtml.match(/编辑<\/button>/g) ?? []).length).toBe(2)
    expect((pausedHtml.match(/跳过<\/button>/g) ?? []).length).toBe(2)
    expect((pausedHtml.match(/重试<\/button>/g) ?? []).length).toBe(1)
    expect(buttonAttrs(pausedHtml, '重试')).not.toContain('disabled=""')
  })
})
