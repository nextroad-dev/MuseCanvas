/**
 * RA02 · 为版本命名、标里程碑并读差异摘要（行为测试）
 * 覆盖规格 A02：命名 v2 并标星、改两段后摘要列变更、撤星不改源码哈希、不存在版本报错。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA02 · 版本命名、里程碑与差异摘要（行为测试）', () => {
  test('命名版本、标星、撤星保持 sha256 不变，并在更新两段内容后返回结构化差异', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A02 版本元数据')
    const v1 = await api.artifactCreate(
      conv.id,
      'markdown',
      '策划书',
      '# 策划书\n\n第一段：原始背景。\n\n第二段：原始排期。',
    )
    const v2 = await api.artifactUpdate(
      v1.id,
      v1.versionId,
      '# 策划书\n\n第一段：更新后的背景。\n\n第二段：更新后的排期。',
      '策划书',
      '调整背景与排期',
    )
    const originalSha = v2.sha256

    const starred = await api.artifactSetVersionMeta(conv.id, v1.id, v2.versionId, '定稿候选', false, true)
    expect(starred.label).toBe('定稿候选')
    expect(starred.milestone).toBe(true)
    expect(starred.sha256).toBe(originalSha)

    const unstarred = await api.artifactSetVersionMeta(conv.id, v1.id, v2.versionId, null, false, false)
    expect(unstarred.milestone).toBe(false)
    expect(unstarred.label).toBe('定稿候选')
    expect(unstarred.sha256).toBe(originalSha)

    const cleared = await api.artifactSetVersionMeta(conv.id, v1.id, v2.versionId, null, true, null)
    expect(cleared.label).toBeNull()

    const diff = await api.artifactDiff(conv.id, v1.id, v1.versionId, v2.versionId)
    expect(diff.fromVersionId).toBe(v1.versionId)
    expect(diff.toVersionId).toBe(v2.versionId)
    expect(diff.lines.some((l) => l.kind === 'added' || l.kind === 'removed')).toBe(true)
  })

  test('对不存在的版本设置元数据必须显式报错', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A02 错误路径')
    const doc = await api.artifactCreate(conv.id, 'markdown', '草稿', 'hello')
    await expect(
      api.artifactSetVersionMeta(conv.id, doc.id, 'non-existent-ver', '标签', false, true),
    ).rejects.toThrow()
  })
})
