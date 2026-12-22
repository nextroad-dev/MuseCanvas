/**
 * RF02 · 查看依赖影响并按需更新（真实前端行为测试）
 * 覆盖：真实版本对解析与去重、影响面板展示去重下游与勾选项，以及环路时禁止自动更新。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { DependencyImpactPanel, resolveImpactVersionPair } from '@/features/projects/impact'

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

describe('RF02 · 作品依赖图、变更影响预览与按需更新（真实前端行为）', () => {
  test('版本对解析去重并按新到旧排序，优先以当前版本为 to 并选择真实不同的 from', () => {
    const pair = resolveImpactVersionPair(
      [
        { id: 'v1', versionNumber: 1 },
        { id: 'v3', versionNumber: 3 },
        { id: 'v2', versionNumber: 2 },
        { id: 'v2', versionNumber: 2 },
      ],
      'v2',
    )
    expect(pair.versions.map((v) => v.id)).toEqual(['v3', 'v2', 'v1'])
    expect(pair.toVersion).toBe('v2')
    expect(pair.fromVersion).toBe('v3')

    const fallbackCurrent = resolveImpactVersionPair(
      [
        { id: 'v1', versionNumber: 1 },
        { id: 'v2', versionNumber: 2 },
      ],
      'missing-version',
    )
    expect(fallbackCurrent.toVersion).toBe('v2')
    expect(fallbackCurrent.fromVersion).toBe('v1')
  })

  test('影响预览展示去重下游勾选项，循环依赖时显示告警并禁用更新按钮', () => {
    const normalHtml = renderToStaticMarkup(
      createElement(DependencyImpactPanel, {
        artifactId: 'art-a',
        preview: {
          fromVersion: 'v1',
          toVersion: 'v2',
          affectedIds: ['art-b', 'art-c', 'art-d'],
          cycleDetected: false,
        },
      }),
    )
    expect(normalHtml).toContain('上游版本 v1 → v2')
    expect(normalHtml).toContain('影响 3 项（已去重）')
    expect((normalHtml.match(/type="checkbox"/g) ?? []).length).toBe(3)
    expect(normalHtml).toContain('art-b')
    expect(normalHtml).toContain('art-c')
    expect(normalHtml).toContain('art-d')
    expect(buttonAttrs(normalHtml, '更新勾选项')).not.toContain('disabled=""')
    expect(normalHtml).not.toContain('检测到循环依赖')

    const cycleHtml = renderToStaticMarkup(
      createElement(DependencyImpactPanel, {
        artifactId: 'art-a',
        preview: {
          fromVersion: 'v1',
          toVersion: 'v2',
          affectedIds: ['art-b'],
          cycleDetected: true,
        },
      }),
    )
    expect(cycleHtml).toContain('检测到循环依赖，已禁止自动更新。')
    expect(buttonAttrs(cycleHtml, '更新勾选项')).toContain('disabled=""')

    const emptyHtml = renderToStaticMarkup(
      createElement(DependencyImpactPanel, {
        artifactId: 'art-a',
        preview: {
          fromVersion: 'v1',
          toVersion: 'v2',
          affectedIds: [],
          cycleDetected: false,
        },
      }),
    )
    expect(emptyHtml).toContain('当前没有受该版本变更影响的下游作品。')
    expect(buttonAttrs(emptyHtml, '更新勾选项')).toContain('disabled=""')
  })
})
