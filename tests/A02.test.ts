/**
 * RA02 · 为版本命名、标里程碑并读差异摘要
 * 覆盖规格 A02：命名 v2 并标星、改两段后摘要列两处、撤星不改源码哈希。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA02 · 版本命名、里程碑与差异摘要', () => {
  test('[GREEN regression] ArtifactVersion 已包含 changeSummary 与 sha256 且支持 artifactDiff', () => {
    expect(contractDeclaresField('ArtifactVersion', 'changeSummary')).toBe(true)
    expect(contractDeclaresField('ArtifactVersion', 'sha256')).toBe(true)
    expect(hasApiMethod('artifactDiff')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_diff')
  })

  test('[RED gap] ArtifactVersion 契约须扩展 label 与 milestone，且提供元数据更新与多段差异摘要', () => {
    expect(contractDeclaresField('ArtifactVersion', 'label')).toBe(true)
    expect(contractDeclaresField('ArtifactVersion', 'milestone')).toBe(true)
    expect(rustContractDeclares('ArtifactVersion', 'label')).toBe(true)
    expect(rustContractDeclares('ArtifactVersion', 'milestone')).toBe(true)
    expect(contractDeclaresField('ArtifactDiff', 'summaryItems')).toBe(true)
    expect(rustContractDeclares('ArtifactDiff', 'summary_items')).toBe(true)
  })

  test('[RED gap] 须注册 artifact_set_version_meta 命令且在 artifact-panel.tsx 呈现命名、标星与摘要', () => {
    expect(listRegisteredTauriCommands()).toContain('artifact_set_version_meta')
    expect(hasApiMethod('artifactSetVersionMeta')).toBe(true)
    const panelSrc = readWorkspaceText('src', 'features', 'artifact', 'artifact-panel.tsx')
    expect(panelSrc).toContain('milestone')
    expect(panelSrc).toContain('artifactSetVersionMeta')
  })
})
