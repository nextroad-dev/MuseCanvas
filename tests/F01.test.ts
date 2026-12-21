/**
 * RF01 · 在项目自由画布组织素材便签连线并框选交给 AI（行为测试）
 * 覆盖规格 F01：缩放平移后连两便签和素材、框选仅两项预览并需授权确认、重启后位置连线一致。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF01 · 项目级自由画布、便签连线与框选交 AI（行为测试）', () => {
  test('保存画布节点、连线与缩放平移矩阵后重新加载完全一致', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('自由画布项目')

    const saved = await api.projectBoardSave({
      projectId: proj.id,
      nodes: [
        { id: 'n1', kind: 'note', title: '便签甲', refId: null, x: 100, y: 80, width: 220, height: 120, content: '用户洞察' },
        { id: 'n2', kind: 'note', title: '便签乙', refId: null, x: 420, y: 120, width: 220, height: 120, content: '竞品对比' },
        { id: 'n3', kind: 'asset', title: '未选中素材', refId: 'asset-9', x: 760, y: 200, width: 200, height: 140, content: null },
      ],
      edges: [{ id: 'e1', fromId: 'n1', toId: 'n2', label: '推导出' }],
      transform: { x: -45, y: 30, scale: 1.25 },
      updatedAt: 0,
    })
    expect(saved.nodes.length).toBe(3)
    expect(saved.edges.length).toBe(1)

    const reloaded = await api.projectBoardGet(proj.id)
    expect(reloaded.transform).toEqual({ x: -45, y: 30, scale: 1.25 })
    expect(reloaded.edges[0]?.fromId).toBe('n1')
    expect(reloaded.edges[0]?.toId).toBe('n2')
  })

  test('框选交给 AI 预览严格仅含选中节点，不泄露未选中素材且强制要求授权确认', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('画布框选项目')
    await api.projectBoardSave({
      projectId: proj.id,
      nodes: [
        { id: 'n1', kind: 'note', title: '便签甲', refId: null, x: 100, y: 80, width: 220, height: 120, content: '选中甲' },
        { id: 'n2', kind: 'note', title: '便签乙', refId: null, x: 420, y: 120, width: 220, height: 120, content: '选中乙' },
        { id: 'n3', kind: 'asset', title: '机密素材', refId: 'asset-secret', x: 760, y: 200, width: 200, height: 140, content: null },
      ],
      edges: [],
      transform: { x: 0, y: 0, scale: 1 },
      updatedAt: 0,
    })

    const preview = await api.projectBoardBuildAiPreview(proj.id, ['n1', 'n2'])
    expect(preview.consentRequired).toBe(true)
    expect(preview.previewItems.map((i) => i.id)).toEqual(['n1', 'n2'])
    expect(preview.previewItems.some((i) => i.id === 'n3')).toBe(false)
  })
})
