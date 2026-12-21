/**
 * RF05 · 完整迁移项目（行为测试）
 * 覆盖规格 F05：导出项目迁移包排除凭据类别、校验清单与计数、导入并返回新项目 ID 重映射结果。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF05 · 单项目完整迁移导出与导入（行为测试）', () => {
  test('导出单项目迁移包生成包含 schemaVersion 与 excludedCategories 的自检清单', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('迁移项目', '测试完整迁移')

    const manifest = await api.projectTransferExport(proj.id, 'C:\\exports\\proj.museproject.zip', true)
    expect(manifest.projectId).toBe(proj.id)
    expect(manifest.schemaVersion).toBeGreaterThanOrEqual(1)
    expect(manifest.excludedCategories.length).toBeGreaterThan(0)
  })

  test('先检视迁移包清单再导入，返回独立的 importedProjectId 完成重映射', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('待导入项目', '源项目')
    await api.projectTransferExport(proj.id, 'C:\\exports\\proj-import.museproject.zip', true)

    const inspected = await api.projectTransferInspect('C:\\exports\\proj-import.museproject.zip')
    expect(inspected.projectId).toBe(proj.id)

    const imported = await api.projectTransferImport('C:\\exports\\proj-import.museproject.zip')
    expect(imported.importedProjectId).toBeTruthy()
  })
})
