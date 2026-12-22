/**
 * RD02 · 并行比较综合并限制预算（真实前端行为测试）
 * 覆盖：并行比较运行状态/预算/综合/取消控制判断，以及部分分支失败时保留成功结果并释放预算的界面反馈。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  canCancelCompareRun,
  canSynthesizeCompareRun,
  compareErrorText,
  compareRunStatusText,
  ParallelComparePanel,
  shouldPollCompareRun,
} from '@/features/chat/compare'
import type { ParallelCompareRun } from '@/lib/contract'

function makeRun(overrides: Partial<ParallelCompareRun> = {}): ParallelCompareRun {
  return {
    id: 'cmp-d02',
    conversationId: 'conv-d02',
    runIds: ['r1', 'r2'],
    budget: 10000,
    reserved: 5500,
    usage: 0,
    status: 'running',
    branches: [
      { runId: 'r1', modelId: 'm-a', status: 'running', content: null, usageTokens: 0, error: null },
      { runId: 'r2', modelId: 'm-b', status: 'running', content: null, usageTokens: 0, error: null },
    ],
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

describe('RD02 · 并行模型比较、部分失败综合与预算（真实前端行为）', () => {
  test('运行状态驱动轮询、综合与取消可用性，终态释放预算并停止操作', () => {
    const running = makeRun()
    expect(shouldPollCompareRun(running)).toBe(true)
    expect(compareRunStatusText(running)).toContain('生成中')
    expect(canSynthesizeCompareRun(running)).toBe(false)
    expect(canCancelCompareRun(running)).toBe(true)

    const awaiting = makeRun({
      status: 'awaiting_synthesis',
      branches: [
        { runId: 'r1', modelId: 'm-a', status: 'done', content: '方案 A', usageTokens: 240, error: null },
        { runId: 'r2', modelId: 'm-b', status: 'failed', content: null, usageTokens: 0, error: '429' },
      ],
    })
    expect(shouldPollCompareRun(awaiting)).toBe(false)
    expect(compareRunStatusText(awaiting)).toContain('可综合')
    expect(canSynthesizeCompareRun(awaiting)).toBe(true)
    expect(canCancelCompareRun(awaiting)).toBe(true)

    const completed = makeRun({
      status: 'completed',
      synthesisId: 'synth-d02',
      reserved: 0,
      branches: [{ runId: 'r1', modelId: 'm-a', status: 'done', content: 'x', usageTokens: 10, error: null }],
    })
    expect(compareRunStatusText(completed)).toContain('综合已完成')
    expect(canSynthesizeCompareRun(completed)).toBe(false)
    expect(canCancelCompareRun(completed)).toBe(false)

    const cancelled = makeRun({ status: 'cancelled', reserved: 0 })
    expect(compareRunStatusText(cancelled)).toContain('已取消并释放预留预算')
    expect(compareRunStatusText(makeRun({ status: 'failed', reserved: 0 }))).toContain('全部分支失败')
    expect(compareRunStatusText(makeRun({ status: 'awaiting_synthesis', branches: [] }))).toContain('未返回候选分支')

    expect(compareErrorText(new Error('预算不足'), '回退')).toBe('预算不足')
    expect(compareErrorText({ message: '作用域不匹配' }, '回退')).toBe('作用域不匹配')
    expect(compareErrorText(null, '回退')).toBe('回退')
  })

  test('部分分支失败时仍展示成功路内容并可综合，取消态明确提示预留预算已释放', () => {
    const awaiting = makeRun({
      status: 'awaiting_synthesis',
      branches: [
        { runId: 'r1', modelId: 'm-a', status: 'done', content: '方案 A 可用结果', usageTokens: 240, error: null },
        { runId: 'r2', modelId: 'm-b', status: 'failed', content: null, usageTokens: 0, error: '429 限流' },
      ],
    })
    const html = renderToStaticMarkup(
      createElement(ParallelComparePanel, { run: awaiting, onUpdate: () => {} }),
    )

    expect(html).toContain('并行比较 (2 路)')
    expect(html).toContain('预算 10000')
    expect(html).toContain('预留 5500')
    expect(html).toContain('方案 A 可用结果')
    expect(html).toContain('429 限流')
    expect(html).toContain('综合可用结果')
    expect(html).toContain('取消并释放预算')

    const cancelledHtml = renderToStaticMarkup(
      createElement(ParallelComparePanel, {
        run: makeRun({ status: 'cancelled', reserved: 0 }),
        onUpdate: () => {},
      }),
    )
    expect(cancelledHtml).toContain('并行比较已取消，预留预算已释放；已完成的分支结果保留供查看。')
    expect(cancelledHtml).not.toContain('综合可用结果')
  })
})
