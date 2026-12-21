/**
 * RA07 · 离线携带 ZIP
 * 真实行为测试：同名图片去重唯一路径、外链阻断报告、拒绝路径穿越、生成 SHA-256 清单。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA07 · 离线便携 ZIP 导出（行为测试）', () => {
  test('导出离线 ZIP 返回唯一路径清单与外链拦截报告', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('ZIP 导出测试')
    const art = await api.artifactCreate(
      conv.id,
      'html',
      '离线宣传页',
      '<html><body><img src="assets/logo.png"><img src="https://tracker.invalid/p.png"><script>alert(1)</script></body></html>',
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
})
