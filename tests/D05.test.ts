/**
 * RD05 · 重新抓取并比较来源更新
 * 覆盖规格 D05：刷新相同内容去重、变化展示增删、确认才换绑定、失败仍能离线看旧文。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RD05 · 来源重新抓取、差异对比与确认换绑', () => {
  test('[GREEN regression] 网页抓取管线配置与测试入口已存在', () => {
    expect(hasApiMethod('fetchOverviewGet')).toBe(true)
    expect(hasApiMethod('fetchPipelineUpdate')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('fetch_overview_get')
  })

  test('[RED gap] 须提供来源刷新比较与确认换绑契约 (oldSnapshotId/newHash/diff/bindingId) 及命令', () => {
    expect(workspaceFileExists('src', 'features', 'sources', 'evidence.tsx')).toBe(true)
    expect(contractDeclaresField('SourceRefreshPreview', 'oldSnapshotId')).toBe(true)
    expect(contractDeclaresField('SourceRefreshPreview', 'newHash')).toBe(true)
    expect(contractDeclaresField('SourceRefreshPreview', 'diff')).toBe(true)
    expect(contractDeclaresField('SourceRefreshPreview', 'bindingId')).toBe(true)
    expect(rustContractDeclares('SourceRefreshPreview', 'old_snapshot_id')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('source_snapshot_refresh')
    expect(cmds).toContain('source_binding_confirm_update')
    expect(hasApiMethod('sourceSnapshotRefresh')).toBe(true)
    expect(hasApiMethod('sourceBindingConfirmUpdate')).toBe(true)
  })
})
