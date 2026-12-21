/**
 * RA12 · 专注、全屏、独立窗口与快捷唤起（行为测试）
 * 覆盖规格 A12：分离独立窗口、拔屏边界找回、唤起主实例、默认关闭全局快捷键且拒绝无效组合键。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA12 · 专注模式、全屏、独立窗口与快捷唤起（行为测试）', () => {
  test('独立窗口分离绑定会话并保留 detached 视图模式', async () => {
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
  })

  test('拔掉外接副屏后，越界坐标 (3400, 120) 被安全找回至主屏可见区域', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('离屏找回会话')
    const detached = await api.windowDetachConversation(conv.id, 'detached', {
      x: 3400,
      y: 120,
      width: 960,
      height: 720,
    })
    const reclaimed = await api.windowReclaimBounds(detached.windowId, {
      x: 3400,
      y: 120,
      width: 960,
      height: 720,
    })
    expect(reclaimed.bounds.x).toBeGreaterThanOrEqual(0)
    expect(reclaimed.bounds.x + reclaimed.bounds.width).toBeLessThanOrEqual(1920)
    expect(reclaimed.bounds.y).toBeGreaterThanOrEqual(0)
  })

  test('单实例唤起始终返回主窗口状态', async () => {
    const api = createMockApi()
    const summoned = await api.windowSummonMain()
    expect(summoned.windowId).toBe('main')
  })

  test('全局快捷唤起默认关闭，拒绝无修饰键组合，支持显式启用与注销', async () => {
    const api = createMockApi()
    const initialShortcut = await api.windowGlobalShortcutGet()
    expect(initialShortcut.enabled).toBe(false)

    await expect(api.windowGlobalShortcutSet(true, 'K')).rejects.toBeTruthy()

    const enabled = await api.windowGlobalShortcutSet(true, 'Ctrl+Alt+M')
    expect(enabled.enabled).toBe(true)
    expect(enabled.registered).toBe(true)

    const disabled = await api.windowGlobalShortcutSet(false, 'Ctrl+Alt+M')
    expect(disabled.enabled).toBe(false)
    expect(disabled.registered).toBe(false)
  })
})
