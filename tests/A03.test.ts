/**
 * RA03 · 从历史分支并比较多个方案（行为测试）
 * 覆盖规格 A03：从 v2 派生两案与 v3 同看、切基准刷新差异、恢复另建版本且三案仍可读。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA03 · 历史版本分支与多方案比较（行为测试）', () => {
  test('从历史版本 v2 派生两个独立分支方案，均记录 parentVersionId 与互异 branchId', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A03 分支创建')
    const v1 = await api.artifactCreate(conv.id, 'markdown', '方案稿', 'v1 初始内容')
    const v2 = await api.artifactUpdate(v1.id, v1.versionId, 'v2 稳定基线', '方案稿')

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
  })

  test('多方案并排比较支持以 v2 或任意分支作为基准并实时刷新差异列表', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A03 多案比较')
    const v1 = await api.artifactCreate(conv.id, 'markdown', '方案稿', 'v1')
    const v2 = await api.artifactUpdate(v1.id, v1.versionId, 'v2 基线', '方案稿')
    const v3 = await api.artifactUpdate(v1.id, v2.versionId, 'v3 主线', '方案稿')
    const branchA = await api.artifactBranch(conv.id, v1.id, v2.versionId, '分支甲内容', '方案甲')
    const branchB = await api.artifactBranch(conv.id, v1.id, v2.versionId, '分支乙内容', '方案乙')

    const cmpFromV2 = await api.artifactCompareMulti(conv.id, v1.id, v2.versionId, [
      v3.versionId,
      branchA.versionId,
      branchB.versionId,
    ])
    expect(cmpFromV2.baseVersionId).toBe(v2.versionId)
    expect(cmpFromV2.diffs.length).toBe(3)

    const cmpFromBranchA = await api.artifactCompareMulti(conv.id, v1.id, branchA.versionId, [
      v3.versionId,
      branchB.versionId,
    ])
    expect(cmpFromBranchA.baseVersionId).toBe(branchA.versionId)
    expect(cmpFromBranchA.diffs.length).toBe(2)
  })

  test('恢复历史版本会追加新版本而不覆盖或损坏已有的主线与分支源码', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A03 恢复保留历史')
    const v1 = await api.artifactCreate(conv.id, 'markdown', '方案稿', 'v1 初始')
    const v2 = await api.artifactUpdate(v1.id, v1.versionId, 'v2 稳定基线', '方案稿')
    const v3 = await api.artifactUpdate(v1.id, v2.versionId, 'v3 主线迭代', '方案稿')
    const branchA = await api.artifactBranch(conv.id, v1.id, v2.versionId, '分支甲：简洁版', '方案甲')
    const branchB = await api.artifactBranch(conv.id, v1.id, v2.versionId, '分支乙：详尽版', '方案乙')

    const reverted = await api.artifactRevert(v1.id, v3.versionId, v2.versionId)
    expect(reverted.revertedFromVersionId).toBe(v2.versionId)
    expect((await api.artifactRead(v1.id, branchA.versionId)).content).toContain('简洁版')
    expect((await api.artifactRead(v1.id, branchB.versionId)).content).toContain('详尽版')
    expect((await api.artifactRead(v1.id, v3.versionId)).content).toContain('v3 主线迭代')
  })
})
