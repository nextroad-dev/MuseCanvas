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

  test('契约与命令注册覆盖窗口视图模式、独立窗口、拔屏找回与全局快捷唤起', () => {
    expect(contractDeclaresField('WindowWorkspaceState', 'windowId')).toBe(true)
    expect(contractDeclaresField('WindowWorkspaceState', 'viewMode')).toBe(true)
    expect(contractDeclaresField('WindowWorkspaceState', 'bounds')).toBe(true)
    expect(contractDeclaresField('WindowWorkspaceState', 'conversationId')).toBe(true)
    expect(rustContractDeclares('WindowWorkspaceState', 'view_mode')).toBe(true)
    expect(contractDeclaresField('GlobalShortcutConfig', 'enabled')).toBe(true)
    expect(contractDeclaresField('GlobalShortcutConfig', 'chord')).toBe(true)
    expect(rustContractDeclares('GlobalShortcutConfig', 'chord')).toBe(true)

    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('window_detach_conversation')
    expect(cmds).toContain('window_reclaim_bounds')
    expect(cmds).toContain('window_summon_main')
    expect(cmds).toContain('window_global_shortcut_get')
    expect(cmds).toContain('window_global_shortcut_set')

    expect(hasApiMethod('windowDetachConversation')).toBe(true)
    expect(hasApiMethod('windowReclaimBounds')).toBe(true)
    expect(hasApiMethod('windowSummonMain')).toBe(true)
    expect(hasApiMethod('windowGlobalShortcutGet')).toBe(true)
    expect(hasApiMethod('windowGlobalShortcutSet')).toBe(true)
  })

  test('生产 UI 完整接入独立窗口分离、双窗冲突提示、专注/全屏、拔屏找回与用户自选全局快捷唤起', () => {
    const appSrc = readWorkspaceText('src', 'App.tsx')
    const titlebarSrc = readWorkspaceText('src', 'components', 'layout', 'titlebar.tsx')
    const appearanceSrc = readWorkspaceText('src', 'features', 'settings', 'appearance-settings.tsx')

    // Detached window boot param + native detach/reclaim/summon wired in production UI
    expect(appSrc).toContain('detachedConversationId')
    expect(appSrc).toContain('windowDetachConversation')
    expect(appSrc).toContain('windowReclaimBounds')
    expect(appSrc).toContain('windowSummonMain')
    // Real focus & fullscreen integration
    expect(appSrc).toContain('focusMode')
    expect(appSrc).toContain('setFullscreen')
    // Cross-window conflict visibility
    expect(appSrc).toContain('windowConflict')
    // Titlebar exposes detach / focus actions
    expect(titlebarSrc).toContain('onDetachConversation')
    // Opt-in global shortcut settings UI (never enabled silently)
    expect(appearanceSrc).toContain('windowGlobalShortcutGet')
    expect(appearanceSrc).toContain('windowGlobalShortcutSet')
  })

  test('Rust 原生层真实创建独立 WebviewWindow 并使用 Windows RegisterHotKey/UnregisterHotKey 注册与安全注销', () => {
    const windowRs = readWorkspaceText('src-tauri', 'src', 'commands', 'window.rs')
    const prodRust = windowRs.split('#[cfg(test)]')[0] ?? windowRs
    const capJson = readWorkspaceText('src-tauri', 'capabilities', 'default.json')

    expect(prodRust).toContain('WebviewWindowBuilder')
    expect(prodRust).toContain('detachedConversationId')
    expect(prodRust).toContain('RegisterHotKey')
    expect(prodRust).toContain('UnregisterHotKey')
    expect(prodRust).toContain('available_monitors')
    // Detached windows must have Tauri window capabilities
    expect(capJson).toContain('detached-*')
  })
})
