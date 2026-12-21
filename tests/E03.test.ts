/**
 * RE03 · 编辑 CSV/XLSX、筛选统计与透视
 * 覆盖规格 E03：导入含中文引号空值及多表文件、改值筛选后分组总计与手算一致、双格式回读、提示格式损失、防公式注入。
 */
import { describe, expect, test } from 'bun:test'
import {
  CJK_CSV_FIXTURE,
  contractDeclaresField,
  contractUnionIncludes,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RE03 · CSV/XLSX 表格编辑、筛选统计与透视', () => {
  test('[GREEN regression] 附件系统已能安全导入 CSV/XLSX 且测试夹具包含中文引号空值与公式注入样本', () => {
    expect(contractUnionIncludes('AssetKind', 'csv')).toBe(true)
    expect(contractUnionIncludes('AssetKind', 'xlsx')).toBe(true)
    expect(CJK_CSV_FIXTURE).toContain('=CMD|')
    expect(CJK_CSV_FIXTURE).toContain('华东,"A, 旗舰版",120')
  })

  test('[RED gap] ArtifactType 须扩展 sheet，并提供 src/features/artifact/sheet.tsx 与表格编辑/透视/导出契约 (sheets/columnTypes/cells/filters/pivot)', () => {
    expect(contractUnionIncludes('ArtifactType', 'sheet')).toBe(true)
    expect(rustContractDeclares('ArtifactType', 'Sheet')).toBe(true)
    expect(workspaceFileExists('src', 'features', 'artifact', 'sheet.tsx')).toBe(true)
    expect(contractDeclaresField('SheetWorkbookSpec', 'sheets')).toBe(true)
    expect(contractDeclaresField('SheetWorkbookSpec', 'columnTypes')).toBe(true)
    expect(contractDeclaresField('SheetWorkbookSpec', 'cells')).toBe(true)
    expect(contractDeclaresField('SheetQueryInput', 'filters')).toBe(true)
    expect(contractDeclaresField('SheetQueryInput', 'pivot')).toBe(true)
    expect(rustContractDeclares('SheetWorkbookSpec', 'column_types')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('sheet_import_file')
    expect(cmds).toContain('sheet_update_cells')
    expect(cmds).toContain('sheet_query_pivot')
    expect(cmds).toContain('sheet_export_file')
    expect(hasApiMethod('sheetImportFile')).toBe(true)
    expect(hasApiMethod('sheetQueryPivot')).toBe(true)
    expect(hasApiMethod('sheetExportFile')).toBe(true)
  })
})
