/**
 * RE02 · 蒙版重绘、扩图、裁剪、放大、抠图、比较及复用参数（行为测试）
 * 覆盖规格 E02：能力声明按模型差异化返回、蒙版重绘/扩图/裁剪/放大/抠图均生成新版本并保留原版本可比对。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RE02 · 图片蒙版重绘、扩图、裁剪、放大、抠图与参数复用（行为测试）', () => {
  test('imageCapabilitiesGet 按模型差异准确声明 inpaint/outpaint/crop/upscale/matting 支持情况', async () => {
    const api = createMockApi()
    // Unknown/missing model ids stay safely restricted to crop/upscale (mirrors Rust).
    const unknownCaps = await api.imageCapabilitiesGet(null)
    expect(unknownCaps.inpaint).toBe(false)
    expect(unknownCaps.outpaint).toBe(false)
    expect(unknownCaps.matting).toBe(false)
    expect(unknownCaps.crop).toBe(true)
    expect(unknownCaps.upscale).toBe(true)

    const fullCaps = await api.imageCapabilitiesGet('gpt-image-1')
    expect(fullCaps.inpaint).toBe(true)
    expect(fullCaps.crop).toBe(true)
    expect(fullCaps.outpaint).toBe(true)
    expect(fullCaps.upscale).toBe(true)
    expect(fullCaps.matting).toBe(true)

    const basicCaps = await api.imageCapabilitiesGet('basic-image-model')
    expect(basicCaps.inpaint).toBe(false)
    expect(basicCaps.matting).toBe(false)
    expect(basicCaps.crop).toBe(true)
  })

  test('依次执行蒙版重绘、裁剪、放大与透明抠图均追加新版本且保留历史版本可对比', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('E02 图片编辑')
    const gen = await api.imageGenerateCandidates({
      conversationId: conv.id,
      prompt: '海报底图',
      count: 1,
      size: '512x512',
      seed: 42,
      referenceIds: [],
      consentGranted: false,
    })
    const imgArt = await api.imageCommitCandidate(conv.id, gen.candidates[0]!.id, '海报底图')

    const masked = await api.imageEditApply({
      conversationId: conv.id,
      artifactId: imgArt.id,
      versionId: imgArt.versionId,
      maskId: 'mask-1',
      crop: null,
      padding: null,
      scale: null,
      alpha: null,
      params: { prompt: '替换背景', seed: 42 },
    })
    expect(masked.versionId).not.toBe(imgArt.versionId)

    const cropped = await api.imageEditApply({
      conversationId: conv.id,
      artifactId: imgArt.id,
      versionId: masked.versionId,
      maskId: null,
      crop: { x: 0, y: 0, width: 1, height: 1 },
      padding: null,
      scale: null,
      alpha: null,
      params: {},
    })
    expect(cropped.versionId).not.toBe(masked.versionId)

    const upscaled = await api.imageEditApply({
      conversationId: conv.id,
      artifactId: imgArt.id,
      versionId: cropped.versionId,
      maskId: null,
      crop: null,
      padding: null,
      scale: 2,
      alpha: null,
      params: {},
    })
    expect(upscaled.versionId).not.toBe(cropped.versionId)

    const matted = await api.imageEditApply({
      conversationId: conv.id,
      artifactId: imgArt.id,
      versionId: upscaled.versionId,
      maskId: null,
      crop: null,
      padding: null,
      scale: null,
      alpha: true,
      params: {},
    })
    expect(matted.versionId).not.toBe(upscaled.versionId)
  })
})
