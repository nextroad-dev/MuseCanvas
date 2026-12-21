/**
 * RA06 · 查看真实导出、分页及脚本资源风险（行为测试）
 * 覆盖规格 A06：调整分页后预览页数一致、列内联脚本/缺图/外链、版本变化使旧摘要失效。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'
import { MALICIOUS_HTML_FIXTURE } from './helpers/workspace-082'

describe('RA06 · 真实导出预览、分页与脚本资源风险检查（行为测试）', () => {
  test('识别内联脚本、缺失图片与外链风险，调整分页更新预览，且版本变更使旧 digest 失效', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('A06 导出预检')
    const v1 = await api.artifactCreate(conv.id, 'html', '风险页面', MALICIOUS_HTML_FIXTURE)

    const preview1 = await api.artifactExportPreview(conv.id, v1.id, 'safeStatic', v1.versionId, [1, 3], [])
    expect(preview1.versionId).toBe(v1.versionId)
    expect(preview1.hasInlineScripts).toBe(true)
    expect(preview1.externalLinks.some((u) => u.includes('tracker.example.invalid'))).toBe(true)
    expect(preview1.missingImages.some((p) => p.includes('missing/not-found.png'))).toBe(true)
    expect(preview1.manifest.some((i) => i.kind === 'inlineScript')).toBe(true)
    expect(preview1.manifest.some((i) => i.kind === 'externalLink')).toBe(true)
    expect(preview1.manifest.some((i) => i.kind === 'missingImage')).toBe(true)
    expect(preview1.pageBreaks).toEqual([1, 3])
    expect(preview1.digest).toBeTruthy()

    // 传入全部已知本地资源路径后，缺失图片列表清空
    const previewResolved = await api.artifactExportPreview(
      conv.id,
      v1.id,
      'safeStatic',
      v1.versionId,
      [1, 3],
      ['missing/not-found.png', 'assets/logo.png', 'other/logo.png'],
    )
    expect(previewResolved.missingImages).toEqual([])

    // 版本内容更新后，新预览的 versionId 与 digest 必须变化，旧摘要自动失效
    const v2 = await api.artifactUpdate(v1.id, v1.versionId, '<main><h1>纯净页面</h1></main>', '纯净页面')
    const preview2 = await api.artifactExportPreview(conv.id, v1.id, 'pdf', v2.versionId, [2], [])
    expect(preview2.versionId).toBe(v2.versionId)
    expect(preview2.digest).not.toBe(preview1.digest)
    expect(preview2.hasInlineScripts).toBe(false)
    expect(preview2.pageBreaks).toEqual([2])
  })
})
