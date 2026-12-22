/**
 * RE03 · 编辑 CSV/XLSX、筛选统计与透视（真实前端行为测试）
 * 覆盖：中文表格筛选保留表头与原始行号、导入成功/拒绝的前端结果处理与回调、工作表视图展示单元格与透视/导入导出入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  executeSheetImport,
  filterSheetRows,
  notifySheetArtifactCreated,
  SheetArtifactView,
} from '@/features/artifact/sheet'
import type { ArtifactDocument } from '@/lib/contract'

function makeSheetArtifact(content: Record<string, unknown>): ArtifactDocument {
  return {
    id: 'art-e03',
    conversationId: 'conv-e03',
    messageId: null,
    type: 'sheet',
    title: '销售表',
    language: null,
    content: JSON.stringify(content),
    versionId: 'ver-e03-1',
    versionNumber: 1,
    versionCount: 1,
    source: 'user',
    sha256: 'sha-e03',
    changeSummary: null,
    parentVersionId: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    updatedAt: 1_766_000_000_000,
  } as ArtifactDocument
}

describe('RE03 · CSV/XLSX 表格编辑、筛选统计与透视（真实前端行为）', () => {
  test('中文/含引号/空值表格按列筛选时始终保留表头与原始行号', () => {
    const cells = [
      ['区域', '产品', '销售额', '备注'],
      ['华东', 'A, 旗舰版', '120', '正常'],
      ['华东', 'B 标准版', '80', ''],
      ['华南', 'A, 旗舰版', '200', "=CMD|' /C calc'!A0"],
      ['华南', 'B 标准版', '50', '含"引号"'],
    ]

    const east = filterSheetRows(cells, 0, '华东')
    expect(east.map((entry) => entry.row)).toEqual([
      cells[0],
      cells[1],
      cells[2],
    ])
    expect(east.map((entry) => entry.sourceIndex)).toEqual([0, 1, 2])

    const quoted = filterSheetRows(cells, 1, '旗舰版')
    expect(quoted.map((entry) => entry.sourceIndex)).toEqual([0, 1, 3])
    expect(quoted[2]?.row[3]).toBe("=CMD|' /C calc'!A0")

    expect(filterSheetRows(cells, 0, '   ').map((entry) => entry.sourceIndex)).toEqual([0, 1, 2, 3, 4])
    expect(filterSheetRows([], 0, 'x')).toEqual([])
  })

  test('表格导入拒绝会转为可展示错误，成功导入会刷新列表并选中新表', async () => {
    const rejected = await executeSheetImport(
      {
        sheetImportFile: async () => {
          throw new Error('拒绝导入本机任意文件路径：超出安全边界')
        },
      },
      {
        conversationId: 'conv-e03',
        title: '越权路径',
        format: 'xlsx',
        rawContent: 'C:\\Windows\\System32\\drivers\\etc\\hosts',
      },
    )
    expect(rejected.ok).toBe(false)
    if (!rejected.ok) expect(rejected.error).toContain('安全边界')

    const imported = makeSheetArtifact({ sheets: [], cells: [] })
    const accepted = await executeSheetImport(
      {
        sheetImportFile: async (_cid, _title, _format, raw) => {
          expect(raw).toContain('华东')
          return imported
        },
      },
      {
        conversationId: 'conv-e03',
        title: '销售表',
        format: 'csv',
        rawContent: '区域,销售额\n华东,120',
      },
    )
    expect(accepted.ok).toBe(true)
    if (!accepted.ok) return
    expect(accepted.doc.type).toBe('sheet')

    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []
    notifySheetArtifactCreated(accepted.doc, {
      onUpdated: (doc) => updated.push(doc),
      onSelectArtifact: (doc) => selected.push(doc),
    })
    expect(updated).toEqual([imported])
    expect(selected).toEqual([imported])
  })

  test('表格作品视图展示中文工作簿、可编辑单元格以及筛选、透视、导入导出与 Python 分析入口', () => {
    const cells = [
      ['区域', '产品', '销售额', '备注'],
      ['华东', 'A, 旗舰版', '120', '正常'],
      ['华南', 'A, 旗舰版', '200', ''],
    ]
    const html = renderToStaticMarkup(
      createElement(SheetArtifactView, {
        artifact: makeSheetArtifact({
          sheets: [{ name: '销售表', cells }],
          cells,
        }),
      }),
    )

    expect(html).toContain('销售表')
    expect(html).toContain('A, 旗舰版')
    expect(html).toContain('正常')
    expect(html).toContain('aria-label="筛选列"')
    expect(html).toContain('aria-label="筛选值"')
    expect(html).toContain('分组透视汇总')
    expect(html).toContain('导入 CSV')
    expect(html).toContain('导出 CSV')
    expect(html).toContain('导出 XLSX')
    expect(html).toContain('Python 分析')
    expect(html).toContain('aria-label="单元格 1-1"')
  })
})
