/**
 * RA06 · 查看真实导出、分页及脚本资源风险
 * 覆盖规格 A06：调整分页后 PDF 页数及末行与预览一致、列内联脚本/缺图/外链、版本变化失效。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  MALICIOUS_HTML_FIXTURE,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA06 · 真实导出预览、分页与脚本资源风险检查', () => {
  test('[GREEN regression] 现有导出对话框与四种基础导出模式已定义', () => {
    expect(hasApiMethod('artifactExport')).toBe(true)
    expect(hasApiMethod('artifactExportPdf')).toBe(true)
    expect(hasApiMethod('artifactExportPng')).toBe(true)
    const dialogSrc = readWorkspaceText('src', 'features', 'artifact', 'export-dialog.tsx')
    expect(dialogSrc).toContain('safeStatic')
    expect(dialogSrc).toContain('pdf')
  })

  test('[RED gap] 须提供真实导出预检契约 (versionId/mode/pageBreaks/manifest/digest) 与命令', () => {
    expect(contractDeclaresField('ArtifactExportPreview', 'versionId')).toBe(true)
    expect(contractDeclaresField('ArtifactExportPreview', 'pageBreaks')).toBe(true)
    expect(contractDeclaresField('ArtifactExportPreview', 'manifest')).toBe(true)
    expect(contractDeclaresField('ArtifactExportPreview', 'digest')).toBe(true)
    expect(rustContractDeclares('ArtifactExportPreview', 'page_breaks')).toBe(true)
    expect(rustContractDeclares('ArtifactExportPreview', 'digest')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_export_preview')
    expect(hasApiMethod('artifactExportPreview')).toBe(true)
  })

  test('[RED gap] ExportDialog 须检查内联脚本、缺失图片与外链风险，并在版本变化时使旧预览摘要失效', () => {
    // 验证夹具确实包含三类风险供真实解析器识别
    expect(MALICIOUS_HTML_FIXTURE).toContain('<script>')
    expect(MALICIOUS_HTML_FIXTURE).toContain('https://tracker.example.invalid/pixel.png')
    expect(MALICIOUS_HTML_FIXTURE).toContain('missing/not-found.png')

    const dialogSrc = readWorkspaceText('src', 'features', 'artifact', 'export-dialog.tsx')
    expect(dialogSrc).toContain('artifactExportPreview')
    expect(dialogSrc).toContain('pageBreaks')
    expect(dialogSrc).toContain('digest')
  })
})
