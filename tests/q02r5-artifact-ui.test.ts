/**
 * Q02R5 frontend behavior tests: E04 bound chart parsing, E02 image capability/compare
 * semantics, A06 fresh PDF preview digest, F07 type normalization helpers, and C04
 * outer-layer isolated selection message sender/validator.
 */
import { describe, expect, test } from 'bun:test'
import type {
  ArtifactDocument,
  ArtifactExportPreview,
  IsolatedNodeSelection,
} from '@/lib/contract'
import { parseChartSpec } from '@/features/artifact/spec'
import {
  imageCapabilityFloor,
  imageModelSupportsAdvancedEdits,
  mergeImageCapabilities,
  resolveCompareBeforeImage,
} from '@/features/artifact/image'
import {
  buildDefaultPdfHtml,
  isExportPreviewFresh,
  normalizePageBreaks,
  requestFreshExportPreview,
} from '@/features/artifact/export-preview'
import { isExportPreviewFresh as isPreviewFreshFromDialog } from '@/features/artifact/export-dialog'
import {
  isIsolatedNodeSelection,
  parseIsolatedSelectionMessage,
  postIsolatedSelectionMessage,
} from '@/features/artifact/artifact-renderer'
import {
  notifyArtifactDataChanged,
  subscribeArtifactDataChanged,
} from '@/features/artifact/artifact-data-events'
import { normalizeCustomTypeKey } from '@/features/library/library-view'
import { createPreviewRecoveryController } from '@/features/artifact/preview-recovery'

const BOUND_ID = 'binding-12345678-90ab-cdef'

function chartPayload(kind: string): Record<string, unknown> {
  const base = {
    schemaVersion: 1,
    kind,
    title: '绑定图表',
    unit: '元',
    datasetBindingId: BOUND_ID,
  }
  switch (kind) {
    case 'line':
    case 'area':
    case 'bar':
    case 'stackedBar':
      return {
        ...base,
        categories: ['一月', '二月'],
        series: [{ name: '销售额', values: [10, 20] }],
      }
    case 'pie':
    case 'donut':
      return { ...base, data: [{ name: '华东', value: 12 }, { name: '华南', value: 8 }] }
    case 'scatter':
      return { ...base, xAxisLabel: 'X', yAxisLabel: 'Y', series: [{ name: '点', points: [[1, 2]] }] }
    case 'radar':
      return {
        ...base,
        indicators: [{ name: 'A', max: 10 }, { name: 'B', max: 10 }, { name: 'C', max: 10 }],
        series: [{ name: '指标', values: [4, 5, 6] }],
      }
    case 'heatmap':
      return {
        ...base,
        xCategories: ['A', 'B'],
        yCategories: ['X', 'Y'],
        values: [[0, 0, 1], [1, 1, 2]],
      }
    default:
      return base
  }
}

describe('Q02R5-03 E04 bound chart spec parsing', () => {
  test('parseChartSpec accepts Rust-written datasetBindingId on every chart kind', () => {
    const kinds = ['line', 'area', 'bar', 'stackedBar', 'pie', 'donut', 'scatter', 'radar', 'heatmap']
    for (const kind of kinds) {
      const res = parseChartSpec(JSON.stringify(chartPayload(kind)))
      expect(res.ok).toBe(true)
      if (res.ok) {
        expect(res.value.kind).toBe(kind as never)
        expect(res.value.datasetBindingId).toBe(BOUND_ID)
      }
    }
  })

  test('datasetBindingId rejects blank/non-string/overlong values and unknown keys still fail', () => {
    const base = chartPayload('bar')
    for (const bad of ['', '   ', 42, null]) {
      const res = parseChartSpec(JSON.stringify({ ...base, datasetBindingId: bad }))
      expect(res.ok).toBe(false)
      if (!res.ok) expect(res.error).toContain('datasetBindingId')
    }
    const overlong = parseChartSpec(JSON.stringify({ ...base, datasetBindingId: 'x'.repeat(129) }))
    expect(overlong.ok).toBe(false)
    const unknown = parseChartSpec(JSON.stringify({ ...base, unexpectedKey: true }))
    expect(unknown.ok).toBe(false)
    if (!unknown.ok) expect(unknown.error).toContain('unknown property')
    const missing = parseChartSpec(JSON.stringify({ ...base, datasetBindingId: undefined }))
    expect(missing.ok).toBe(true)
  })
})

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    messageId: null,
    type: 'image',
    title: '图片',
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

function makePreview(overrides: Partial<ArtifactExportPreview> = {}): ArtifactExportPreview {
  return {
    artifactId: 'art-1',
    versionId: 'v1',
    mode: 'pdf',
    pageBreaks: [800],
    pageCount: 2,
    manifest: [],
    digest: 'digest-v1',
    hasInlineScripts: false,
    missingImages: [],
    externalLinks: [],
    ...overrides,
  }
}

describe('Q02R5-08 E02 image capabilities & compare state', () => {
  test('unknown or blank models never gain advanced capabilities even if backend returns true', () => {
    expect(imageModelSupportsAdvancedEdits(undefined)).toBe(false)
    expect(imageModelSupportsAdvancedEdits('')).toBe(false)
    expect(imageModelSupportsAdvancedEdits('unknown-model')).toBe(false)
    expect(imageCapabilityFloor('unknown-model')).toEqual({
      inpaint: false,
      outpaint: false,
      crop: true,
      upscale: true,
      matting: false,
    })
    const merged = mergeImageCapabilities('unknown-model', {
      inpaint: true,
      outpaint: true,
      crop: true,
      upscale: true,
      matting: true,
    })
    expect(merged.inpaint).toBe(false)
    expect(merged.outpaint).toBe(false)
    expect(merged.matting).toBe(false)
    expect(mergeImageCapabilities('basic-readonly', {
      inpaint: true,
      outpaint: true,
      crop: true,
      upscale: true,
      matting: true,
    }).inpaint).toBe(false)
  })

  test('known model capabilities respect remote restrictions and keep string-based unknown false', () => {
    const known = mergeImageCapabilities('gpt-image-1', {
      inpaint: true,
      outpaint: false,
      crop: true,
      upscale: true,
      matting: true,
    })
    expect(known.inpaint).toBe(true)
    expect(known.outpaint).toBe(false)
    expect(imageModelSupportsAdvancedEdits('gpt-image-1')).toBe(true)
    expect(mergeImageCapabilities(null, {
      inpaint: true,
      outpaint: true,
      crop: true,
      upscale: true,
      matting: true,
    }).inpaint).toBe(false)
  })

  test('before/after compare only promotes the saved image after success and avoids before === after', () => {
    const pngA = 'AAAA'
    const pngB = 'BBBB'
    const pngC = 'CCCC'
    const next = (png: string) => ({ content: JSON.stringify({ pngBase64: png }) })
    expect(resolveCompareBeforeImage(pngA, next(pngB), null)).toBe(pngA)
    // No visual change: never set before === after.
    expect(resolveCompareBeforeImage(pngA, next(pngA), null)).toBeNull()
    // Previous already equals new after: drop it rather than showing identical panes.
    expect(resolveCompareBeforeImage(pngA, next(pngA), pngA)).toBeNull()
    // Edit result differs from previous: previous remains a valid distinct "before".
    expect(resolveCompareBeforeImage(pngA, next(pngA), pngB)).toBe(pngB)
    // Second edit: current becomes the new "before" while preserving distinctness.
    expect(resolveCompareBeforeImage(pngB, next(pngC), pngA)).toBe(pngB)
    // Missing next png keeps prior state, never overwrites before with unverified data.
    expect(resolveCompareBeforeImage(pngA, { content: '{}' }, pngB)).toBe(pngB)
  })
})

describe('Q02R5-09 A06 fresh export preview helpers', () => {
  test('freshness requires version, artifact, mode, pagination and non-empty digest', () => {
    const preview = makePreview({ pageBreaks: [1600, 800, 800] })
    expect(isPreviewFreshFromDialog(preview, 'v1')).toBe(true)
    expect(isExportPreviewFresh(preview, 'v1')).toBe(true)
    expect(isExportPreviewFresh(preview, 'v2')).toBe(false)
    expect(isExportPreviewFresh(makePreview({ digest: '   ' }), 'v1')).toBe(false)
    expect(
      isExportPreviewFresh(preview, 'v1', { artifactId: 'other-art', mode: 'pdf', pageBreaks: [800, 1600] }),
    ).toBe(false)
    expect(
      isExportPreviewFresh(preview, 'v1', { artifactId: 'art-1', mode: 'safeStatic', pageBreaks: [800, 1600] }),
    ).toBe(false)
    expect(
      isExportPreviewFresh(preview, 'v1', { artifactId: 'art-1', mode: 'pdf', pageBreaks: [1600, 800] }),
    ).toBe(true)
    expect(normalizePageBreaks([1600, 0, 800, 1600, -1])).toEqual([800, 1600])
  })

  test('requestFreshExportPreview requests known paths and rejects stale/missing digests', async () => {
    const calls: unknown[][] = []
    const client = {
      artifactExportPreview: async (...args: unknown[]) => {
        calls.push(args)
        return makePreview({ pageBreaks: [800], digest: 'fresh-digest' })
      },
    }
    const doc = makeDoc({ type: 'markdown', title: 'Export Doc', content: '<img src="assets/logo.png">' })
    const expectedPdfHtml = await buildDefaultPdfHtml(doc, [800])
    const preview = await requestFreshExportPreview(
      client as never,
      doc,
      'pdf',
      [800],
    )
    expect(preview.digest).toBe('fresh-digest')
    expect(calls[0]).toEqual([
      'conv-1',
      'art-1',
      'pdf',
      'v1',
      [800],
      ['assets/logo.png'],
      expectedPdfHtml,
    ])

    const staleClient = {
      artifactExportPreview: async () => makePreview({ versionId: 'v-old' }),
    }
    await expect(requestFreshExportPreview(staleClient, doc, 'pdf', [])).rejects.toThrow(/过期|版本/)
    const missingDigestClient = {
      artifactExportPreview: async () => makePreview({ digest: '' }),
    }
    await expect(requestFreshExportPreview(missingDigestClient, doc, 'pdf', [])).rejects.toThrow(/摘要/)
    const wrongArtifactClient = {
      artifactExportPreview: async () => makePreview({ artifactId: 'other' }),
    }
    await expect(requestFreshExportPreview(wrongArtifactClient, doc, 'pdf', [])).rejects.toThrow(/过期|版本/)
  })
})

function makeNode(overrides: Partial<IsolatedNodeSelection> = {}): IsolatedNodeSelection {
  return {
    tag: 'p',
    idAttr: 'hero',
    sourceRange: { start: 10, end: 42 },
    nodeFingerprint: 'fp-1',
    dynamicReadonly: false,
    textPreview: '<p id="hero">hello</p>',
    ...overrides,
  }
}

describe('Q02R5-07 C04 isolated selection message sender', () => {
  test('outer overlay posts nonce-bound muse:isolated-selection messages', () => {
    const node = makeNode()
    const sent: Array<{ message: unknown; origin: string }> = []
    const fakeWindow = {
      postMessage: (message: unknown, origin: string) => sent.push({ message, origin }),
    }
    postIsolatedSelectionMessage(node, 'nonce-abc', fakeWindow, 'https://app.example')
    expect(sent).toHaveLength(1)
    expect(sent[0]?.origin).toBe('https://app.example')
    expect(sent[0]?.message).toEqual({
      type: 'muse:isolated-selection',
      nonce: 'nonce-abc',
      selection: node,
    })
    // Blank nonce or malformed selection must not post.
    postIsolatedSelectionMessage(node, '', fakeWindow, 'https://app.example')
    postIsolatedSelectionMessage({ ...node, nodeFingerprint: '' }, 'nonce-abc', fakeWindow)
    expect(sent).toHaveLength(1)
  })

  test('parser validates nonce/shape and canonical backend node', () => {
    const node = makeNode()
    const payload = { type: 'muse:isolated-selection', nonce: 'nonce-abc', selection: node }
    expect(isIsolatedNodeSelection(node)).toBe(true)
    expect(isIsolatedNodeSelection({ ...node, sourceRange: { start: 5, end: 2 } })).toBe(false)
    expect(parseIsolatedSelectionMessage(payload, 'nonce-abc', [node])).toEqual(node)
    expect(parseIsolatedSelectionMessage(payload, 'nonce-wrong', [node])).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, type: 'other' }, 'nonce-abc', [node])).toBeNull()
    const forged = makeNode({ nodeFingerprint: 'fp-forged' })
    expect(parseIsolatedSelectionMessage({ ...payload, selection: forged }, 'nonce-abc', [node])).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, selection: forged }, 'nonce-abc')).toEqual(forged)
    expect(parseIsolatedSelectionMessage(payload, 'nonce-abc', [])).toBeNull()
  })
})

describe('Q02R5-11 F07 custom type key normalization', () => {
  test('custom artifact type keys are trimmed/lowercased before registering or displaying', () => {
    expect(normalizeCustomTypeKey('  Brief_Card  ')).toBe('brief_card')
    expect(normalizeCustomTypeKey('\tstory-board\n')).toBe('story-board')
    expect(normalizeCustomTypeKey('   ')).toBe('')
  })
})

describe('Q02R5 artifact data event + list refresh', () => {
  test('subscribeArtifactDataChanged receives events and unsubscribes cleanly', () => {
    const seen: string[] = []
    const unsubscribe = subscribeArtifactDataChanged((detail) => {
      seen.push(`${detail.kind}:${detail.datasetArtifactId ?? detail.artifactId ?? ''}`)
    })
    notifyArtifactDataChanged({ kind: 'datasetUpdated', datasetArtifactId: 'sheet-1' })
    notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'chart-1' })
    unsubscribe()
    notifyArtifactDataChanged({ kind: 'datasetUpdated', datasetArtifactId: 'sheet-2' })
    expect(seen).toEqual(['datasetUpdated:sheet-1', 'artifactUpdated:chart-1'])
  })

  test('controller selectArtifact refreshes the artifact list and emits selection', async () => {
    let listCalls = 0
    const listAccepted: Array<{ ids: string[]; selectedId: string | null }> = []
    const doc = { ...makeDoc({ id: 'art-new', versionId: 'v-new', content: '{"pngBase64":"AA"}' }), type: 'image' }
    const controller = createPreviewRecoveryController({
      listArtifacts: async () => {
        listCalls += 1
        return [
          { id: 'art-old', title: '旧', type: 'markdown' },
          { id: 'art-new', title: '新', type: 'image' },
        ]
      },
      readArtifact: async (artifactId) =>
        artifactId === 'art-new'
          ? (doc as never)
          : ({ id: 'art-old', conversationId: 'conv-1', title: '旧', type: 'markdown', versionId: 'v-old', versionNumber: 1, content: '# old' } as never),
      registerHtml: async () => ({ id: 'reg', url: 'http://preview/reg' }),
      releaseHtml: () => {},
      sanitizeSvg: () => ({ safe: true, srcDoc: '' }),
      clock: { now: () => 0, setTimeout: () => 1, clearTimeout: () => {} },
      onListAccepted: (_conversationId, list, selectedId) => {
        listAccepted.push({ ids: list.map((item) => item.id), selectedId })
      },
    })
    await controller.openConversation('conv-1')
    await controller.selectArtifact('art-new')
    expect(listCalls).toBeGreaterThanOrEqual(2)
    expect(listAccepted.at(-1)).toEqual({ ids: ['art-old', 'art-new'], selectedId: 'art-new' })
    expect(controller.getSnapshot().activeArtifactId).toBe('art-new')
    expect(controller.getSnapshot().displayedVersionId).toBe('v-new')
    controller.dispose()
  })
})
