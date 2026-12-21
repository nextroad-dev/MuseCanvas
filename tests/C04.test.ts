/**
 * RC04 · 在隔离 HTML 和静态 SVG 中编辑
 * 真实行为测试：SVG 静态零脚本 CSP、HTML 独立源沙箱严禁 allow-same-origin、后端签发一次性 nonce、拒绝空/伪造/重放 nonce 与危险属性注入。
 */
import { describe, expect, test } from 'bun:test'
import { ARTIFACT_CSP } from '@/features/artifact/sanitize'
import { HTML_PREVIEW_SANDBOX } from '@/features/artifact/html-preview'
import { inspectSvgDimensions } from '@/features/artifact/svg-preview-state'
import { createMockApi } from '@/lib/mock-api'
import { MALICIOUS_SVG_FIXTURE } from './helpers/workspace-082'

describe('RC04 · 隔离 HTML 与静态 SVG 可视化编辑与安全边界（行为测试）', () => {
  test('SVG 静态预览 CSP 零脚本零外连，HTML 预览严禁 allow-same-origin', () => {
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

  test('隔离编辑强制消费一次性后端 nonce，拒绝空/伪造/重放 nonce 及危险属性注入', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('隔离编辑测试')
    const nodes = await api.artifactIsolatedInspectTree(conv.id, 'art-html-1', 'v1')
    expect(nodes.length).toBeGreaterThan(0)
    const target = nodes[0]

    // 1. 空 nonce 必须被拒绝
    await expect(
      api.artifactIsolatedApplyEdits({
        conversationId: conv.id,
        artifactId: 'art-html-1',
        baseVersionId: 'v1',
        sourceRange: target.sourceRange,
        nodeFingerprint: target.nodeFingerprint,
        nonce: '',
        operations: [{ op: 'setText', text: 'ShouldFail' }],
      }),
    ).rejects.toThrow(/nonce/)

    // 2. 伪造 nonce 必须被拒绝
    await expect(
      api.artifactIsolatedApplyEdits({
        conversationId: conv.id,
        artifactId: 'art-html-1',
        baseVersionId: 'v1',
        sourceRange: target.sourceRange,
        nodeFingerprint: target.nodeFingerprint,
        nonce: 'nonce-forged-12345',
        operations: [{ op: 'setText', text: 'ShouldFail' }],
      }),
    ).rejects.toThrow(/nonce/)

    // 3. 合法一次性 nonce + 危险事件属性注入必须被拒绝
    const nonceForBadAttr = await api.artifactIsolatedIssueNonce()
    await expect(
      api.artifactIsolatedApplyEdits({
        conversationId: conv.id,
        artifactId: 'art-html-1',
        baseVersionId: 'v1',
        sourceRange: target.sourceRange,
        nodeFingerprint: target.nodeFingerprint,
        nonce: nonceForBadAttr,
        operations: [
          {
            op: 'setAttr',
            attrName: 'data-x="1" onclick="alert(1)"',
            attrValue: 'bad',
          },
        ],
      }),
    ).rejects.toThrow(/禁止|属性/)

    // 4. 合法一次性 nonce 执行安全文本编辑成功，重放同一 nonce 必须失败
    const validNonce = await api.artifactIsolatedIssueNonce()
    const updated = await api.artifactIsolatedApplyEdits({
      conversationId: conv.id,
      artifactId: 'art-html-1',
      baseVersionId: 'v1',
      sourceRange: target.sourceRange,
      nodeFingerprint: target.nodeFingerprint,
      nonce: validNonce,
      operations: [{ op: 'setText', text: 'Safe Updated <script>x</script>' }],
    })
    expect(updated.content).not.toContain('<script>')
    expect(updated.content).toContain('&lt;script&gt;')

    await expect(
      api.artifactIsolatedApplyEdits({
        conversationId: conv.id,
        artifactId: 'art-html-1',
        baseVersionId: updated.versionId,
        sourceRange: target.sourceRange,
        nodeFingerprint: target.nodeFingerprint,
        nonce: validNonce,
        operations: [{ op: 'setText', text: 'Replay' }],
      }),
    ).rejects.toThrow(/nonce/)
  })
})
