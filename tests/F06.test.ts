/**
 * RF06 · 检查外发记录并开启严格离线 (P0)
 * 覆盖规格 F06：严格离线立即取消在途、重启保持、全出口零外连、外发审计日志无正文与凭据。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RF06 · 严格离线与外发记录审计', () => {
  test('[GREEN regression] 离线打印 CSP 已具备零外连零脚本基线', () => {
    const previewRs = readWorkspaceText('src-tauri', 'src', 'artifact_preview.rs')
    expect(previewRs).toContain("script-src 'none'")
    expect(previewRs).toContain("connect-src 'none'")
  })

  test('[RED gap] 缺少隐私设置入口 src/features/settings/privacy.tsx 与严格离线状态契约', () => {
    expect(workspaceFileExists('src', 'features', 'settings', 'privacy.tsx')).toBe(true)
    expect(contractDeclaresField('RuntimePreferences', 'strictOffline')).toBe(true)
    expect(rustContractDeclares('RuntimePreferences', 'strict_offline')).toBe(true)
    expect(contractDeclaresField('OutboundAuditEntry', 'destination')).toBe(true)
    expect(contractDeclaresField('OutboundAuditEntry', 'category')).toBe(true)
    expect(contractDeclaresField('OutboundAuditEntry', 'bytes')).toBe(true)
    expect(contractDeclaresField('OutboundAuditEntry', 'outcome')).toBe(true)
    expect(rustContractDeclares('OutboundAuditEntry', 'destination')).toBe(true)
  })

  test('[RED gap] 缺少严格离线开关、外发记录查询与清除命令注册及 API', () => {
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('strict_offline_set')
    expect(cmds).toContain('outbound_audit_list')
    expect(cmds).toContain('outbound_audit_clear')
    expect(hasApiMethod('strictOfflineSet')).toBe(true)
    expect(hasApiMethod('outboundAuditList')).toBe(true)
    expect(hasApiMethod('outboundAuditClear')).toBe(true)
  })

  test('[RED gap] 启用严格离线时 store 须立即取消所有在途请求且预览注册表切至零外联 CSP', () => {
    const storeSrc = readWorkspaceText('src', 'state', 'store.ts')
    expect(storeSrc).toContain('strictOffline')
    expect(storeSrc).toContain('setStrictOffline')

    const previewRs = readWorkspaceText('src-tauri', 'src', 'artifact_preview.rs')
    // 严格离线模式须销毁联网预览并使用禁外联 CSP
    expect(previewRs).toContain('set_strict_offline')
    expect(previewRs).toContain('ARTIFACT_OFFLINE_PREVIEW_CSP')
  })
})
