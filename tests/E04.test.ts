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

    const binding = await api.chartBindDataset(
      'chart-art-1',
      sheet.id,
      sheet.versionId,
      'A1:D5',
      'sha256-script-v1',
      { x: '区域', y: '销售额' },
    )
    expect(binding.stale).toBe(false)
    expect(binding.datasetVersion).toBe(sheet.versionId)

    const recomputed = await api.chartRecomputeBinding(binding.id, 'v2-updated', { x: '区域', y: '总计' })
    expect(recomputed.datasetVersion).toBe('v2-updated')
    expect(recomputed.stale).toBe(false)
  })
})
