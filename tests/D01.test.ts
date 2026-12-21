/**
 * RD01 · 按任务选模并授权备用（行为测试）
 * 覆盖规格 D01：未授权停下、429 仅切获准备用、认证失败要求重登、绝不改写全局手选模型。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD01 · 按任务选模与授权备用回退（行为测试）', () => {
  test('未授权时 429 停下不切模，授权后 429 仅切换到获准备用模型', async () => {
    const api = createMockApi()

    await api.routingRulesSave([
      { taskKind: 'writing', primaryId: 'm1', allowedFallbacks: ['m2'], consent: false },
    ])
    const denied = await api.routingResolveFallback('writing', 'rateLimit', ['m1', 'm2'])
    expect(denied.switched).toBe(false)
    expect(denied.selectedModelId).toBeNull()

    await api.routingRulesSave([
      { taskKind: 'writing', primaryId: 'm1', allowedFallbacks: ['m2'], consent: true },
    ])
    const ok = await api.routingResolveFallback('writing', 'rateLimit', ['m1', 'm2'])
    expect(ok.switched).toBe(true)
    expect(ok.selectedModelId).toBe('m2')
  })

  test('认证失败必须提示重登且不切备用，同时绝不修改全局手选模型', async () => {
    const api = createMockApi()
    await api.runtimePreferencesUpdate({ manualModelId: 'manual-primary' })
    await api.routingRulesSave([
      { taskKind: 'writing', primaryId: 'm1', allowedFallbacks: ['m2'], consent: true },
    ])

    const authErr = await api.routingResolveFallback('writing', 'auth', ['m1', 'm2'])
    expect(authErr.switched).toBe(false)
    expect(authErr.requiresReauth).toBe(true)

    const prefs = await api.runtimePreferencesGet()
    expect(prefs.manualModelId).toBe('manual-primary')
  })
})
