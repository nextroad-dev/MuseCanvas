/**
 * RA12 · 专注、全屏、独立窗口与快捷唤起（真实前端行为测试）
 * 覆盖：专注/全屏逐层退出，以及窗口管理/全局快捷唤起设置的默认关闭与显式配置入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { escapeLayerTransition, resolveEscapeLayer } from '@/lib/escape-layers'

describe('RA12 · 专注模式、全屏与快捷唤起（真实前端行为）', () => {
  test('全屏与专注模式按层退出，对话框或已处理按键不会越层关闭', () => {
    const base = {
      defaultPrevented: false,
      dialogOpen: false,
      artifactPanelExpanded: false,
      viewMode: 'fullscreen' as const,
      focusMode: true,
    }

    expect(resolveEscapeLayer({ ...base, defaultPrevented: true })).toBe('none')
    expect(resolveEscapeLayer({ ...base, dialogOpen: true })).toBe('none')

    // 全屏叠加专注时，第一次 Esc 只退出全屏，仍保留专注模式。
    const leaveFullscreen = escapeLayerTransition(base)
    expect(leaveFullscreen).toMatchObject({
      layer: 'fullscreen',
      handledByApp: true,
      nextViewMode: 'focus',
      nextFocusMode: true,
    })

    // 专注模式下一次 Esc 回到普通界面。
    const leaveFocus = escapeLayerTransition({
      ...base,
      viewMode: 'focus',
      focusMode: true,
    })
    expect(leaveFocus).toMatchObject({
      layer: 'focus',
      handledByApp: true,
      nextViewMode: 'normal',
      nextFocusMode: false,
    })

    // 仅全屏（未开启专注）一次退出到普通界面。
    expect(
      escapeLayerTransition({
        ...base,
        viewMode: 'fullscreen',
        focusMode: false,
      }),
    ).toMatchObject({ layer: 'fullscreen', nextViewMode: 'normal', nextFocusMode: false })
  })

  test('窗口与快捷唤起设置默认关闭，提供显式启用组合键、唤起主窗口与找回窗口位置入口', async () => {
    const reactDom = require('react-dom') as { createPortal: unknown }
    const originalCreatePortal = reactDom.createPortal
    const previousDocument = (globalThis as { document?: unknown }).document
    // SSR 下 Select 的关闭态 portal 无法渲染；用透传 shim 渲染真实 AppearanceSettings。
    reactDom.createPortal = (children: unknown) => children
    ;(globalThis as { document?: unknown }).document = {
      body: { nodeType: 1 },
      documentElement: { dataset: {}, nodeType: 1 },
    }
    try {
      const { AppearanceSettings } = await import('@/features/settings/appearance-settings')
      const html = renderToStaticMarkup(createElement(AppearanceSettings))

      expect(html).toContain('系统级快捷唤起')
      expect(html).toContain('唤起组合键')
      expect(html).toContain('全局唤起组合键')
      expect(html).toContain('placeholder="Ctrl+Alt+M"')
      // 默认未启用、未注册，必须由用户显式勾选并应用组合键。
      expect(html).toContain(
        '<input type="checkbox" aria-label="启用系统级快捷唤起"/><span>未启用</span>',
      )
      expect(html).not.toContain('已注册')
      expect(html).toContain('唤起主窗口')
      expect(html).toContain('找回窗口位置')
    } finally {
      reactDom.createPortal = originalCreatePortal
      ;(globalThis as { document?: unknown }).document = previousDocument
    }
  })
})
