/**
 * RB01 · 固定、排序、恢复及并排画布标签（真实前端行为测试）
 * 覆盖：默认标签区收起、标签拖动重排、窄视口并排单栏显示，以及多作品标签计数入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { ArtifactPanel } from '@/features/artifact/artifact-panel'
import { reorderTabIds, shouldShowNarrowPane } from '@/features/artifact/tab-order'
import type {
  ArtifactDocument,
  ArtifactSummary,
  ArtifactVersion,
} from '@/lib/contract'

function makeSummary(id: string, title: string): ArtifactSummary {
  return {
    id,
    conversationId: 'conv-b01',
    type: 'markdown',
    title,
    currentVersionId: `ver-${id}`,
    updatedAt: 1_766_000_000_000,
  }
}

function makeDocument(id: string, title: string): ArtifactDocument {
  return {
    id,
    conversationId: 'conv-b01',
    type: 'markdown',
    title,
    versionId: `ver-${id}`,
    versionNumber: 1,
    parentVersionId: null,
    source: 'assistant',
    messageId: null,
    language: null,
    content: `# ${title}`,
    sha256: 'sha',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
  }
}

function makeVersion(id: string, title: string): ArtifactVersion {
  return {
    id: `ver-${id}`,
    versionNumber: 1,
    parentId: null,
    source: 'assistant',
    messageId: null,
    language: null,
    title,
    changeSummary: null,
    revertedFromVersionId: null,
    sha256: 'sha',
    createdAt: 1_766_000_000_000,
  }
}

describe('RB01 · 画布标签页固定、排序、恢复与并排（真实前端行为）', () => {
  test('标签重排保持全部标签并在未知源/目标时安全不变，窄视口并排仅显示当前栏', () => {
    expect(reorderTabIds(['art-2', 'art-1', 'art-3'], 'art-3', 'art-2')).toEqual([
      'art-3',
      'art-2',
      'art-1',
    ])
    expect(reorderTabIds(['art-2', 'art-1'], 'art-1', 'art-1')).toEqual(['art-2', 'art-1'])
    expect(reorderTabIds(['art-2', 'art-1'], 'missing', 'art-1')).toEqual(['art-2', 'art-1'])

    // 宽视口始终显示双栏；窄视口并排时只显示当前激活栏。
    expect(shouldShowNarrowPane(false, true, true, 'secondary', 'primary')).toBe(true)
    expect(shouldShowNarrowPane(true, true, true, 'secondary', 'primary')).toBe(false)
    expect(shouldShowNarrowPane(true, true, true, 'secondary', 'secondary')).toBe(true)
    expect(shouldShowNarrowPane(true, false, true, 'secondary', 'primary')).toBe(true)
    expect(shouldShowNarrowPane(true, true, false, 'primary', 'secondary')).toBe(true)
  })

  test('画布默认收起标签区，多作品仅显示可展开的标签计数入口', () => {
    const artifacts = [
      makeSummary('art-2', '方案 B'),
      makeSummary('art-1', '方案 A'),
      makeSummary('art-3', '方案 C'),
    ]
    const current = makeDocument('art-1', '方案 A')
    const noop = () => {}

    const html = renderToStaticMarkup(
      createElement(ArtifactPanel, {
        loading: false,
        error: null,
        artifacts,
        activeId: 'art-1',
        current,
        displayed: current,
        versions: [makeVersion('art-1', '方案 A')],
        expanded: false,
        onToggleExpand: noop,
        onRetryLoad: noop,
        onSelect: noop,
        onSelectVersion: noop,
        onSave: async () => current,
        onRevert: async () => {},
        onClose: noop,
        conversationId: 'conv-b01',
      }),
    )

    expect(html).toContain('标签(3)')
    expect(html).toContain('aria-label="展开画布标签栏"')
    expect(html).toContain('aria-expanded="false"')
    expect(html).not.toContain('role="tablist"')
    expect(html).not.toContain('并排对比')
  })
})
