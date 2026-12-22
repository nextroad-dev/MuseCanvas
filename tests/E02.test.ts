/**
 * RE02 · 蒙版重绘、扩图、裁剪、放大、抠图、比较及复用参数（真实前端行为测试）
 * 覆盖：模型能力下限与合并不越权、前后对比保留不同图像、受限能力下编辑按钮按能力禁用。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  imageCapabilityFloor,
  ImageArtifactView,
  imageModelSupportsAdvancedEdits,
  mergeImageCapabilities,
  resolveCompareBeforeImage,
} from '@/features/artifact/image'
import type { ArtifactDocument } from '@/lib/contract'

const ALL_CAPABILITIES = {
  inpaint: true,
  outpaint: true,
  crop: true,
  upscale: true,
  matting: true,
}

function makeImageArtifact(content: Record<string, unknown>): ArtifactDocument {
  return {
    id: 'art-e02',
    conversationId: 'conv-e02',
    messageId: null,
    type: 'image',
    title: '海报底图',
    language: null,
    content: JSON.stringify(content),
    versionId: 'ver-e02-1',
    versionNumber: 1,
    versionCount: 1,
    source: 'assistant',
    sha256: 'sha-e02',
    changeSummary: null,
    parentVersionId: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    updatedAt: 1_766_000_000_000,
  } as ArtifactDocument
}

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

describe('RE02 · 图片编辑能力、前后对比与参数复用（真实前端行为）', () => {
  test('未知/基础模型保持受限能力下限，已知模型也不会被远端授予超出下限的能力', () => {
    expect(imageModelSupportsAdvancedEdits('gpt-image-1')).toBe(true)
    expect(imageModelSupportsAdvancedEdits('basic-image-model')).toBe(false)
    expect(imageModelSupportsAdvancedEdits('unknown-model')).toBe(false)
    expect(imageModelSupportsAdvancedEdits(undefined)).toBe(false)

    expect(imageCapabilityFloor(null)).toEqual({
      inpaint: false,
      outpaint: false,
      crop: true,
      upscale: true,
      matting: false,
    })
    expect(mergeImageCapabilities(null, ALL_CAPABILITIES)).toEqual({
      inpaint: false,
      outpaint: false,
      crop: true,
      upscale: true,
      matting: false,
    })
    expect(mergeImageCapabilities('basic-image-model', ALL_CAPABILITIES)).toEqual({
      inpaint: false,
      outpaint: false,
      crop: true,
      upscale: true,
      matting: false,
    })
    expect(mergeImageCapabilities('gpt-image-1', ALL_CAPABILITIES)).toEqual(ALL_CAPABILITIES)
    expect(
      mergeImageCapabilities('gpt-image-1', { ...ALL_CAPABILITIES, outpaint: false }).outpaint,
    ).toBe(false)
  })

  test('前后对比只在编辑成功后推进 before，且绝不保留与当前图相同的重复图', () => {
    const pngA = 'AAAA'
    const pngB = 'BBBB'
    const pngC = 'CCCC'
    const next = (png: string) => ({ content: JSON.stringify({ pngBase64: png }) })

    // 首次编辑成功：当前图成为可对比的 before。
    expect(resolveCompareBeforeImage(pngA, next(pngB), null)).toBe(pngA)
    // 无视觉变化时不设置 before === after。
    expect(resolveCompareBeforeImage(pngA, next(pngA), null)).toBeNull()
    // 上一次 before 已与当前图相同则丢弃，避免两侧重复。
    expect(resolveCompareBeforeImage(pngA, next(pngA), pngA)).toBeNull()
    // 后续编辑保留不同的历史 before。
    expect(resolveCompareBeforeImage(pngA, next(pngA), pngB)).toBe(pngB)
    expect(resolveCompareBeforeImage(pngB, next(pngC), pngA)).toBe(pngB)
    // 编辑结果缺少 PNG 时保持原 before，不覆盖成未验证数据。
    expect(resolveCompareBeforeImage(pngA, { content: '{}' }, pngB)).toBe(pngB)
  })

  test('未确认能力前仅开放裁剪/放大，蒙版重绘、扩图、抠图与前后对比保持禁用', () => {
    const html = renderToStaticMarkup(
      createElement(ImageArtifactView, {
        artifact: makeImageArtifact({
          prompt: '海报底图',
          modelId: 'gpt-image-1',
          width: 512,
          height: 512,
          pngBase64: 'AAAA',
        }),
      }),
    )

    expect(buttonAttrs(html, '蒙版重绘')).toContain('disabled=""')
    expect(buttonAttrs(html, '扩图')).toContain('disabled=""')
    expect(buttonAttrs(html, '抠图透明')).toContain('disabled=""')
    expect(buttonAttrs(html, '前后对比')).toContain('disabled=""')
    expect(buttonAttrs(html, '裁剪')).not.toContain('disabled=""')
    expect(buttonAttrs(html, '2× 放大')).not.toContain('disabled=""')
    expect(html).toContain('裁剪区域')
    expect(html).toContain('512×512')
  })
})
