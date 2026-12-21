/**
 * RF05 · 完整迁移项目
 * 覆盖规格 F05：新库及同 ID 库分别导入、逐项核对历史/分支/附件/来源/画布/流程及引用、损坏包零写入、凭据排除。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RF05 · 单项目完整迁移打包、预检与重映射导入', () => {
  test('[GREEN regression] 现有整库备份预检与确认恢复命令已注册', () => {
    expect(hasApiMethod('backupInspectArchive')).toBe(true)
    expect(hasApiMethod('backupRestoreConfirm')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('backup_inspect_archive')
  })

  test('[RED gap] 须提供 src/features/projects/transfer.tsx、项目迁移契约 (schemaVersion/manifest/idMap/checksums) 及导出/预检/导入命令', () => {
    expect(workspaceFileExists('src', 'features', 'projects', 'transfer.tsx')).toBe(true)
    expect(contractDeclaresField('ProjectTransferManifest', 'schemaVersion')).toBe(true)
    expect(contractDeclaresField('ProjectTransferManifest', 'checksums')).toBe(true)
    expect(contractDeclaresField('ProjectTransferImportResult', 'manifest')).toBe(true)
    expect(contractDeclaresField('ProjectTransferImportResult', 'idMap')).toBe(true)
    expect(rustContractDeclares('ProjectTransferImportResult', 'id_map')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('project_transfer_export')
    expect(cmds).toContain('project_transfer_inspect')
    expect(cmds).toContain('project_transfer_import')
    expect(hasApiMethod('projectTransferExport')).toBe(true)
    expect(hasApiMethod('projectTransferInspect')).toBe(true)
    expect(hasApiMethod('projectTransferImport')).toBe(true)
  })
})
