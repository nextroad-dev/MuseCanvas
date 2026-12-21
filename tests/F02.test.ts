/**
 * RF02 · 查看依赖影响并按需更新（行为测试）
 * 覆盖规格 F02：菱形依赖去重、环路报错、预览后只更新勾选项、其余标过期并保留旧指针。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF02 · 作品依赖图、变更影响预览与按需更新（行为测试）', () => {
  test('菱形依赖去重报告受影响作品、拒绝环形依赖，并仅更新勾选项同时保留未勾选项旧指针', async () => {
    const api = createMockApi()
    // 构建菱形依赖：A -> B, A -> C, B -> D, C -> D
    await api.artifactDependencyLink('art-a', 'art-b', 'v1')
    await api.artifactDependencyLink('art-a', 'art-c', 'v1')
    await api.artifactDependencyLink('art-b', 'art-d', 'v1')
    await api.artifactDependencyLink('art-c', 'art-d', 'v1')

    // 环路 D -> A 必须报错拒绝
    await expect(api.artifactDependencyLink('art-d', 'art-a', 'v1')).rejects.toThrow()

    // 影响分析对 D 去重，仅列出 [B, C, D]
    const impact = await api.artifactDependencyImpact('art-a', 'v1', 'v2')
    expect(impact.cycleDetected).toBe(false)
    expect(new Set(impact.affectedIds)).toEqual(new Set(['art-b', 'art-c', 'art-d']))
    expect(impact.affectedIds.length).toBe(3)

    // 按需更新：仅勾选 art-b，art-c 标为过期并保留旧指针
    const res = await api.artifactDependencyUpdateSelected({
      artifactId: 'art-a',
      fromVersion: 'v1',
      toVersion: 'v2',
      updateSet: ['art-b'],
    })
    expect(res.updatedIds).toEqual(['art-b'])
    expect(res.staleIds).toEqual(['art-c'])
    expect(res.preservedOldPointers).toEqual(['art-c'])
  })
})
