import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

import {
  DEFAULT_APPEARANCE,
  getAppearance,
  resolveEffectiveTheme,
  updateAppearance,
} from '@/lib/appearance'
import { installDesktopGuards } from '@/lib/desktop'

const ROOT = process.cwd()

describe('WS5 外观设置：默认值与非法值兜底', () => {
  it('DEFAULT_APPEARANCE 覆盖全部外观维度且取值合法', () => {
    expect(DEFAULT_APPEARANCE.theme).toBe('system')
    expect(DEFAULT_APPEARANCE.palette).toBe('paper')
    expect(DEFAULT_APPEARANCE.fontScale).toBe('default')
    expect(DEFAULT_APPEARANCE.fontFamily).toBe('sans')
    expect(DEFAULT_APPEARANCE.density).toBe('default')
    expect(DEFAULT_APPEARANCE.radius).toBe('default')
    expect(DEFAULT_APPEARANCE.readingWidth).toBe('default')
  })

  it('非法主题档位被丢弃并回退默认，合法档位保留', async () => {
    await updateAppearance({ theme: 'dark' })
    expect(getAppearance().theme).toBe('dark')

    await updateAppearance({ theme: 'bogus' as never })
    expect(getAppearance().theme).toBe(DEFAULT_APPEARANCE.theme)

    await updateAppearance({ density: 'relaxed' })
    expect(getAppearance().density).toBe('relaxed')

    await updateAppearance({ density: 'tiny' as never })
    expect(getAppearance().density).toBe(DEFAULT_APPEARANCE.density)
  })

  it('resolveEffectiveTheme 透明暗色，system 在无 DOM 时回退浅色', () => {
    expect(resolveEffectiveTheme('light')).toBe('light')
    expect(resolveEffectiveTheme('dark')).toBe('dark')
    expect(resolveEffectiveTheme('system')).toBe('light')
  })
})

describe('WS5 外观设置：DOM 数据属性与设计令牌对接', () => {
  it('appearance.ts 写入的 dataset 名称与 globals.css 选择器一一对应', () => {
    const appearanceSource = readFileSync(join(ROOT, 'src', 'lib', 'appearance.ts'), 'utf8')
    const globalsSource = readFileSync(join(ROOT, 'src', 'styles', 'globals.css'), 'utf8')

    const datasetPairs: Array<[string, string]> = [
      ['dataset.theme', 'data-theme'],
      ['dataset.palette', 'data-palette'],
      ['dataset.fontScale', 'data-font-scale'],
      ['dataset.fontFamily', 'data-font-family'],
      ['dataset.density', 'data-density'],
      ['dataset.radius', 'data-radius'],
      ['dataset.readingWidth', 'data-reading-width'],
    ]

    for (const [write, selector] of datasetPairs) {
      expect(appearanceSource).toContain(write)
      expect(globalsSource).toContain(selector)
    }
  })
})

describe('WS5 设置弹窗：深链目标解析与返回层级', () => {
  const modalSource = readFileSync(join(ROOT, 'src', 'features', 'settings', 'settings-modal.tsx'), 'utf8')

  it('parseSettingsTarget 对 models 解析为模型总览（PC-003 横幅入口回归）', () => {
    expect(modalSource).toContain("if (target === 'models') return { top: 'models', page: 'overview' }")
    expect(modalSource).toContain("if (target === 'tools:web-search') return { top: 'tools', page: 'web-search' }")
    expect(modalSource).toContain("if (target === 'tools:mcp') return { top: 'tools', page: 'mcp' }")
  })

  it('厂商详情深链携带 providerId，未知目标返回 null', () => {
    expect(modalSource).toContain("target.startsWith('models:provider:')")
    expect(modalSource).toContain("return providerId ? { top: 'models', page: 'provider-detail', providerId }")
    expect(modalSource).toContain('return null')
  })

  it('一级总览没有上级返回路径，子页才回退到所属总览', () => {
    expect(modalSource).toContain("case 'personalization':")
    expect(modalSource).toContain("route.page === 'overview' ? null")
    expect(modalSource).toContain("route.page === 'overview'")
  })
})

describe('WS5 桌面守卫：快捷键与拖放防护', () => {
  type Listener = (event: Record<string, unknown>) => void

  function createFakeWindow() {
    const listeners = new Map<string, Set<Listener>>()
    const selection = { text: '' }
    return {
      selection,
      addEventListener(type: string, fn: Listener) {
        if (!listeners.has(type)) listeners.set(type, new Set())
        listeners.get(type)!.add(fn)
      },
      removeEventListener(type: string, fn: Listener) {
        listeners.get(type)?.delete(fn)
      },
      getSelection: () => ({ toString: () => selection.text }),
      listenerCount: (type: string) => listeners.get(type)?.size ?? 0,
      dispatch(type: string, event: Record<string, unknown>) {
        for (const fn of listeners.get(type) ?? []) fn(event)
      },
    }
  }

  function createKeyEvent(init: Record<string, unknown> = {}) {
    return {
      key: 'n',
      keyCode: 78,
      ctrlKey: true,
      metaKey: false,
      altKey: false,
      shiftKey: false,
      isComposing: false,
      prevented: 0,
      target: null,
      preventDefault() {
        this.prevented += 1
      },
      ...init,
    }
  }

  function withFakeWindow<T>(run: (fake: ReturnType<typeof createFakeWindow>) => T): T {
    const fake = createFakeWindow()
    const g = globalThis as { window?: unknown; HTMLElement?: unknown }
    const previousWindow = g.window
    const previousHTMLElement = g.HTMLElement
    g.window = fake
    g.HTMLElement ??= class {}
    try {
      return run(fake)
    } finally {
      g.window = previousWindow
      if (previousHTMLElement === undefined) delete g.HTMLElement
      else g.HTMLElement = previousHTMLElement
    }
  }

  it('默认绑定 Ctrl/Cmd+N / B / 逗号，并拦截浏览器默认、外部拖放导航与空选区右键菜单', () => {
    withFakeWindow((fake) => {
      const calls: string[] = []
      const uninstall = installDesktopGuards({
        onNewConversation: () => calls.push('new'),
        onToggleSidebar: () => calls.push('sidebar'),
        onToggleSettings: () => calls.push('settings'),
      })
      const newEvent = createKeyEvent({ key: 'n' })
      const sidebarEvent = createKeyEvent({ key: 'b', keyCode: 66 })
      const settingsEvent = createKeyEvent({ key: ',', keyCode: 188, ctrlKey: false, metaKey: true })
      fake.dispatch('keydown', newEvent)
      fake.dispatch('keydown', sidebarEvent)
      fake.dispatch('keydown', settingsEvent)
      expect(calls).toEqual(['new', 'sidebar', 'settings'])
      expect(newEvent.prevented).toBe(1)
      expect(sidebarEvent.prevented).toBe(1)
      expect(settingsEvent.prevented).toBe(1)

      const dropEvent = createKeyEvent({})
      const dragOverEvent = createKeyEvent({})
      fake.dispatch('drop', dropEvent)
      fake.dispatch('dragover', dragOverEvent)
      expect(dropEvent.prevented).toBe(1)
      expect(dragOverEvent.prevented).toBe(1)

      const contextMenuEvent = createKeyEvent({})
      fake.dispatch('contextmenu', contextMenuEvent)
      expect(contextMenuEvent.prevented).toBe(1)

      // 有文本选区时保留原生右键菜单
      fake.selection.text = 'selected text'
      const contextMenuWithSelection = createKeyEvent({})
      fake.dispatch('contextmenu', contextMenuWithSelection)
      expect(contextMenuWithSelection.prevented).toBe(0)

      uninstall()
      expect(fake.listenerCount('keydown')).toBe(0)
    })
  })

  it('按持久化绑定覆盖默认快捷键，且组合输入（输入法）期间不触发', () => {
    withFakeWindow((fake) => {
      const calls: string[] = []
      const uninstall = installDesktopGuards({
        onNewConversation: () => calls.push('new'),
        onToggleSidebar: () => calls.push('sidebar'),
        onToggleSettings: () => calls.push('settings'),
        getBindings: () => [
          { commandId: 'chat.new', scope: 'global', chord: 'Mod+K' },
          { commandId: 'sidebar.toggle', scope: 'global', chord: 'Mod+B' },
        ],
      })
      fake.dispatch('keydown', createKeyEvent({ key: 'n' }))
      expect(calls).toEqual([])
      fake.dispatch('keydown', createKeyEvent({ key: 'k', keyCode: 75 }))
      expect(calls).toEqual(['new'])
      fake.dispatch('keydown', createKeyEvent({ key: 'n', isComposing: true }))
      fake.dispatch('keydown', createKeyEvent({ key: 'k', keyCode: 229 }))
      expect(calls).toEqual(['new'])
      uninstall()
    })
  })
})
