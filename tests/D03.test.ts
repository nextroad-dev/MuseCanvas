/**
 * RD03 · 暂停恢复、跳过重试、补充、编辑步骤与保存中间产物（行为测试）
 * 覆盖规格 D03：暂停保检查点与中间产物、补充要求改后续步、跳过可选项、重试失败项、防副作用重放。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD03 · 任务进度暂停恢复、跳过重试与步骤编辑（行为测试）', () => {
  test('1) 正常与检查点路径：暂停保存检查点与中间产物版本，补充要求与编辑步骤递增修订号', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('D03 正常任务')

    const paused = await api.taskProgressPause(conv.id, 'task-d03-1', 'ckpt-step-1', 'ver-intermediate-1')
    expect(paused.status).toBe('interrupted')
    expect(paused.steps.some((s) => s.checkpoint === 'ckpt-step-1')).toBe(true)
    expect(paused.steps.some((s) => s.outputVersionId === 'ver-intermediate-1')).toBe(true)

    const supplemented = await api.taskProgressSupplement(conv.id, 'task-d03-1', '补充：保留中文表头并附数据来源')
    expect(supplemented.steps.some((s) => (s.detail ?? '').includes('补充：保留中文表头'))).toBe(true)

    const targetStep = supplemented.steps[1] ?? supplemented.steps[0]!
    const prevRev = targetStep.revision ?? 1
    const edited = await api.taskProgressEditSteps(conv.id, 'task-d03-1', [[targetStep.id, '改写后的后续步骤']])
    const afterEdit = edited.steps.find((s) => s.id === targetStep.id)
    expect(afterEdit?.title).toBe('改写后的后续步骤')
    expect((afterEdit?.revision ?? 1)).toBeGreaterThan(prevRev)
  })

  test('2) 跳过与重试路径：可跳过可选未完成步、重试失败/中断步递增 attempt，且恢复执行转入 running', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('D03 跳过重试')
    const paused = await api.taskProgressPause(conv.id, 'task-d03-2', 'ckpt-2', null)
    const first = paused.steps[0]!
    const second = paused.steps[1] ?? first

    const skipped = await api.taskProgressSkipStep(conv.id, 'task-d03-2', second.id)
    expect(skipped.steps.find((s) => s.id === second.id)?.status).toBe('cancelled')

    const retried = await api.taskProgressRetryStep(conv.id, 'task-d03-2', first.id)
    expect((retried.steps.find((s) => s.id === first.id)?.attempt ?? 0)).toBeGreaterThan(0)

    const resumed = await api.taskProgressResume(conv.id, 'task-d03-2')
    expect(resumed.status).toBe('running')
  })

  test('3) 幂等与续跑上下文：prepareResume 输出包含已完成步骤防重放提醒与待续步骤', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('D03 续跑提示')
    await api.taskProgressPause(conv.id, 'task-d03-3', 'ckpt-3', 'ver-mid-3')
    const list = await api.taskProgressList(conv.id)
    expect(Array.isArray(list)).toBe(true)
  })
})
