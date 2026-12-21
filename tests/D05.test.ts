/**
 * RD05 · 重新抓取并比较来源更新（行为测试）
 * 覆盖规格 D05：离线/抓取失败保留旧快照、内容变化展示差异且确认才换绑。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD05 · 来源重抓去重、差异对比与确认换绑（行为测试）', () => {
  test('离线或抓取失败时安全回退并保留旧快照可读，绝不自动覆盖', async () => {
    const api = createMockApi()
    const offlineRes = await api.sourceSnapshotRefresh('bind-1', 'snap-old', null)
    expect(offlineRes.offlineFallback).toBe(true)
    expect(offlineRes.changed).toBe(false)
    expect(offlineRes.confirmed).toBe(false)
  })

  test('内容更新时输出差异且默认不换绑，仅在显式确认后才完成换绑', async () => {
    const api = createMockApi()
    const changedRes = await api.sourceSnapshotRefresh('bind-1', 'snap-old', '更新后的条款正文')
    expect(changedRes.changed).toBe(true)
    expect(changedRes.diff.length).toBeGreaterThan(0)
    expect(changedRes.confirmed).toBe(false)

    const confirmed = await api.sourceBindingConfirmUpdate(changedRes.id, true)
    expect(confirmed.confirmed).toBe(true)
  })
})
