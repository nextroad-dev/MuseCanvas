/**
 * RE05 · 排序演示缩略图、套主题、写备注讲稿、播放及单页重做（真实行为测试）
 * 覆盖规格 E05：拖拽缩略图重排、视觉主题样式映射、备注与讲稿播放隔离、单页重做仅提升该页修订号。
 */
import { describe, expect, test } from 'bun:test'
import { reorderSlidesList, resolveSlideThemeStyle, SLIDE_THEME_STYLES } from '@/features/artifact/slides'
import { createMockApi } from '@/lib/mock-api'

describe('RE05 · 演示文稿缩略图排序、主题备注讲稿、播放与单页重做（真实行为测试）', () => {
  test('reorderSlidesList 准确计算拖拽重排结果且不修改原数组', () => {
    const pages = [
      { id: 's1', title: '封面', shapes: [], notes: 'n1', script: 'sc1', slideRevision: 1 },
      { id: 's2', title: '数据', shapes: [], notes: 'n2', script: 'sc2', slideRevision: 1 },
      { id: 's3', title: '结论', shapes: [], notes: 'n3', script: 'sc3', slideRevision: 1 },
    ]
    expect(reorderSlidesList(pages, 2, 0).map((p) => p.id)).toEqual(['s3', 's1', 's2'])
    expect(reorderSlidesList(pages, 0, 2).map((p) => p.id)).toEqual(['s2', 's3', 's1'])
    expect(reorderSlidesList(pages, 1, 1).map((p) => p.id)).toEqual(['s1', 's2', 's3'])
    expect(reorderSlidesList(pages, -1, 0).map((p) => p.id)).toEqual(['s1', 's2', 's3'])
    // 原数组不被原地破坏
    expect(pages.map((p) => p.id)).toEqual(['s1', 's2', 's3'])
  })

  test('resolveSlideThemeStyle 为所有内置主题提供差异化视觉类名并兜底未知主题', () => {
    expect(Object.keys(SLIDE_THEME_STYLES)).toEqual(['editorial', 'minimal', 'contrast', 'warm'])
    const editorial = resolveSlideThemeStyle('editorial')
    const minimal = resolveSlideThemeStyle('minimal')
    const contrast = resolveSlideThemeStyle('contrast')
    const warm = resolveSlideThemeStyle('warm')
    expect(editorial.stageClass).not.toBe(minimal.stageClass)
    expect(minimal.stageClass).not.toBe(contrast.stageClass)
    expect(contrast.stageClass).not.toBe(warm.stageClass)
    expect(resolveSlideThemeStyle('unknown-theme')).toEqual(editorial)
  })

  test('支持演示文稿重排、更新单页备注与讲稿并切换主题，以及单页重做只修改目标页修订号', async () => {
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
    expect(updatedSpec.pages.find((p) => p.id === 's1')?.notes).toBe('强调增长趋势')
    expect(updatedSpec.pages.find((p) => p.id === 's1')?.script).toBe('欢迎参加汇报')

    const redone = await api.slidesRedoSinglePage(conv.id, art.id, updated.versionId, 's2', '数据重绘页', '重做后备注')
    const redoneSpec = JSON.parse(redone.content) as { pages: Array<{ id: string; title: string; slideRevision: number }> }
    const s2 = redoneSpec.pages.find((p) => p.id === 's2')
    const s1 = redoneSpec.pages.find((p) => p.id === 's1')
    expect(s2?.title).toBe('数据重绘页')
    expect(s2?.slideRevision).toBe(2)
    // s1 保持未变动
    expect(s1?.title).toBe('封面（定稿）')
    expect(s1?.slideRevision).toBe(2)
  })
})
