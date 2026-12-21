/**
 * RF08 · 自选跨设备同步 (P2)
 * 覆盖规格 F08：默认关闭零上传、逐项目预览清单、仅同步获选版本/资源/画布/索引、客户端加密、双端冲突保留双版、离线暂停、撤权停止、远端删除二次确认与回执核验。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RF08 · 自选端到端加密跨设备同步与冲突保护', () => {
  test('[GREEN regression] 凭据边界保证默认无云同步配置与无凭据入库', () => {
    expect(contractDeclaresField('Provider', 'hasKey')).toBe(true)
    expect(listRegisteredTauriCommands()).not.toContain('auto_cloud_upload')
  })

  test('[RED gap] 须提供 src/features/settings/sync.tsx、同步契约 (endpoint/projectIds/cursor/tombstones/conflicts) 及配对/预览/推送拉取/远端删除确认命令', () => {
    expect(workspaceFileExists('src', 'features', 'settings', 'sync.tsx')).toBe(true)
    expect(contractDeclaresField('SyncConfig', 'endpoint')).toBe(true)
    expect(contractDeclaresField('SyncConfig', 'projectIds')).toBe(true)
    expect(contractDeclaresField('SyncState', 'cursor')).toBe(true)
    expect(contractDeclaresField('SyncState', 'tombstones')).toBe(true)
    expect(contractDeclaresField('SyncState', 'conflicts')).toBe(true)
    expect(rustContractDeclares('SyncState', 'tombstones')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('sync_config_get')
    expect(cmds).toContain('sync_preview_scope')
    expect(cmds).toContain('sync_enable')
    expect(cmds).toContain('sync_run_once')
    expect(cmds).toContain('sync_disable_and_revoke')
    expect(cmds).toContain('sync_confirm_remote_delete')
    expect(hasApiMethod('syncConfigGet')).toBe(true)
    expect(hasApiMethod('syncPreviewScope')).toBe(true)
    expect(hasApiMethod('syncRunOnce')).toBe(true)
    expect(hasApiMethod('syncConfirmRemoteDelete')).toBe(true)
  })
})
