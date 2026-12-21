/**
 * RC02 · 拖排、调整尺寸、复制删除与锁定
 * 覆盖规格 C02：锁定节点不可移删、复制生成新 ID、拖排缩放后撤销恢复、禁止环形嵌套。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RC02 · 节点拖排、调尺寸、复制删除、锁定与防环校验', () => {
  test('[GREEN regression] target-locator 已支持节点定位与 canonicalJson 校验', () => {
    const locatorSrc = readWorkspaceText('src', 'features', 'artifact', 'target-locator.ts')
    expect(locatorSrc).toContain('findCompositionNodeById')
    expect(locatorSrc).toContain('canonicalJson')
  })

  test('[RED gap] 须提供节点几何操作契约 (op/nodeId/parentId/index/rect/locked)、锁定保护、复制新 ID 与防环形嵌套校验', () => {
    expect(contractDeclaresField('VisualNodeOperation', 'op')).toBe(true)
    expect(contractDeclaresField('VisualNodeOperation', 'nodeId')).toBe(true)
    expect(contractDeclaresField('VisualNodeOperation', 'parentId')).toBe(true)
    expect(contractDeclaresField('VisualNodeOperation', 'index')).toBe(true)
    expect(contractDeclaresField('VisualNodeOperation', 'rect')).toBe(true)
    expect(contractDeclaresField('VisualNodeOperation', 'locked')).toBe(true)
    expect(rustContractDeclares('VisualNodeOperation', 'locked')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_apply_node_ops')
    expect(hasApiMethod('artifactApplyNodeOps')).toBe(true)
    const locatorSrc = readWorkspaceText('src', 'features', 'artifact', 'target-locator.ts')
    expect(locatorSrc).toContain('detectCircularNesting')
  })
})
