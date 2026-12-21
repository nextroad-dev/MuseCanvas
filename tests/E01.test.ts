/**
 * RE01 · 原生生成图片、参考图和多候选
 * 覆盖规格 E01：获准参考图生成三候选、部分失败可重试、选中一张存版、重启可预览并导出 PNG。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  contractUnionIncludes,
  hasApiMethod,
  KNOWN_2X2_PNG_BASE64,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RE01 · 原生图片生成、参考图授权与多候选版本化', () => {
  test('[GREEN regression] 已知 2x2 PNG 样本可安全解码且六类既有作品类型完整保留', () => {
    const raw = Buffer.from(KNOWN_2X2_PNG_BASE64, 'base64')
    expect(raw.subarray(0, 8).toString('hex')).toBe('89504e470d0a1a0a')
    for (const kind of ['markdown', 'code', 'html', 'svg', 'chart', 'composition']) {
      expect(contractUnionIncludes('ArtifactType', kind)).toBe(true)
    }
  })

  test('[RED gap] ArtifactType 须扩展 image，并提供 src/features/artifact/image.tsx 及多候选生成契约 (prompt/referenceIds/count/seed/modelId)', () => {
    expect(contractUnionIncludes('ArtifactType', 'image')).toBe(true)
    expect(rustContractDeclares('ArtifactType', 'Image')).toBe(true)
    expect(workspaceFileExists('src', 'features', 'artifact', 'image.tsx')).toBe(true)
    expect(contractDeclaresField('ImageGenerateInput', 'prompt')).toBe(true)
    expect(contractDeclaresField('ImageGenerateInput', 'referenceIds')).toBe(true)
    expect(contractDeclaresField('ImageGenerateInput', 'count')).toBe(true)
    expect(contractDeclaresField('ImageGenerateInput', 'seed')).toBe(true)
    expect(contractDeclaresField('ImageGenerateInput', 'modelId')).toBe(true)
    expect(rustContractDeclares('ImageGenerateInput', 'reference_ids')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('image_generate_candidates')
    expect(cmds).toContain('image_commit_candidate')
    expect(hasApiMethod('imageGenerateCandidates')).toBe(true)
    expect(hasApiMethod('imageCommitCandidate')).toBe(true)
  })
})
