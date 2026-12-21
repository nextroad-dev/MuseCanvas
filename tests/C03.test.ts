/**
 * RC03 · 区域批注、批量提案、逐项取舍与恢复
 * 覆盖规格 C03：三条批注批处理、接受一条拒绝一条保留一条、另一窗口先写拒绝过期提交、可恢复为新版本。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RC03 · 区域批注、批量提案与分项接受拒绝及冲突保护', () => {
  test('[GREEN regression] 单条编辑提案创建、应用与拒绝接口已就绪', () => {
    expect(contractDeclaresField('ArtifactEditProposal', 'baseVersionId')).toBe(true)
    expect(hasApiMethod('artifactProposalCreate')).toBe(true)
    expect(hasApiMethod('artifactProposalApply')).toBe(true)
    expect(hasApiMethod('artifactProposalReject')).toBe(true)
  })

  test('[RED gap] 须提供区域批注与批量提案决策契约 (baseVersionId/region/proposalIds/decisions) 及原子冲突校验命令', () => {
    expect(contractDeclaresField('ArtifactRegionAnnotation', 'region')).toBe(true)
    expect(contractDeclaresField('ArtifactProposalBatchDecisionInput', 'baseVersionId')).toBe(true)
    expect(contractDeclaresField('ArtifactProposalBatchDecisionInput', 'proposalIds')).toBe(true)
    expect(contractDeclaresField('ArtifactProposalBatchDecisionInput', 'decisions')).toBe(true)
    expect(rustContractDeclares('ArtifactProposalBatchDecisionInput', 'decisions')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('artifact_region_annotations_batch')
    expect(cmds).toContain('artifact_proposal_resolve_batch')
    expect(hasApiMethod('artifactRegionAnnotationsBatch')).toBe(true)
    expect(hasApiMethod('artifactProposalResolveBatch')).toBe(true)
    const cardSrc = readWorkspaceText('src', 'features', 'artifact', 'proposal-preview-card.tsx')
    expect(cardSrc).toContain('decisions')
  })
})
