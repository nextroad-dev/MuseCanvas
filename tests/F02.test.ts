/**
 * RF02 · 查看依赖影响并按需更新
 * 覆盖规格 F02：菱形依赖去重、环路报错、预览后只更新勾选项、其余标过期、失败保留旧指针。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RF02 · 作品依赖图、变更影响预览与按需更新', () => {
  test('[GREEN regression] 现有作品历史与来源绑定提供上游版本指针基线', () => {
    expect(hasApiMethod('artifactHistory')).toBe(true)
    expect(hasApiMethod('sourcesForArtifactVersion')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/projects/impact.tsx、依赖影响契约 (fromVersion/toVersion/affectedIds/updateSet) 与拓扑分析/按需更新命令', () => {
    expect(workspaceFileExists('src', 'features', 'projects', 'impact.tsx')).toBe(true)
    expect(contractDeclaresField('DependencyImpactPreview', 'fromVersion')).toBe(true)
    expect(contractDeclaresField('DependencyImpactPreview', 'toVersion')).toBe(true)
    expect(contractDeclaresField('DependencyImpactPreview', 'affectedIds')).toBe(true)
    expect(contractDeclaresField('DependencyUpdateInput', 'updateSet')).toBe(true)
    expect(rustContractDeclares('DependencyImpactPreview', 'affected_ids')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('artifact_dependency_link')
    expect(cmds).toContain('artifact_dependency_impact')
    expect(cmds).toContain('artifact_dependency_update_selected')
    expect(hasApiMethod('artifactDependencyLink')).toBe(true)
    expect(hasApiMethod('artifactDependencyImpact')).toBe(true)
    expect(hasApiMethod('artifactDependencyUpdateSelected')).toBe(true)
  })
})
