/**
 * RA04 · 按设备旋转、并排试主题
 * 覆盖规格 A04：手机 390x844 旋转后宽高互换，另一桌面浅色窗及应用主题不变，保持隔离沙箱。
 */
import { describe, expect, test } from 'bun:test'
import * as htmlPreview from '@/features/artifact/html-preview'
import { contractDeclaresField, readWorkspaceText, rustContractDeclares } from './helpers/workspace-082'

describe('RA04 · HTML 设备尺寸、旋转、并排与独立主题', () => {
  test('[GREEN regression] HTML 预览沙箱严格保持 allow-scripts 且禁止 allow-same-origin', () => {
    expect(htmlPreview.HTML_PREVIEW_SANDBOX).toBe('allow-scripts')
    expect(htmlPreview.HTML_PREVIEW_SANDBOX).not.toContain('allow-same-origin')
    const injected = htmlPreview.injectPreviewStyle(
      '<html><head><title>T</title></head><body>Hi</body></html>',
      '<style>body{color:red}</style>',
    )
    expect(injected).toContain('<style>body{color:red}</style></head>')
  })

  test('[RED gap] html-preview.ts 须提供设备预设 (390x844)、旋转宽高互换、并排 paneId 与独立主题状态', () => {
    const mod = htmlPreview as Record<string, unknown>
    expect(typeof mod.DEVICE_VIEWPORT_PRESETS).toBe('object')
    expect(typeof mod.rotateViewport).toBe('function')
    expect(typeof mod.createPreviewPaneState).toBe('function')
    expect(typeof mod.buildScopedThemeStyle).toBe('function')

    if (typeof mod.rotateViewport === 'function') {
      const rotate = mod.rotateViewport as (v: { width: number; height: number; rotated?: boolean }) => {
        width: number
        height: number
        rotated: boolean
      }
      const landscape = rotate({ width: 390, height: 844, rotated: false })
      expect(landscape.width).toBe(844)
      expect(landscape.height).toBe(390)
      expect(landscape.rotated).toBe(true)
    }
  })

  test('[RED gap] 前后端预览注册契约须承载 paneId / width / height / theme 且不污染全局应用主题', () => {
    expect(contractDeclaresField('ArtifactPreviewViewport', 'paneId')).toBe(true)
    expect(contractDeclaresField('ArtifactPreviewViewport', 'width')).toBe(true)
    expect(contractDeclaresField('ArtifactPreviewViewport', 'height')).toBe(true)
    expect(contractDeclaresField('ArtifactPreviewViewport', 'theme')).toBe(true)
    expect(rustContractDeclares('ArtifactPreviewViewport', 'pane_id')).toBe(true)
    const rendererSrc = readWorkspaceText('src', 'features', 'artifact', 'artifact-renderer.tsx')
    expect(rendererSrc).toContain('paneId')
  })
})
