/**
 * RE05 · 排序演示缩略图、套主题、写备注讲稿、播放及单页重做（行为测试）
 * 覆盖规格 E05：重排两页、更新页面与主题、单页重做提升该页修订号。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RE05 · 演示文稿缩略图排序、主题备注讲稿、播放与单页重做（行为测试）', () => {
  test('支持演示文稿重排、更新单页备注与讲稿并切换主题，以及单页重做生成新版本', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('E05 演示文稿')
    const initialDeck = JSON.stringify({
      slideIds: ['s1', 's2'],
      theme: 'editorial',
      pages: [
        { id: 's1', title: '封面', shapes: [], notes: '开场备注', script: '大家好', slideRevision: 1 },
        { id: 's2', title: '数据', shapes: [], notes: '第二页备注', script: '看指标', slideRevision: 1 },
      ],
    })
    const art = await api.artifactCreate(conv.id, 'slides', '季度汇报', initialDeck)

    const reordered = await api.slidesReorder(conv.id, art.id, art.versionId, ['s2', 's1'])
    const reorderedSpec = JSON.parse(reordered.content) as { slideIds: string[] }
    expect(reorderedSpec.slideIds).toEqual(['s2', 's1'])

    const updated = await api.slidesUpdatePage(
      conv.id,
      art.id,
      reordered.versionId,
      {
        id: 's1',
        title: '封面（定稿）',
        shapes: [{ id: 'sh1', kind: 'text', text: '2026 Q4', x: 40, y: 80, width: 400, height: 60 }],
        notes: '强调增长趋势',
        script: '欢迎参加汇报',
        slideRevision: 2,
      },
      'slate',
    )
    const updatedSpec = JSON.parse(updated.content) as { theme: string; pages: Array<{ id: string; notes: string; script: string }> }
    expect(updatedSpec.theme).toBe('slate')
    expect(updatedSpec.pages[0]?.notes).toBe('强调增长趋势')
    expect(updatedSpec.pages[0]?.script).toBe('欢迎参加汇报')

    const redone = await api.slidesRedoSinglePage(conv.id, art.id, updated.versionId, 's2', '数据重绘页', '重做后备注')
    const redoneSpec = JSON.parse(redone.content) as { pages: Array<{ id: string; title: string; slideRevision: number }> }
    expect(redoneSpec.pages[0]?.title).toBe('数据重绘页')
    expect(redoneSpec.pages[0]?.slideRevision).toBe(2)
  })
})
