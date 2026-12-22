/**
 * RF08 · 自选跨设备同步（行为测试）
 * 覆盖规格 F08：默认关闭零上传、逐项目预览清单排除凭据与对话、离线暂停、撤权停止、远端删除二次确认。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF08 · 自选端到端加密跨设备同步与冲突保护（行为测试）', () => {
  test('默认关闭零上传；同步范围预览严格排除 credentials 与 chatHistory', async () => {
    const api = createMockApi()
    const initial = await api.syncConfigGet()
    expect(initial.enabled).toBe(false)
    expect(initial.projectIds).toEqual([])

    const idleRun = await api.syncRunOnce()
    expect(idleRun.syncedObjects).toBe(0)

    const proj = await api.projectCreate('同步项目')
    const preview = await api.syncPreviewScope(proj.id, ['ver-1'], true)
    expect(preview.projectId).toBe(proj.id)
    expect(preview.includedVersions).toEqual(['ver-1'])
    expect(preview.excludedCategories).toContain('credentials')
    expect(preview.excludedCategories).toContain('chatHistory')
  })

  test('显式配对后支持离线自动暂停、在线增量同步、远端删除二次确认及撤权清空范围', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('配对同步项目')

    const enabled = await api.syncEnable(
      'https://sync.example.invalid/v1',
      [proj.id],
      'device-alpha',
      ['ver-passed'],
      true,
      true,
      null,
      [{ projectId: proj.id, selectedVersionIds: ['ver-1'], includeAssets: true, includeBoard: true }],
    )
    expect(enabled.enabled).toBe(true)
    expect(enabled.projectIds).toEqual([proj.id])
    expect(enabled.projectScopes).toEqual([
      { projectId: proj.id, selectedVersionIds: ['ver-1'], includeAssets: true, includeBoard: true },
    ])
    const reloadedConfig = await api.syncConfigGet()
    expect(reloadedConfig.projectScopes).toEqual(enabled.projectScopes)

    await api.strictOfflineSet(true)
    const offlineState = await api.syncRunOnce()
    expect(offlineState.pausedOffline).toBe(true)
    expect(offlineState.syncedObjects).toBe(0)
    await expect(api.syncConfirmRemoteDelete(proj.id, 'obj-offline', true, 'forged')).rejects.toThrow()

    await api.strictOfflineSet(false)
    const onlineState = await api.syncRunOnce()
    expect(onlineState.pausedOffline).toBe(false)
    expect(onlineState.syncedObjects).toBe(1)

    await expect(api.syncConfirmRemoteDelete(proj.id, 'obj-1', false, null)).rejects.toThrow()
    // Client-provided receipt must never be accepted as remote verified.
    const tombstone = await api.syncConfirmRemoteDelete(proj.id, 'obj-1', true, 'rcpt-999')
    expect(tombstone.remoteConfirmed).toBe(true)
    expect(tombstone.receiptId).not.toBe('rcpt-999')
    expect(tombstone.receiptId).toContain('server-delete')

    const revoked = await api.syncDisableAndRevoke()
    expect(revoked.enabled).toBe(false)
    expect(revoked.projectIds).toEqual([])
    expect(revoked.projectScopes).toEqual([])
    expect(revoked.pairedDeviceId).toBeNull()
    await expect(api.syncConfirmRemoteDelete(proj.id, 'obj-disabled', true, null)).rejects.toThrow()
  })
})
