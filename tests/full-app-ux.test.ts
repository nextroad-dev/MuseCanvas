import { describe, expect, it } from 'bun:test'
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join } from 'node:path'

function collectTsxFiles(dir: string): string[] {
  const out: string[] = []
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry)
    const st = statSync(full)
    if (st.isDirectory()) {
      out.push(...collectTsxFiles(full))
    } else if (entry.endsWith('.tsx')) {
      out.push(full)
    }
  }
  return out
}

describe('full-app UX simplification invariants', () => {
  it('keeps user-facing feature TSX free of banned developer jargon', () => {
    const banned =
      /SQLite|SHA-256|FTS5|trigram|PKCE|Keychain|Credential Manager|rmcp|2025-11-25|空 sandbox|严格 CSP|稳定节点|可见不等于可发送|指令合成顺序|显式复制|生成独立 ID|允许同名，以 ID 区分|1\.5 秒|本机搜索|注入上下文|项目空间/
    const violations: string[] = []
    const root = join(process.cwd(), 'src', 'features')

    for (const file of collectTsxFiles(root)) {
      const lines = readFileSync(file, 'utf8').split(/\r?\n/)
      lines.forEach((line, idx) => {
        if (/^\s*(\/\/|\*|\/\*)/.test(line)) return
        if (banned.test(line)) {
          violations.push(`${file}:${idx + 1}: ${line.trim()}`)
        }
      })
    }

    expect(violations).toEqual([])
  })

  it('keeps SVG previews static and HTML previews in a script-only sandbox', () => {
    const renderer = readFileSync(join(process.cwd(), 'src', 'features', 'artifact', 'artifact-renderer.tsx'), 'utf8')
    const svgPreview = readFileSync(join(process.cwd(), 'src', 'features', 'artifact', 'svg-preview.tsx'), 'utf8')
    const htmlPreview = readFileSync(join(process.cwd(), 'src', 'features', 'artifact', 'html-preview.ts'), 'utf8')
    // HTML artifacts: scripts allowed, but never same-origin access.
    const htmlPreviewCode = htmlPreview
      .split(/\r?\n/)
      .filter((line) => !/^\s*(\/\/|\*|\/\*)/.test(line))
      .join('\n')
    expect(htmlPreview).toContain("export const HTML_PREVIEW_SANDBOX = 'allow-scripts'")
    expect(htmlPreviewCode).not.toContain('allow-same-origin')
    expect(renderer).toContain('sandbox={HTML_PREVIEW_SANDBOX}')
    expect(renderer).toContain('referrerPolicy="no-referrer"')
    expect(renderer).not.toContain('allow-same-origin')
    // SVG artifacts stay fully static.
    expect(svgPreview).toContain('sandbox=""')
    expect(svgPreview).toContain('referrerPolicy="no-referrer"')
  })

  it('preserves raw HTML/SVG acknowledgement gate and native save-path overwrite handling', () => {
    const exportDialog = readFileSync(join(process.cwd(), 'src', 'features', 'artifact', 'export-dialog.tsx'), 'utf8')
    expect(exportDialog).toContain('needsRawAck')
    expect(exportDialog).toContain('acknowledgeRawUntrusted')
    expect(exportDialog).toContain('overwriteConfirmed')
  })

  it('preserves IME composition guarding and empty-query browse in Search', () => {
    const searchView = readFileSync(join(process.cwd(), 'src', 'features', 'library', 'search-view.tsx'), 'utf8')
    expect(searchView).toContain('onCompositionStart')
    expect(searchView).toContain('onCompositionEnd')
    expect(searchView).toContain('搜索会话和作品')
    expect(searchView).toContain('重建索引')
  })

  it('preserves backup confirmation dialogs and clean settings-card layout without p tags', () => {
    const backup = readFileSync(join(process.cwd(), 'src', 'features', 'settings', 'backup-settings.tsx'), 'utf8')
    expect(backup).toContain('ConfirmDialog')
    expect(backup).toContain('settings-card')
    expect(backup).not.toMatch(/<p[\s>]/i)
  })
})
