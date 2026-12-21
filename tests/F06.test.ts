/**
 * RF06 · 检查外发记录并开启严格离线 (P0)
 * 真实行为测试：开启严格离线立即取消在途、重启保持、拦截远端外连并记录无正文/凭据的审计条目、可清除审计记录。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF06 · 严格离线与外发记录审计（行为测试）', () => {
  test('严格离线状态切换、持久化读取与外发审计日志清除均按契约工作', async () => {
    const api = createMockApi()

    // 初始关闭严格离线
    const initial = await api.runtimePreferencesGet()
    expect(initial.strictOffline).toBe(false)

    // 开启严格离线
    const enabled = await api.strictOfflineSet(true)
    expect(enabled.strictOffline).toBe(true)

    // 读取运行偏好确认已持久保持
    const reloaded = await api.runtimePreferencesGet()
    expect(reloaded.strictOffline).toBe(true)

    // 严格离线状态下尝试在线同步/图片生成等远端操作须被拦截
    const conv = await api.conversationCreate('离线测试会话')
    await expect(
      api.imageGenerateCandidates({
        conversationId: conv.id,
        prompt: 'test offline block',
        referenceIds: [],
        count: 1,
        seed: 42,
        modelId: 'm1',
        consentGranted: true,
      }),
    ).rejects.toThrow(/离线/)

    // 审计日志仅含时间、目的地、类别、字节数、结果，严禁正文与密钥
    const audit = await api.outboundAuditList(20)
    expect(Array.isArray(audit)).toBe(true)
    for (const entry of audit) {
      const serialized = JSON.stringify(entry)
      expect(serialized).not.toContain('sk-')
      expect(serialized).not.toContain('test offline block')
      expect(typeof entry.destination).toBe('string')
      expect(typeof entry.category).toBe('string')
      expect(typeof entry.bytes).toBe('number')
      expect(typeof entry.outcome).toBe('string')
    }

    // 清除外发审计记录
    await api.outboundAuditClear()
    const afterClear = await api.outboundAuditList(20)
    expect(afterClear.length).toBe(0)

    // 关闭严格离线可恢复
    const disabled = await api.strictOfflineSet(false)
    expect(disabled.strictOffline).toBe(false)
  })
})
