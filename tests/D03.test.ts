/**
 * RD03 · 暂停恢复、跳过重试、补充、编辑步骤与保存中间产物
 * 真实行为测试：暂停保存检查点与中间产物、补充要求、编辑步骤、跳过与重试。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD03 · 任务进度暂停恢复、跳过重试与步骤编辑（行为测试）', () => {
  test('暂停保检查点与中间产物、补充要求、编辑步骤、跳过与重试全闭环', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('任务控制测试')

    const paused = await api.taskProgressPause(conv.id, 'task-1', 'step-1', 'art-v1')
    expect(paused.status).toBe('interrupted')
    expect(paused.steps[0]?.checkpoint).toBe('step-1')
    expect(paused.steps[0]?.outputVersionId).toBe('art-v1')

    const supplemented = await api.taskProgressSupplement(conv.id, 'task-1', '补充：增加对比表')
    expect(supplemented.steps[0]?.detail).toContain('对比表')

    const edited = await api.taskProgressEditSteps(conv.id, 'task-1', [
      ['step-1', '整理资料'],
      ['step-2', '输出终稿'],
    ])
    expect(edited.totalCount).toBe(2)
    expect(edited.steps[1]?.title).toBe('输出终稿')

    const skipped = await api.taskProgressSkipStep(conv.id, 'task-1', 'step-1')
    expect(skipped.steps[0]?.status).toBe('cancelled')

    const retried = await api.taskProgressRetryStep(conv.id, 'task-1', 'step-2')
    expect(retried.steps[0]?.attempt).toBeGreaterThanOrEqual(2)
  })
})
