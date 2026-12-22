/**
 * RA02 · 为版本命名、标里程碑并读差异摘要（真实前端行为测试）
 * 覆盖规格 A02：命名版本与里程碑元数据展示、差异摘要读取，以及历史版本切换保持只读与最新版本信息。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  createPreviewRecoveryController,
  type PreviewArtifactDoc,
  type PreviewClock,
  type PreviewRecoveryDeps,
} from '@/features/artifact/preview-recovery'
import type { ArtifactDiff, ArtifactDocument, ArtifactVersion } from '@/lib/contract'

function makeVersion(overrides: Partial<ArtifactVersion>): ArtifactVersion {
  return {
    id: 'ver-1',
    versionNumber: 1,
    parentId: null,
    source: 'agent',
    messageId: null,
    language: null,
    title: '策划书',
    changeSummary: null,
    revertedFromVersionId: null,
    sha256: 'sha-1',
    createdAt: 1_766_000_000_000,
    ...overrides,
  }
}

function makeDoc(overrides: Partial<ArtifactDocument>): ArtifactDocument {
  return {
    id: 'art-a02',
    conversationId: 'conv-a02',
    type: 'markdown',
    title: '策划书',
    versionId: 'ver-2',
    versionNumber: 2,
    parentVersionId: 'ver-1',
    source: 'user',
    messageId: null,
    language: null,
    content: '段落甲：新',
    sha256: 'sha-2',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    ...overrides,
  }
}

function createFakeClock(): PreviewClock {
  let now = 1000
  let seq = 0
  const timers = new Map<number, () => void>()
  return {
    now: () => now,
    setTimeout: (callback) => {
      const id = ++seq
      timers.set(id, callback)
      return id
    },
    clearTimeout: (id) => {
      timers.delete(id)
    },
  }
}

describe('RA02 · 版本命名、里程碑与差异摘要（真实前端行为）', () => {
  test('版本对比弹窗展示命名版本标签、差异摘要行统计、增删行与恢复入口', async () => {
    const ReactDOM = require('react-dom') as { createPortal: (children: unknown) => unknown }
    const originalCreatePortal = ReactDOM.createPortal
    const previousDocument = (globalThis as { document?: unknown }).document
    ReactDOM.createPortal = (children: unknown) => children
    ;(globalThis as { document?: unknown }).document = {
      body: { nodeType: 1 },
      documentElement: { dataset: {}, nodeType: 1 },
    }
    try {
      const { VersionCompareModal } = await import('@/features/artifact/version-compare-modal')
      const versions: ArtifactVersion[] = [
        makeVersion({ id: 'ver-1', versionNumber: 1, sha256: 'sha-1' }),
        makeVersion({
          id: 'ver-2',
          versionNumber: 2,
          parentId: 'ver-1',
          source: 'user',
          sha256: 'sha-2',
          label: '评审基线',
          milestone: true,
          changeSummary: '重写两段',
        }),
        makeVersion({
          id: 'ver-3',
          versionNumber: 3,
          parentId: 'ver-2',
          source: 'user',
          sha256: 'sha-3',
        }),
      ]
      const toDoc = makeDoc({ versionId: 'ver-3', versionNumber: 3, content: '段落甲：新\n段落丙：增补', sha256: 'sha-3' })
      const diff: ArtifactDiff = {
        artifactId: 'art-a02',
        artifactType: 'markdown',
        fromVersionId: 'ver-2',
        fromVersionNumber: 2,
        toVersionId: 'ver-3',
        toVersionNumber: 3,
        fromTitle: '策划书',
        toTitle: '策划书',
        identical: false,
        lines: [
          { kind: 'removed', fromLine: 1, toLine: null, text: '段落甲：旧' },
          { kind: 'added', fromLine: null, toLine: 1, text: '段落甲：新' },
          { kind: 'added', fromLine: null, toLine: 2, text: '段落丙：增补' },
        ],
        nodes: [],
      }

      const html = renderToStaticMarkup(
        createElement(VersionCompareModal, {
          open: true,
          artifactTitle: '策划书',
          versions,
          fromVersionId: 'ver-2',
          toVersionId: 'ver-3',
          fromDoc: makeDoc({ versionId: 'ver-2', versionNumber: 2, content: '段落甲：旧' }),
          toDoc,
          diff,
          loading: false,
          error: null,
          currentVersionId: 'ver-3',
          reverting: false,
          onChangeFromVersion: () => {},
          onChangeToVersion: () => {},
          onRestoreVersion: async () => {},
          onClose: () => {},
        }),
      )

      expect(html).toContain('版本对比 · 策划书')
      expect(html).toContain('v2 · 评审基线')
      expect(html).toContain('v3 (当前)')
      expect(html).toContain('+2 / -1')
      expect(html).toContain('段落甲：旧')
      expect(html).toContain('段落甲：新')
      expect(html).toContain('段落丙：增补')
      expect(html).toContain('恢复 v2')
    } finally {
      ReactDOM.createPortal = originalCreatePortal
      ;(globalThis as { document?: unknown }).document = previousDocument
    }
  })

  test('切换历史版本保持最新版本与只读状态，读取失败提示版本标签且不丢失已显示内容', async () => {
    const v1 = makeDoc({
      versionId: 'ver-1',
      versionNumber: 1,
      content: '段落甲：旧\n段落乙：旧',
      sha256: 'sha-1',
    })
    const v2 = makeDoc({
      versionId: 'ver-2',
      versionNumber: 2,
      content: '段落甲：新\n段落乙：新',
      sha256: 'sha-2',
      changeSummary: '重写两段',
    })
    const docs = new Map<string, PreviewArtifactDoc>([
      ['ver-1', { ...v1, type: 'markdown' }],
      ['ver-2', { ...v2, type: 'markdown' }],
    ])
    const deps: PreviewRecoveryDeps = {
      listArtifacts: async () => [{ id: 'art-a02', title: '策划书', type: 'markdown' }],
      readArtifact: async (_artifactId, versionId) => {
        if (versionId === 'ver-missing') throw new Error('版本不可读')
        const doc = versionId ? docs.get(versionId) : docs.get('ver-2')
        if (!doc) throw new Error('版本不存在')
        return doc
      },
      registerHtml: async () => ({ id: 'reg-1', url: 'http://preview.local/1' }),
      releaseHtml: () => {},
      sanitizeSvg: () => ({ safe: true, srcDoc: '' }),
      clock: createFakeClock(),
      initialHistoryVersionIds: ['ver-1', 'ver-2'],
      formatVersionLabel: (id) => (id === 'ver-missing' ? '丢失版本' : id),
    }
    const controller = createPreviewRecoveryController(deps)

    await controller.openConversation('conv-a02')
    expect(controller.getSnapshot().displayedVersionId).toBe('ver-2')
    expect(controller.getSnapshot().latestVersionId).toBe('ver-2')
    expect(controller.getSnapshot().displayedReadOnly).toBe(false)
    expect(controller.getSnapshot().historyVersionIds).toEqual(['ver-1', 'ver-2'])

    await controller.selectVersion('ver-1')
    const historical = controller.getSnapshot()
    expect(historical.displayedVersionId).toBe('ver-1')
    expect(historical.latestVersionId).toBe('ver-2')
    expect(historical.displayedReadOnly).toBe(true)
    expect(historical.displayedContent).toBe('段落甲：旧\n段落乙：旧')

    await controller.selectVersion('ver-missing')
    const failed = controller.getSnapshot()
    expect(failed.stage).toBe('error')
    expect(failed.failedVersionId).toBe('ver-missing')
    expect(failed.errorMessage).toContain('丢失版本 读取失败：版本不可读')
    expect(failed.displayedVersionId).toBe('ver-1')
    expect(failed.displayedContent).toBe('段落甲：旧\n段落乙：旧')
    expect(failed.historyVersionIds).toEqual(['ver-1', 'ver-2'])
  })
})
