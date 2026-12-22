/**
 * RC03 · 区域批注、批量提案、逐项取舍与恢复（真实前端行为测试）
 * 覆盖规格 C03：三条批注批处理、接受/拒绝/保留分项取舍、版本冲突不覆盖、预览不改写当前稿并可生成新版本。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { buildPreviewAfterDoc, ProposalPreviewCard } from '@/features/artifact/proposal-preview-card'
import { parseCompositionSpec } from '@/features/artifact/spec'
import {
  canonicalJson,
  findCompositionNodeById,
  sha256Hex,
  splitMarkdownBlocks,
} from '@/features/artifact/target-locator'
import type { ArtifactDocument, ArtifactEditProposal } from '@/lib/contract'

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-c03',
    conversationId: 'conv-c03',
    type: 'markdown',
    title: '方案稿',
    versionId: 'ver-c03-1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'assistant',
    messageId: null,
    language: null,
    content: '# 标题\n\n第一段\n\n第二段\n\n第三段',
    sha256: 'sha-c03',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    ...overrides,
  }
}

function makeProposal(overrides: Partial<ArtifactEditProposal> = {}): ArtifactEditProposal {
  return {
    id: 'prop-c03-1',
    conversationId: 'conv-c03',
    artifactId: 'art-c03',
    baseVersionId: 'ver-c03-1',
    target: { kind: 'markdownParagraph', startLine: 3, endLine: 3 },
    originalHash: 'hash-old',
    originalFragment: '第一段',
    proposedFragment: '第一段（精简）',
    proposedTitle: null,
    changeSummary: '精简标题区',
    requestId: null,
    callId: null,
    status: 'pending',
    resultVersionId: null,
    createdAt: 1,
    resolvedAt: null,
    ...overrides,
  }
}

describe('RC03 · 区域批注、批量提案与分项接受拒绝及冲突保护（真实前端行为）', () => {
  test('区域批注可映射到精确 Markdown 行范围，规范 JSON 与 SHA-256 对修改片段稳定且可区分', async () => {
    const markdown = '# 标题\n\n第一段\n\n第二段\n\n第三段'
    const blocks = splitMarkdownBlocks(markdown)

    expect(blocks.map((block) => block.kind)).toEqual(['heading', 'paragraph', 'paragraph', 'paragraph'])
    expect(blocks.map((block) => block.startLine)).toEqual([1, 3, 5, 7])
    expect(blocks.map((block) => block.endLine)).toEqual([1, 3, 5, 7])
    expect(blocks.map((block) => block.occurrenceIndex)).toEqual([0, 0, 0, 0])
    expect(blocks[1]?.rawText).toBe('第一段')
    expect(blocks[3]?.rawText).toBe('第三段')

    expect(canonicalJson({ z: 1, a: { d: true, b: [2, 1] } })).toBe('{"a":{"b":[2,1],"d":true},"z":1}')
    const firstHash = await sha256Hex('第一段')
    const secondHash = await sha256Hex('第二段改写')
    expect(firstHash).toMatch(/^[0-9a-f]{64}$/)
    expect(firstHash).not.toBe(secondHash)
  })

  test('三条区域批注批量提案展示逐项取舍，版本冲突时禁止覆盖当前版本但仍保留拒绝入口', () => {
    const doc = makeDoc()
    const first = makeProposal({
      id: 'prop-c03-1',
      target: { kind: 'markdownParagraph', startLine: 3, endLine: 3 },
      originalFragment: '第一段',
      proposedFragment: '第一段（精简）',
      changeSummary: '精简标题区',
    })
    const second = makeProposal({
      id: 'prop-c03-2',
      target: { kind: 'markdownParagraph', startLine: 5, endLine: 5 },
      originalFragment: '第二段',
      proposedFragment: '第二段改写',
      changeSummary: '改写第二段',
    })
    const third = makeProposal({
      id: 'prop-c03-3',
      target: { kind: 'markdownParagraph', startLine: 7, endLine: 7 },
      originalFragment: '第三段',
      proposedFragment: '第三段备选',
      changeSummary: '保留待审',
    })

    const html = renderToStaticMarkup(
      createElement(ProposalPreviewCard, {
        proposal: first,
        currentDoc: doc,
        busy: false,
        onApprove: async () => {},
        onReject: async () => {},
        batchProposals: [first, second, third],
        onResolveBatch: async () => {},
      }),
    )

    expect(html).toContain('待确认修改 · 第 3 行段落')
    expect(html).toContain('批量提案逐项取舍 (3 项)')
    expect(html).toContain('提交批量取舍')
    expect(html).toContain('第 5 行段落')
    expect(html).toContain('第 7 行段落')
    expect(html).toContain('第一段（精简）')
    expect((html.match(/>接受</g) ?? []).length).toBe(3)
    expect((html.match(/>拒绝</g) ?? []).length).toBe(4)
    expect((html.match(/>保留</g) ?? []).length).toBe(3)
    expect(buttonAttrs(html, '提交批量取舍')).not.toContain('disabled=""')

    const staleHtml = renderToStaticMarkup(
      createElement(ProposalPreviewCard, {
        proposal: { ...first, baseVersionId: 'ver-c03-old' },
        currentDoc: { ...doc, versionId: 'ver-c03-2' },
        busy: false,
        onApprove: async () => {},
        onReject: async () => {},
        batchProposals: [first, second, third],
        onResolveBatch: async () => {},
      }),
    )

    expect(staleHtml).toContain(
      '基准版本已过期，已禁止覆盖当前版本；请重新选择目标后再发起修改。',
    )
    expect(buttonAttrs(staleHtml, '接受并生成新版')).toContain('disabled=""')
    expect(buttonAttrs(staleHtml, '提交批量取舍')).toContain('disabled=""')
    expect(buttonAttrs(staleHtml, '拒绝')).not.toContain('disabled=""')
    expect(staleHtml).not.toContain('提案预览模式')
  })

  test('内存预览基于当前稿生成候选新内容且不修改原稿，整篇与组合节点替换均可定位校验', () => {
    const currentDoc = makeDoc()
    const wholeProposal = makeProposal({
      target: { kind: 'wholeDocument' },
      originalFragment: currentDoc.content,
      proposedFragment: '# 精简标题\n\n第一段\n\n第三段',
      proposedTitle: '方案稿（精简）',
      changeSummary: '整体精简',
    })

    const afterWhole = buildPreviewAfterDoc(currentDoc, wholeProposal)
    expect(afterWhole).not.toBeNull()
    expect(afterWhole?.id).toBe(currentDoc.id)
    expect(afterWhole?.versionId).toBe(currentDoc.versionId)
    expect(afterWhole?.title).toBe('方案稿（精简）')
    expect(afterWhole?.content).toBe('# 精简标题\n\n第一段\n\n第三段')
    expect(currentDoc.title).toBe('方案稿')
    expect(currentDoc.content).toBe('# 标题\n\n第一段\n\n第二段\n\n第三段')

    const compositionDoc = makeDoc({
      type: 'composition',
      title: '视觉稿',
      content: JSON.stringify({
        schemaVersion: 1,
        root: {
          id: 'page-1',
          type: 'Page',
          title: '页面',
          children: [
            { id: 'heading-1', type: 'Heading', level: 1, text: '原标题' },
            { id: 'text-1', type: 'Text', text: '第一段' },
            { id: 'text-2', type: 'Text', text: '第二段' },
          ],
        },
      }),
    })
    const nodeProposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'text-2' },
      originalFragment: JSON.stringify({ id: 'text-2', type: 'Text', text: '第二段' }),
      proposedFragment: JSON.stringify({ id: 'text-2', type: 'Text', text: '第二段改写' }),
    })
    const afterComposition = buildPreviewAfterDoc(compositionDoc, nodeProposal)
    expect(afterComposition).not.toBeNull()
    const parsed = parseCompositionSpec(afterComposition!.content)
    expect(parsed.ok).toBe(true)
    if (parsed.ok) {
      expect(findCompositionNodeById(parsed.value, 'heading-1')).toMatchObject({ text: '原标题' })
      expect(findCompositionNodeById(parsed.value, 'text-1')).toMatchObject({ text: '第一段' })
      expect(findCompositionNodeById(parsed.value, 'text-2')).toMatchObject({ text: '第二段改写' })
    }

    expect(
      buildPreviewAfterDoc(
        currentDoc,
        makeProposal({
          target: { kind: 'markdownParagraph', startLine: 3, endLine: 3 },
          proposedFragment: '第一段改写',
        }),
      ),
    ).toBeNull()
  })
})
