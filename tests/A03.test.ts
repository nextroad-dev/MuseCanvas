/**
 * RA03 · 从历史分支并比较多个方案
 * 覆盖规格 A03：从 v2 派生两案与 v3 同看、切基准刷新差异、恢复另建版本且三案仍可读。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA03 · 历史版本分支与多方案比较', () => {
  test('[GREEN regression] 现有历史恢复与双版本对比入口已存在且不覆盖历史', () => {
    expect(contractDeclaresField('ArtifactVersion', 'parentId')).toBe(true)
    expect(contractDeclaresField('ArtifactVersion', 'revertedFromVersionId')).toBe(true)
    expect(hasApiMethod('artifactRevert')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_revert')
  })

  test('[RED gap] 契约与后端须支持 branchId、从历史版本派生分支及多方案 compareIds 比较', () => {
    expect(contractDeclaresField('ArtifactVersion', 'branchId')).toBe(true)
    expect(rustContractDeclares('ArtifactVersion', 'branch_id')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_branch')
    expect(hasApiMethod('artifactBranch')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_compare_multi')
    expect(hasApiMethod('artifactCompareMulti')).toBe(true)
  })

  test('[RED gap] VersionCompareModal 须支持 compareIds 多方案并排比较并可切换基准版本刷新差异', () => {
    const modalSrc = readWorkspaceText('src', 'features', 'artifact', 'version-compare-modal.tsx')
    expect(modalSrc).toContain('compareIds')
    expect(modalSrc).toContain('branchId')
  })
})
