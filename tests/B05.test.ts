/**
 * RB05 · 编辑本地模板、替参及导入导出（行为测试）
 * 覆盖规格 B05：必填参数校验、缺参拒绝、HTML 特殊字符转义、拒绝表达式执行、导入导出一致且撞名另存。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB05 · 本地模板管理、安全参数替换与导入导出（行为测试）', () => {
  test('缺参拒绝、HTML 特殊字符按目标转义不执行代码、导出后重新导入撞名另存不覆盖原模板', async () => {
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

    // 缺少必填参数 title 必须拒绝
    await expect(api.templateRender(tpl.id, {})).rejects.toThrow()

    // 传入包含脚本标签的特殊字符必须按 HTML 目标转义
    const rendered = await api.templateRender(tpl.id, {
      title: '<script>alert(1)</script> & 发布',
    })
    expect(rendered.content).not.toContain('<script>')
    expect(rendered.content).toContain('&lt;script&gt;')
    expect(rendered.content).toContain('#2563EB')

    // 导出并重新导入：撞名另存为新副本，原模板保留
    const exportedJson = await api.templateExport(tpl.id)
    const imported = await api.templateImport(exportedJson)
    expect(imported.id).not.toBe(tpl.id)
    expect(imported.name).toContain('产品发布卡')
    const all = await api.templateList()
    expect(all.some((t) => t.id === tpl.id)).toBe(true)
    expect(all.some((t) => t.id === imported.id)).toBe(true)
  })
})
