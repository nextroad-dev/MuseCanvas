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
    expect(api).toContain('artifactPreviewRegister = (html: string, allowNetwork = false)')
    expect(api).toContain("invoke<ArtifactPreviewRegistration>('artifact_preview_register'")
    expect(api).toContain('allowNetwork ? { allowNetwork } : {}')
    expect(api).toContain("invoke<void>('artifact_preview_release', { id })")
    expect(mockApi).toContain('artifactPreviewRegister')
    expect(mockApi).toContain('artifactPreviewRelease')
  })
})

describe('HTML preview notices and source entries', () => {
  it('drops the permanent filtering notices while keeping recovery/diagnostic source entries scoped', () => {
    expect(renderer).not.toContain('部分脚本或外部资源已隐藏')
    expect(svgPreview).not.toContain('部分不支持元素或外部引用已隐藏')
    // FR-02 / FR-05 allow "查看源码" only inside recovery / missing-dimension alerts, never as a permanent filtering notice.
    expect(renderer).toContain('onViewSource')
    expect(svgPreview).toContain('viewport.showDimensionError')
  })

  it('stops sanitizing HTML previews but keeps SVG sanitizing', () => {
    expect(renderer).not.toContain('sanitizeArtifact')
    expect(composition).not.toContain('sanitizeArtifact')
    expect(svgPreview).toContain("sanitizeArtifact(content, 'svg')")
    expect(svgPreview).toContain('sandbox=""')
  })

  it('renders HTML artifacts through the preview channel in both renderers', () => {
    expect(renderer).toContain('useHtmlPreview(html, allowNetwork)')
    expect(htmlPreview).toContain('allowNetwork = false')
    expect(htmlPreview).toContain("connect-src 'none'")
    expect(renderer).toContain('撤回联网授权')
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

/*
 * Manual desktop verification script (T09, Windows & macOS via `bun run app:dev`):
 * - A21 (HTML isolation before & after retry):
 *   Load `A21_ISOLATION_PROBE_HTML` from `tests/fixtures/preview-recovery-samples.ts`.
 *   Confirm origin uses platform custom protocol (not main window origin), `sandbox="allow-scripts"`
 *   without `allow-same-origin`/`allow-top-navigation`/`allow-popups`/`allow-forms`/`allow-downloads`,
 *   and probe reports `parentDom: "blocked"`, `localStorage: "blocked"`, `tauriIpc: "blocked"`,
 *   `parentTauriIpc: "blocked"` both before and after clicking "重新预览" -> confirm.
 * - A22 (SVG static sanitization before & after retry):
 *   Load `A22_DANGEROUS_SVG_SAMPLE` from `tests/fixtures/preview-recovery-samples.ts`.
 *   Confirm `sandbox=""`, static CSP, no script execution (`window.__svgPwned` never set),
 *   no request sent to `https://blocked.invalid/pixel.png` before or after retry.
 * - A23 (Rapid v2/v3 version switch × 10 per OS):
 *   Use `A23_RAPID_SWITCH_SCRIPT` (`v2Html` / `v3Html`), delay v2 registration/read response,
 *   switch v2 → v3 ten consecutive times on Windows and macOS separately.
 *   Record platform, panel dimensions, event order, stale overwrites (must be 0),
 *   newly created versions (must be 0), and unsent chat draft preservation.
 */
describe('preview isolation regressions (A21–A23 static guards & fixture readiness)', () => {
  const sanitizeSource = src('src', 'features', 'artifact', 'sanitize.ts')
  const samples = src('tests', 'fixtures', 'preview-recovery-samples.ts')

  it('forbids unsafe sandbox tokens in HTML_PREVIEW_SANDBOX', () => {
    const match = /export const HTML_PREVIEW_SANDBOX = '([^']+)'/.exec(htmlPreview)
    expect(match).not.toBeNull()
    const tokens = new Set((match?.[1] ?? '').split(/\s+/).filter(Boolean))
    expect(tokens.has('allow-scripts')).toBe(true)
    for (const forbidden of [
      'allow-same-origin',
      'allow-top-navigation',
      'allow-top-navigation-by-user-activation',
      'allow-popups',
      'allow-forms',
      'allow-downloads',
    ]) {
      expect(tokens.has(forbidden)).toBe(false)
    }
  })

  it('keeps main-window CSP strict and preview protocol responses hardened (A21)', () => {
    const conf = JSON.parse(tauriConf) as { app?: { security?: { csp?: string } } }
    const csp = conf.app?.security?.csp ?? ''
    expect(csp).toContain("default-src 'self'")
    expect(csp).toContain("frame-src 'self' data: blob: musecanvas-artifact: http://musecanvas-artifact.localhost")
    expect(csp).not.toContain('script-src')
    expect(csp).not.toContain("'unsafe-eval'")
    expect(rustPreview).toContain('StatusCode::NOT_FOUND')
    expect(rustPreview).toContain('StatusCode::METHOD_NOT_ALLOWED')
    expect(rustPreview).toContain('StatusCode::INTERNAL_SERVER_ERROR')
    expect(rustPreview).toContain("script-src 'none'")
    expect(rustPreview).toContain('no-referrer')
    expect(rustPreview).toContain('no-store')
    expect(rustPreview).toContain('nosniff')
  })

  it('never reads cross-origin iframe DOM from renderer or html-preview helpers (A21)', () => {
    expect(codeOnly(renderer)).not.toContain('contentDocument')
    expect(codeOnly(renderer)).not.toContain('contentWindow.document')
    expect(codeOnly(htmlPreview)).not.toContain('contentDocument')
    expect(codeOnly(htmlPreview)).not.toContain('contentWindow')
    expect(renderer).toContain('referrerPolicy="no-referrer"')
  })

  it('keeps SVG static CSP and sandbox="" intact (A22)', () => {
    expect(sanitizeSource).toContain("default-src 'none'")
    expect(sanitizeSource).toContain("script-src 'none'")
    expect(sanitizeSource).toContain("connect-src 'none'")
    expect(sanitizeSource).toContain("frame-src 'none'")
    expect(sanitizeSource).toContain("base-uri 'none'")
    expect(sanitizeSource).toContain("form-action 'none'")
    expect(sanitizeSource).toContain("navigate-to 'none'")
    expect(svgPreview).toContain('sandbox=""')
    expect(svgPreview).toContain('referrerPolicy="no-referrer"')
  })

  it('provides local synthetic fixtures for A21, A22, and A23 without real external hosts or credentials', () => {
    expect(samples).toContain('A21_ISOLATION_PROBE_HTML')
    expect(samples).toContain('A22_DANGEROUS_SVG_SAMPLE')
    expect(samples).toContain('A23_RAPID_SWITCH_SCRIPT')
    expect(samples).toContain('iterations: 10')
    expect(samples).toContain('blocked.invalid')
  })
})
