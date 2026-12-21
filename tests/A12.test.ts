/**
 * RA12 · 专注、全屏、独立窗口与快捷唤起（行为测试）
 * 覆盖规格 A12：分离独立窗口、拔屏边界找回、唤起主实例、默认关闭全局快捷键且拒绝无效组合键。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA12 · 专注模式、全屏、独立窗口与快捷唤起（行为测试）', () => {
  test('独立窗口分离、离屏边界找回至主屏、单实例唤起与自选全局快捷唤起校验', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('独立窗会话')

    const detached = await api.windowDetachConversation(conv.id, 'detached', {
      x: 100,
      y: 80,
      width: 960,
      height: 720,
    })
    expect(detached.conversationId).toBe(conv.id)
    expect(detached.viewMode).toBe('detached')
    expect(detached.windowId).toBeTruthy()

    // 拔掉外接副屏后，越界坐标 (3400, 120) 必须被安全找回到主屏可见区域
    const reclaimed = await api.windowReclaimBounds(detached.windowId, {
      x: 3400,
      y: 120,
      width: 960,
      height: 720,
    })
    expect(reclaimed.bounds.x).toBeGreaterThanOrEqual(0)
    expect(reclaimed.bounds.x + reclaimed.bounds.width).toBeLessThanOrEqual(1920)
    expect(reclaimed.bounds.y).toBeGreaterThanOrEqual(0)

    const summoned = await api.windowSummonMain()
    expect(summoned.windowId).toBe('main')

    // 全局快捷唤起默认关闭（不静默抢占系统热键）
    const initialShortcut = await api.windowGlobalShortcutGet()
    expect(initialShortcut.enabled).toBe(false)

    // 缺少修饰键的组合必须被拒绝
    await expect(api.windowGlobalShortcutSet(true, 'K')).rejects.toBeTruthy()

    // 用户显式启用合法组合键后生效，再关闭则解除注册
    const enabled = await api.windowGlobalShortcutSet(true, 'Ctrl+Alt+M')
    expect(enabled.enabled).toBe(true)
    expect(enabled.registered).toBe(true)
    const disabled = await api.windowGlobalShortcutSet(false, 'Ctrl+Alt+M')
    expect(disabled.enabled).toBe(false)
    expect(disabled.registered).toBe(false)
  })
})
