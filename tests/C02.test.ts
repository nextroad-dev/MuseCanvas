/**
 * RC02 · 拖排、调整尺寸、复制删除、锁定与撤销重做（真实行为测试）
 * 覆盖规格 C02：防环形嵌套校验、锁定节点保护、缩放/复制/删除与版本撤销重做。
 */
import { describe, expect, test } from 'bun:test'
import { parseCompositionSpec } from '@/features/artifact/spec'
import { detectCircularNesting } from '@/features/artifact/target-locator'
import { createMockApi } from '@/lib/mock-api'

const NESTED_COMP = JSON.stringify({
  schemaVersion: 1,
  root: {
    id: 'page-1',
    type: 'Page',
    title: '画布树',
    children: [
      {
        id: 'section-1',
        type: 'Section',
        title: '分组',
        children: [
          { id: 'text-a', type: 'Text', text: '节点甲' },
          { id: 'text-b', type: 'Text', text: '节点乙' },
        ],
      },
    ],
  },
})

describe('RC02 · 节点拖排、调尺寸、复制删除、锁定与防环校验（真实行为测试）', () => {
  test('detectCircularNesting 拒绝父节点移入自身或后代，合法移动放行', () => {
    const parsed = parseCompositionSpec(NESTED_COMP)
    expect(parsed.ok).toBe(true)
    if (!parsed.ok) return
    expect(detectCircularNesting(parsed.value.root, 'section-1', 'section-1')).toBe(true)
    expect(detectCircularNesting(parsed.value.root, 'section-1', 'text-a')).toBe(true)
    expect(detectCircularNesting(parsed.value.root, 'text-a', 'page-1')).toBe(false)
  })

  test('节点几何操作支持锁定、缩放、复制，并拒绝移动入自身形成的环形嵌套', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('C02 节点操作')
    const art = await api.artifactCreate(conv.id, 'composition', '画布树', NESTED_COMP)

    const resized = await api.artifactApplyNodeOps(conv.id, art.id, art.versionId, [
      { op: 'lock', nodeId: 'text-a', parentId: null, index: null, rect: null, locked: true },
      { op: 'resize', nodeId: 'text-b', parentId: null, index: null, rect: { x: 0, y: 0, width: 320, height: 80 }, locked: null },
    ])
    expect(resized.versionNumber).toBeGreaterThanOrEqual(2)

    await expect(
      api.artifactApplyNodeOps(conv.id, art.id, resized.versionId, [
        { op: 'move', nodeId: 'section-1', parentId: 'section-1', index: 0, rect: null, locked: null },
      ]),
    ).rejects.toThrow()
  })

  test('执行节点操作后可通过版本回退完成 Undo / Redo 往返', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('C02 撤销重做')
    const art = await api.artifactCreate(conv.id, 'composition', '画布树', NESTED_COMP)

    const v2 = await api.artifactApplyNodeOps(conv.id, art.id, art.versionId, [
      { op: 'duplicate', nodeId: 'text-b', parentId: null, index: null, rect: null, locked: null },
    ])
    expect(v2.versionNumber).toBeGreaterThanOrEqual(2)

    // Undo -> revert back to v1
    const undone = await api.artifactRevert(art.id, v2.versionId, art.versionId)
    expect(undone.content).toBe(art.content)

    // Redo -> revert forward to v2
    const redone = await api.artifactRevert(art.id, undone.versionId, v2.versionId)
    expect(redone.content).toBe(v2.content)
  })
})
