/**
 * RB02 · 分支对话并换模型重答
 * 真实行为测试：同一问题换模型生成兄弟回复且不修改全局手选模型、切换变体聚焦当前分支。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB02 · 对话分支与换模型重答（行为测试）', () => {
  test('同一父消息换模型生成多个兄弟回复，切换变体且绝不修改全局手选模型', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('分支对话测试')
    await api.runtimePreferencesUpdate({ manualModelId: 'model-manual-keep' })

    const variantA = await api.chatBranchRetry(conv.id, 'msg-parent-1', 'model-alt-a', '方案 A 答复')
    const variantB = await api.chatBranchRetry(conv.id, 'msg-parent-1', 'model-alt-b', '方案 B 答复')

    expect(variantA.parentMessageId).toBe('msg-parent-1')
    expect(variantB.parentMessageId).toBe('msg-parent-1')
    expect(variantA.variantId).toBeTruthy()
    expect(variantB.variantId).toBeTruthy()
    expect(variantA.variantId).not.toBe(variantB.variantId)

    const selected = await api.messageSelectVariant(conv.id, 'msg-parent-1', variantA.variantId!)
    expect(selected.id).toBe(variantA.id)

    // 全局手选模型保持不变
    const prefs = await api.runtimePreferencesGet()
    expect(prefs.manualModelId).toBe('model-manual-keep')
  })
})
