/**
 * RF04 · 查看空间、去重并管理备份保留
 * 覆盖规格 F04：两项目共享大图仅占一份、删除一个仍可读、清理预览与实收一致、保留最近可恢复备份。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RF04 · 空间占用分析、去重统计与备份保留管理', () => {
  test('[GREEN regression] 现有资产引用计数与整库备份清单基线已存在', () => {
    expect(contractDeclaresField('AssetRecord', 'sha256')).toBe(true)
    expect(contractDeclaresField('AssetRecord', 'refCount')).toBe(true)
    expect(hasApiMethod('backupExport')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/settings/storage.tsx、空间与清理契约 (hash/refCount/bytes/retention/previewId) 及扫描清理命令', () => {
    expect(workspaceFileExists('src', 'features', 'settings', 'storage.tsx')).toBe(true)
    expect(contractDeclaresField('StorageBlobEntry', 'hash')).toBe(true)
    expect(contractDeclaresField('StorageBlobEntry', 'refCount')).toBe(true)
    expect(contractDeclaresField('StorageBlobEntry', 'bytes')).toBe(true)
    expect(contractDeclaresField('BackupRetentionPolicy', 'retention')).toBe(true)
    expect(contractDeclaresField('StorageCleanupPreview', 'previewId')).toBe(true)
    expect(rustContractDeclares('StorageCleanupPreview', 'preview_id')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('storage_usage_report')
    expect(cmds).toContain('storage_cleanup_preview')
    expect(cmds).toContain('storage_cleanup_commit')
    expect(cmds).toContain('backup_retention_apply')
    expect(hasApiMethod('storageUsageReport')).toBe(true)
    expect(hasApiMethod('storageCleanupPreview')).toBe(true)
    expect(hasApiMethod('backupRetentionApply')).toBe(true)
  })
})
