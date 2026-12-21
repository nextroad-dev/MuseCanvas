/**
 * RC01 · 点选框选 Composition 并改文字样式图片
 * 覆盖规格 C01：缩放下框中两节点、改字/色及图片只影响选区、非法属性被拒。
 */
import { describe, expect, test } from 'bun:test'
import { parseCompositionSpec } from '@/features/artifact/spec'
import { findCompositionNodeById } from '@/features/artifact/target-locator'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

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

describe('RC01 · Composition 点选框选与文字样式图片编辑', () => {
  test('[GREEN regression] Composition 规范解析与按稳定 ID 定位节点正常工作', () => {
    const parsed = parseCompositionSpec(SAMPLE_COMPOSITION)
    expect(parsed.ok).toBe(true)
    if (parsed.ok) {
      expect(findCompositionNodeById(parsed.value, 'heading-1')?.type).toBe('Heading')
      expect(findCompositionNodeById(parsed.value, 'text-1')?.type).toBe('Text')
      expect(findCompositionNodeById(parsed.value, 'text-2')?.type).toBe('Text')
    }
  })

  test('[RED gap] 须提供多选可视化补丁契约 (nodeIds/stylePatch/text/assetId)、缩放框选命中与受限补丁命令', () => {
    expect(contractDeclaresField('CompositionVisualPatch', 'nodeIds')).toBe(true)
    expect(contractDeclaresField('CompositionVisualPatch', 'stylePatch')).toBe(true)
    expect(contractDeclaresField('CompositionVisualPatch', 'text')).toBe(true)
    expect(contractDeclaresField('CompositionVisualPatch', 'assetId')).toBe(true)
    expect(rustContractDeclares('CompositionVisualPatch', 'style_patch')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_apply_visual_patch')
    expect(hasApiMethod('artifactApplyVisualPatch')).toBe(true)
    const compSrc = readWorkspaceText('src', 'features', 'artifact', 'composition-renderer.tsx')
    expect(compSrc).toContain('stylePatch')
    expect(compSrc).toContain('selectedNodeIds')
  })
})
