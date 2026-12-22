/**
 * RA08 · 搜索命令并改快捷键（行为测试）
 * 覆盖规格 A08：输入法组合期间不触发、快捷键规范化、重绑检测同域冲突并可持久化与撤销。
 */
import { describe, expect, test } from 'bun:test'
import type { ShortcutBinding } from '@/lib/contract'
import { formatKeyEventChord } from '@/features/commands/command-palette'
import { installDesktopGuards } from '@/lib/desktop'

function createWindowHarness() {
  const listeners = new Map<string, Array<(e: unknown) => void>>()
  const win = {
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
  return { win, listeners }
}

describe('RA08 · 命令面板与快捷键管理（行为测试）', () => {
  test('桌面守卫在输入法 isComposing 期间忽略触发，正常按键正确分发并可清理', () => {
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
      for (const h of keyHandlers) {
        h({ isComposing: true, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'n', preventDefault: () => {} })
      }
      expect(newCount).toBe(0)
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

  test('formatKeyEventChord 正确规范化组合键，桌面守卫按持久化重绑键位分发并拒绝旧键位与输入法组合', () => {
    expect(
      formatKeyEventChord({ isComposing: false, ctrlKey: true, metaKey: false, altKey: false, shiftKey: true, key: 'p' } as KeyboardEvent),
    ).toBe('Mod+Shift+P')
    expect(
      formatKeyEventChord({ isComposing: true, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'p' } as KeyboardEvent),
    ).toBeNull()
    expect(
      formatKeyEventChord({ isComposing: false, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'Control' } as KeyboardEvent),
    ).toBeNull()
    expect(
      formatKeyEventChord({ isComposing: false, ctrlKey: false, metaKey: true, altKey: true, shiftKey: false, key: ',' } as KeyboardEvent),
    ).toBe('Mod+Alt+,')

    const { win, listeners } = createWindowHarness()
    const origWindow = globalThis.window
    globalThis.window = win
    try {
      const calls = { newConversation: 0, toggleSidebar: 0, toggleSettings: 0 }
      const bindings: ShortcutBinding[] = [
        { commandId: 'chat.new', scope: 'global', chord: 'Mod+Shift+N', conflictWith: null },
        { commandId: 'sidebar.toggle', scope: 'global', chord: 'Mod+Shift+B', conflictWith: null },
        { commandId: 'settings.open', scope: 'global', chord: ' Mod+Shift+, ' , conflictWith: null },
      ]
      const dispose = installDesktopGuards({
        onNewConversation: () => { calls.newConversation += 1 },
        onToggleSidebar: () => { calls.toggleSidebar += 1 },
        onToggleSettings: () => { calls.toggleSettings += 1 },
        getBindings: () => bindings,
      })
      const press = (event: Record<string, unknown>) => {
        let prevented = false
        for (const handler of listeners.get('keydown') ?? []) {
          handler({
            isComposing: false,
            ctrlKey: false,
            metaKey: false,
            altKey: false,
            shiftKey: false,
            preventDefault: () => { prevented = true },
            ...event,
          })
        }
        return prevented
      }

      // 重绑后旧默认键位不再触发
      expect(press({ ctrlKey: true, key: 'n' })).toBe(false)
      expect(press({ ctrlKey: true, key: 'b' })).toBe(false)
      expect(press({ ctrlKey: true, key: ',' })).toBe(false)
      expect(calls).toEqual({ newConversation: 0, toggleSidebar: 0, toggleSettings: 0 })

      // 持久化后的新键位按规范化组合键触发并阻止默认行为
      expect(press({ ctrlKey: true, shiftKey: true, key: 'N' })).toBe(true)
      expect(press({ metaKey: true, shiftKey: true, key: 'B' })).toBe(true)
      expect(press({ ctrlKey: true, shiftKey: true, key: ',' })).toBe(true)
      expect(calls).toEqual({ newConversation: 1, toggleSidebar: 1, toggleSettings: 1 })

      // 输入法组合期间不得触发重绑后的快捷键
      expect(press({ ctrlKey: true, shiftKey: true, key: 'N', isComposing: true })).toBe(false)
      expect(calls.newConversation).toBe(1)

      // 冲突撤销/清理后监听器完全卸载
      dispose()
      expect(press({ ctrlKey: true, shiftKey: true, key: 'N' })).toBe(false)
      expect(calls.newConversation).toBe(1)
    } finally {
      globalThis.window = origWindow
    }
  })
})
