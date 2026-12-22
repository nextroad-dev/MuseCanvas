/**
 * RA07 · 离线携带 ZIP（真实前端行为测试）
 * 覆盖规格 A07：离线 ZIP 导出入口与命名、本地资源路径去重、外链剥离及版本内容哈希区分。
 */
import { afterAll, describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { collectLocalAssetRefs, sanitizeHtmlForCapture } from '@/features/artifact/export-client'
import { sha256Hex } from '@/features/artifact/target-locator'
import type { ArtifactDocument } from '@/lib/contract'

const ReactDOM = require('react-dom') as { createPortal: (children: unknown) => unknown }
const originalCreatePortal = ReactDOM.createPortal
// SSR has no portal host; render dialog/menu children inline before importing the components.
ReactDOM.createPortal = (children: unknown) => children
afterAll(() => {
  ReactDOM.createPortal = originalCreatePortal
})

function makeHtmlArtifact(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-a07',
    conversationId: 'conv-a07',
    type: 'html',
    title: '离线宣传页',
    versionId: 'ver-a07-1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'user',
    messageId: null,
    language: null,
    content: '<html><body><img src="assets/logo.png"><h1>活动页</h1></body></html>',
    sha256: 'sha-a07',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    ...overrides,
  }
}

describe('RA07 · 离线便携 ZIP 导出（真实前端行为）', () => {
  test('离线 ZIP 导出入口仅对可打包类型开放，扩展名与建议文件名绑定当前版本', async () => {
    const {
      defaultExportModeForType,
      defaultExtForMode,
      exportDialogSupportsMode,
      suggestedExportFileName,
    } = await import('@/features/artifact/export-dialog')

    expect(exportDialogSupportsMode('html', 'zip')).toBe(true)
    expect(exportDialogSupportsMode('svg', 'zip')).toBe(true)
    expect(exportDialogSupportsMode('markdown', 'zip')).toBe(true)
    expect(exportDialogSupportsMode('composition', 'zip')).toBe(false)
    expect(exportDialogSupportsMode('slides', 'zip')).toBe(false)
    expect(exportDialogSupportsMode('chart', 'zip')).toBe(false)

    expect(defaultExportModeForType('html')).toBe('safeStatic')
    expect(defaultExtForMode('html', 'zip')).toBe('zip')
    expect(suggestedExportFileName(makeHtmlArtifact({ versionNumber: 2 }), 'zip')).toBe(
      '离线宣传页-v2.zip',
    )
  })

  test('导出弹窗展示离线便携 ZIP 选项与资源本地化说明，并保留安全静态副本推荐', async () => {
    const previousDocument = (globalThis as { document?: unknown }).document
    ;(globalThis as { document?: unknown }).document = {
      body: { nodeType: 1 },
      documentElement: { dataset: {}, nodeType: 1 },
    }
    try {
      const { ExportDialog } = await import('@/features/artifact/export-dialog')
      const html = renderToStaticMarkup(
        createElement(ExportDialog, {
          open: true,
          artifact: makeHtmlArtifact(),
          initialMode: null,
          draftDirty: false,
          exporting: false,
          error: null,
          lastResult: null,
          onSaveDraftFirst: async () => true,
          onSubmit: async () => {},
          onClose: () => {},
        }),
      )
      expect(html).toContain('导出作品 · 离线宣传页（v1）')
      expect(html).toContain('安全静态副本（推荐）')
      expect(html).toContain('离线便携 ZIP 包 (.zip)')
      expect(html).toContain('本地化静态资源、去外链并附带资源清单，断网解压可读。')
    } finally {
      ;(globalThis as { document?: unknown }).document = previousDocument
    }
  })

  test('本地资源清单路径去重并排除外链，清洗脚本与事件属性，不同版本内容哈希可区分', async () => {
    const page =
      '<html><body onclick="steal()">' +
      '<img src="assets/logo.png"><img src="assets/logo.png">' +
      '<img src="other/logo.png"><img src="https://tracker.invalid/p.png">' +
      '<img src="data:image/png;base64,AAAA"><a href="#top">top</a>' +
      '<script>alert(1)</script><iframe src="https://evil.invalid"></iframe></body></html>'

    const localRefs = collectLocalAssetRefs(page)
    expect(localRefs).toEqual(['assets/logo.png', 'other/logo.png'])
    expect(new Set(localRefs).size).toBe(localRefs.length)
    expect(localRefs).not.toContain('https://tracker.invalid/p.png')

    const clean = sanitizeHtmlForCapture(page)
    expect(clean).not.toContain('<script')
    expect(clean).not.toContain('<iframe')
    expect(clean).not.toContain('onclick')
    expect(clean).toContain('assets/logo.png')
    expect(clean).toContain('other/logo.png')

    const v1Html = '<html><body>v1</body></html>'
    const v2Html = '<html><body>v2</body></html>'
    const h1 = await sha256Hex(v1Html)
    const h1Again = await sha256Hex(v1Html)
    const h2 = await sha256Hex(v2Html)
    expect(h1).toMatch(/^[0-9a-f]{64}$/)
    expect(h1).toBe(h1Again)
    expect(h2).not.toBe(h1)
  })
})
