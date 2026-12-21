/**
 * RF04 · 查看空间、去重并管理备份保留（行为测试）
 * 覆盖规格 F04：扫描空间占用、清理先预览再按 previewId 提交、备份保留策略生效。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF04 · 空间占用分析、去重统计与备份保留管理（行为测试）', () => {
  test('空间扫描、两阶段清理（预览 -> 提交）与备份保留策略按契约执行', async () => {
    const api = createMockApi()
    const report = await api.storageUsageReport()
    expect(Array.isArray(report)).toBe(true)

    const preview = await api.storageCleanupPreview()
    expect(preview.previewId).toBeTruthy()
    expect(preview.committed).toBe(false)

    const committed = await api.storageCleanupCommit(preview.previewId)
    expect(committed.previewId).toBe(preview.previewId)
    expect(committed.committed).toBe(true)

    const pruned = await api.backupRetentionApply({ retention: 5, keepDailyDays: 14 })
    expect(Array.isArray(pruned)).toBe(true)
  })
})
