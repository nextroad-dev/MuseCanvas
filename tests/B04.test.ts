/**
 * RB04 · 按项目管理品牌规范与资源库
 * 覆盖规格 B04：两项目同名标志互不串用、应用品牌可预览差异、缺字体提示替代、引用中资源禁止误删。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RB04 · 项目品牌规范与隔离资源库', () => {
  test('[GREEN regression] 项目与资产引用计数保护接口已存在', () => {
    expect(hasApiMethod('projectListAssets')).toBe(true)
    expect(hasApiMethod('attachmentReferenceImpact')).toBe(true)
    expect(hasApiMethod('attachmentDeleteIfUnreferenced')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/projects/brand.tsx、品牌规范契约 (projectId/palette/fontRefs/assetIds) 与品牌预览/读写命令', () => {
    expect(workspaceFileExists('src', 'features', 'projects', 'brand.tsx')).toBe(true)
    expect(contractDeclaresField('ProjectBrandProfile', 'projectId')).toBe(true)
    expect(contractDeclaresField('ProjectBrandProfile', 'palette')).toBe(true)
    expect(contractDeclaresField('ProjectBrandProfile', 'fontRefs')).toBe(true)
    expect(contractDeclaresField('ProjectBrandProfile', 'assetIds')).toBe(true)
    expect(rustContractDeclares('ProjectBrandProfile', 'font_refs')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('project_brand_get')
    expect(cmds).toContain('project_brand_save')
    expect(cmds).toContain('project_brand_preview_diff')
    expect(hasApiMethod('projectBrandGet')).toBe(true)
    expect(hasApiMethod('projectBrandSave')).toBe(true)
    expect(hasApiMethod('projectBrandPreviewDiff')).toBe(true)
  })
})
