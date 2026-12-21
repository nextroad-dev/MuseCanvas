/**
 * RF06 · 检查外发记录并开启严格离线 (P0 行为测试)
 * 覆盖规格 F06：默认关闭、开启严格离线后持久化保持、拦截远端外连且 0 外发、审计日志不含正文与凭据、支持清除与恢复。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF06 · 严格离线与外发记录审计（行为测试）', () => {
  test('严格离线默认关闭，显式开启后持久保持并可再次关闭恢复', async () => {
    const api = createMockApi()
    const initial = await api.runtimePreferencesGet()
    expect(initial.strictOffline).toBe(false)

    const enabled = await api.strictOfflineSet(true)
    expect(enabled.strictOffline).toBe(true)
    expect((await api.runtimePreferencesGet()).strictOffline).toBe(true)

    const disabled = await api.strictOfflineSet(false)
    expect(disabled.strictOffline).toBe(false)
    expect((await api.runtimePreferencesGet()).strictOffline).toBe(false)
  })

  test('严格离线开启期间拦截远端生图请求并明确返回离线提示', async () => {
    const api = createMockApi()
    await api.strictOfflineSet(true)
    const conv = await api.conversationCreate('离线生图阻断测试')

    await expect(
      api.imageGenerateCandidates({
        conversationId: conv.id,
        prompt: 'secret offline prompt sk-test-1234',
        referenceIds: [],
        count: 1,
        seed: 42,
        modelId: 'm1',
        consentGranted: true,
      }),
    ).rejects.toThrow(/离线/)
  })

  test('严格离线开启期间同步任务自动暂停且外发对象计数为 0', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('离线同步项目')
    await api.syncEnable('https://sync.example.invalid/v1', [proj.id], 'dev-1')
    await api.strictOfflineSet(true)

    const syncState = await api.syncRunOnce()
    expect(syncState.pausedOffline).toBe(true)
    expect(syncState.syncedObjects).toBe(0)
  })

  test('外发审计日志严格仅记录目的地/类别/字节/结果，严禁泄露正文与密钥，并支持一键清除', async () => {
    const api = createMockApi()
    await api.strictOfflineSet(true)
    const conv = await api.conversationCreate('离线审计隐私测试')
    await expect(
      api.imageGenerateCandidates({
        conversationId: conv.id,
        prompt: 'private prompt body sk-secret-9999',
        referenceIds: [],
        count: 1,
        seed: 1,
        modelId: 'm1',
        consentGranted: true,
      }),
    ).rejects.toThrow(/离线/)

    const audit = await api.outboundAuditList(20)
    expect(Array.isArray(audit)).toBe(true)
    for (const entry of audit) {
      const serialized = JSON.stringify(entry)
      expect(serialized).not.toContain('sk-secret-9999')
      expect(serialized).not.toContain('private prompt body')
      expect(typeof entry.destination).toBe('string')
      expect(typeof entry.category).toBe('string')
      expect(typeof entry.bytes).toBe('number')
      expect(typeof entry.outcome).toBe('string')
    }

    await api.outboundAuditClear()
    expect((await api.outboundAuditList(20)).length).toBe(0)
  })
})
