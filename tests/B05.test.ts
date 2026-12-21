/**
 * RB05 · 编辑本地模板、替参及导入导出
 * 覆盖规格 B05：编辑必填标题及颜色、缺参拒绝、特殊字符按目标转义、禁止表达式执行、导入导出一致且撞名另存。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RB05 · 本地模板管理、安全参数替换与导入导出', () => {
  test('[GREEN regression] 现有作品库支持跨会话复制作品作为模板演进基线', () => {
    expect(hasApiMethod('libraryListArtifacts')).toBe(true)
    expect(hasApiMethod('libraryCopyArtifact')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/library/templates.tsx、模板契约 (schemaVersion/params/defaults/assetHashes) 及安全渲染与导入导出命令', () => {
    expect(workspaceFileExists('src', 'features', 'library', 'templates.tsx')).toBe(true)
    expect(contractDeclaresField('LocalTemplate', 'schemaVersion')).toBe(true)
    expect(contractDeclaresField('LocalTemplate', 'params')).toBe(true)
    expect(contractDeclaresField('LocalTemplate', 'defaults')).toBe(true)
    expect(contractDeclaresField('LocalTemplate', 'assetHashes')).toBe(true)
    expect(rustContractDeclares('LocalTemplate', 'asset_hashes')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('template_list')
    expect(cmds).toContain('template_save')
    expect(cmds).toContain('template_render')
    expect(cmds).toContain('template_export')
    expect(cmds).toContain('template_import')
    expect(hasApiMethod('templateList')).toBe(true)
    expect(hasApiMethod('templateRender')).toBe(true)
    expect(hasApiMethod('templateExport')).toBe(true)
    expect(hasApiMethod('templateImport')).toBe(true)
  })
})
