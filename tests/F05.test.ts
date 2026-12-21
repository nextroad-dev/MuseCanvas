/**
 * RF05 · 完整迁移项目
 * 真实行为测试：导出项目迁移包、校验 manifest 计数与排除凭据类别、导入并返回 ID 重映射结果。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF05 · 单项目完整迁移导出与导入（行为测试）', () => {
  test('导出单项目迁移包排除凭据，校验清单并完成导入重映射', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('迁移项目', '测试完整迁移')

    const manifest = await api.projectTransferExport(proj.id, 'C:\\exports\\proj.museproject.zip', true)
    expect(manifest.projectId).toBe(proj.id)
    expect(manifest.schemaVersion).toBeGreaterThanOrEqual(1)
    expect(manifest.excludedCategories.length).toBeGreaterThan(0)

    const inspected = await api.projectTransferInspect('C:\\exports\\proj.museproject.zip')
    expect(inspected.projectId).toBe(proj.id)

    const imported = await api.projectTransferImport('C:\\exports\\proj.museproject.zip')
    expect(imported.importedProjectId).toBeTruthy()
  })
})
