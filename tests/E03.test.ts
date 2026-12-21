/**
 * RE03 · 编辑 CSV/XLSX、筛选统计与透视（行为测试）
 * 覆盖规格 E03：导入中文含引号与空值 CSV、单元格编辑保存、分组透视总计手算一致、拒绝本机任意路径导入与相对导出路径。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'
import { CJK_CSV_FIXTURE } from './helpers/workspace-082'

describe('RE03 · CSV/XLSX 表格编辑、筛选统计与透视（行为测试）', () => {
  test('导入中文含引号与空值 CSV，编辑单元格后分组透视求和与手算结果完全一致', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('表格工作簿测试')

    const doc = await api.sheetImportFile(conv.id, '销售表', 'csv', CJK_CSV_FIXTURE)
    expect(doc.type).toBe('sheet')
    const parsed = JSON.parse(doc.content) as { sheets: Array<{ name: string; cells: string[][] }> }
    expect(parsed.sheets.length).toBeGreaterThanOrEqual(1)
    expect(parsed.sheets[0].cells.length).toBeGreaterThanOrEqual(4)

    const nextSheets = structuredClone(parsed.sheets)
    nextSheets[0].cells[1][2] = '150' // 华东 120 -> 150
    const updated = await api.sheetUpdateCells(conv.id, doc.id, doc.versionId, {
      ...parsed,
      sheets: nextSheets,
      columnTypes: ['text', 'text', 'number', 'text'],
      cells: nextSheets[0].cells,
      warnings: [],
    })
    expect(updated.versionNumber).toBeGreaterThan(doc.versionNumber)

    // 分组透视求和（150 + 80 + 200 + 50 = 480；华东 230、华南 250）
    const pivot = await api.sheetQueryPivot(conv.id, doc.id, {
      sheetName: nextSheets[0].name,
      filters: [],
      pivot: { groupBy: 0, valueColumn: 2, agg: 'sum' },
    })
    expect(pivot.total).toBe(480)
    expect(pivot.pivotRows.find((r) => r.groupKey === '华东')?.value).toBe(230)
    expect(pivot.pivotRows.find((r) => r.groupKey === '华南')?.value).toBe(250)
  })

  test('严格文件边界保护：拒绝本机任意文件路径导入 XLSX 与相对导出路径，放行授权绝对路径导出', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('表格文件边界测试')
    const doc = await api.sheetImportFile(conv.id, '边界表', 'csv', CJK_CSV_FIXTURE)

    await expect(
      api.sheetImportFile(conv.id, '越权路径', 'xlsx', 'C:\\Windows\\System32\\drivers\\etc\\hosts'),
    ).rejects.toThrow(/安全边界|文件路径/)

    await expect(
      api.sheetExportFile(conv.id, doc.id, 'relative.csv', 'csv', false),
    ).rejects.toThrow(/绝对路径/)

    const exported = await api.sheetExportFile(conv.id, doc.id, 'C:\\exports\\sales.csv', 'csv', true)
    expect(exported.path).toBe('C:\\exports\\sales.csv')
  })
})
