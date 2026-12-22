/**
 * RB05 · 编辑本地模板、替参及导入导出（真实前端行为测试）
 * 覆盖规格 B05：本地模板入口、受限安全占位符说明、导入导出与撞名另存入口，以及 HTML 特殊字符转义与脚本清洗。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { escapeArtifactText } from '@/features/artifact/sanitize'
import { sanitizeHtmlForCapture } from '@/features/artifact/export-client'
import { TemplatesView } from '@/features/library/templates'

describe('RB05 · 本地模板管理、安全参数替换与导入导出（真实前端行为测试）', () => {
  test('本地模板视图展示受限占位符安全说明、导入导出与新建模板入口', () => {
    const html = renderToStaticMarkup(createElement(TemplatesView))

    expect(html).toContain('本地模板')
    expect(html).toContain('受限安全占位符替换（禁止表达式执行），支持导入导出与撞名另存。')
    expect(html).toContain('导入 JSON')
    expect(html).toContain('新建模板')
  })

  test('HTML 特殊字符按 HTML 上下文安全转义，脚本与事件属性不会进入渲染结果', () => {
    const escaped = escapeArtifactText('<script>alert(1)</script> & "发布" \'本周\'')
    expect(escaped).not.toContain('<script>')
    expect(escaped).toContain('&lt;script&gt;')
    expect(escaped).toContain('&amp;')
    expect(escaped).toContain('&quot;发布&quot;')
    expect(escaped).toContain('&#39;本周&#39;')

    const renderedTemplate =
      '<section data-accent="#2563EB"><h1>' +
      escapeArtifactText('产品发布 & 预告') +
      '</h1><script>alert(1)</script><img src="x" onerror="steal()" /></section>'
    const safe = sanitizeHtmlForCapture(renderedTemplate)
    expect(safe).not.toContain('<script>')
    expect(safe).not.toContain('onerror')
    expect(safe).toContain('产品发布 &amp; 预告')
    expect(safe).toContain('data-accent="#2563EB"')
  })
})
