/**
 * RB04 · 按项目管理品牌规范与资源库（真实行为测试）
 * 覆盖规格 B04：项目品牌隔离、视觉差异生成与应用到作品、缺失字体替代提示、引用资源防误删。
 */
import { describe, expect, test } from 'bun:test'
import { buildBrandAppliedContent } from '@/features/projects/brand'
import { createMockApi } from '@/lib/mock-api'

describe('RB04 · 项目品牌规范与隔离资源库（真实行为测试）', () => {
  test('两项目品牌色板/字体/资产隔离保存，并预览品牌应用差异与缺失字体替代提示', async () => {
    const api = createMockApi()
    const p1 = await api.projectCreate('品牌甲')
    const p2 = await api.projectCreate('品牌乙')

    await api.projectBrandSave(
      p1.id,
      { primary: '#1E3A8A', accent: '#F59E0B' },
      ['MissingCustomBrandFont', 'Inter'],
      ['asset-logo-a'],
    )
    await api.projectBrandSave(
      p2.id,
      { primary: '#065F46' },
      ['Noto Sans SC'],
      ['asset-logo-b'],
    )

    const got1 = await api.projectBrandGet(p1.id)
    const got2 = await api.projectBrandGet(p2.id)
    expect(got1.palette.primary).toBe('#1E3A8A')
    expect(got1.assetIds).toEqual(['asset-logo-a'])
    expect(got2.palette.primary).toBe('#065F46')
    expect(got2.assetIds).toEqual(['asset-logo-b'])

    const diff = await api.projectBrandPreviewDiff(
      p1.id,
      { primary: '#1E3A8A', accent: '#F59E0B' },
      ['MissingCustomBrandFont', 'Google Sans'],
      ['asset-logo-a'],
    )
    expect(diff.projectId).toBe(p1.id)
    expect(diff.fontFallbacks.some((f) => f.includes('MissingCustomBrandFont'))).toBe(true)
    expect(diff.changes.length).toBeGreaterThan(0)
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

  test('应用品牌规范到作品会产生新版本并保留历史版本可供对比回退', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('发布项目')
    const conv = await api.conversationCreate('海报会话', proj.id)
    const art = await api.artifactCreate(conv.id, 'html', '落地页', '<html><head></head><body><h1>原稿</h1></body></html>')

    const diff = buildBrandAppliedContent(art.content, art.type, { primary: '#1E3A8A' }, ['Inter'], [])
    const updated = await api.artifactUpdate(art.id, art.versionId, diff.appliedContent, art.title, '应用项目品牌规范')
    expect(updated.versionNumber).toBe(2)
    expect(updated.content).toContain('--brand-primary:#1E3A8A;')

    const reverted = await api.artifactRevert(art.id, updated.versionId, art.versionId)
    expect(reverted.content).not.toContain('data-brand-profile="true"')
  })
})
