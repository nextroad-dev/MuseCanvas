/**
 * RE06 · 交付 PDF 和可编辑 PPTX（行为测试）
 * 覆盖规格 E06：PPTX 导出携带 pageSize/shapes/notesMode/fontMap 并返回校验哈希与字节数；Slides PDF 分页输出隐藏讲稿。
 */
import { describe, expect, test } from 'bun:test'
import { buildPaginatedPrintableHtml } from '@/features/artifact/export-client'
import { createMockApi } from '@/lib/mock-api'

describe('RE06 · 演示文稿 PDF 与可编辑 PPTX 导出交付（行为测试）', () => {
  test('导出可编辑 PPTX 返回有效字节数、sha256 与模式标识，支持自定义版式、备注模式与字体映射', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('E06 导出交付')
    const deck = await api.artifactCreate(
      conv.id,
      'slides',
      '交付演示',
      JSON.stringify({
        slideIds: ['s1'],
        theme: 'editorial',
        pages: [{ id: 's1', title: '总览', shapes: [], notes: '讲者备注', script: '讲稿', slideRevision: 1 }],
      }),
    )

    const res = await api.artifactExportPptx(
      conv.id,
      deck.id,
      'D:/exports/demo.pptx',
      {
        pageSize: '16:9',
        shapes: [{ id: 'sh1', kind: 'text', text: '可编辑标题', x: 40, y: 40, width: 600, height: 80 }],
        notesMode: 'speaker',
        fontMap: { Inter: 'Calibri' },
      },
      deck.versionId,
      true,
    )
    expect(res.mode).toBe('pptx')
    expect(res.bytesWritten).toBeGreaterThan(0)
    expect(res.sha256).toBeTruthy()
    expect(res.path).toContain('demo.pptx')
  })

  test('演示文稿 PDF 分页输出按 slideIds 顺序分页且不泄露讲者讲稿 script', () => {
    const deckJson = JSON.stringify({
      slideIds: ['s2', 's1'],
      theme: 'contrast',
      pages: [
        { id: 's1', title: '封面页', shapes: [], notes: '公开备注', script: '内部私密讲稿一', slideRevision: 1 },
        { id: 's2', title: '核心结论', shapes: [], notes: '结论备注', script: '内部私密讲稿二', slideRevision: 1 },
      ],
    })
    const built = buildPaginatedPrintableHtml({
      title: '季度演示',
      type: 'slides',
      content: deckJson,
      pageSize: 'a4',
      orientation: 'landscape',
      marginMm: 10,
      pageBreaks: [1],
    })
    expect(built.pageCount).toBe(2)
    expect(built.html.indexOf('核心结论')).toBeLessThan(built.html.indexOf('封面页'))
    expect(built.html).not.toContain('内部私密讲稿一')
    expect(built.html).not.toContain('内部私密讲稿二')
  })
})
