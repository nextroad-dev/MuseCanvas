/**
 * RA08 · 搜索命令并改快捷键（行为测试）
 * 覆盖规格 A08：输入法组合期间不触发、快捷键规范化、重绑检测同域冲突并可持久化与撤销。
 */
import { describe, expect, test } from 'bun:test'
import { formatKeyEventChord } from '@/features/commands/command-palette'
import { installDesktopGuards } from '@/lib/desktop'
import { createMockApi } from '@/lib/mock-api'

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

  test('formatKeyEventChord 正确规范化组合键，重绑持久化后标出同域冲突并支持撤销恢复', async () => {
    expect(
      formatKeyEventChord({ isComposing: false, ctrlKey: true, metaKey: false, altKey: false, shiftKey: true, key: 'p' } as KeyboardEvent),
    ).toBe('Mod+Shift+P')
    expect(
      formatKeyEventChord({ isComposing: true, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'p' } as KeyboardEvent),
    ).toBeNull()
    expect(
      formatKeyEventChord({ isComposing: false, ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, key: 'Control' } as KeyboardEvent),
    ).toBeNull()

    const api = createMockApi()
    const saved = await api.shortcutBindingsSet([
      { commandId: 'command.palette', scope: 'global', chord: 'Mod+P', conflictWith: null },
      { commandId: 'chat.new', scope: 'global', chord: 'Mod+P', conflictWith: null },
    ])
    expect(saved[0]?.conflictWith).toBe('chat.new')
    expect(saved[1]?.conflictWith).toBe('command.palette')

    // 撤销冲突改回独立快捷键后冲突清零
    const resolved = await api.shortcutBindingsSet([
      { commandId: 'command.palette', scope: 'global', chord: 'Mod+K', conflictWith: null },
      { commandId: 'chat.new', scope: 'global', chord: 'Mod+Shift+N', conflictWith: null },
    ])
    expect(resolved.every((b) => b.conflictWith === null)).toBe(true)
    const reloaded = await api.shortcutBindingsGet()
    expect(reloaded.find((b) => b.commandId === 'chat.new')?.chord).toBe('Mod+Shift+N')
  })
})
