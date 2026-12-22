/**
 * RC01 · 点选框选 Composition 并改文字样式图片（真实行为测试）
 * 覆盖规格 C01：缩放坐标下的框选命中、选中多节点渲染样式补丁、非法/危险属性被拒、节点定位准确。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { CompositionRenderer, selectNodesInMarquee } from '@/features/artifact/composition-renderer'
import { parseCompositionSpec } from '@/features/artifact/spec'
import { findCompositionNodeById } from '@/features/artifact/target-locator'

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

  test('Composition 规范解析与按稳定 ID 定位节点准确，渲染器按选区与多节点样式补丁输出可操作标记', () => {
    const parsed = parseCompositionSpec(SAMPLE_COMPOSITION)
    expect(parsed.ok).toBe(true)
    if (!parsed.ok) return
    expect(findCompositionNodeById(parsed.value, 'heading-1')?.type).toBe('Heading')
    expect(findCompositionNodeById(parsed.value, 'text-1')?.type).toBe('Text')
    expect(findCompositionNodeById(parsed.value, 'text-2')?.type).toBe('Text')
    expect(findCompositionNodeById(parsed.value, 'missing-node')).toBeNull()

    const html = renderToStaticMarkup(
      createElement(CompositionRenderer, {
        spec: parsed.value,
        selectedNodeIds: ['heading-1', 'text-1'],
        stylePatch: { tone: 'accent', size: 'lg' },
        onSelectionChange: () => {},
        onNodeOp: () => {},
      }),
    )
    expect(html).toContain('data-selected-nodes="heading-1,text-1"')
    expect(html).toContain('data-style-patch-tone="accent"')
    expect(html).toContain('已选 2 个节点')
    expect(html).toContain('缩放手柄 +')
    expect(html).toContain('data-node-id="heading-1"')
    expect(html).toContain('原始标题')
    expect(html).toContain('段落乙（未选中）')
  })

  test('危险属性 onclick / __proto__ 被规范解析拒绝，空节点集合不显示可操作手柄且危险补丁键不进入 DOM', () => {
    const withProto = parseCompositionSpec(
      '{"schemaVersion":1,"root":{"id":"page-1","type":"Page","children":[],"__proto__":{"polluted":true}}}',
    )
    expect(withProto.ok).toBe(false)
    if (!withProto.ok) expect(withProto.error).toContain('__proto__')

    const withDangerousAttr = parseCompositionSpec(
      JSON.stringify({
        schemaVersion: 1,
        root: {
          id: 'page-1',
          type: 'Page',
          children: [{ id: 'text-1', type: 'Text', text: 'x', onclick: 'alert(1)' }],
        },
      }),
    )
    expect(withDangerousAttr.ok).toBe(false)
    if (!withDangerousAttr.ok) expect(withDangerousAttr.error).toContain('unknown property')

    const parsed = parseCompositionSpec(SAMPLE_COMPOSITION)
    expect(parsed.ok).toBe(true)
    if (!parsed.ok) return
    const emptySelection = renderToStaticMarkup(
      createElement(CompositionRenderer, {
        spec: parsed.value,
        selectedNodeIds: [],
        stylePatch: { onclick: 'alert(1)', tone: 'danger', size: 'sm' },
        onSelectionChange: () => {},
        onNodeOp: () => {},
      }),
    )
    expect(emptySelection).not.toContain('缩放手柄')
    expect(emptySelection).toContain('data-style-patch-tone="danger"')
    expect(emptySelection).not.toContain('onclick')
    expect(emptySelection).not.toContain('alert(1)')
  })
})
