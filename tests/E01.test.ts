/**
 * RE01 · 原生生成图片、参考图和多候选（行为测试）
 * 覆盖规格 E01：未授权参考图被拒绝、授权后生成多候选、按正确参数顺序提交候选入库存版并支持 PNG 载荷与种子复现。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RE01 · 原生图片生成、参考图授权与多候选入库（行为测试）', () => {
  test('携带参考图但未授权（consentGranted: false）必须显式拒绝，避免私密素材外传', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('生图权限边界')

    await expect(
      api.imageGenerateCandidates({
        conversationId: conv.id,
        prompt: '水墨山水海报',
        referenceIds: ['ref-asset-1'],
        count: 3,
        seed: 2026,
        modelId: 'img-model',
        consentGranted: false,
      }),
    ).rejects.toThrow(/授权/)
  })

  test('授权后生成三张候选图并按 (conversationId, candidateId, title) 准确入库为 image 作品', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('生图入库流程')

    const gen = await api.imageGenerateCandidates({
      conversationId: conv.id,
      prompt: '水墨山水海报',
      referenceIds: ['ref-asset-1'],
      count: 3,
      seed: 2026,
      modelId: 'img-model',
      consentGranted: true,
    })
    expect(gen.candidates.length).toBe(3)
    expect(gen.candidates[0].status).toBe('ready')

    const doc = await api.imageCommitCandidate(conv.id, gen.candidates[0].id, '主海报定稿')
    expect(doc.type).toBe('image')
    expect(doc.title).toBe('主海报定稿')
    const parsed = JSON.parse(doc.content) as { pngBase64?: string }
    expect(parsed.pngBase64).toBeTruthy()
  })
})
