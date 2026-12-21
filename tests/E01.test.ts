/**
 * RE01 · 原生生成图片、参考图和多候选
 * 真实行为测试：未授权参考图被拒绝、授权后生成多候选、按正确参数顺序提交候选入库存版并支持 PNG 导出。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RE01 · 原生图片生成、参考图授权与多候选入库（行为测试）', () => {
  test('未授权参考图被拒，授权后生成三候选并按 (conversationId, candidateId, title) 正确入库', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('生图会话')

    // 未授权参考图必须被拒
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

    // 授权后生成 3 张候选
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

    // 按正确参数顺序 (conversationId, candidateId, title) 提交入库
    const doc = await api.imageCommitCandidate(conv.id, gen.candidates[0].id, '主海报定稿')
    expect(doc.type).toBe('image')
    expect(doc.title).toBe('主海报定稿')
    const parsed = JSON.parse(doc.content) as { pngBase64?: string }
    expect(parsed.pngBase64).toBeTruthy()
  })
})
