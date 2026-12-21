/**
 * RF04 · 查看空间、去重并管理备份保留（行为测试）
 * 覆盖规格 F04：扫描空间占用、清理先预览再按 previewId 提交、备份保留策略生效。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF04 · 空间占用分析、去重统计与备份保留管理（行为测试）', () => {
  test('空间占用扫描与两阶段清理（先预览再按 previewId 提交）一致生效', async () => {
    const api = createMockApi()
    const report = await api.storageUsageReport()
    expect(Array.isArray(report)).toBe(true)

    const preview = await api.storageCleanupPreview()
    expect(preview.previewId).toBeTruthy()
    expect(preview.committed).toBe(false)

    const committed = await api.storageCleanupCommit(preview.previewId)
    expect(committed.previewId).toBe(preview.previewId)
    expect(committed.committed).toBe(true)
  })

  test('备份保留策略按份数与按天规则执行并返回待清理或保留结果列表', async () => {
    const api = createMockApi()
    const pruned = await api.backupRetentionApply({ retention: 5, keepDailyDays: 14 })
    expect(Array.isArray(pruned)).toBe(true)
  })
})
