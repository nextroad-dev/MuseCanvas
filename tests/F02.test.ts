/**
 * RF02 · 查看依赖影响并按需更新（行为测试）
 * 覆盖规格 F02：菱形依赖去重、环路报错、预览后只更新勾选项、其余标过期并保留旧指针。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF02 · 作品依赖图、变更影响预览与按需更新（行为测试）', () => {
  test('菱形依赖去重报告受影响下游并拒绝引入环形依赖', async () => {
    const api = createMockApi()
    await api.artifactDependencyLink('art-a', 'art-b', 'v1')
    await api.artifactDependencyLink('art-a', 'art-c', 'v1')
    await api.artifactDependencyLink('art-b', 'art-d', 'v1')
    await api.artifactDependencyLink('art-c', 'art-d', 'v1')

    await expect(api.artifactDependencyLink('art-d', 'art-a', 'v1')).rejects.toThrow()

    const impact = await api.artifactDependencyImpact('art-a', 'v1', 'v2')
    expect(impact.cycleDetected).toBe(false)
    expect(new Set(impact.affectedIds)).toEqual(new Set(['art-b', 'art-c', 'art-d']))
    expect(impact.affectedIds.length).toBe(3)
  })

  test('按需更新仅推进勾选项，未勾选项标记过期并保留旧版本指针', async () => {
    const api = createMockApi()
    await api.artifactDependencyLink('art-a', 'art-b', 'v1')
    await api.artifactDependencyLink('art-a', 'art-c', 'v1')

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
