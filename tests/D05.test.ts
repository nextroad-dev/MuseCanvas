/**
 * RD05 · 重新抓取并比较来源更新（真实前端行为测试）
 * 覆盖规格 D05：离线/抓取失败保留旧快照、内容变化展示差异且确认才换绑、URL 去重与独立证据计数。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { EvidencePanel } from '@/features/sources/evidence'
import { SourcePanel } from '@/features/sources/source-panel'
import {
  canonicalizeUrlForDedup,
  countIndependentEvidence,
  formatLocatorSummary,
  isSafeHttpUrl,
  warningLabel,
} from '@/features/sources/citation-utils'
import type { SourceBindingView, SourceRefreshPreview, SourceSnapshot } from '@/lib/contract'

function makeBinding(
  overrides: Partial<SourceBindingView> & { snapshot?: Partial<SourceSnapshot> } = {},
): SourceBindingView {
  const { snapshot, ...rest } = overrides
  return {
    bindingId: 'bind-1',
    localLabel: 'A1',
    labelGroup: 'manual',
    position: null,
    anchor: null,
    verificationStatus: 'verified',
    ...rest,
    snapshot: {
      id: 'snap-old',
      kind: 'web',
      title: '服务条款页面',
      safeUrl: 'https://example.com/terms',
      canonicalUrl: 'https://example.com/terms',
      domain: 'example.com',
      retrievedAt: 1_766_000_000_000,
      publishedAt: '2026-01-02',
      providerId: 'prov-1',
      providerDisplayName: 'Tavily',
      providerKind: 'tavily',
      batchId: null,
      runId: null,
      queryText: null,
      snippet: '旧条款正文',
      snippetBasis: 'webPageBody',
      supportsFacts: true,
      assetId: null,
      assetSha256: null,
      assetName: null,
      locator: null,
      warnings: [],
      duplicateOfSourceId: null,
      republicationOfSourceId: null,
      createdAt: 1_766_000_000_000,
      ...snapshot,
    },
  }
}

function makePreview(overrides: Partial<SourceRefreshPreview> = {}): SourceRefreshPreview {
  return {
    id: 'refresh-1',
    oldSnapshotId: 'snap-old',
    newHash: 'hash-new',
    diff: [],
    bindingId: 'bind-1',
    changed: false,
    offlineFallback: false,
    confirmed: false,
    ...overrides,
  }
}

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

describe('RD05 · 来源重抓去重、差异对比与确认换绑（真实前端行为）', () => {
  test('离线回退保留旧快照，仅内容变化时展示差异并显式确认换绑，确认后按钮消失', () => {
    const check = {
      claimId: 'claim-1',
      claimText: '条款约定 30 日退款',
      verdict: 'verified' as const,
      detail: '已核实',
      snapshotId: 'snap-old',
      bindingId: 'bind-1',
      publishedAt: '2026-01-02',
    }

    const offlineHtml = renderToStaticMarkup(
      createElement(EvidencePanel, {
        checks: [check],
        refreshPreview: makePreview({ offlineFallback: true, changed: false }),
      }),
    )
    expect(offlineHtml).toContain('当前离线或抓取失败，继续保留旧快照可读')
    expect(offlineHtml).not.toContain('确认换绑')
    expect(offlineHtml).toContain('支持主张 · snap-old')
    expect(offlineHtml).toContain('发布于 2026-01-02')
    expect(buttonAttrs(offlineHtml, '重新抓取')).not.toContain('disabled=""')

    const changedHtml = renderToStaticMarkup(
      createElement(EvidencePanel, {
        checks: [check],
        refreshPreview: makePreview({
          changed: true,
          offlineFallback: false,
          diff: [
            { kind: 'removed', text: '旧条款正文' },
            { kind: 'added', text: '更新后的条款正文' },
          ],
        }),
      }),
    )
    expect(changedHtml).toContain('来源内容有更新，请确认是否替换引用绑定')
    expect(changedHtml).toContain('- 旧条款正文')
    expect(changedHtml).toContain('+ 更新后的条款正文')
    expect(buttonAttrs(changedHtml, '确认换绑')).not.toContain('disabled=""')

    const confirmedHtml = renderToStaticMarkup(
      createElement(EvidencePanel, {
        checks: [check],
        refreshPreview: makePreview({ changed: true, confirmed: true }),
      }),
    )
    expect(confirmedHtml).not.toContain('确认换绑')

    const sameHashHtml = renderToStaticMarkup(
      createElement(EvidencePanel, {
        checks: [check],
        refreshPreview: makePreview({ changed: false, offlineFallback: false }),
      }),
    )
    expect(sameHashHtml).toContain('内容哈希一致，已去重')

    const unboundHtml = renderToStaticMarkup(
      createElement(EvidencePanel, {
        checks: [{
          ...check,
          bindingId: null,
          snapshotRefs: [{
            snapshotId: 'snap-unbound',
            bindingId: null,
            supportsClaim: true,
          }],
        }],
      }),
    )
    expect(buttonAttrs(unboundHtml, '重新抓取')).toContain('disabled=""')
    expect(unboundHtml).toContain('该来源尚未绑定到消息或作品')
  })

  test('URL 规范化去重、安全协议校验与独立证据计数正确，来源面板安全展示快照与未核实引用', () => {
    expect(isSafeHttpUrl('https://example.com/a')).toBe(true)
    expect(isSafeHttpUrl('http://localhost/a')).toBe(false)
    expect(isSafeHttpUrl('https://user:pass@example.com/a')).toBe(false)
    expect(isSafeHttpUrl('javascript:alert(1)')).toBe(false)
    expect(canonicalizeUrlForDedup('https://Example.COM:443/a/?utm_source=x&b=2&a=1#frag')).toBe(
      'https://example.com/a?a=1&b=2',
    )
    expect(canonicalizeUrlForDedup('http://localhost/private')).toBeNull()
    expect(
      formatLocatorSummary({ sheetName: '条款表', pageStart: 2, pageEnd: 4, rowStart: 3, rowEnd: 3, lineStart: 10, lineEnd: 12 }),
    ).toBe('工作表 条款表 · 第 2–4 页 · 第 3 行 · 第 10–12 行')
    expect(warningLabel('promptInjectionDetected')).toContain('可疑指令文本')

    const independent = makeBinding({ bindingId: 'b1' })
    const duplicate = makeBinding({ bindingId: 'b2', snapshot: { id: 's2', duplicateOfSourceId: 'snap-old' } })
    const republished = makeBinding({ bindingId: 'b3', snapshot: { id: 's3', republicationOfSourceId: 'snap-old' } })
    const linkOnly = makeBinding({ bindingId: 'b4', snapshot: { id: 's4', supportsFacts: false } })
    expect(countIndependentEvidence([independent, duplicate, republished, linkOnly])).toBe(1)

    const web = makeBinding({
      localLabel: 'A1',
      snapshot: {
        snippet: '旧条款正文 <script>alert(1)</script>',
        locator: { pageStart: 2, pageEnd: 4, lineStart: 10, lineEnd: 12 },
        warnings: ['truncated', 'promptInjectionDetected'],
      },
    })
    const local = makeBinding({
      bindingId: 'bind-2',
      localLabel: 'B2',
      snapshot: {
        id: 'snap-local',
        kind: 'attachmentPage',
        title: '合同附件',
        safeUrl: null,
        snippet: '附件摘录',
        snippetBasis: 'attachmentExcerpt',
        assetName: '合同.pdf',
        locator: { sheetName: '条款表', rowStart: 2, rowEnd: 3 },
      },
    })
    const html = renderToStaticMarkup(
      createElement(SourcePanel, {
        sources: [web, local],
        selectedLabel: 'B2',
        unresolvedLabels: ['F3'],
        onOpenUrl: () => {},
      }),
    )
    expect(html).toContain('来源')
    expect(html).toContain('共 2 条 · 含已读取网页正文')
    expect(html).toContain('来源待核实')
    expect(html).toContain('以下引用缺少对应来源：F3')
    expect(html).toContain('合同.pdf')
    expect(html).toContain('工作表 条款表 · 第 2–3 行')
    expect(html).toContain('第 2–4 页 · 第 10–12 行')
    expect(html).not.toContain('<script>alert(1)</script>')
    expect(html).toContain('&lt;script&gt;alert(1)&lt;/script&gt;')
    expect(html).toContain('摘要已截断')
    expect((html.match(/打开原文/g) ?? []).length).toBe(1)
  })
})
