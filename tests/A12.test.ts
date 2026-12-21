/**
 * RA12 · 专注、全屏、独立窗口与快捷唤起
 * 覆盖规格 A12：快捷键唤起同一实例、分离后双窗编辑冲突可见、Esc 退出全屏再退专注、拔屏可找回。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA12 · 专注模式、全屏、独立窗口与快捷唤起', () => {
  test('[GREEN regression] App 已支持分栏宽度持久化与右栏工作区扩大展示', () => {
    const appSrc = readWorkspaceText('src', 'App.tsx')
    expect(appSrc).toContain('SPLIT_STORAGE_KEY')
    expect(appSrc).toContain('setExpanded')
  })

  test('[RED gap] 须定义窗口视图模式契约 (windowId/viewMode/bounds/conversationId)、独立窗口命令与 Esc 逐层退出', () => {
    expect(contractDeclaresField('WindowWorkspaceState', 'windowId')).toBe(true)
    expect(contractDeclaresField('WindowWorkspaceState', 'viewMode')).toBe(true)
    expect(contractDeclaresField('WindowWorkspaceState', 'bounds')).toBe(true)
    expect(contractDeclaresField('WindowWorkspaceState', 'conversationId')).toBe(true)
    expect(rustContractDeclares('WindowWorkspaceState', 'view_mode')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('window_detach_conversation')
    expect(cmds).toContain('window_reclaim_bounds')
    expect(cmds).toContain('window_summon_main')
    expect(hasApiMethod('windowDetachConversation')).toBe(true)
    expect(hasApiMethod('windowReclaimBounds')).toBe(true)
    const appSrc = readWorkspaceText('src', 'App.tsx')
    expect(appSrc).toContain('focusMode')
    expect(appSrc).toContain('viewMode')
  })
})
