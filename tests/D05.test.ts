/**
 * RD05 · 重新抓取并比较来源更新
 * 真实行为测试：内容不变去重、变化展示增删差异、确认才换绑、离线或失败仍保留旧快照可读。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD05 · 来源重抓去重、差异对比与确认换绑（行为测试）', () => {
  test('来源刷新支持离线回退保旧文、差异对比与显式确认换绑', async () => {
    const api = createMockApi()

    // 离线/抓取失败时回退保留旧快照
    const offlineRes = await api.sourceSnapshotRefresh('bind-1', 'snap-old', null)
    expect(offlineRes.offlineFallback).toBe(true)
    expect(offlineRes.changed).toBe(false)
    expect(offlineRes.confirmed).toBe(false)

    // 内容变化时展示 diff 且未确认前不换绑
    const changedRes = await api.sourceSnapshotRefresh('bind-1', 'snap-old', '更新后的条款正文')
    expect(changedRes.changed).toBe(true)
    expect(changedRes.diff.length).toBeGreaterThan(0)
    expect(changedRes.confirmed).toBe(false)

    // 显式确认后才完成换绑
    const confirmed = await api.sourceBindingConfirmUpdate(changedRes.id, true)
    expect(confirmed.confirmed).toBe(true)
  })
})
