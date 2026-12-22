/**
 * RE04 · 用 Python 分析并绑定图表（行为测试）
 * 覆盖规格 E04：授权执行选区 Python 分析、输出隔离标记与脚本哈希、绑定图表数据源并支持改源重算。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'
import { CJK_CSV_FIXTURE } from './helpers/workspace-082'

describe('RE04 · Python 隔离分析与图表数据绑定（行为测试）', () => {
  test('对表格选区运行 Python 聚合分析返回隔离标记与可追溯脚本哈希', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('Python 分析测试')
    const sheet = await api.sheetImportFile(conv.id, '指标表', 'csv', CJK_CSV_FIXTURE)

    const py = await api.sheetRunPythonAnalysis(
      conv.id,
      sheet.id,
      'A1:D5',
      'RESULT = {"sum": 450}',
      { sheetName: 'Sheet1', filters: [], pivot: { groupBy: 0, valueColumn: 2, agg: 'sum' } },
    )
    expect(py.isolated).toBe(true)
    expect(typeof py.scriptHash).toBe('string')
    expect(String(py.scriptHash).length).toBeGreaterThan(0)
  })

  test('图表绑定数据集版本与脚本哈希，改源重算后更新 datasetVersion 并清除过期标记', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('Python 图表绑定')
    const sheet = await api.sheetImportFile(conv.id, '指标表', 'csv', CJK_CSV_FIXTURE)
    const chart = await api.artifactCreate(
      conv.id,
      'chart',
      '指标柱状图',
      JSON.stringify({
        schemaVersion: 1,
        kind: 'bar',
        title: '指标柱状图',
        categories: ['初始'],
        series: [{ name: '销售额', values: [1] }],
      }),
    )

    const binding = await api.chartBindDataset(
      chart.id,
      sheet.id,
      sheet.versionId,
      'A1:D5',
      'sha256-script-v1',
      { x: '区域', y: '销售额' },
    )
    expect(binding.stale).toBe(false)
    expect(binding.datasetVersion).toBe(sheet.versionId)
    const chartAfterBind = await api.artifactRead(chart.id)
    expect(JSON.parse(chartAfterBind.content).datasetBindingId).toBe(binding.id)

    // Editing the dataset creates a new sheet version and marks the bound chart stale.
    const updatedSheet = await api.sheetUpdateCells(conv.id, sheet.id, sheet.versionId, {
      sheets: [
        {
          name: 'Sheet1',
          columnTypes: ['text', 'text', 'number', 'text'],
          cells: [
            ['区域', '产品', '销售额', '备注'],
            ['华东', 'A', '999', ''],
          ],
        },
      ],
      columnTypes: ['text', 'text', 'number', 'text'],
      cells: [
        ['区域', '产品', '销售额', '备注'],
        ['华东', 'A', '999', ''],
      ],
      warnings: [],
    })
    const staleBinding = await api.chartDataBindingGet(binding.id)
    expect(staleBinding.stale).toBe(true)

    // Recompute uses the persisted sheet's real current version, ignoring caller-supplied data.
    const recomputed = await api.chartRecomputeBinding(binding.id, 'v2-updated', { x: '区域', y: '总计' })
    expect(recomputed.datasetVersion).toBe(updatedSheet.versionId)
    expect(recomputed.stale).toBe(false)
    expect((recomputed.seriesMap as { categories?: string[] }).categories).toContain('华东')
  })
})
