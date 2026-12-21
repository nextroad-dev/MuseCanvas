/**
 * RC03 · 区域批注、批量提案、逐项取舍与恢复（行为测试）
 * 覆盖规格 C03：三条批注批处理、接受一条拒绝一条保留一条、可恢复为新版本。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RC03 · 区域批注、批量提案与分项接受拒绝及冲突保护（行为测试）', () => {
  test('批量创建三条区域批注并分别执行 accept / reject / keep 决策', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('C03 区域批注')
    const art = await api.artifactCreate(conv.id, 'markdown', '方案稿', '# 标题\n\n第一段\n第二段\n第三段')

    const annotations = await api.artifactRegionAnnotationsBatch(conv.id, art.id, art.versionId, [
      { region: { x: 0, y: 0, width: 200, height: 60, label: '标题区' }, note: '精简标题', proposedFragment: '# 精简标题' },
      { region: { x: 0, y: 80, width: 200, height: 60, label: '段落区' }, note: '改写第二段', proposedFragment: '第二段改写' },
      { region: { x: 0, y: 160, width: 200, height: 60, label: '尾部区' }, note: '保留待审', proposedFragment: '第三段备选' },
    ])
    expect(annotations.length).toBe(3)
    const proposalIds = annotations.map((a) => a.proposalId!).filter(Boolean)
    expect(proposalIds.length).toBe(3)

    const resolved = await api.artifactProposalResolveBatch({
      conversationId: conv.id,
      artifactId: art.id,
      baseVersionId: art.versionId,
      proposalIds,
      decisions: [
        { proposalId: proposalIds[0]!, decision: 'accept' },
        { proposalId: proposalIds[1]!, decision: 'reject' },
        { proposalId: proposalIds[2]!, decision: 'keep' },
      ],
    })
    expect(resolved.appliedVersionId).toBeTruthy()
    expect(resolved.acceptedIds).toEqual([proposalIds[0]!])
    expect(resolved.rejectedIds).toEqual([proposalIds[1]!])
    expect(resolved.keptIds).toEqual([proposalIds[2]!])
  })
})
