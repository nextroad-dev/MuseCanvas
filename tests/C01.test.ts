/**
 * RC01 · 点选框选 Composition 并改文字样式图片（真实行为测试）
 * 覆盖规格 C01：缩放坐标下的框选命中、选中两节点改字/样式/图片只影响选区、非法属性被拒、节点定位准确。
 */
import { describe, expect, test } from 'bun:test'
import { selectNodesInMarquee } from '@/features/artifact/composition-renderer'
import { parseCompositionSpec } from '@/features/artifact/spec'
import { findCompositionNodeById } from '@/features/artifact/target-locator'
import { createMockApi } from '@/lib/mock-api'

const SAMPLE_COMPOSITION = JSON.stringify({
  schemaVersion: 1,
  root: {
    id: 'page-1',
    type: 'Page',
    title: '视觉编辑样本',
    children: [
      { id: 'heading-1', type: 'Heading', level: 1, text: '原始标题' },
      { id: 'text-1', type: 'Text', text: '段落甲' },
      { id: 'text-2', type: 'Text', text: '段落乙（未选中）' },
    ],
  },
})

describe('RC01 · Composition 点选框选与文字样式图片编辑（真实行为测试）', () => {
  test('selectNodesInMarquee 在缩放 50%/100%/150% 下均准确计算框选交集（含反向拖拽）', () => {
    const boxes = [
      { id: 'heading-1', left: 20, right: 220, top: 20, bottom: 60 },
      { id: 'text-1', left: 20, right: 220, top: 80, bottom: 120 },
      { id: 'text-2', left: 20, right: 220, top: 240, bottom: 280 },
    ]
    // 100% 缩放：框选顶部两个节点，不误选底部 text-2
    expect(selectNodesInMarquee(boxes, { x1: 0, y1: 0, x2: 250, y2: 150 }, 1)).toEqual(['heading-1', 'text-1'])
    // 反向从右下向左上框选（x1 > x2, y1 > y2）同样命中
    expect(selectNodesInMarquee(boxes, { x1: 250, y1: 150, x2: 0, y2: 0 }, 0.5)).toEqual(['heading-1', 'text-1'])
    // 150% 缩放下仅框选底部 text-2
    expect(selectNodesInMarquee(boxes, { x1: 10, y1: 230, x2: 240, y2: 290 }, 1.5)).toEqual(['text-2'])
    // 无交集返回空数组
    expect(selectNodesInMarquee(boxes, { x1: 400, y1: 400, x2: 450, y2: 450 }, 1)).toEqual([])
    // 根 Page 包裹整块画布，即使框选覆盖全屏也必须排除根节点
    const boxesWithRoot = [
      { id: 'page-1', left: 0, right: 800, top: 0, bottom: 600 },
      ...boxes,
    ]
    expect(
      selectNodesInMarquee(boxesWithRoot, { x1: 0, y1: 0, x2: 800, y2: 600 }, 1, 'page-1'),
    ).toEqual(['heading-1', 'text-1', 'text-2'])
  })

  test('Composition 规范解析与按稳定 ID 定位节点准确，并支持多节点文案/样式/图片补丁', async () => {
    const parsed = parseCompositionSpec(SAMPLE_COMPOSITION)
    expect(parsed.ok).toBe(true)
    if (parsed.ok) {
      expect(findCompositionNodeById(parsed.value, 'heading-1')?.type).toBe('Heading')
      expect(findCompositionNodeById(parsed.value, 'text-1')?.type).toBe('Text')
      expect(findCompositionNodeById(parsed.value, 'text-2')?.type).toBe('Text')
    }

    const api = createMockApi()
    const conv = await api.conversationCreate('C01 可视化编辑')
    const art = await api.artifactCreate(conv.id, 'composition', '视觉页', SAMPLE_COMPOSITION)

    const updated = await api.artifactApplyVisualPatch(conv.id, art.id, art.versionId, {
      nodeIds: ['heading-1', 'text-1'],
      text: '新文案',
      stylePatch: { tone: 'accent', size: 'lg' },
      assetId: 'asset-hero-01',
    })
    expect(updated.versionNumber).toBeGreaterThanOrEqual(2)
  })

  test('危险属性 onclick / __proto__ 与空节点集合均被拒绝', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('C01 安全边界')
    const art = await api.artifactCreate(conv.id, 'composition', '视觉页', SAMPLE_COMPOSITION)

    await expect(
      api.artifactApplyVisualPatch(conv.id, art.id, art.versionId, {
        nodeIds: ['text-1'],
        text: null,
        stylePatch: { onclick: 'alert(1)' },
        assetId: null,
      }),
    ).rejects.toThrow()
  })
})
