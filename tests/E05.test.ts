/**
 * RE05 · 排序演示缩略图、套主题、写备注讲稿、播放及单页重做（真实行为测试）
 * 覆盖规格 E05：拖拽缩略图重排、视觉主题样式映射、备注与讲稿渲染隔离、单页重做入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  reorderSlidesList,
  resolveSlideThemeStyle,
  SLIDE_THEME_STYLES,
  SlidesArtifactView,
} from '@/features/artifact/slides'
import type { ArtifactDocument } from '@/lib/contract'

function makeSlidesArtifact(content: string, overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-slides-1',
    conversationId: 'conv-1',
    messageId: null,
    type: 'slides',
    title: '季度汇报',
    language: null,
    content,
    versionId: 'v1',
    versionNumber: 1,
    versionCount: 1,
    source: 'user',
    sha256: 'sha',
    changeSummary: null,
    parentVersionId: null,
    revertedFromVersionId: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  } as ArtifactDocument
}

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
    expect(resolveSlideThemeStyle(null)).toEqual(editorial)
  })

  test('SlidesArtifactView 渲染主题选择、缩略图排序、当前页形状、备注讲稿与单页重做入口', () => {
    const deck = JSON.stringify({
      slideIds: ['s1', 's2'],
      theme: 'contrast',
      pages: [
        {
          id: 's1',
          title: '封面',
          shapes: [{ id: 'sh1', kind: 'text', text: '2026 Q4 汇报', x: 40, y: 80, width: 400, height: 60 }],
          notes: '开场备注',
          script: '内部讲稿第一段',
          slideRevision: 2,
        },
        {
          id: 's2',
          title: '数据',
          shapes: [{ id: 'sh2', kind: 'text', text: '收入同比增长 18%', x: 40, y: 80, width: 400, height: 60 }],
          notes: '第二页备注',
          script: '内部讲稿第二段',
          slideRevision: 1,
        },
      ],
    })
    const html = renderToStaticMarkup(
      createElement(SlidesArtifactView, { artifact: makeSlidesArtifact(deck) }),
    )
    expect(html).toContain('data-slides-theme="contrast"')
    expect(html).toContain('data-slides-presenting="false"')
    expect(html).toContain('季度汇报 · 共 2 页 · 主题 contrast')
    expect(html).toContain('1. 封面')
    expect(html).toContain('2. 数据')
    expect(html).toContain('2026 Q4 汇报')
    expect(html).toContain('开场备注')
    expect(html).toContain('内部讲稿第一段')
    expect(html).toContain('重做当前页')
    expect(html).toContain('全屏播放')
    expect(html).toContain('上移第 1 页')
    expect(html).toContain('下移第 1 页')
    expect(html).toContain('杂志主题 (editorial)')
    expect(html).toContain('高对比主题 (contrast)')
    // 未选中的第二页只出现在缩略图列表，不把第二页备注混入当前页编辑区
    expect(html).not.toContain('第二页备注')
  })

  test('损坏或空的演示文稿内容回退到编辑主题与空态提示而不崩溃', () => {
    const brokenHtml = renderToStaticMarkup(
      createElement(SlidesArtifactView, { artifact: makeSlidesArtifact('{not valid json') }),
    )
    expect(brokenHtml).toContain('data-slides-theme="editorial"')
    expect(brokenHtml).toContain('暂无幻灯片页面')
    expect(brokenHtml).not.toContain('重做当前页')
  })
})
