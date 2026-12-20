import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

function src(...parts: string[]): string {
  return readFileSync(join(process.cwd(), ...parts), 'utf8')
}

/** Drops comment lines so guards only look at executable code. */
function codeOnly(source: string): string {
  return source
    .split(/\r?\n/)
    .filter((line) => !/^\s*(\/\/|\*|\/\*)/.test(line))
    .join('\n')
}

const renderer = src('src', 'features', 'artifact', 'artifact-renderer.tsx')
const composition = src('src', 'features', 'artifact', 'composition-renderer.tsx')
const svgPreview = src('src', 'features', 'artifact', 'svg-preview.tsx')
const htmlPreview = src('src', 'features', 'artifact', 'html-preview.ts')
const echarts = src('src', 'features', 'artifact', 'echarts-renderer.tsx')
const api = src('src', 'lib', 'api.ts')
const mockApi = src('src', 'lib', 'mock-api.ts')
const tauriConf = src('src-tauri', 'tauri.conf.json')
const rustPreview = src('src-tauri', 'src', 'artifact_preview.rs')

describe('HTML artifact preview channel', () => {
  it('serves previews from the app protocol with a script-only sandbox', () => {
    // The origin is platform specific, so the frontend must use the URL returned by the backend.
    expect(htmlPreview).toContain('registration.url')
    expect(codeOnly(htmlPreview)).not.toContain('musecanvas-artifact://')
    expect(htmlPreview).toContain("export const HTML_PREVIEW_SANDBOX = 'allow-scripts'")
    expect(codeOnly(htmlPreview)).not.toContain('allow-same-origin')
    expect(htmlPreview).toContain('artifactPreviewRegister')
    expect(htmlPreview).toContain('artifactPreviewRelease')
  })

  it('lets the main window embed the preview protocol and nothing else', () => {
    expect(tauriConf).toContain('frame-src')
    // macOS / Linux serve the scheme directly, Windows / Android use the wry workaround origin.
    expect(tauriConf).toContain('musecanvas-artifact:')
    expect(tauriConf).toContain('http://musecanvas-artifact.localhost')
    // The app itself keeps its strict policy: no inline scripts for the main window.
    expect(tauriConf).toContain("default-src 'self'")
    expect(tauriConf).not.toContain('script-src')
    expect(tauriConf).not.toContain("'unsafe-eval'")
  })

  it('keeps the preview registry in memory with a dedicated CSP', () => {
    expect(rustPreview).toContain('ARTIFACT_PREVIEW_SCHEME: &str = "musecanvas-artifact"')
    expect(rustPreview).toContain("script-src 'unsafe-inline' 'unsafe-eval' https:")
    expect(rustPreview).toContain("frame-src 'none'")
    expect(rustPreview).toContain('x-content-type-options')
    expect(rustPreview).toContain('no-store')
    expect(rustPreview).not.toContain('std::fs')
    expect(rustPreview).not.toContain('std::net')
  })

  it('builds the platform-specific preview URL in the backend', () => {
    expect(rustPreview).toContain('pub fn preview_url(id: &str) -> String')
    expect(rustPreview).toContain('http://{ARTIFACT_PREVIEW_SCHEME}.localhost/{id}')
    expect(rustPreview).toContain('{ARTIFACT_PREVIEW_SCHEME}://localhost/{id}')
  })

  it('exposes the register / release commands in both api layers', () => {
    expect(api).toContain(
      "invoke<ArtifactPreviewRegistration>('artifact_preview_register', { html })",
    )
    expect(api).toContain("invoke<void>('artifact_preview_release', { id })")
    expect(mockApi).toContain('artifactPreviewRegister')
    expect(mockApi).toContain('artifactPreviewRelease')
  })
})

describe('HTML preview notices and source entries', () => {
  it('drops the filtering notice and the small source entries', () => {
    expect(renderer).not.toContain('部分脚本或外部资源已隐藏')
    expect(renderer).not.toContain('查看源码')
    expect(svgPreview).not.toContain('查看源码')
    expect(svgPreview).not.toContain('部分不支持元素或外部引用已隐藏')
  })

  it('stops sanitizing HTML previews but keeps SVG sanitizing', () => {
    expect(renderer).not.toContain('sanitizeArtifact')
    expect(composition).not.toContain('sanitizeArtifact')
    expect(svgPreview).toContain("sanitizeArtifact(content, 'svg')")
    expect(svgPreview).toContain('sandbox=""')
  })

  it('renders HTML artifacts through the preview channel in both renderers', () => {
    expect(renderer).toContain('useHtmlPreview(html)')
    expect(renderer).toContain('sandbox={HTML_PREVIEW_SANDBOX}')
    expect(composition).toContain('useHtmlPreview(html)')
    expect(composition).toContain('injectPreviewStyle(node.content, css)')
  })
})

describe('element-level AI edit removal and unified export dropdown', () => {
  const panel = src('src', 'features', 'artifact', 'artifact-panel.tsx')

  it('removes inline "让 AI 修改" actions from normal preview elements while keeping invalid-spec repair', () => {
    expect(renderer).not.toContain('让 AI 修改')
    expect(renderer).not.toContain('按源码行选择')
    expect(renderer).not.toContain('LineSelectable')
    expect(renderer).toContain('让 AI 修复')
    expect(composition).not.toContain('让 AI 修改')
    expect(composition).not.toContain('SelectableNodeShell')
    expect(composition).not.toContain('onSelectNode')
    expect(composition).not.toContain('onSelectLines')
  })

  it('unifies all 6 artifact types behind a single export dropdown menu without browser blob bypass', () => {
    expect(panel).not.toContain('svgExportMenuOpen')
    expect(panel).not.toContain('triggerBlobDownload')
    expect(panel).toContain('exportMenuOpen')
    expect(panel).toContain('导出为 PDF (.pdf)')
    expect(panel).toContain('更多导出选项…')
  })
})
