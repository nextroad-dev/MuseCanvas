/**
 * RB04 · 按项目管理品牌规范与资源库（真实前端行为测试）
 * 覆盖规格 B04：项目品牌隔离面板、视觉差异生成与应用到作品、缺失字体替代提示、危险值过滤。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { buildBrandAppliedContent, ProjectBrandPanel } from '@/features/projects/brand'

describe('RB04 · 项目品牌规范与隔离资源库（真实前端行为测试）', () => {
  test('品牌规范面板按项目名称隔离展示，提供主色/字体栈、引用资源防误删说明与预览保存入口', () => {
    const html = renderToStaticMarkup(
      createElement(ProjectBrandPanel, { projectId: 'proj-brand-a', projectName: '品牌甲' }),
    )

    expect(html).toContain('品牌规范 · 品牌甲')
    expect(html).toContain('按项目隔离，引用资源禁止误删')
    expect(html).toContain('品牌主色值')
    expect(html).toContain('品牌字体栈（逗号分隔）')
    expect(html).toContain('预览品牌差异')
    expect(html).toContain('保存品牌规范')

    const otherHtml = renderToStaticMarkup(
      createElement(ProjectBrandPanel, { projectId: 'proj-brand-b', projectName: '品牌乙' }),
    )
    expect(otherHtml).toContain('品牌规范 · 品牌乙')
    expect(otherHtml).not.toContain('品牌规范 · 品牌甲')
  })

  test('buildBrandAppliedContent 为 HTML/Composition/Slides 生成真实前后视觉差异且可重复幂等应用', () => {
    const htmlIn = '<html><head><title>海报</title></head><body><h1>活动</h1></body></html>'
    const first = buildBrandAppliedContent(htmlIn, 'html', { primary: '#1E3A8A' }, ['Google Sans', 'Noto Sans SC'], ['logo-1'])
    expect(first.appliedContent).toContain('data-brand-profile="true"')
    expect(first.appliedContent).toContain('--brand-primary:#1E3A8A;')
    expect(first.appliedContent).toContain('Google Sans, Noto Sans SC')
    expect(first.summaryLines.length).toBe(3)
    // 二次应用应替换旧的 brand style 而不是重复叠加
    const second = buildBrandAppliedContent(first.appliedContent, 'html', { primary: '#065F46' }, ['Inter'], ['logo-1'])
    expect(second.appliedContent.match(/data-brand-profile="true"/g)?.length).toBe(1)
    expect(second.appliedContent).toContain('--brand-primary:#065F46;')

    const compV1In = JSON.stringify({
      schemaVersion: 1,
      root: {
        id: 'p1',
        type: 'Page',
        children: [{ id: 't1', type: 'Text', text: '品牌标题' }],
      },
    })
    const compDiff = buildBrandAppliedContent(compV1In, 'composition', { primary: '#1E3A8A' }, ['Source Serif'], [])
    const compParsed = JSON.parse(compDiff.appliedContent) as {
      theme?: unknown
      root: { children: Array<{ tone?: string }> }
    }
    // Composition v1 must not add a top-level theme (Rust strictly rejects it); accent applied via valid tone token.
    expect(compParsed.theme).toBeUndefined()
    expect(compParsed.root.children[0].tone).toBe('accent')

    const compV2In = JSON.stringify({
      schemaVersion: 2,
      components: {},
      layout: { id: 'p1', type: 'Page', children: [] },
      tray: [],
      theme: { accent: '#0F172A', font: 'sans', mode: 'light' },
    })
    const compV2Diff = buildBrandAppliedContent(compV2In, 'composition', { primary: '#1E3A8A' }, ['Source Serif'], [])
    const compV2Parsed = JSON.parse(compV2Diff.appliedContent) as { theme: { accent: string; font: string; mode: string } }
    expect(compV2Parsed.theme.accent).toBe('#1E3A8A')
    expect(compV2Parsed.theme.font).toBe('serif')
    expect(compV2Parsed.theme.mode).toBe('light')

    // Malicious palette/font values cannot break out of the injected style block.
    const hostile = buildBrandAppliedContent(
      '<html><head></head><body>x</body></html>',
      'html',
      { primary: 'red;}</style><script>alert(1)</script>' },
      ['Inter</style><script>alert(2)</script>'],
      [],
    )
    expect(hostile.appliedContent).not.toContain('<script>')
    expect(hostile.appliedContent).not.toContain('</style><script')
    expect(hostile.appliedContent.match(/<\/style>/g)?.length).toBe(1)

    const slidesIn = JSON.stringify({ slideIds: ['s1'], theme: 'editorial', pages: [{ id: 's1', title: '封面', shapes: [], notes: '', script: '', slideRevision: 1 }] })
    const slidesDiff = buildBrandAppliedContent(slidesIn, 'slides', { primary: '#1E3A8A' }, ['Inter'], ['logo-a'])
    const slidesParsed = JSON.parse(slidesDiff.appliedContent) as { theme: string; brandFonts: string[] }
    expect(slidesParsed.theme).toBe('contrast')
    expect(slidesParsed.brandFonts).toEqual(['Inter'])
  })

  test('品牌应用结果保留原内容摘要并支持切换项目后得到不同内容', () => {
    const original = '<html><head></head><body><h1>原稿</h1></body></html>'
    const brandA = buildBrandAppliedContent(original, 'html', { primary: '#1E3A8A' }, ['Inter'], [])
    const brandB = buildBrandAppliedContent(original, 'html', { primary: '#065F46' }, ['Noto Sans SC'], [])
    expect(brandA.beforeSnippet).toBe(original.slice(0, 140))
    expect(brandA.afterSnippet).toContain('--brand-primary:#1E3A8A;')
    expect(brandB.afterSnippet).toContain('--brand-primary:#065F46;')
    expect(brandA.appliedContent).not.toBe(brandB.appliedContent)
  })
})
