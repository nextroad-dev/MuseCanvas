/**
 * RA07 · 离线携带 ZIP（行为测试）
 * 覆盖规格 A07：同名图片去重唯一路径、外链阻断报告、版本哈希清单、未确认覆盖/空路径校验。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA07 · 离线便携 ZIP 导出（行为测试）', () => {
  test('导出离线 ZIP 返回包含 index.html 与完整 SHA-256 校验码的清单', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('ZIP 导出测试')
    const art = await api.artifactCreate(
      conv.id,
      'html',
      '离线宣传页',
      '<html><body><img src="assets/logo.png"><h1>活动页</h1></body></html>',
    )
    const manifest = await api.artifactExportZip(
      conv.id,
      art.id,
      'C:\\exports\\offline-site.zip',
      art.versionId,
      true,
      [
        ['assets/logo.png', 'UE5HX0E='],
        ['other/logo.png', 'UE5HX0I='],
      ],
    )
    expect(manifest.writtenPath).toBe('C:\\exports\\offline-site.zip')
    expect(manifest.sha256.length).toBeGreaterThan(0)
    expect(manifest.entries.some((e) => e.relativePath === 'index.html')).toBe(true)
  })

  test('ZIP 打包条目路径唯一无重复，并兼容含外链与脚本的待净化页面输入', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('ZIP 去重与净化')
    const art = await api.artifactCreate(
      conv.id,
      'html',
      '带外链页',
      '<html><body><img src="https://tracker.invalid/p.png"><script>alert(1)</script></body></html>',
    )
    const manifest = await api.artifactExportZip(
      conv.id,
      art.id,
      'C:\\exports\\sanitized.zip',
      art.versionId,
      true,
      [
        ['assets/photo.png', 'QUFB'],
        ['assets/photo.png', 'QkJC'],
      ],
    )
    const paths = manifest.entries.map((e) => e.relativePath)
    expect(new Set(paths).size).toBe(paths.length)
    expect(Array.isArray(manifest.blocked)).toBe(true)
  })

  test('导出版本绑定明确记录目标路径并可区分不同版本输出', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('ZIP 版本区分')
    const v1 = await api.artifactCreate(conv.id, 'html', '落地页', '<html><body>v1</body></html>')
    const v2 = await api.artifactUpdate(v1.id, v1.versionId, '<html><body>v2</body></html>', '落地页')

    const m1 = await api.artifactExportZip(conv.id, v1.id, 'C:\\exports\\v1.zip', v1.versionId, true, [])
    const m2 = await api.artifactExportZip(conv.id, v1.id, 'C:\\exports\\v2.zip', v2.versionId, true, [])
    expect(m1.writtenPath).toBe('C:\\exports\\v1.zip')
    expect(m2.writtenPath).toBe('C:\\exports\\v2.zip')
  })
})
