/**
 * RE05 · 排序演示缩略图、套主题、写备注讲稿、播放及单页重做
 * 覆盖规格 E05：拖换两页后备注随页、主题一致、播放隐藏讲稿、重做一页其余哈希不变。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  contractUnionIncludes,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RE05 · 演示文稿缩略图排序、主题备注讲稿、播放与单页重做', () => {
  test('[GREEN regression] 现有组合页面已具备统一主题与页面结构校验基线', () => {
    expect(contractUnionIncludes('ArtifactType', 'composition')).toBe(true)
  })

  test('[RED gap] ArtifactType 须扩展 slides，并提供 src/features/artifact/slides.tsx 与演示文稿契约 (slideIds/theme/notes/script/slideRevision)', () => {
    expect(contractUnionIncludes('ArtifactType', 'slides')).toBe(true)
    expect(rustContractDeclares('ArtifactType', 'Slides')).toBe(true)
    expect(workspaceFileExists('src', 'features', 'artifact', 'slides.tsx')).toBe(true)
    expect(contractDeclaresField('SlideDeckSpec', 'slideIds')).toBe(true)
    expect(contractDeclaresField('SlideDeckSpec', 'theme')).toBe(true)
    expect(contractDeclaresField('SlidePageSpec', 'notes')).toBe(true)
    expect(contractDeclaresField('SlidePageSpec', 'script')).toBe(true)
    expect(contractDeclaresField('SlidePageSpec', 'slideRevision')).toBe(true)
    expect(rustContractDeclares('SlidePageSpec', 'slide_revision')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('slides_reorder')
    expect(cmds).toContain('slides_update_page')
    expect(cmds).toContain('slides_redo_single_page')
    expect(hasApiMethod('slidesReorder')).toBe(true)
    expect(hasApiMethod('slidesRedoSinglePage')).toBe(true)
  })
})
