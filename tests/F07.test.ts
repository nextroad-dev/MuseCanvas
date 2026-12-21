/**
 * RF07 · 注册自定义作品类型 (P2)
 * 覆盖规格 F07：注册声明式卡片、保存版本预览导出再迁移、卸载仍可读原始数据、拒绝执行代码。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RF07 · 声明式自定义作品类型注册与只读降级', () => {
  test('[GREEN regression] ArtifactRenderer 已承载现有 6 类作品统一分发', () => {
    const rendererSrc = readWorkspaceText('src', 'features', 'artifact', 'artifact-renderer.tsx')
    expect(rendererSrc).toContain("case 'composition'")
    expect(rendererSrc).toContain("case 'chart'")
  })

  test('[RED gap] 须提供自定义作品类型契约 (typeKey/schemaVersion/renderer/exportModes)、声明式白名单注册与卸载降级命令', () => {
    expect(contractDeclaresField('CustomArtifactTypeDefinition', 'typeKey')).toBe(true)
    expect(contractDeclaresField('CustomArtifactTypeDefinition', 'schemaVersion')).toBe(true)
    expect(contractDeclaresField('CustomArtifactTypeDefinition', 'renderer')).toBe(true)
    expect(contractDeclaresField('CustomArtifactTypeDefinition', 'exportModes')).toBe(true)
    expect(rustContractDeclares('CustomArtifactTypeDefinition', 'type_key')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('custom_artifact_type_register')
    expect(cmds).toContain('custom_artifact_type_list')
    expect(cmds).toContain('custom_artifact_type_unregister')
    expect(hasApiMethod('customArtifactTypeRegister')).toBe(true)
    expect(hasApiMethod('customArtifactTypeList')).toBe(true)
    expect(hasApiMethod('customArtifactTypeUnregister')).toBe(true)
    const rendererSrc = readWorkspaceText('src', 'features', 'artifact', 'artifact-renderer.tsx')
    expect(rendererSrc).toContain('customArtifactType')
  })
})
