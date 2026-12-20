import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  canonicalizeUrlForDedup,
  countIndependentEvidence,
  formatLocatorSummary,
  isSafeHttpUrl,
  parseCitationMarkers,
  previewUnsupportedFilters,
  resolveCitationMarkers,
  snippetBasisLabel,
  UNVERIFIED_LABEL_TEXT,
  verificationStatusLabel,
  warningLabel,
} from '@/features/sources/citation-utils'
import type { SourceBindingView } from '@/lib/contract'

function makeBinding(
  localLabel: string,
  overrides: Partial<SourceBindingView['snapshot']> = {},
  verificationStatus: SourceBindingView['verificationStatus'] = 'verified',
): SourceBindingView {
  return {
    bindingId: `bind-${localLabel}`,
    localLabel,
    labelGroup: localLabel.startsWith('A') ? 'manual' : localLabel.startsWith('F') ? 'attachment' : 'autoBatch',
    position: 0,
    anchor: null,
    verificationStatus,
    snapshot: {
      id: `src-${localLabel}`,
      kind: localLabel.startsWith('F') ? 'tableRow' : 'web',
      title: `Source ${localLabel}`,
      safeUrl: 'https://example.org/doc',
      canonicalUrl: 'https://example.org/doc',
      domain: 'example.org',
      retrievedAt: 1766000000000,
      publishedAt: '2026-12-01',
      providerId: 'p1',
      providerDisplayName: 'Exa',
      providerKind: 'exa',
      batchId: null,
      runId: null,
      queryText: 'q',
      snippet: 'Excerpt text',
      snippetBasis: 'searchSnippet',
      supportsFacts: true,
      assetId: null,
      assetSha256: null,
      assetName: null,
      locator: null,
      warnings: [],
      duplicateOfSourceId: null,
      republicationOfSourceId: null,
      createdAt: 1766000000000,
      ...overrides,
    },
  }
}

describe('research & citations frontend helpers', () => {
  it('validates http/https URLs strictly and canonicalizes tracking params', () => {
    expect(isSafeHttpUrl('https://docs.example.org/guide?version=2')).toBe(true)
    expect(isSafeHttpUrl('javascript:alert(1)')).toBe(false)
    expect(isSafeHttpUrl('data:text/html,hi')).toBe(false)
    expect(isSafeHttpUrl('https://user:pass@example.org/')).toBe(false)
    expect(isSafeHttpUrl('http://localhost:3000/')).toBe(false)

    const a = canonicalizeUrlForDedup('HTTPS://Docs.Example.ORG:443/guide/?utm_source=exa&version=2&fbclid=1#frag')
    const b = canonicalizeUrlForDedup('https://docs.example.org/guide?version=2&gclid=2')
    expect(a).toBe(b)
    expect(a).toBe('https://docs.example.org/guide?version=2')
  })

  it('parses only explicit citation markers outside code and flags unknown IDs', () => {
    const sample = '结论 [B1]，结合 [F1, A1]。普通编号 [1]、裸文本 B2、[A1](https://x.test)、`[B9]` 与\n```\n[F9]\n```\n不解析。脚注 [^B2] 未知 [B99]。'
    const markers = parseCitationMarkers(sample)
    expect(markers.map((m) => m.label)).toEqual(['B1', 'F1', 'A1', 'B2', 'B99'])

    const resolved = resolveCitationMarkers(sample, [
      makeBinding('A1'),
      makeBinding('B1'),
      makeBinding('B2'),
      makeBinding('F1'),
    ])
    expect(resolved[0]?.bound).toBe(true)
    expect(resolved[4]?.bound).toBe(false)
    expect(resolved[4]?.fallbackText).toBe(UNVERIFIED_LABEL_TEXT)
  })

  it('reports unsupported filters before sending and excludes non-independent evidence', () => {
    expect(previewUnsupportedFilters('exa', 'zh-cn', false)).toEqual(['language'])
    expect(previewUnsupportedFilters('exa', 'zh-cn', true)).toEqual(['language', 'filterByLanguage'])
    expect(previewUnsupportedFilters('brave', 'zh-cn', true)).toEqual(['filterByLanguage'])
    expect(previewUnsupportedFilters('tavily', 'zh-cn', true)).toEqual([])
    expect(previewUnsupportedFilters('tavily', null, true)).toEqual(['filterByLanguage'])

    const bindings: SourceBindingView[] = [
      makeBinding('B1'),
      makeBinding('B2', { republicationOfSourceId: 'src-B1', warnings: ['possibleRepublication'] }),
      makeBinding('B3', { supportsFacts: false, snippet: '', snippetBasis: 'linkLeadOnly' }, 'linkLeadOnly'),
      makeBinding('F1', { kind: 'tableRow', snippetBasis: 'tableRow' }),
    ]
    expect(countIndependentEvidence(bindings)).toBe(2)
    expect(snippetBasisLabel('searchSnippet')).toBe('根据搜索摘要')
    expect(verificationStatusLabel('unverified')).toBe('来源待核实')
    expect(warningLabel('possibleRepublication')).toContain('可能转载')
    expect(formatLocatorSummary({ sheetName: 'Q4', rowStart: 1, rowEnd: 12 })).toBe('工作表 Q4 · 第 1–12 行')
  })

  it('keeps the 24-question bilingual evaluation dataset offline and balanced', () => {
    const raw = readFileSync(
      join(process.cwd(), 'src-tauri', 'tests', 'fixtures', 'search', 'eval_24_bilingual.json'),
      'utf8',
    )
    const parsed = JSON.parse(raw) as {
      liveExecutionAuthorized: boolean
      maxAuthorizedQueriesIfApproved: number
      liveMetricsStatus: Record<string, string>
      items: Array<{ language: string; category: string }>
    }
    expect(parsed.liveExecutionAuthorized).toBe(false)
    expect(parsed.maxAuthorizedQueriesIfApproved).toBe(72)
    expect(parsed.items.length).toBe(24)
    expect(Object.values(parsed.liveMetricsStatus).every((v) => v === '未测')).toBe(true)

    for (const lang of ['zh', 'en']) {
      for (const cat of ['recent_info', 'official_docs', 'long_tail', 'ambiguous']) {
        const count = parsed.items.filter((i) => i.language === lang && i.category === cat).length
        expect(count).toBe(3)
      }
    }
  })
})
