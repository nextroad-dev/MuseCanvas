/**
 * RB04 · 按项目管理品牌规范与资源库（行为测试）
 * 覆盖规格 B04：两项目品牌互不串用、应用品牌前预览差异、缺字体提示替代。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB04 · 项目品牌规范与隔离资源库（行为测试）', () => {
  test('两项目品牌色板/字体/资产隔离保存，并预览品牌应用差异与缺失字体替代提示', async () => {
    const api = createMockApi()
    const p1 = await api.projectCreate('品牌甲')
    const p2 = await api.projectCreate('品牌乙')

    await api.projectBrandSave(
      p1.id,
      { primary: '#1E3A8A', accent: '#F59E0B' },
      ['MissingCustomBrandFont', 'Inter'],
      ['asset-logo-a'],
    )
    await api.projectBrandSave(
      p2.id,
      { primary: '#065F46' },
      ['Noto Sans SC'],
      ['asset-logo-b'],
    )

    const got1 = await api.projectBrandGet(p1.id)
    const got2 = await api.projectBrandGet(p2.id)
    expect(got1.palette.primary).toBe('#1E3A8A')
    expect(got1.assetIds).toEqual(['asset-logo-a'])
    expect(got2.palette.primary).toBe('#065F46')
    expect(got2.assetIds).toEqual(['asset-logo-b'])

    const diff = await api.projectBrandPreviewDiff(
      p1.id,
      { primary: '#1E3A8A', accent: '#F59E0B' },
      ['MissingCustomBrandFont', 'Google Sans'],
      ['asset-logo-a'],
    )
    expect(diff.projectId).toBe(p1.id)
    expect(diff.fontFallbacks.some((f) => f.includes('MissingCustomBrandFont'))).toBe(true)
    expect(diff.changes.length).toBeGreaterThan(0)
  })
})
