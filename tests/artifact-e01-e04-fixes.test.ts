/**
 * Q02R4-07 frontend behavior tests for E01/E03/E04 sheet & image artifact helpers.
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import type { ArtifactDocument } from '@/lib/contract'
import {
  executeSheetImport,
  filterSheetRows,
  notifySheetArtifactCreated,
} from '@/features/artifact/sheet'
import {
  ImageArtifactView,
  imageCapabilityModelId,
  notifyImageArtifactCommitted,
} from '@/features/artifact/image'

function makeArtifact(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-sheet-1',
    conversationId: 'conv-1',
    messageId: null,
    type: 'sheet',
    title: '销售表',
    language: null,
    content: '{}',
    versionId: 'v1',
    versionNumber: 1,
    versionCount: 1,
    source: 'user',
    sha256: 'sha',
    changeSummary: null,
    parentVersionId: null,
    revertedFromVersionId: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  } as ArtifactDocument
}

describe('Q02R4-07 E03 sheet UI filter & import helpers', () => {
  test('filterSheetRows keeps the header and filters displayed data rows while preserving original indexes', () => {
    const cells = [
      ['区域', '产品', '销售额'],
      ['华东', 'A', '120'],
      ['华南', 'A', '200'],
      ['华东', 'B', '80'],
    ]
    const filtered = filterSheetRows(cells, 0, '华东')
    expect(filtered.map((entry) => entry.row)).toEqual([
      ['区域', '产品', '销售额'],
      ['华东', 'A', '120'],
      ['华东', 'B', '80'],
    ])
    expect(filtered.map((entry) => entry.sourceIndex)).toEqual([0, 1, 3])

    const all = filterSheetRows(cells, 1, '   ')
    expect(all).toHaveLength(4)
    expect(all.map((entry) => entry.sourceIndex)).toEqual([0, 1, 2, 3])

    const empty = filterSheetRows([], 0, 'x')
    expect(empty).toEqual([])
  })

  test('executeSheetImport catches rejected CSV imports and returns a displayable error', async () => {
    const result = await executeSheetImport(
      {
        sheetImportFile: async () => {
          throw new Error('CSV 解析失败：引号未闭合')
        },
      },
      {
        conversationId: 'conv-1',
        title: '导入表',
        format: 'csv',
        rawContent: '"broken',
      },
    )
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.error).toContain('CSV 解析失败')
    }
  })

  test('executeSheetImport success and notifySheetArtifactCreated signal updated + selection callbacks', async () => {
    const imported = makeArtifact({ id: 'art-imported-2', title: '销售表 (导入)' })
    const result = await executeSheetImport(
      { sheetImportFile: async () => imported },
      {
        conversationId: 'conv-1',
        title: '销售表 (导入)',
        format: 'csv',
        rawContent: '区域,销售额\n华东,120',
      },
    )
    expect(result.ok).toBe(true)
    if (!result.ok) return

    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []
    notifySheetArtifactCreated(result.doc, {
      onUpdated: (doc) => updated.push(doc),
      onSelectArtifact: (doc) => selected.push(doc),
    })
    expect(updated).toEqual([imported])
    expect(selected).toEqual([imported])
    expect(selected[0]?.id).toBe('art-imported-2')
  })
})

describe('Q02R4-07 E01/E02 image artifact helpers', () => {
  test('notifyImageArtifactCommitted refreshes list and selects newly committed candidate artifact', () => {
    const committed = makeArtifact({ id: 'art-image-new', type: 'image', title: '主海报定稿' })
    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []
    notifyImageArtifactCommitted(committed, {
      onUpdated: (doc) => updated.push(doc),
      onSelectArtifact: (doc) => selected.push(doc),
    })
    expect(updated).toEqual([committed])
    expect(selected).toEqual([committed])
    expect(selected[0]?.id).toBe('art-image-new')
  })

  test('imageCapabilityModelId only uses the artifact model and normalizes blanks to null', () => {
    expect(imageCapabilityModelId(' gpt-image-1 ')).toBe('gpt-image-1')
    expect(imageCapabilityModelId('')).toBeNull()
    expect(imageCapabilityModelId(undefined)).toBeNull()
  })

  test('ImageArtifactView disables before/after compare when no previous image exists', () => {
    const artifact = makeArtifact({
      id: 'art-image-1',
      type: 'image',
      title: '图片',
      content: JSON.stringify({ prompt: '山水', modelId: 'gpt-image-1', pngBase64: 'AAAA' }),
    })
    const html = renderToStaticMarkup(createElement(ImageArtifactView, { artifact }))
    expect(html).toMatch(/<button[^>]*disabled=""[^>]*>[\s\S]*?前后对比/)
  })
})
