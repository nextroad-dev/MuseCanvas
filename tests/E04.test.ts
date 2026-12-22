/**
 * RE04 · 用 Python 分析并绑定图表（真实前端行为测试）
 * 覆盖：图表规格接受 datasetBindingId、绑定图表展示重算入口、表格视图提供 Python 分析与图表绑定入口，以及数据集变更事件广播。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { parseChartSpec } from '@/features/artifact/spec'
import { EChartsRenderer } from '@/features/artifact/echarts-renderer'
import { SheetArtifactView } from '@/features/artifact/sheet'
import {
  notifyArtifactDataChanged,
  subscribeArtifactDataChanged,
} from '@/features/artifact/artifact-data-events'
import type { ArtifactDocument } from '@/lib/contract'

function makeArtifact(type: ArtifactDocument['type'], content: string): ArtifactDocument {
  return {
    id: 'art-e04',
    conversationId: 'conv-e04',
    messageId: null,
    type,
    title: '指标表',
    language: null,
    content,
    versionId: 'ver-e04-1',
    versionNumber: 1,
    versionCount: 1,
    source: 'assistant',
    sha256: 'sha-e04',
    changeSummary: null,
    parentVersionId: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    updatedAt: 1_766_000_000_000,
  } as ArtifactDocument
}

describe('RE04 · Python 隔离分析与图表数据绑定（真实前端行为）', () => {
  test('图表规格解析保留 datasetBindingId，并拒绝空白、超长或非字符串绑定 ID', () => {
    const base = {
      schemaVersion: 1,
      kind: 'bar',
      title: '指标柱状图',
      datasetBindingId: 'binding-e04-123',
      categories: ['华东', '华南'],
      series: [{ name: '销售额', values: [120, 200] }],
    }
    const parsed = parseChartSpec(JSON.stringify(base))
    expect(parsed.ok).toBe(true)
    if (parsed.ok) {
      expect(parsed.value.kind).toBe('bar')
      expect(parsed.value.datasetBindingId).toBe('binding-e04-123')
    }

    for (const bad of ['', '   ', 42, null, 'x'.repeat(129)]) {
      const result = parseChartSpec(JSON.stringify({ ...base, datasetBindingId: bad }))
      expect(result.ok).toBe(false)
      if (!result.ok) expect(result.error).toContain('datasetBindingId')
    }
  })

  test('绑定图表渲染标题与重算绑定入口，表格视图提供 Python 分析与绑定图表控件', () => {
    const parsed = parseChartSpec(
      JSON.stringify({
        schemaVersion: 1,
        kind: 'bar',
        title: '指标柱状图',
        datasetBindingId: 'binding-e04-123',
        categories: ['华东'],
        series: [{ name: '销售额', values: [120] }],
      }),
    )
    expect(parsed.ok).toBe(true)
    if (!parsed.ok) return
    const chartHtml = renderToStaticMarkup(
      createElement(EChartsRenderer, {
        spec: parsed.value,
        height: 200,
        conversationId: 'conv-e04',
        artifactId: 'art-chart-e04',
      }),
    )
    expect(chartHtml).toContain('指标柱状图')
    expect(chartHtml).toContain('重算绑定')

    const sheetHtml = renderToStaticMarkup(
      createElement(SheetArtifactView, {
        artifact: makeArtifact(
          'sheet',
          JSON.stringify({
            sheets: [
              {
                name: 'Sheet1',
                cells: [
                  ['区域', '产品', '销售额'],
                  ['华东', 'A', '120'],
                ],
              },
            ],
            cells: [
              ['区域', '产品', '销售额'],
              ['华东', 'A', '120'],
            ],
          }),
        ),
      }),
    )
    expect(sheetHtml).toContain('输入 Python 分析代码（授权隔离运行，不改原表）')
    expect(sheetHtml).toContain('aria-label="绑定目标图表作品"')
    expect(sheetHtml).toContain('aria-label="图表数据源范围"')
    expect(sheetHtml).toContain('绑定图表')
    expect(sheetHtml).toContain('Python 分析')
  })

  test('数据源或图表更新事件通知已订阅面板并在取消订阅后停止', () => {
    const seen: string[] = []
    const unsubscribe = subscribeArtifactDataChanged((detail) => {
      seen.push(`${detail.kind}:${detail.datasetArtifactId ?? detail.artifactId ?? ''}`)
    })

    notifyArtifactDataChanged({
      kind: 'datasetUpdated',
      conversationId: 'conv-e04',
      datasetArtifactId: 'art-sheet-e04',
    })
    notifyArtifactDataChanged({
      kind: 'artifactUpdated',
      conversationId: 'conv-e04',
      artifactId: 'art-chart-e04',
    })
    unsubscribe()
    notifyArtifactDataChanged({ kind: 'datasetUpdated', datasetArtifactId: 'art-sheet-e04-late' })

    expect(seen).toEqual(['datasetUpdated:art-sheet-e04', 'artifactUpdated:art-chart-e04'])
  })
})
