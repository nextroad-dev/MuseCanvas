/**
 * Q02 round-6 mock parity tests: image edit PNG, full chart recompute kinds, B07 preview metadata.
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('Q02R6-07 mock parity', () => {
  test('imageEditApply returns a distinct valid pngBase64 so before/after compare works', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('图片编辑')
    const gen = await api.imageGenerateCandidates({
      conversationId: conv.id,
      prompt: '山景',
      count: 1,
      size: '512x512',
      seed: 1,
      referenceIds: [],
      consentGranted: false,
    })
    const committed = await api.imageCommitCandidate(conv.id, gen.candidates[0]!.id, '山景')
    const before = (JSON.parse(committed.content) as { pngBase64?: string }).pngBase64
    expect(before).toBeTruthy()
    const edited = await api.imageEditApply({
      conversationId: conv.id,
      artifactId: committed.id,
      versionId: committed.versionId,
      maskId: null,
      crop: { x: 0, y: 0, width: 1, height: 1 },
      padding: null,
      scale: null,
      alpha: null,
      params: { seed: 2 },
    })
    const after = (JSON.parse(edited.content) as { pngBase64?: string }).pngBase64
    expect(after).toBeTruthy()
    expect(after).not.toBe(before)
  })

  test('chart recompute supports scatter, radar and heatmap in mock', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('图表重算')
    const csv = '名称,数值\nA,10\nB,20\nC,30\n'
    const specs: Record<string, Record<string, unknown>> = {
      scatter: {
        schemaVersion: 1,
        kind: 'scatter',
        title: '散点',
        xAxisLabel: 'X',
        yAxisLabel: 'Y',
        series: [{ name: '旧', points: [[1, 1]] }],
      },
      radar: {
        schemaVersion: 1,
        kind: 'radar',
        title: '雷达',
        indicators: [
          { name: 'A', max: 1 },
          { name: 'B', max: 1 },
          { name: 'C', max: 1 },
        ],
        series: [{ name: '旧', values: [1, 1, 1] }],
      },
      heatmap: {
        schemaVersion: 1,
        kind: 'heatmap',
        title: '热力',
        xCategories: ['旧'],
        yCategories: ['旧'],
        values: [[0, 0, 1]],
      },
    }
    for (const [kind, spec] of Object.entries(specs)) {
      const sheet = await api.sheetImportFile(conv.id, `表-${kind}`, 'csv', csv)
      const chart = await api.artifactCreate(conv.id, 'chart', `${kind}-chart`, JSON.stringify(spec))
      const binding = await api.chartBindDataset(chart.id, sheet.id, sheet.versionId, 'A1:B4', 'hash-1', {
        x: '名称',
        y: '数值',
      })
      const updatedSheet = await api.sheetUpdateCells(conv.id, sheet.id, sheet.versionId, {
        sheets: [
          {
            name: 'Sheet1',
            columnTypes: ['text', 'number'],
            cells: [
              ['名称', '数值'],
              ['A', '11'],
              ['B', '22'],
              ['C', '33'],
            ],
          },
        ],
        columnTypes: ['text', 'number'],
        cells: [
          ['名称', '数值'],
          ['A', '11'],
          ['B', '22'],
          ['C', '33'],
        ],
        warnings: [],
      })
      expect((await api.chartDataBindingGet(binding.id)).stale).toBe(true)
      const recomputed = await api.chartRecomputeBinding(binding.id)
      expect(recomputed.datasetVersion).toBe(updatedSheet.versionId)
      expect(recomputed.stale).toBe(false)
      const map = recomputed.seriesMap as Record<string, unknown>
      if (kind === 'scatter') {
        expect(map.series).toEqual([{ name: '数值', points: [[1, 11], [2, 22], [3, 33]] }])
      } else if (kind === 'radar') {
        expect(map.series).toEqual([{ name: '数值', values: [11, 22, 33] }])
        expect((map.indicators as Array<{ name: string; max: number }>).length).toBe(3)
      } else {
        expect(map.values).toEqual([[0, 0, 11], [1, 0, 22], [2, 0, 33]])
        expect(map.xCategories).toEqual(['A', 'B', 'C'])
      }
      const refreshed = await api.artifactRead(chart.id)
      expect(refreshed.versionId).not.toBe(chart.versionId)
    }
  })

  test('redacted preview exposes metadata fields matching Rust contract', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('预览元数据')
    const preview = await api.chatPreviewRedactedRequest(conv.id, 'model-1', '你好')
    expect(preview.blockedReason).toBeNull()
    expect(typeof preview.budgetTokens).toBe('number')
    expect(preview.trimmed).toBe(false)

    const eph = await api.ephemeralSessionCreate(null)
    const ephPreview = await api.chatPreviewRedactedRequest(eph.id, 'model-1', '草稿', true)
    expect(ephPreview.blockedReason).toBeNull()
    expect(ephPreview.budgetTokens).toBeNull()
    expect(ephPreview.trimmed).toBe(false)

    // Blocked context plan returns an Ok preview carrying the block reason (parity with Rust).
    await api.contextItemSetPolicy(conv.id, 'pinned-over', 'message', true, false, 999999)
    const blocked = await api.chatPreviewRedactedRequest(conv.id, 'model-1', '继续')
    expect(blocked.blockedReason).toBeTruthy()
    expect(typeof blocked.budgetTokens).toBe('number')
    expect(blocked.trimmed).toBe(false)
  })
})
