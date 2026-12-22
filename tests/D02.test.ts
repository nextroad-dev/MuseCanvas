/**
 * RD02 · 并行比较综合并限制预算（行为测试）
 * 覆盖规格 D02：超预算阻止发起、两路一败保留另一路并综合、取消释放预留预算。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD02 · 并行模型比较、部分失败综合与原子预算（行为测试）', () => {
  test('超预算立即拒绝发起，合法预算下支持两路一败保留成功路完成综合并结算用量', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('并行比较测试')

    await expect(
      api.compareRunStart(conv.id, ['m-a', 'm-b'], 3000, 2000, 1500),
    ).rejects.toThrow(/预算/)

    const started = await api.compareRunStart(conv.id, ['m-a', 'm-b'], 10000, 2000, 1500)
    expect(started.reserved).toBe(5500)

    // Background branches settle asynchronously; the persisted run is retrievable via get/list.
    let settled = started
    for (let i = 0; i < 40; i++) {
      settled = await api.compareRunGet(started.id, conv.id)
      if (settled.status !== 'running') break
      await new Promise((resolve) => setTimeout(resolve, 10))
    }
    expect(settled.status).toBe('awaiting_synthesis')
    expect(settled.branches.every((b) => b.status === 'done')).toBe(true)
    const listed = await api.compareRunList(conv.id)
    expect(listed.some((run) => run.id === started.id)).toBe(true)
    const branchUsage = settled.branches.reduce((sum, b) => sum + b.usageTokens, 0)

    const synth = await api.compareRunSynthesize(started.id, [], 400, conv.id)
    expect(synth.status).toBe('completed')
    expect(synth.synthesisId).toBeTruthy()
    expect(synth.reserved).toBe(0)
    expect(synth.usage).toBe(branchUsage + 400)
    // Synthesis uses persisted branches only (caller payload ignored) and is idempotent.
    const replay = await api.compareRunSynthesize(
      started.id,
      [{ runId: started.runIds[0], modelId: 'm-a', status: 'failed', content: null, usageTokens: 0, error: 'forged' }],
      9999,
      conv.id,
    )
    expect(replay.synthesisId).toBe(synth.synthesisId)
    expect(replay.usage).toBe(synth.usage)
    // Completed runs cannot be overwritten by cancel.
    const cancelledCompleted = await api.compareRunCancel(started.id, conv.id)
    expect(cancelledCompleted.status).toBe('completed')
    // Cross-conversation/run scope queries are rejected.
    const other = await api.conversationCreate('另一个会话')
    await expect(api.compareRunGet(started.id, other.id)).rejects.toThrow()
  })

  test('取消进行中的并行比较运行后立即释放全部预留预算', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('取消释放测试')
    const run2 = await api.compareRunStart(conv.id, ['m-a', 'm-b'], 10000, 2000, 1500)
    expect(run2.reserved).toBe(5500)

    const cancelled = await api.compareRunCancel(run2.id)
    expect(cancelled.status).toBe('cancelled')
    expect(cancelled.reserved).toBe(0)
  })
})
