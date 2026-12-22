/**
 * RE06 · 交付 PDF 和可编辑 PPTX（行为测试）
 * 覆盖规格 E06：Slides 默认导出可编辑 PPTX 入口与扩展名/文件名映射，PDF 导出按 slideIds 分页并隐藏讲稿。
 */
import { describe, expect, test } from 'bun:test'
import { buildPaginatedPrintableHtml } from '@/features/artifact/export-client'
import {
  defaultExportModeForType,
  defaultExtForMode,
  exportDialogSupportsMode,
  suggestedExportFileName,
} from '@/features/artifact/export-dialog'
import { buildDefaultPdfHtml } from '@/features/artifact/export-preview'

describe('RE06 · 演示文稿 PDF 与可编辑 PPTX 导出交付（行为测试）', () => {
  test('Slides 导出默认提供可编辑 PPTX 模式、扩展名与建议文件名，并保留 PDF 可选项', () => {
    expect(exportDialogSupportsMode('slides', 'pptx')).toBe(true)
    expect(exportDialogSupportsMode('slides', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('markdown', 'pptx')).toBe(false)
    expect(defaultExportModeForType('slides')).toBe('pptx')
    expect(defaultExtForMode('slides', 'pptx')).toBe('pptx')
    expect(defaultExtForMode('slides', 'pdf')).toBe('pdf')
    expect(
      suggestedExportFileName(
        { title: '交付演示', versionNumber: 2, type: 'slides', language: null },
        'pptx',
      ),
    ).toBe('交付演示-v2.pptx')
  })

  test('演示文稿 PDF 分页输出按 slideIds 顺序分页且不泄露讲者讲稿 script', () => {
    const deckJson = JSON.stringify({
      slideIds: ['s2', 's1'],
      theme: 'contrast',
      pages: [
        { id: 's1', title: '封面页', shapes: [], notes: '公开备注', script: '内部私密讲稿一', slideRevision: 1 },
        { id: 's2', title: '核心结论', shapes: [{ id: 'sh1', kind: 'text', text: '可编辑正文', x: 0, y: 0, width: 100, height: 20 }], notes: '结论备注', script: '内部私密讲稿二', slideRevision: 1 },
      ],
    })
    const built = buildPaginatedPrintableHtml(
      {
        title: '季度演示',
        type: 'slides',
        content: deckJson,
      },
      [1],
    )
    expect(built.pageCount).toBe(2)
    expect(built.html.indexOf('核心结论')).toBeLessThan(built.html.indexOf('封面页'))
    expect(built.html).toContain('可编辑正文')
    expect(built.html).not.toContain('内部私密讲稿一')
    expect(built.html).not.toContain('内部私密讲稿二')
    expect(built.html).not.toContain('公开备注')
  })

  test('演示文稿默认 PDF 打印 HTML 构建器复用同一分页规则并隐藏讲稿', async () => {
    const deckJson = JSON.stringify({
      slideIds: ['s2', 's1'],
      theme: 'editorial',
      pages: [
        { id: 's1', title: '开场', shapes: [], notes: '备注一', script: '秘密讲稿一', slideRevision: 1 },
        { id: 's2', title: '收尾', shapes: [{ id: 'sh1', kind: 'text', text: '下一步行动', x: 0, y: 0, width: 100, height: 20 }], notes: '备注二', script: '秘密讲稿二', slideRevision: 1 },
      ],
    })
    const html = await buildDefaultPdfHtml(
      { type: 'slides', title: '年度复盘', content: deckJson, versionNumber: 3 },
      [1],
    )
    expect(html).toContain('年度复盘')
    expect(html).toContain('下一步行动')
    expect(html.indexOf('收尾')).toBeLessThan(html.indexOf('开场'))
    expect(html).not.toContain('秘密讲稿一')
    expect(html).not.toContain('秘密讲稿二')
  })
})
