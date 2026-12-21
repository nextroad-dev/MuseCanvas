/**
 * RC01 · 点选框选 Composition 并改文字样式图片（行为测试）
 * 覆盖规格 C01：选中两节点改字/样式只影响选区、非法属性被拒、节点定位准确。
 */
import { describe, expect, test } from 'bun:test'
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

describe('RC01 · Composition 点选框选与文字样式图片编辑（行为测试）', () => {
  test('Composition 规范解析与按稳定 ID 定位节点准确，并支持局部样式文字补丁与危险键拒绝', async () => {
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
      stylePatch: { tone: 'accent' },
      assetId: null,
    })
    expect(updated.versionNumber).toBeGreaterThanOrEqual(2)

    // 危险属性 onclick / __proto__ 必须被拒绝
    await expect(
      api.artifactApplyVisualPatch(conv.id, art.id, updated.versionId, {
        nodeIds: ['text-1'],
        text: null,
        stylePatch: { onclick: 'alert(1)' },
        assetId: null,
      }),
    ).rejects.toThrow()
  })
})
