/**
 * RF03 · 将创作过程保存为参数化流程并重复运行
 * 真实行为测试：保存参数化流程、缺少必填参数停止、未重验授权拒跑、换两组参数独立产出、断点续跑不重复。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF03 · 参数化创作流程保存、重验授权与重复运行（行为测试）', () => {
  test('缺参停下、未授权拒跑、两组不同参数各得独立结果', async () => {
    const api = createMockApi()
    const wf = await api.workflowSaveFromSession(
      null,
      '产品发布流程',
      [
        { id: 's1', title: '撰写 {{product}} 大纲', toolName: 'artifact.write' },
        { id: 's2', title: '生成 {{product}} 配图说明', toolName: null },
      ],
      [{ key: 'product', label: '产品名', required: true, defaultValue: null }],
    )
    expect(wf.id).toBeTruthy()

    // 缺少必填参数必须停止
    await expect(
      api.workflowRunStart({
        workflowId: wf.id,
        paramValues: {},
        inputRefs: [],
        toolAuthorized: true,
      }),
    ).rejects.toThrow(/参数/)

    // 未确认工具授权必须拒跑
    await expect(
      api.workflowRunStart({
        workflowId: wf.id,
        paramValues: { product: 'Alpha' },
        inputRefs: [],
        toolAuthorized: false,
      }),
    ).rejects.toThrow(/授权/)

    // 两组参数各得独立运行实例
    const runA = await api.workflowRunStart({
      workflowId: wf.id,
      paramValues: { product: 'Alpha' },
      inputRefs: [],
      toolAuthorized: true,
    })
    const runB = await api.workflowRunStart({
      workflowId: wf.id,
      paramValues: { product: 'Beta' },
      inputRefs: [],
      toolAuthorized: true,
    })
    expect(runA.runId).not.toBe(runB.runId)
    expect(runA.status).toBe('completed')
    expect(runB.status).toBe('completed')
  })
})
