/**
 * RE06 · 交付 PDF 和可编辑 PPTX（行为测试）
 * 覆盖规格 E06：PPTX 导出携带 pageSize/shapes/notesMode/fontMap 并返回校验哈希与字节数。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RE06 · 演示文稿 PDF 与可编辑 PPTX 导出交付（行为测试）', () => {
  test('导出可编辑 PPTX 返回有效字节数、sha256 与模式标识，且支持自定义版式/备注模式/字体映射', async () => {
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
})
