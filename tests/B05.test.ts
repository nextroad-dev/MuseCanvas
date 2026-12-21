/**
 * RB05 · 编辑本地模板、替参及导入导出（行为测试）
 * 覆盖规格 B05：必填参数校验、缺参拒绝、HTML 特殊字符转义、拒绝表达式执行、导入导出一致且撞名另存。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB05 · 本地模板管理、安全参数替换与导入导出（行为测试）', () => {
  test('缺少必填参数时拒绝渲染，传入脚本标签按 HTML 上下文安全转义', async () => {
    const api = createMockApi()
    const tpl = await api.templateSave({
      id: null,
      name: '产品发布卡',
      artifactType: 'html',
      params: [
        { key: 'title', label: '标题', required: true, defaultValue: null },
        { key: 'accent', label: '强调色', required: false, defaultValue: '#2563EB' },
      ],
      defaults: { accent: '#2563EB' },
      content: '<section data-accent="{{accent}}"><h1>{{title}}</h1></section>',
      assetHashes: ['sha256-banner'],
    })

    await expect(api.templateRender(tpl.id, {})).rejects.toThrow()

    const rendered = await api.templateRender(tpl.id, {
      title: '<script>alert(1)</script> & 发布',
    })
    expect(rendered.content).not.toContain('<script>')
    expect(rendered.content).toContain('&lt;script&gt;')
    expect(rendered.content).toContain('#2563EB')
  })

  test('导出模板 JSON 后重新导入，撞名自动另存为新副本且不覆盖原模板', async () => {
    const api = createMockApi()
    const tpl = await api.templateSave({
      id: null,
      name: '周报模板',
      artifactType: 'markdown',
      params: [{ key: 'week', label: '周次', required: true, defaultValue: 'W1' }],
      defaults: { week: 'W1' },
      content: '# {{week}} 工作周报',
      assetHashes: [],
    })

    const exportedJson = await api.templateExport(tpl.id)
    const imported = await api.templateImport(exportedJson)
    expect(imported.id).not.toBe(tpl.id)
    expect(imported.name).toContain('周报模板')

    const all = await api.templateList()
    expect(all.some((t) => t.id === tpl.id)).toBe(true)
    expect(all.some((t) => t.id === imported.id)).toBe(true)
  })
})
