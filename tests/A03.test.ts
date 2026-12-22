/**
 * RA03 · 从历史分支并比较多个方案（行为测试）
 * 覆盖规格 A03：从 v2/任意分支派生多案同看、切基准刷新差异作用域并丢弃旧基准结果。
 */
import { describe, expect, test } from 'bun:test'
import type { ArtifactMultiCompareResult } from '@/lib/contract'
import {
  buildMultiCompareScope,
  isMultiCompareCurrent,
  multiCompareScopeKey,
} from '@/features/artifact/version-compare-helpers'

const versions = [
  { id: 'v2' },
  { id: 'v3' },
  { id: 'branch-a' },
  { id: 'branch-b' },
  { id: 'branch-b' },
]

function makeMultiResult(
  baseVersionId: string,
  compareIds: string[],
  artifactId = 'art-1',
): ArtifactMultiCompareResult {
  return { artifactId, baseVersionId, compareIds, diffs: [] }
}

describe('RA03 · 历史版本分支与多方案比较（行为测试）', () => {
  test('多方案作用域排除基准版本、按候选顺序去重并支持以 v2 或任意分支作为基准', () => {
    const fromV2 = buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: 'v2', versions })
    expect(fromV2).toEqual({
      artifactId: 'art-1',
      baseVersionId: 'v2',
      targets: ['v3', 'branch-a', 'branch-b'],
    })

    // 切换基准为任意分支后，候选列表同步刷新且仍排除基准自身
    const fromBranchA = buildMultiCompareScope({
      artifactId: 'art-1',
      baseVersionId: 'branch-a',
      versions,
    })
    expect(fromBranchA).toEqual({
      artifactId: 'art-1',
      baseVersionId: 'branch-a',
      targets: ['v2', 'v3', 'branch-b'],
    })

    // 上限限制与空候选/缺作品时不生成比较作用域
    expect(
      buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: 'v2', versions, limit: 2 })?.targets,
    ).toEqual(['v3', 'branch-a'])
    expect(buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: 'v2', versions: [{ id: 'v2' }] })).toBeNull()
    expect(buildMultiCompareScope({ artifactId: '   ', baseVersionId: 'v2', versions })).toBeNull()
    expect(buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: '', versions })).toBeNull()
  })

  test('基准版本切换或候选集合变化时旧的多方案结果立即失效，新基准结果才匹配', () => {
    const scopeV2 = buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: 'v2', versions })
    const scopeBranchA = buildMultiCompareScope({
      artifactId: 'art-1',
      baseVersionId: 'branch-a',
      versions,
    })

    expect(multiCompareScopeKey(scopeV2)).not.toBe(multiCompareScopeKey(scopeBranchA))
    expect(multiCompareScopeKey(null)).toBe('')
    expect(multiCompareScopeKey(scopeV2)).not.toBe('')

    const resultFromV2 = makeMultiResult('v2', ['v3', 'branch-a', 'branch-b'])
    expect(isMultiCompareCurrent(resultFromV2, scopeV2)).toBe(true)
    // 基准切到分支后，旧基准的结果必须被丢弃重新请求
    expect(isMultiCompareCurrent(resultFromV2, scopeBranchA)).toBe(false)

    const refreshedFromBranchA = makeMultiResult('branch-a', ['v2', 'v3', 'branch-b'])
    expect(isMultiCompareCurrent(refreshedFromBranchA, scopeBranchA)).toBe(true)
    expect(isMultiCompareCurrent(refreshedFromBranchA, scopeV2)).toBe(false)
  })

  test('旧基准/旧作品/缺漏或重复候选的比较结果均被判定为过期', () => {
    const scope = buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: 'v2', versions })
    const fresh = makeMultiResult('v2', ['v3', 'branch-a', 'branch-b'])
    expect(isMultiCompareCurrent(fresh, scope)).toBe(true)

    expect(isMultiCompareCurrent(makeMultiResult('v2', ['v3', 'branch-a', 'branch-b'], 'art-other'), scope)).toBe(false)
    expect(isMultiCompareCurrent(makeMultiResult('v3', ['v3', 'branch-a', 'branch-b']), scope)).toBe(false)
    expect(isMultiCompareCurrent(makeMultiResult('v2', ['v3', 'branch-a']), scope)).toBe(false)
    expect(isMultiCompareCurrent(makeMultiResult('v2', ['v3', 'branch-a', 'branch-b', 'extra']), scope)).toBe(false)
    expect(isMultiCompareCurrent(makeMultiResult('v2', ['v3', 'branch-a', 'branch-a']), scope)).toBe(false)
    expect(isMultiCompareCurrent(null, scope)).toBe(false)
    expect(isMultiCompareCurrent(fresh, null)).toBe(false)
  })
})
