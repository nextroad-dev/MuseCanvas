/**
 * RA03 · 从历史分支并比较多个方案（行为测试）
 * 覆盖规格 A03：从 v2 派生两案与 v3 同看、切基准刷新差异、恢复另建版本且三案仍可读。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA03 · 历史版本分支与多方案比较（行为测试）', () => {
  test('从 v2 派生两个分支方案，与 v3 并排比较、切换基准刷新差异，并恢复为新版本保留全部历史', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A03 分支比较')
    const v1 = await api.artifactCreate(conv.id, 'markdown', '方案稿', 'v1 初始内容')
    const v2 = await api.artifactUpdate(v1.id, v1.versionId, 'v2 稳定基线', '方案稿')
    const v3 = await api.artifactUpdate(v1.id, v2.versionId, 'v3 主线迭代', '方案稿')

    const branchA = await api.artifactBranch(conv.id, v1.id, v2.versionId, '分支甲：简洁版', '方案甲')
    const branchB = await api.artifactBranch(conv.id, v1.id, v2.versionId, '分支乙：详尽版', '方案乙')
    expect(branchA.parentVersionId).toBe(v2.versionId)
    expect(branchB.parentVersionId).toBe(v2.versionId)
    expect(branchA.versionId).not.toBe(branchB.versionId)

    const hist = await api.artifactHistory(v1.id)
    const metaA = hist.find((h) => h.id === branchA.versionId)
    const metaB = hist.find((h) => h.id === branchB.versionId)
    expect(metaA?.branchId).toBeTruthy()
    expect(metaB?.branchId).toBeTruthy()
    expect(metaA?.branchId).not.toBe(metaB?.branchId)

    const cmpFromV2 = await api.artifactCompareMulti(conv.id, v1.id, v2.versionId, [
      v3.versionId,
      branchA.versionId,
      branchB.versionId,
    ])
    expect(cmpFromV2.baseVersionId).toBe(v2.versionId)
    expect(cmpFromV2.diffs.length).toBe(3)

    // 切换基准为 branchA 刷新差异
    const cmpFromBranchA = await api.artifactCompareMulti(conv.id, v1.id, branchA.versionId, [
      v3.versionId,
      branchB.versionId,
    ])
    expect(cmpFromBranchA.baseVersionId).toBe(branchA.versionId)
    expect(cmpFromBranchA.diffs.length).toBe(2)

    // 恢复 v2 创建新版本，不覆盖 branchA / branchB / v3
    const reverted = await api.artifactRevert(v1.id, v3.versionId, v2.versionId)
    expect(reverted.revertedFromVersionId).toBe(v2.versionId)
    const readA = await api.artifactRead(v1.id, branchA.versionId)
    const readB = await api.artifactRead(v1.id, branchB.versionId)
    const readV3 = await api.artifactRead(v1.id, v3.versionId)
    expect(readA.content).toContain('简洁版')
    expect(readB.content).toContain('详尽版')
    expect(readV3.content).toContain('v3 主线迭代')
  })
})
