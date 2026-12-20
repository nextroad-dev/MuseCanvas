import { describe, expect, test } from 'bun:test'
import {
  MAX_BATCH_BYTES,
  MAX_BATCH_ITEMS,
  MAX_ITEM_BYTES,
  filterContextSelectedProjectAssets,
  formatAttachmentCitationBadge,
  formatBytes,
  formatSliceSummary,
  inferAssetKindHint,
  queryContainsAttachmentExcerpt,
  selectSendableAttachments,
  validateAttachmentBatch,
  validateSliceRange,
  visionGateMessage,
} from '../src/features/attachments/attachment-helpers'
import type { ProjectAssetBinding } from '../src/lib/contract'
import type { StagedAttachment } from '../src/features/attachments/types'

describe('attachments batch & format validation', () => {
  test('accepts valid supported files within caps', () => {
    const res = validateAttachmentBatch([
      { name: 'report.pdf', size: 1024, type: 'application/pdf' },
      { name: 'q3.csv', size: 512, type: 'text/csv' },
      { name: 'shot.png', size: 2048, type: 'image/png' },
      { name: 'data.xlsx', size: 4096 },
      { name: 'spec.docx', size: 4096 },
    ])
    expect(res.batchError).toBeNull()
    expect(res.rejected).toHaveLength(0)
    expect(res.accepted).toHaveLength(5)
  })

  test('enforces max 10 items, 25 MiB/item, and 60 MiB/batch', () => {
    const eleven = Array.from({ length: MAX_BATCH_ITEMS + 1 }, (_, i) => ({
      name: `f${i}.txt`,
      size: 100,
    }))
    expect(validateAttachmentBatch(eleven).batchError).toContain('10')

    const tooBig = validateAttachmentBatch([{ name: 'huge.pdf', size: MAX_ITEM_BYTES + 1 }])
    expect(tooBig.accepted).toHaveLength(0)
    expect(tooBig.rejected).toHaveLength(1)

    const overBatch = validateAttachmentBatch([
      { name: 'a.pdf', size: MAX_ITEM_BYTES },
      { name: 'b.pdf', size: MAX_ITEM_BYTES },
      { name: 'c.pdf', size: MAX_BATCH_BYTES - MAX_ITEM_BYTES * 2 + 1 },
    ])
    expect(overBatch.batchError).toContain('60')
  })

  test('blocks macro-enabled and unsupported formats', () => {
    const res = validateAttachmentBatch([
      { name: 'finance.xlsm', size: 500 },
      { name: 'memo.docm', size: 500 },
      { name: 'vector.svg', size: 500 },
      { name: 'empty.txt', size: 0 },
      { name: 'ok.md', size: 100 },
    ])
    expect(res.accepted.map((f) => f.name)).toEqual(['ok.md'])
    expect(res.rejected).toHaveLength(4)
  })

  test('infers kinds and formats byte sizes cleanly', () => {
    expect(inferAssetKindHint('chart.webp')).toBe('image')
    expect(inferAssetKindHint('notes.MARKDOWN')).toBe('markdown')
    expect(inferAssetKindHint('table.tsv')).toBe('csv')
    expect(formatBytes(512)).toBe('512 B')
    expect(formatBytes(2048)).toBe('2.0 KiB')
  })
})

describe('slice validation, sendability, vision gating & isolation', () => {
  test('validates slice bounds and formats summaries', () => {
    expect(validateSliceRange('pdf', { pageStart: 2, pageEnd: 4 })).toBeNull()
    expect(validateSliceRange('pdf', { pageStart: 5, pageEnd: 2 })).not.toBeNull()
    expect(validateSliceRange('csv', { rowStart: 1, rowEnd: 20, colStart: 1, colEnd: 4 })).toBeNull()
    expect(validateSliceRange('xlsx', { rowStart: 0, rowEnd: 5 })).not.toBeNull()
    expect(formatSliceSummary('pdf', { pageStart: 3, pageEnd: 3 })).toBe('第 3 页')
    expect(formatSliceSummary('csv', null)).toContain('仅预览')
  })

  test('visibility != sendability for staged and project assets', () => {
    const staged: StagedAttachment[] = [
      {
        localId: '1',
        asset: {
          id: 'a1',
          sha256: 'a'.repeat(64),
          originalName: 'doc.pdf',
          kind: 'pdf',
          mime: 'application/pdf',
          sizeBytes: 100,
          parseStatus: 'parsed',
          parseError: null,
          meta: null,
          refCount: 1,
          confirmed: true,
          createdAt: 1,
          updatedAt: 1,
        },
        fileName: 'doc.pdf',
        sizeBytes: 100,
        kindHint: 'pdf',
        status: 'ready',
        error: null,
        preview: null,
        warnings: [],
        selectedSlice: { pageStart: 1, pageEnd: 2 },
        selectedForSend: false,
      },
      {
        localId: '2',
        asset: {
          id: 'a2',
          sha256: 'b'.repeat(64),
          originalName: 'table.csv',
          kind: 'csv',
          mime: 'text/csv',
          sizeBytes: 100,
          parseStatus: 'parsed',
          parseError: null,
          meta: null,
          refCount: 1,
          confirmed: true,
          createdAt: 1,
          updatedAt: 1,
        },
        fileName: 'table.csv',
        sizeBytes: 100,
        kindHint: 'csv',
        status: 'ready',
        error: null,
        preview: null,
        warnings: [],
        selectedSlice: { rowStart: 1, rowEnd: 10, colStart: 1, colEnd: 3 },
        selectedForSend: true,
      },
    ]
    expect(selectSendableAttachments(staged).map((x) => x.localId)).toEqual(['2'])

    const projectBindings: ProjectAssetBinding[] = [
      {
        projectId: 'p1',
        displayName: 'hidden.pdf',
        selectedSlice: null,
        selectedForContext: false,
        addedAt: 1,
        asset: staged[0]!.asset!,
      },
      {
        projectId: 'p1',
        displayName: 'selected.csv',
        selectedSlice: { rowStart: 1, rowEnd: 5, colStart: 1, colEnd: 3 },
        selectedForContext: true,
        addedAt: 2,
        asset: staged[1]!.asset!,
      },
    ]
    expect(filterContextSelectedProjectAssets(projectBindings).map((b) => b.displayName)).toEqual([
      'selected.csv',
    ])
  })

  test('gates vision strictly on Codex OAuth and unknown/unsupported models', () => {
    expect(visionGateMessage('supported', 'api-key', true)).toBeNull()
    expect(visionGateMessage('unknown', 'api-key', false)).toBeNull()
    expect(visionGateMessage('unknown', 'codex-oauth', true)).toContain('Codex')
    expect(visionGateMessage('unsupported', 'api-key', true)).toContain('不支持图像输入')
  })

  test('formats immutable citation badges and guards search query isolation', () => {
    const badge = formatAttachmentCitationBadge({
      sourceId: 's1',
      assetId: 'a1',
      sha256: '1234567890abcdef'.repeat(4),
      originalName: '营收.csv',
      sourceKind: 'tableRow',
      snippetBasis: 'tableRow',
      locator: { rowStart: 2, rowEnd: 6, colStart: 1, colEnd: 4 },
      snippet: '营收 1200',
      localLabel: 'F1',
      warnings: [],
    })
    expect(badge).toContain('[F1]')
    expect(badge).toContain('营收.csv')
    expect(badge).toContain('#12345678')

    const secret = '公司内部财务保密数据第三季度净利润四千两百万'
    expect(queryContainsAttachmentExcerpt('2026行业趋势', [secret])).toBe(false)
    expect(queryContainsAttachmentExcerpt(`搜索 ${secret}`, [secret])).toBe(true)
  })
})
