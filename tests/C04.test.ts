/**
 * RC04 · 在隔离 HTML 和静态 SVG 中编辑
 * 覆盖规格 C04：在隔离 HTML 与静态 SVG 中复跑 C01-03、脚本生成节点只读、伪造消息无效、保存后 SVG 仍无脚本。
 */
import { describe, expect, test } from 'bun:test'
import { ARTIFACT_CSP } from '@/features/artifact/sanitize'
import { HTML_PREVIEW_SANDBOX } from '@/features/artifact/html-preview'
import { inspectSvgDimensions } from '@/features/artifact/svg-preview-state'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  MALICIOUS_SVG_FIXTURE,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RC04 · 隔离 HTML 与静态 SVG 可视化编辑与安全边界', () => {
  test('[GREEN regression] SVG 静态预览 CSP 零脚本零外连，HTML 预览严禁 allow-same-origin', () => {
    expect(HTML_PREVIEW_SANDBOX).toBe('allow-scripts')
    expect(HTML_PREVIEW_SANDBOX).not.toContain('allow-same-origin')
    expect(ARTIFACT_CSP).toContain("script-src 'none'")
    expect(ARTIFACT_CSP).toContain("connect-src 'none'")
    expect(ARTIFACT_CSP).toContain("frame-src 'none'")
    const dims = inspectSvgDimensions(MALICIOUS_SVG_FIXTURE)
    expect(dims.valid).toBe(true)
    if (dims.valid) {
      expect(dims.width).toBe(320)
      expect(dims.height).toBe(180)
    }
  })

  test('[RED gap] 须提供隔离源码树映射契约 (sourceRange/nodeFingerprint/operations)、动态节点只读保护、伪造消息 nonce 校验与安全回写命令', () => {
    expect(contractDeclaresField('IsolatedNodeSelection', 'sourceRange')).toBe(true)
    expect(contractDeclaresField('IsolatedNodeSelection', 'nodeFingerprint')).toBe(true)
    expect(contractDeclaresField('IsolatedVisualEditInput', 'operations')).toBe(true)
    expect(rustContractDeclares('IsolatedVisualEditInput', 'node_fingerprint')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('artifact_isolated_inspect_tree')
    expect(cmds).toContain('artifact_isolated_apply_edits')
    expect(hasApiMethod('artifactIsolatedInspectTree')).toBe(true)
    expect(hasApiMethod('artifactIsolatedApplyEdits')).toBe(true)
    const rendererSrc = readWorkspaceText('src', 'features', 'artifact', 'artifact-renderer.tsx')
    expect(rendererSrc).toContain('nodeFingerprint')
    expect(rendererSrc).toContain('verifyOverlayMessageNonce')
  })
})
