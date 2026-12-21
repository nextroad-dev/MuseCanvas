/**
 * RD01 · 按任务选模并授权备用
 * 真实行为测试：未授权停下、429 仅切获准备用、认证失败要求重登、绝不改写全局手选模型。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD01 · 按任务选模与授权备用回退（行为测试）', () => {
  test('未授权停下、429 切获准备用、认证失败要求重登且不修改全局手选模型', async () => {
    const api = createMockApi()
    await api.runtimePreferencesUpdate({ manualModelId: 'manual-primary' })

    // 未授权时 429 必须停下
    await api.routingRulesSave([
      { taskKind: 'writing', primaryId: 'm1', allowedFallbacks: ['m2'], consent: false },
    ])
    const denied = await api.routingResolveFallback('writing', 'rateLimit', ['m1', 'm2'])
    expect(denied.switched).toBe(false)
    expect(denied.selectedModelId).toBeNull()

    // 授权后 429 切换到 m2
    await api.routingRulesSave([
      { taskKind: 'writing', primaryId: 'm1', allowedFallbacks: ['m2'], consent: true },
    ])
    const ok = await api.routingResolveFallback('writing', 'rateLimit', ['m1', 'm2'])
    expect(ok.switched).toBe(true)
    expect(ok.selectedModelId).toBe('m2')

    // 认证失败必须提示重登且不切换
    const authErr = await api.routingResolveFallback('writing', 'auth', ['m1', 'm2'])
    expect(authErr.switched).toBe(false)
    expect(authErr.requiresReauth).toBe(true)

    // 全局手选模型保持不变
    const prefs = await api.runtimePreferencesGet()
    expect(prefs.manualModelId).toBe('manual-primary')
  })
})
