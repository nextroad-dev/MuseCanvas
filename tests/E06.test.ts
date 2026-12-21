/**
 * RE06 · 交付 PDF 和可编辑 PPTX
 * 覆盖规格 E06：PDF 页数与播放一致、PPTX 重开能改文字移动形状并读备注、栅格化项预警。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  contractUnionIncludes,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RE06 · 演示文稿 PDF 与可编辑 PPTX 导出交付', () => {
  test('[GREEN regression] PDF 导出通道已存在并用于组合页面交付', () => {
    expect(contractUnionIncludes('ArtifactExportMode', 'pdf')).toBe(true)
    expect(hasApiMethod('artifactExportPdf')).toBe(true)
  })

  test('[RED gap] ArtifactExportMode 须扩展 pptx，提供 pageSize/shapes/notesMode/fontMap 契约及可编辑 OOXML PPTX 导出命令', () => {
    expect(contractUnionIncludes('ArtifactExportMode', 'pptx')).toBe(true)
    expect(rustContractDeclares('ArtifactExportMode', 'Pptx')).toBe(true)
    expect(contractDeclaresField('SlidesExportOptions', 'pageSize')).toBe(true)
    expect(contractDeclaresField('SlidesExportOptions', 'shapes')).toBe(true)
    expect(contractDeclaresField('SlidesExportOptions', 'notesMode')).toBe(true)
    expect(contractDeclaresField('SlidesExportOptions', 'fontMap')).toBe(true)
    expect(rustContractDeclares('SlidesExportOptions', 'notes_mode')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_export_pptx')
    expect(hasApiMethod('artifactExportPptx')).toBe(true)
    const dialogSrc = readWorkspaceText('src', 'features', 'artifact', 'export-dialog.tsx')
    expect(dialogSrc).toContain('pptx')
  })
})
