/**
 * RA08 · 搜索命令并改快捷键
 * 覆盖规格 A08：搜索打开作品、重绑后旧键失效、冲突可撤销、输入法组合期间不触发。
 */
import { describe, expect, test } from 'bun:test'
import { installDesktopGuards } from '@/lib/desktop'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA08 · 命令面板与快捷键管理', () => {
  test('[GREEN regression] 现有桌面守卫已绑定基础快捷键并在输入法 isComposing 期间忽略触发', () => {
    let newCount = 0
    let sidebarCount = 0
    let settingsCount = 0
    const listeners = new Map<string, Array<(e: unknown) => void>>()
    const origWindow = globalThis.window
    globalThis.window = {
      addEventListener: (type: string, fn: (e: unknown) => void) => {
        const list = listeners.get(type) ?? []
        list.push(fn)
        listeners.set(type, list)
      },
      removeEventListener: (type: string, fn: (e: unknown) => void) => {
        const list = (listeners.get(type) ?? []).filter((x) => x !== fn)
        listeners.set(type, list)
      },
      getSelection: () => ({ toString: () => '' }),
    } as unknown as Window & typeof globalThis

    try {
      const dispose = installDesktopGuards({
        onNewConversation: () => { newCount += 1 },
        onToggleSidebar: () => { sidebarCount += 1 },
        onToggleSettings: () => { settingsCount += 1 },
      })
      const keyHandlers = listeners.get('keydown') ?? []
      // 输入法组合期间不触发
      for (const h of keyHandlers) {
        h({ isComposing: true, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'n', preventDefault: () => {} })
      }
      expect(newCount).toBe(0)
      // 正常触发 Ctrl+N / Ctrl+B / Ctrl+,
      for (const h of keyHandlers) {
        h({ isComposing: false, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'n', preventDefault: () => {} })
        h({ isComposing: false, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'b', preventDefault: () => {} })
        h({ isComposing: false, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: ',', preventDefault: () => {} })
      }
      expect(newCount).toBe(1)
      expect(sidebarCount).toBe(1)
      expect(settingsCount).toBe(1)
      dispose()
    } finally {
      globalThis.window = origWindow
    }
  })

  test('[RED gap] 须提供命令面板与快捷键绑定契约 (commandId/scope/chord)、重绑失效与冲突撤销', () => {
    expect(contractDeclaresField('ShortcutBinding', 'commandId')).toBe(true)
    expect(contractDeclaresField('ShortcutBinding', 'scope')).toBe(true)
    expect(contractDeclaresField('ShortcutBinding', 'chord')).toBe(true)
    expect(rustContractDeclares('ShortcutBinding', 'command_id')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('shortcut_bindings_get')
    expect(listRegisteredTauriCommands()).toContain('shortcut_bindings_set')
    expect(hasApiMethod('shortcutBindingsGet')).toBe(true)
    expect(hasApiMethod('shortcutBindingsSet')).toBe(true)
    const appSrc = readWorkspaceText('src', 'App.tsx')
    expect(appSrc).toContain('CommandPalette')
  })
})
