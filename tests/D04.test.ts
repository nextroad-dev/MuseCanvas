/**
 * RD04 · 定位原文并核查矛盾与时效
 * 覆盖规格 D04：两份日期不同的冲突证据可跳原句、过期标记、缺依据显示未核实。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RD04 · 引用原文定位快照、证据矛盾与时效核查', () => {
  test('[GREEN regression] SourceSnapshot 与 SourceBindingView 已具备检索时间、发布时间与基础核验状态', () => {
    expect(contractDeclaresField('SourceSnapshot', 'retrievedAt')).toBe(true)
    expect(contractDeclaresField('SourceSnapshot', 'publishedAt')).toBe(true)
    expect(contractDeclaresField('SourceBindingView', 'verificationStatus')).toBe(true)
    expect(hasApiMethod('sourcesForMessage')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/sources/evidence.tsx、声明核验契约 (claimId/snapshotId/range/fetchedAt/verdict) 与冲突/时效检查命令', () => {
    expect(workspaceFileExists('src', 'features', 'sources', 'evidence.tsx')).toBe(true)
    expect(contractDeclaresField('EvidenceClaimCheck', 'claimId')).toBe(true)
    expect(contractDeclaresField('EvidenceClaimCheck', 'snapshotId')).toBe(true)
    expect(contractDeclaresField('EvidenceClaimCheck', 'range')).toBe(true)
    expect(contractDeclaresField('EvidenceClaimCheck', 'fetchedAt')).toBe(true)
    expect(contractDeclaresField('EvidenceClaimCheck', 'verdict')).toBe(true)
    expect(rustContractDeclares('EvidenceClaimCheck', 'verdict')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('evidence_verify_claims')
    expect(cmds).toContain('evidence_locate_quote')
    expect(hasApiMethod('evidenceVerifyClaims')).toBe(true)
    expect(hasApiMethod('evidenceLocateQuote')).toBe(true)
  })
})
