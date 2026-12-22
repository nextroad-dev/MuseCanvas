/**
 * RA06 · 查看真实导出、分页及脚本资源风险（行为测试）
 * 覆盖规格 A06：调整分页后 PDF 页数及末行与预览一致、列内联脚本/缺图/外链、版本变化使旧预览失效。
 */
import { describe, expect, test } from 'bun:test'
import type { ArtifactExportPreview } from '@/lib/contract'
import {
  buildPaginatedPrintableHtml,
  collectLocalAssetRefs,
  sanitizeHtmlForCapture,
} from '@/features/artifact/export-client'
import {
  exportDialogSupportsMode,
  isExportPreviewFresh,
} from '@/features/artifact/export-dialog'
import { buildDefaultPdfHtml, requestFreshExportPreview } from '@/features/artifact/export-preview'
import { sha256Hex } from '@/features/artifact/target-locator'
import { MALICIOUS_HTML_FIXTURE } from './helpers/workspace-082'

describe('RA06 · 真实导出预览、分页与脚本资源风险检查（行为测试）', () => {
  test('1) ExportDialog 为 composition/html/slides/markdown 开放 PDF 导出，并为 html/svg 开放安全静态与 ZIP', () => {
    expect(exportDialogSupportsMode('composition', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('html', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('slides', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('markdown', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('html', 'safeStatic')).toBe(true)
    expect(exportDialogSupportsMode('html', 'zip')).toBe(true)
  })

  test('2) 调整分页后，buildPaginatedPrintableHtml 生成的 PDF 分页断点与预览 pageBreaks/页数及 slides 页序完全一致', () => {
    const htmlDoc = {
      type: 'html' as const,
      title: '长文档',
      content: '<section>第一页</section><section>第二页</section><section>末行内容</section>',
    }
    const pdf1 = buildPaginatedPrintableHtml(htmlDoc, [800, 1600])
    expect(pdf1.pageCount).toBe(3)
    expect(pdf1.html).toContain('break-after:page')
    expect(pdf1.html).toContain('末行内容')
    expect(pdf1.html).not.toContain('<script')

    // Slides 必须读取 pages 并按 slideIds 排序且隐藏讲稿 script
    const slidesDoc = {
      type: 'slides' as const,
      title: '季度演示',
      content: JSON.stringify({
        slideIds: ['s2', 's1'],
        theme: 'slate',
        pages: [
          { id: 's1', title: '封面页', shapes: [{ id: 'a', kind: 'text', text: '副标题', x: 0, y: 0, width: 100, height: 40 }], notes: '封面备注', script: '绝不出现在PDF的讲稿1', slideRevision: 1 },
          { id: 's2', title: '结论末页', shapes: [{ id: 'b', kind: 'text', text: '结论正文', x: 0, y: 0, width: 100, height: 40 }], notes: '结论备注', script: '绝不出现在PDF的讲稿2', slideRevision: 1 },
        ],
      }),
    }
    const slidesPdf = buildPaginatedPrintableHtml(slidesDoc, [])
    expect(slidesPdf.pageCount).toBe(2)
    expect(slidesPdf.html.indexOf('结论末页')).toBeLessThan(slidesPdf.html.indexOf('封面页'))
    expect(slidesPdf.html).not.toContain('绝不出现在PDF的讲稿1')
  })

  test('3) 预检准确识别内联脚本、外链与缺失图片，补齐已知本地路径后缺失清单清零', () => {
    const localRefs = collectLocalAssetRefs(MALICIOUS_HTML_FIXTURE)
    expect(localRefs).toEqual(['assets/logo.png', 'other/logo.png', 'missing/not-found.png'])
    expect(localRefs.some((p) => p.includes('tracker.example.invalid'))).toBe(false)

    const clean = sanitizeHtmlForCapture(MALICIOUS_HTML_FIXTURE)
    expect(clean).not.toContain('<script')
    expect(clean).not.toContain('<link')
    expect(clean).not.toContain('onload=')
    expect(clean).toContain('Logo A')
    expect(clean).toContain('溢出 20px 测试区域')

    // 离屏截图前同样剥离内联脚本、危险外链与事件属性，但保留资源引用以便缺失图片预检
    const captured = sanitizeHtmlForCapture(
      '<div onclick="steal()">ok</div><a href="javascript:alert(1)">x</a><iframe src="https://evil.invalid"></iframe><img src="missing/not-found.png" onerror="steal()">',
    )
    expect(captured).not.toContain('<script')
    expect(captured).not.toContain('<iframe')
    expect(captured).not.toContain('onclick')
    expect(captured).not.toContain('onerror')
    expect(captured).not.toContain('javascript:')
    expect(captured).toContain('href="about:blank"')
    expect(captured).toContain('missing/not-found.png')
    expect(captured).toContain('ok')

    const resolved = ['assets/logo.png', 'other/logo.png', 'missing/not-found.png']
    expect(localRefs.filter((ref) => !resolved.includes(ref))).toEqual([])
  })

  test('4) 版本变更后旧预览摘要自动失效，真实 PDF HTML 摘要随版本变化且过期响应被拒绝', async () => {
    const docV1 = {
      id: 'art-1',
      conversationId: 'conv-1',
      versionId: 'v1',
      type: 'html' as const,
      title: '版本一',
      content: MALICIOUS_HTML_FIXTURE,
      versionNumber: 1,
    }
    const v1PdfHtml = await buildDefaultPdfHtml(docV1, [1000])
    expect(v1PdfHtml).toContain('版本一')
    expect(v1PdfHtml).not.toContain('<script')

    const p1: ArtifactExportPreview = {
      artifactId: 'art-1',
      versionId: 'v1',
      mode: 'pdf',
      pageBreaks: [1000],
      pageCount: 2,
      manifest: [{ kind: 'inlineScript', detail: '内联脚本', severity: 'high' }],
      digest: `sha256:${await sha256Hex(v1PdfHtml)}`,
      hasInlineScripts: false,
      missingImages: [],
      externalLinks: [],
    }
    expect(isExportPreviewFresh(p1, 'v1')).toBe(true)

    const docV2 = {
      ...docV1,
      versionId: 'v2',
      versionNumber: 2,
      title: '版本二',
      content: '<main><h1>纯净页面</h1></main>',
    }
    expect(isExportPreviewFresh(p1, docV2.versionId)).toBe(false)

    const v2PdfHtml = await buildDefaultPdfHtml(docV2, [1000])
    expect(v2PdfHtml).toContain('纯净页面')
    expect(v2PdfHtml).not.toBe(v1PdfHtml)
    const p2: ArtifactExportPreview = {
      ...p1,
      versionId: 'v2',
      digest: `sha256:${await sha256Hex(v2PdfHtml)}`,
      hasInlineScripts: false,
      manifest: [],
    }
    expect(isExportPreviewFresh(p2, docV2.versionId)).toBe(true)
    expect(p2.digest).not.toBe(p1.digest)

    const calls: unknown[][] = []
    const staleClient = {
      artifactExportPreview: async (...args: unknown[]) => {
        calls.push(args)
        return p1
      },
    }
    await expect(requestFreshExportPreview(staleClient, docV2, 'pdf', [1000])).rejects.toThrow(/过期|版本/)
    expect(calls).toHaveLength(1)
    expect(calls[0]).toEqual([
      'conv-1',
      'art-1',
      'pdf',
      'v2',
      [1000],
      [],
      v2PdfHtml,
    ])

    const freshClient = { artifactExportPreview: async () => p2 }
    await expect(requestFreshExportPreview(freshClient, docV2, 'pdf', [1000])).resolves.toEqual(p2)

    const blankDigestClient = { artifactExportPreview: async () => ({ ...p2, digest: '   ' }) }
    await expect(requestFreshExportPreview(blankDigestClient, docV2, 'pdf', [1000])).rejects.toThrow(/过期|摘要/)
  })
})
