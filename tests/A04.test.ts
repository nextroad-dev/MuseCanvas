/**
 * RA04 · 按设备旋转、并排试主题（行为测试）
 * 覆盖规格 A04：手机 390x844 旋转后宽高互换，另一桌面浅色窗及应用主题不变，保持隔离沙箱。
 */
import { describe, expect, test } from 'bun:test'
import {
  buildScopedThemeStyle,
  createPreviewPaneState,
  DEVICE_VIEWPORT_PRESETS,
  HTML_PREVIEW_SANDBOX,
  injectPreviewStyle,
  rotateViewport,
} from '@/features/artifact/html-preview'

describe('RA04 · HTML 设备尺寸、旋转、并排与独立主题（行为测试）', () => {
  test('HTML 预览沙箱严格保持 allow-scripts 且禁止 allow-same-origin', () => {
    expect(HTML_PREVIEW_SANDBOX).toBe('allow-scripts')
    expect(HTML_PREVIEW_SANDBOX).not.toContain('allow-same-origin')
    const injected = injectPreviewStyle(
      '<html><head><title>T</title></head><body>Hi</body></html>',
      '<style>body{color:red}</style>',
    )
    expect(injected).toContain('<style>body{color:red}</style></head>')
  })

  test('手机 390x844 旋转宽高互换且与桌面浅色并排窗格互不串扰', () => {
    expect(DEVICE_VIEWPORT_PRESETS.mobile.width).toBe(390)
    expect(DEVICE_VIEWPORT_PRESETS.mobile.height).toBe(844)

    const mobilePane = createPreviewPaneState('pane-mobile', 'mobile', 'dark')
    const desktopPane = createPreviewPaneState('pane-desktop', 'desktop', 'light')
    const rotated = rotateViewport(mobilePane)

    expect(rotated.width).toBe(844)
    expect(rotated.height).toBe(390)
    expect(rotated.rotated).toBe(true)
    expect(desktopPane.width).toBe(DEVICE_VIEWPORT_PRESETS.desktop.width)
    expect(desktopPane.height).toBe(DEVICE_VIEWPORT_PRESETS.desktop.height)
    expect(desktopPane.rotated).toBe(false)
    expect(desktopPane.theme).toBe('light')
  })

  test('窗格级明暗主题注入互不干扰且支持无 head 标签的 HTML 片段与多次旋转往返', () => {
    const darkStyle = buildScopedThemeStyle('dark')
    const lightStyle = buildScopedThemeStyle('light')
    expect(darkStyle).toContain('color-scheme')
    expect(darkStyle).not.toBe(lightStyle)

    const darkHtml = injectPreviewStyle('<div>无 head 片段</div>', darkStyle)
    const lightHtml = injectPreviewStyle('<div>无 head 片段</div>', lightStyle)
    expect(darkHtml).toContain(darkStyle)
    expect(lightHtml).toContain(lightStyle)
    expect(darkHtml).not.toBe(lightHtml)

    const tablet = createPreviewPaneState('pane-tablet', 'tablet', 'light')
    const once = rotateViewport(tablet)
    const twice = rotateViewport(once)
    expect(twice.width).toBe(tablet.width)
    expect(twice.height).toBe(tablet.height)
    expect(twice.rotated).toBe(false)
  })
})
