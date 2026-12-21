/**
 * RB02 · 分支对话并换模型重答（行为测试）
 * 覆盖规格 B02：同一问题换模型生成兄弟回复、切换变体聚焦当前分支、绝不修改全局手选模型、已有会话独立。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB02 · 对话分支与换模型重答（行为测试）', () => {
  test('同一父消息换模型生成多个兄弟回复并支持无损切换变体', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('分支对话测试')

    const variantA = await api.chatBranchRetry(conv.id, 'msg-parent-1', 'model-alt-a', '方案 A 答复')
    const variantB = await api.chatBranchRetry(conv.id, 'msg-parent-1', 'model-alt-b', '方案 B 答复')

    expect(variantA.parentMessageId).toBe('msg-parent-1')
    expect(variantB.parentMessageId).toBe('msg-parent-1')
    expect(variantA.variantId).toBeTruthy()
    expect(variantB.variantId).toBeTruthy()
    expect(variantA.variantId).not.toBe(variantB.variantId)

    const selectedA = await api.messageSelectVariant(conv.id, 'msg-parent-1', variantA.variantId!)
    expect(selectedA.id).toBe(variantA.id)

    const selectedB = await api.messageSelectVariant(conv.id, 'msg-parent-1', variantB.variantId!)
    expect(selectedB.id).toBe(variantB.id)
  })

  test('局部换模型重答绝不改写全局上次手选模型偏好（保护新会话选模规则）', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('模型隔离验证')
    await api.runtimePreferencesUpdate({ manualModelId: 'model-manual-keep' })

    await api.chatBranchRetry(conv.id, 'msg-parent-2', 'model-override-temp', '临时换模回答')

    const prefs = await api.runtimePreferencesGet()
    expect(prefs.manualModelId).toBe('model-manual-keep')
  })
})
