/**
 * RC04 · 在隔离 HTML 和静态 SVG 中编辑
 * 真实行为测试：SVG 静态零脚本 CSP、HTML 独立源沙箱严禁 allow-same-origin、危险标记与链接触发清洗、
 * 一次性 overlay nonce 绑定隔离节点选择消息，以及文本编辑转义。
 */
import { describe, expect, test } from 'bun:test'
import { ARTIFACT_CSP, escapeArtifactText } from '@/features/artifact/sanitize'
import { HTML_PREVIEW_SANDBOX, injectPreviewStyle } from '@/features/artifact/html-preview'
import { inspectSvgDimensions } from '@/features/artifact/svg-preview-state'
import { sanitizeHtmlForCapture } from '@/features/artifact/export-client'
import {
  isIsolatedNodeSelection,
  parseIsolatedSelectionMessage,
  postIsolatedSelectionMessage,
  verifyOverlayMessageNonce,
} from '@/features/artifact/artifact-renderer'
import type { IsolatedNodeSelection } from '@/lib/contract'
import { MALICIOUS_HTML_FIXTURE, MALICIOUS_SVG_FIXTURE } from './helpers/workspace-082'

function makeIsolatedNode(overrides: Partial<IsolatedNodeSelection> = {}): IsolatedNodeSelection {
  return {
    tag: 'p',
    idAttr: 'hero',
    sourceRange: { start: 10, end: 42 },
    nodeFingerprint: 'fp-1',
    dynamicReadonly: false,
    textPreview: '<p id="hero">hello</p>',
    ...overrides,
  }
}

describe('RC04 · 隔离 HTML 与静态 SVG 可视化编辑与安全边界（行为测试）', () => {
  test('SVG 静态预览 CSP 零脚本零外连，HTML 预览严禁 allow-same-origin，尺寸校验拒绝非法 SVG', () => {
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
    expect(inspectSvgDimensions('<svg width="50%" height="100%"></svg>').valid).toBe(false)
    expect(inspectSvgDimensions('<svg viewBox="0 0 0 180"></svg>').valid).toBe(false)
    expect(inspectSvgDimensions('<div>not svg</div>').valid).toBe(false)
  })

  test('隔离预览前清洗移除脚本、事件属性、外链与 javascript 链接，同时保留安全样式与文本并正确转义编辑文本', () => {
    const html = sanitizeHtmlForCapture(MALICIOUS_HTML_FIXTURE)
    expect(html).not.toContain('<script')
    expect(html).not.toContain('<link')
    expect(html).not.toContain('onload=')
    expect(html).not.toContain('fetch(')
    expect(html).toContain('溢出 20px 测试区域')
    expect(html).toContain('Logo A')
    expect(html).toContain('<style>.wide { width: 1400px; }</style>')

    const dangerous = sanitizeHtmlForCapture(
      '<a href="javascript:alert(1)">链接</a><iframe src="https://evil.invalid"></iframe><div onclick="steal()">文本</div>',
    )
    expect(dangerous).not.toContain('javascript:')
    expect(dangerous).toContain('href="about:blank"')
    expect(dangerous).not.toContain('<iframe')
    expect(dangerous).not.toContain('onclick')
    expect(dangerous).toContain('文本')

    const injected = injectPreviewStyle('<div>片段</div>', '<style>body{color:red}</style>')
    expect(injected.startsWith('<style>body{color:red}</style>')).toBe(true)

    const safeText = escapeArtifactText('Safe Updated <script>x</script> & "quoted"')
    expect(safeText).toContain('&lt;script&gt;')
    expect(safeText).not.toContain('<script>')
    expect(safeText).toContain('&amp;')
    expect(safeText).toContain('&quot;')
  })

  test('隔离节点选择消息绑定一次性 nonce 与后端规范节点，拒绝空/伪造/错位 nonce 及只读或非法范围节点', () => {
    const canonical = makeIsolatedNode()
    expect(isIsolatedNodeSelection(canonical)).toBe(true)
    expect(isIsolatedNodeSelection(makeIsolatedNode({ nodeFingerprint: '   ' }))).toBe(false)
    expect(isIsolatedNodeSelection(makeIsolatedNode({ sourceRange: { start: 42, end: 10 } }))).toBe(false)
    expect(isIsolatedNodeSelection({ ...canonical, dynamicReadonly: undefined })).toBe(false)

    const sent: Array<{ message: unknown; origin: string }> = []
    const fakeWindow = {
      postMessage: (message: unknown, origin: string) => sent.push({ message, origin }),
    }
    postIsolatedSelectionMessage(canonical, 'nonce-once', fakeWindow, 'https://app.example')
    expect(sent).toEqual([
      {
        message: { type: 'muse:isolated-selection', nonce: 'nonce-once', selection: canonical },
        origin: 'https://app.example',
      },
    ])
    postIsolatedSelectionMessage(canonical, '', fakeWindow, 'https://app.example')
    postIsolatedSelectionMessage(makeIsolatedNode({ nodeFingerprint: '' }), 'nonce-once', fakeWindow)
    expect(sent).toHaveLength(1)

    expect(verifyOverlayMessageNonce('nonce-once', 'nonce-once')).toBe(true)
    expect(verifyOverlayMessageNonce('', '')).toBe(false)
    expect(verifyOverlayMessageNonce('nonce-once', 'nonce-twice')).toBe(false)
    expect(verifyOverlayMessageNonce('short', 'longer')).toBe(false)

    const payload = { type: 'muse:isolated-selection', nonce: 'nonce-once', selection: canonical }
    expect(parseIsolatedSelectionMessage(payload, 'nonce-once', [canonical])).toEqual(canonical)
    // 空 nonce、错误 nonce、重放不同 nonce、错误消息类型均拒绝
    expect(parseIsolatedSelectionMessage(payload, '', [canonical])).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, nonce: 'nonce-forged' }, 'nonce-once', [canonical])).toBeNull()
    expect(parseIsolatedSelectionMessage(payload, 'nonce-twice', [canonical])).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, type: 'other' }, 'nonce-once', [canonical])).toBeNull()
    // 不在后端规范节点清单中的伪造指纹被拒绝
    const forged = makeIsolatedNode({ nodeFingerprint: 'fp-forged' })
    expect(parseIsolatedSelectionMessage({ ...payload, selection: forged }, 'nonce-once', [canonical])).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, selection: forged }, 'nonce-once')).toEqual(forged)
  })
})
