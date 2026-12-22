/**
 * RE01 · 原生生成图片、参考图和多候选（真实前端行为测试）
 * 覆盖：PNG 载荷解析、候选入库后的列表刷新与显式选中、以及图片视图的预览/多候选生成表单入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  ImageArtifactView,
  notifyImageArtifactCommitted,
  parseImagePngBase64,
} from '@/features/artifact/image'
import type { ArtifactDocument } from '@/lib/contract'

function makeArtifact(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-e01',
    conversationId: 'conv-e01',
    messageId: null,
    type: 'image',
    title: '主海报定稿',
    language: null,
    content: '{}',
    versionId: 'ver-e01-1',
    versionNumber: 1,
    versionCount: 1,
    source: 'assistant',
    sha256: 'sha-e01',
    changeSummary: null,
    parentVersionId: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    updatedAt: 1_766_000_000_000,
    ...overrides,
  } as ArtifactDocument
}

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

describe('RE01 · 原生图片生成、参考图与多候选入库（真实前端行为）', () => {
  test('解析图片作品中的 PNG 载荷并拒绝缺失或非法内容', () => {
    const png = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0k'
    expect(parseImagePngBase64(JSON.stringify({ pngBase64: png, seed: 2026 }))).toBe(png)
    expect(parseImagePngBase64(JSON.stringify({ pngBase64: '' }))).toBeNull()
    expect(parseImagePngBase64(JSON.stringify({ pngBase64: 123 }))).toBeNull()
    expect(parseImagePngBase64('not-json')).toBeNull()
  })

  test('候选入库后同时通知刷新作品列表并显式选中新作品', () => {
    const committed = makeArtifact({ id: 'art-image-committed', title: '主海报定稿' })
    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []

    notifyImageArtifactCommitted(committed, {
      onUpdated: (doc) => updated.push(doc),
      onSelectArtifact: (doc) => selected.push(doc),
    })

    expect(updated).toEqual([committed])
    expect(selected).toEqual([committed])
  })

  test('图片视图展示 PNG 预览、提示词与多候选生成表单，缺少提示词/模型时阻止发起', () => {
    const artifact = makeArtifact({
      content: JSON.stringify({
        prompt: '水墨山水海报',
        modelId: 'img-model',
        seed: 2026,
        pngBase64: 'AAAA',
      }),
    })
    const html = renderToStaticMarkup(createElement(ImageArtifactView, { artifact }))

    expect(html).toContain('data:image/png;base64,AAAA')
    expect(html).toContain('提示词：水墨山水海报')
    expect(html).toContain('生成多候选')
    expect(html).toContain('支持参考图')
    expect(buttonAttrs(html, '生成多候选')).not.toContain('disabled=""')

    const emptyHtml = renderToStaticMarkup(
      createElement(ImageArtifactView, { artifact: makeArtifact({ content: '{}' }) }),
    )
    expect(emptyHtml).toContain('暂无可预览的图像数据')
    expect(buttonAttrs(emptyHtml, '生成多候选')).toContain('disabled=""')
  })
})
