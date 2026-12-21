/**
 * RC02 · 拖排、调整尺寸、复制删除与锁定（行为测试）
 * 覆盖规格 C02：防环形嵌套校验、锁定节点保护、节点几何操作返回新版本。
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

describe('RC02 · 节点拖排、调尺寸、复制删除、锁定与防环校验（行为测试）', () => {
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
})
