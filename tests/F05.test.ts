/**
 * RF05 · 完整迁移项目（真实前端行为测试）
 * 覆盖规格 F05：迁移面板排除凭据与覆盖确认入口、导出清洁与新鲜度预检客户端规则。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  buildPaginatedPrintableHtml,
  collectLocalAssetRefs,
  sanitizeHtmlForCapture,
} from '@/features/artifact/export-client'
import {
  isExportPreviewFresh,
  normalizePageBreaks,
  requestFreshExportPreview,
  type ExportPreviewClient,
} from '@/features/artifact/export-preview'
import { ProjectTransferPanel } from '@/features/projects/transfer'
import type { ArtifactExportMode, ArtifactExportPreview } from '@/lib/contract'

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

function makePreview(overrides: Partial<ArtifactExportPreview> = {}): ArtifactExportPreview {
  return {
    artifactId: 'art-f05',
    versionId: 'ver-f05-1',
    mode: 'safeStatic',
    pageBreaks: [],
    pageCount: 1,
    manifest: [],
    digest: 'sha256:f05',
    hasInlineScripts: false,
    missingImages: [],
    externalLinks: [],
    ...overrides,
  }
}

describe('RF05 · 单项目完整迁移导出与导入（真实前端行为）', () => {
  test('迁移面板说明自动排除凭据，导出/导入路径为空时禁用提交并默认不确认覆盖', () => {
    const html = renderToStaticMarkup(createElement(ProjectTransferPanel, { projectId: 'proj-f05' }))
    expect(html).toContain('aria-label="单项目完整迁移"')
    expect(html).toContain('项目完整迁移（含历史、分支、画布与流程，自动排除凭据）')
    expect(html).toContain('导出迁移包路径（.zip，由系统保存对话框授权）')
    expect(html).toContain('待导入迁移包路径（.zip，由系统文件选择器选择）')
    expect(html).toContain('选择导出路径')
    expect(html).toContain('选择迁移包')
    expect(html).toContain('已确认允许覆盖导出目标（仅在保存对话框确认后勾选）')
    expect(html).toContain('type="checkbox"')
    expect(html).not.toMatch(/<input[^>]*type="checkbox"[^>]*checked=""/)
    expect(buttonAttrs(html, '导出项目包')).toContain('disabled=""')
    expect(buttonAttrs(html, '校验并导入')).toContain('disabled=""')
    expect(html).not.toContain('清单 v')
    expect(html).not.toContain('已导入为项目')
  })

  test('导出清洁、本地资源收集与分页打印规则去除脚本并标记分页符', () => {
    const refs = collectLocalAssetRefs(
      '<img src="assets/a.png"><img src="assets/a.png"><img src="https://cdn.example/x.png">' +
        '<img src="data:image/png;base64,AA"><a href="#top">x</a><a href="docs/readme.pdf">',
    )
    expect(refs).toEqual(['assets/a.png', 'docs/readme.pdf'])

    const dangerous =
      '<div onclick="steal()">正文</div><script>fetch("https://evil.invalid")</script>' +
      '<iframe src="https://evil.invalid"></iframe><a href="javascript:alert(1)">链接</a>'
    const clean = sanitizeHtmlForCapture(dangerous)
    expect(clean).toContain('正文')
    expect(clean).not.toContain('<script')
    expect(clean).not.toContain('<iframe')
    expect(clean).not.toContain('onclick')
    expect(clean).not.toContain('javascript:')
    expect(clean).toContain('href="about:blank"')

    expect(normalizePageBreaks([3, 0, -1, 1, 3, Number.NaN])).toEqual([1, 3])
    const paginated = buildPaginatedPrintableHtml(
      { type: 'html', title: '迁移导出', content: '<p>第一页</p><p>第二页</p><script>bad()</script>' },
      [10],
    )
    expect(paginated.pageCount).toBe(2)
    expect(paginated.html).toContain('data-page-break="10"')
    expect(paginated.html).toContain('<p>第一页</p>')
    expect(paginated.html).not.toContain('<script')
  })

  test('导出预检客户端按版本/模式/分页收集本地资源校验新鲜度并拒绝过期摘要', async () => {
    const calls: Array<{
      conversationId: string
      artifactId: string
      mode: ArtifactExportMode
      versionId?: string | null
      pageBreaks?: number[] | null
      knownLocalPaths?: string[] | null
      pdfHtml?: string | null
    }> = []
    const client: ExportPreviewClient = {
      artifactExportPreview: async (
        conversationId,
        artifactId,
        mode,
        versionId,
        pageBreaks,
        knownLocalPaths,
        pdfHtml,
      ) => {
        calls.push({ conversationId, artifactId, mode, versionId, pageBreaks, knownLocalPaths, pdfHtml })
        return makePreview({
          artifactId,
          versionId: versionId ?? '',
          mode,
          pageBreaks: pageBreaks ?? [],
        })
      },
    }
    const doc = {
      id: 'art-f05',
      conversationId: 'conv-f05',
      versionId: 'ver-f05-1',
      content: '<img src="assets/a.png"><img src="https://cdn.example/x.png">',
      type: 'html' as const,
      title: '导出稿',
      versionNumber: 1,
    }

    const preview = await requestFreshExportPreview(client, doc, 'safeStatic', [5, 5, 0])
    expect(calls[0]).toEqual({
      conversationId: 'conv-f05',
      artifactId: 'art-f05',
      mode: 'safeStatic',
      versionId: 'ver-f05-1',
      pageBreaks: [5],
      knownLocalPaths: ['assets/a.png'],
      pdfHtml: null,
    })
    expect(preview.artifactId).toBe('art-f05')
    expect(isExportPreviewFresh(preview, 'ver-f05-1', { mode: 'safeStatic', pageBreaks: [5] })).toBe(true)
    expect(isExportPreviewFresh(preview, 'ver-f05-2')).toBe(false)
    expect(isExportPreviewFresh({ ...preview, digest: '   ' }, 'ver-f05-1')).toBe(false)

    await requestFreshExportPreview(client, doc, 'pdf', [])
    expect(calls[1]?.mode).toBe('pdf')
    expect(calls[1]?.pdfHtml).toContain('<!doctype html>')
    expect(calls[1]?.pdfHtml).toContain('导出稿')

    const staleClient: ExportPreviewClient = {
      artifactExportPreview: async () => makePreview({ digest: '' }),
    }
    await expect(requestFreshExportPreview(staleClient, doc, 'safeStatic', [])).rejects.toThrow(
      /摘要已过期或作品版本已变化/,
    )
    const wrongVersionClient: ExportPreviewClient = {
      artifactExportPreview: async () => makePreview({ versionId: 'ver-other' }),
    }
    await expect(requestFreshExportPreview(wrongVersionClient, doc, 'safeStatic', [])).rejects.toThrow(
      /摘要已过期或作品版本已变化/,
    )
  })
})
