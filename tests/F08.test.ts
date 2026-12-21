/**
 * RF08 · 自选跨设备同步（行为测试）
 * 覆盖规格 F08：默认关闭零上传、逐项目预览清单排除凭据与对话、离线暂停、撤权停止、远端删除二次确认。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF08 · 自选端到端加密跨设备同步与冲突保护（行为测试）', () => {
  test('默认关闭零同步；启用后预览严格排除凭据，离线自动暂停，撤权清空范围，远端删除须二次确认', async () => {
    const api = createMockApi()
    const initial = await api.syncConfigGet()
    expect(initial.enabled).toBe(false)
    expect(initial.projectIds).toEqual([])

    const proj = await api.projectCreate('同步项目')
    const preview = await api.syncPreviewScope(proj.id, ['ver-1'], true)
    expect(preview.projectId).toBe(proj.id)
    expect(preview.includedVersions).toEqual(['ver-1'])
    expect(preview.excludedCategories).toContain('credentials')
    expect(preview.excludedCategories).toContain('chatHistory')

    // 未启用时运行同步零上传
    const idleRun = await api.syncRunOnce()
    expect(idleRun.syncedObjects).toBe(0)

    // 显式配对并启用
    const enabled = await api.syncEnable('https://sync.example.invalid/v1', [proj.id], 'device-alpha')
    expect(enabled.enabled).toBe(true)
    expect(enabled.projectIds).toEqual([proj.id])

    // 严格离线开启时，同步必须自动暂停且零外发
    await api.strictOfflineSet(true)
    const offlineState = await api.syncRunOnce()
    expect(offlineState.pausedOffline).toBe(true)
    expect(offlineState.syncedObjects).toBe(0)

    await api.strictOfflineSet(false)
    const onlineState = await api.syncRunOnce()
    expect(onlineState.pausedOffline).toBe(false)
    expect(onlineState.syncedObjects).toBe(1)

    // 远端删除未二次确认必须拒绝，确认后写入带回执的 tombstone
    await expect(api.syncConfirmRemoteDelete(proj.id, 'obj-1', false, null)).rejects.toThrow()
    const tombstone = await api.syncConfirmRemoteDelete(proj.id, 'obj-1', true, 'rcpt-999')
    expect(tombstone.remoteConfirmed).toBe(true)
    expect(tombstone.receiptId).toBe('rcpt-999')

    // 撤权后停止同步并清空项目范围
    const revoked = await api.syncDisableAndRevoke()
    expect(revoked.enabled).toBe(false)
    expect(revoked.projectIds).toEqual([])
    expect(revoked.pairedDeviceId).toBeNull()
  })
})
