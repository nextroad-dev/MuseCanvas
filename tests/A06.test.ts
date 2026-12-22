/**
 * RA06 · 查看真实导出、分页及脚本资源风险（行为测试）
 * 覆盖规格 A06：调整分页后 PDF 页数及末行与预览一致、列内联脚本/缺图/外链、版本变化使旧预览失效。
 */
import { describe, expect, test } from 'bun:test'
import { buildPaginatedPrintableHtml } from '@/features/artifact/export-client'
import {
  exportDialogSupportsMode,
  isExportPreviewFresh,
} from '@/features/artifact/export-dialog'
import { createMockApi } from '@/lib/mock-api'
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

  test('3) 预检准确识别内联脚本、缺失图片与外链风险，补齐已知本地路径后缺失清单清零', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A06 导出预检')
    const v1 = await api.artifactCreate(conv.id, 'html', '风险页面', MALICIOUS_HTML_FIXTURE)

    const preview1 = await api.artifactExportPreview(conv.id, v1.id, 'safeStatic', v1.versionId, [1, 3], [])
    expect(preview1.versionId).toBe(v1.versionId)
    expect(preview1.hasInlineScripts).toBe(true)
    expect(preview1.externalLinks.some((u) => u.includes('tracker.example.invalid'))).toBe(true)
    expect(preview1.missingImages.some((p) => p.includes('missing/not-found.png'))).toBe(true)
    expect(preview1.manifest.some((i) => i.kind === 'inlineScript')).toBe(true)
    expect(preview1.manifest.some((i) => i.kind === 'externalLink')).toBe(true)
    expect(preview1.manifest.some((i) => i.kind === 'missingImage')).toBe(true)
    expect(preview1.pageBreaks).toEqual([1, 3])
    expect(isExportPreviewFresh(preview1, v1.versionId)).toBe(true)

    const previewResolved = await api.artifactExportPreview(
      conv.id,
      v1.id,
      'safeStatic',
      v1.versionId,
      [1, 3],
      ['missing/not-found.png', 'assets/logo.png', 'other/logo.png'],
    )
    expect(previewResolved.missingImages).toEqual([])
  })

  test('4) 版本变更后旧预览摘要自动失效（isExportPreviewFresh === false），新预览生成新 digest', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A06 版本失效')
    const v1 = await api.artifactCreate(conv.id, 'html', '版本一', MALICIOUS_HTML_FIXTURE)
    const p1 = await api.artifactExportPreview(conv.id, v1.id, 'pdf', v1.versionId, [1000], [], '<html><body>v1 print</body></html>')
    await expect(
      api.artifactExportPreview(conv.id, v1.id, 'pdf', v1.versionId, [1000], [], null),
    ).rejects.toThrow()

    const v2 = await api.artifactUpdate(v1.id, v1.versionId, '<main><h1>纯净页面</h1></main>', '纯净页面')
    expect(isExportPreviewFresh(p1, v2.versionId)).toBe(false)

    const p2 = await api.artifactExportPreview(conv.id, v1.id, 'pdf', v2.versionId, [1000], [], '<html><body>v2 print</body></html>')
    expect(isExportPreviewFresh(p2, v2.versionId)).toBe(true)
    expect(p2.digest).not.toBe(p1.digest)
    expect(p2.hasInlineScripts).toBe(false)
    const p2Tampered = await api.artifactExportPreview(conv.id, v1.id, 'pdf', v2.versionId, [1000], [], '<html><body>tampered</body></html>')
    expect(p2Tampered.digest).not.toBe(p2.digest)
  })
})
