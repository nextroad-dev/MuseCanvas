import { describe, expect, test } from 'bun:test'
import type { ArtifactDocument, ArtifactEditProposal } from '../src/lib/contract'
import { buildPreviewAfterDoc } from '../src/features/artifact/proposal-preview-card'

function makeDoc(overrides: Partial<ArtifactDocument> & { content: string }): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'composition',
    title: '复盘报告',
    versionId: 'ver-1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'agent',
    messageId: null,
    language: null,
    sha256: '',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 0,
    ...overrides,
  }
}

function makeProposal(
  overrides: Partial<ArtifactEditProposal> & { target: ArtifactEditProposal['target']; proposedFragment: string },
): ArtifactEditProposal {
  return {
    id: 'prop-1',
    conversationId: 'conv-1',
    artifactId: 'art-1',
    baseVersionId: 'ver-1',
    originalHash: '',
    originalFragment: 'old',
    proposedTitle: null,
    changeSummary: '局部修改',
    requestId: null,
    callId: null,
    status: 'pending',
    resultVersionId: null,
    createdAt: 0,
    resolvedAt: null,
    ...overrides,
  }
}

describe('buildPreviewAfterDoc (WS-3)', () => {
  test('v2 composition replaces the pool component and leaves layout/tray intact', () => {
    const raw = {
      schemaVersion: 2,
      components: {
        trend: {
          name: '收入趋势',
          type: 'Chart',
          props: { spec: { schemaVersion: 1, kind: 'line', title: '收入趋势' } },
        },
        notes: {
          name: '备注',
          type: 'Markdown',
          props: { content: '保持不变' },
        },
      },
      layout: {
        id: 'p',
        type: 'Page',
        children: [{ ref: 'trend' }, { ref: 'notes' }],
      },
      tray: [],
    }
    const doc = makeDoc({ content: JSON.stringify(raw) })
    const proposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'trend' },
      proposedFragment: JSON.stringify({
        id: 'trend',
        type: 'Chart',
        spec: { schemaVersion: 1, kind: 'bar', title: '收入趋势（柱状）' },
      }),
    })

    const after = buildPreviewAfterDoc(doc, proposal)
    expect(after).not.toBeNull()
    const parsed = JSON.parse(after!.content) as typeof raw
    expect(parsed.schemaVersion).toBe(2)
    expect(parsed.components.trend.type).toBe('Chart')
    expect(parsed.components.trend.props).toEqual({
      spec: { schemaVersion: 1, kind: 'bar', title: '收入趋势（柱状）' },
    })
    // Sibling and layout must not be touched.
    expect(parsed.components.notes).toEqual(raw.components.notes)
    expect(parsed.layout).toEqual(raw.layout)
  })

  test('v2 pool keeps a proposed top-level name out of props and preserves it', () => {
    const raw = {
      schemaVersion: 2,
      components: {
        trend: {
          name: '旧标题',
          type: 'Chart',
          props: { spec: { schemaVersion: 1, kind: 'line' } },
        },
      },
      layout: { id: 'p', type: 'Page', children: [{ ref: 'trend' }] },
      tray: [],
    }
    const doc = makeDoc({ content: JSON.stringify(raw) })
    const proposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'trend' },
      proposedFragment: JSON.stringify({
        id: 'trend',
        type: 'Chart',
        name: '新标题',
        spec: { schemaVersion: 1, kind: 'bar' },
      }),
    })

    const after = buildPreviewAfterDoc(doc, proposal)
    expect(after).not.toBeNull()
    const parsed = JSON.parse(after!.content) as typeof raw
    const entry = parsed.components.trend
    expect(entry.name).toBe('新标题')
    expect(entry.type).toBe('Chart')
    expect(entry.props).toEqual({ spec: { schemaVersion: 1, kind: 'bar' } })
    expect(entry.props).not.toHaveProperty('name')
    expect(entry.props).not.toHaveProperty('id')
    expect(entry.props).not.toHaveProperty('type')
  })

  test('v1 composition replaces the target node in the root tree and keeps siblings', () => {
    const raw = {
      schemaVersion: 1,
      root: {
        id: 'page',
        type: 'Page',
        children: [
          { id: 'trend', type: 'Chart', spec: { kind: 'line' } },
          { id: 'notes', type: 'Markdown', content: '保持不变' },
        ],
      },
    }
    const doc = makeDoc({ content: JSON.stringify(raw) })
    const proposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'trend' },
      proposedFragment: JSON.stringify({ id: 'trend', type: 'Chart', spec: { kind: 'bar' } }),
    })

    const after = buildPreviewAfterDoc(doc, proposal)
    expect(after).not.toBeNull()
    const parsed = JSON.parse(after!.content)
    expect(parsed.root.children[0]).toEqual({ id: 'trend', type: 'Chart', spec: { kind: 'bar' } })
    expect(parsed.root.children[1]).toEqual(raw.root.children[1])
  })

  test('whole-document target replaces content and applies optional title', () => {
    const doc = makeDoc({ type: 'markdown', content: '旧正文' })
    const proposal = makeProposal({
      target: { kind: 'wholeDocument' },
      proposedFragment: '新正文',
      proposedTitle: '新标题',
    })
    const after = buildPreviewAfterDoc(doc, proposal)
    expect(after?.content).toBe('新正文')
    expect(after?.title).toBe('新标题')
  })

  test('line-level targets cannot produce a visual preview document', () => {
    const doc = makeDoc({ type: 'code', content: 'const a = 1' })
    const proposal = makeProposal({
      target: { kind: 'codeLines', startLine: 1, endLine: 1 },
      proposedFragment: 'const a = 2',
    })
    expect(buildPreviewAfterDoc(doc, proposal)).toBeNull()
  })

  test('malformed current document returns null instead of throwing', () => {
    const doc = makeDoc({ content: '{ not valid json' })
    const proposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'trend' },
      proposedFragment: '{}',
    })
    expect(buildPreviewAfterDoc(doc, proposal)).toBeNull()
  })

  test('missing v2 pool component returns null', () => {
    const raw = {
      schemaVersion: 2,
      components: {},
      layout: { id: 'p', type: 'Page', children: [] },
      tray: [],
    }
    const doc = makeDoc({ content: JSON.stringify(raw) })
    const proposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'missing' },
      proposedFragment: JSON.stringify({ id: 'missing', type: 'Markdown', content: 'x' }),
    })
    expect(buildPreviewAfterDoc(doc, proposal)).toBeNull()
  })
})
