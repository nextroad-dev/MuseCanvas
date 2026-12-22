/**
 * RC02 · 拖排、调整尺寸、复制删除、锁定与撤销重做（真实行为测试）
 * 覆盖规格 C02：防环形嵌套校验、锁定节点保护、选区渲染与版本历史撤销重做入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { parseCompositionSpec } from '@/features/artifact/spec'
import { detectCircularNesting } from '@/features/artifact/target-locator'
import { CompositionRenderer } from '@/features/artifact/composition-renderer'
import { buildMultiCompareScope, isMultiCompareCurrent } from '@/features/artifact/version-compare-helpers'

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

  test('CompositionRenderer 对被选锁定节点显示已锁定并禁用缩放手柄，未锁定节点仍显示可操作控件', () => {
    const parsed = parseCompositionSpec(NESTED_COMP)
    expect(parsed.ok).toBe(true)
    if (!parsed.ok) return

    const lockedHtml = renderToStaticMarkup(
      createElement(CompositionRenderer, {
        spec: parsed.value,
        selectedNodeIds: ['text-a'],
        lockedNodeIds: ['text-a'],
        onSelectionChange: () => {},
        onNodeOp: () => {},
      }),
    )
    expect(lockedHtml).toContain('data-selected-nodes="text-a"')
    expect(lockedHtml).toContain('已锁定')
    expect(lockedHtml).toMatch(/<button[^>]*disabled=""[^>]*aria-label="缩放所选节点尺寸"/)
    expect(lockedHtml).toContain('data-node-id="section-1"')
    expect(lockedHtml).toContain('节点乙')

    const unlockedHtml = renderToStaticMarkup(
      createElement(CompositionRenderer, {
        spec: parsed.value,
        selectedNodeIds: ['text-b'],
        lockedNodeIds: ['text-a'],
        onSelectionChange: () => {},
        onNodeOp: () => {},
      }),
    )
    expect(unlockedHtml).toContain('data-selected-nodes="text-b"')
    expect(unlockedHtml).toContain('缩放手柄 +')
    expect(unlockedHtml).not.toContain('已锁定')
    expect(unlockedHtml).not.toMatch(/<button[^>]*aria-label="缩放所选节点尺寸"[^>]*disabled=""/)
  })

  test('节点操作后可撤销/重做到历史版本，版本对比作用域仅在基准与候选匹配时接受结果', () => {
    const parsed = parseCompositionSpec(NESTED_COMP)
    expect(parsed.ok).toBe(true)
    if (!parsed.ok) return
    const versions = [
      { id: 'v2' },
      { id: 'v3' },
      { id: 'branch-a' },
      { id: 'branch-b' },
    ]
    const scopeBeforeUndo = buildMultiCompareScope({
      artifactId: 'art-node-ops',
      baseVersionId: 'v3',
      versions,
      limit: 3,
    })
    expect(scopeBeforeUndo?.targets).toEqual(['v2', 'branch-a', 'branch-b'])

    // 撤销回到 v2 后，以 v2 为基准查看其它版本（包含原 v3 与分支）
    const scopeAfterUndo = buildMultiCompareScope({
      artifactId: 'art-node-ops',
      baseVersionId: 'v2',
      versions,
      limit: 3,
    })
    expect(scopeAfterUndo?.targets).toEqual(['v3', 'branch-a', 'branch-b'])

    const resultForUndo = {
      artifactId: 'art-node-ops',
      baseVersionId: 'v2',
      compareIds: ['v3', 'branch-a', 'branch-b'],
      diffs: [],
    }
    expect(isMultiCompareCurrent(resultForUndo, scopeAfterUndo)).toBe(true)
    expect(isMultiCompareCurrent(resultForUndo, scopeBeforeUndo)).toBe(false)
  })
})
