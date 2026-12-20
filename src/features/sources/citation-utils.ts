import type {
  SearchProviderKind,
  SnippetBasis,
  SourceBindingView,
  SourceVerificationStatus,
} from '@/lib/contract'

export const UNVERIFIED_LABEL_TEXT = '来源待核实'
const VALID_LABEL_RE = /^[ABF][1-9]\d*$/
const TRACKING_PARAMS = new Set([
  'fbclid',
  'gclid',
  'gclsrc',
  'dclid',
  'msclkid',
  'twclid',
  'yclid',
  'mc_cid',
  'mc_eid',
  'igshid',
  'mkt_tok',
  'oly_anon_id',
  'oly_enc_id',
  '_hsenc',
  '_hsmi',
  'hsctatracking',
  'vero_id',
  'ref',
  'ref_src',
  'ref_url',
  'spm',
  'si',
  'sc_cid',
])

export interface ParsedCitationMarker {
  label: string
  start: number
  end: number
}

export interface ResolvedCitationMarker extends ParsedCitationMarker {
  bound: boolean
  fallbackText: string | null
  binding: SourceBindingView | null
}

/** Validates an http/https URL strictly (rejects embedded credentials and dangerous schemes). */
export function isSafeHttpUrl(raw: string | null | undefined): raw is string {
  if (!raw || raw.length > 2048) return false
  try {
    const parsed = new URL(raw.trim())
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return false
    if (parsed.username || parsed.password) return false
    const host = parsed.hostname.toLowerCase()
    if (!host || host === 'localhost' || host.endsWith('.local') || host === '0.0.0.0' || host === '::1') {
      return false
    }
    return true
  } catch {
    return false
  }
}

export function canonicalizeUrlForDedup(raw: string): string | null {
  if (!isSafeHttpUrl(raw)) return null
  try {
    const parsed = new URL(raw.trim())
    parsed.hash = ''
    parsed.hostname = parsed.hostname.toLowerCase()
    if ((parsed.protocol === 'http:' && parsed.port === '80') || (parsed.protocol === 'https:' && parsed.port === '443')) {
      parsed.port = ''
    }
    const kept: Array<[string, string]> = []
    parsed.searchParams.forEach((value, key) => {
      const lower = key.toLowerCase()
      if (!lower.startsWith('utm_') && !TRACKING_PARAMS.has(lower)) {
        kept.push([key, value])
      }
    })
    kept.sort((a, b) => a[0].localeCompare(b[0]) || a[1].localeCompare(b[1]))
    parsed.search = ''
    for (const [k, v] of kept) parsed.searchParams.append(k, v)
    if (parsed.pathname.length > 1 && parsed.pathname.endsWith('/')) {
      parsed.pathname = parsed.pathname.replace(/\/+$/, '')
    }
    return parsed.toString()
  } catch {
    return null
  }
}

/**
 * Mirrors Rust `citations::parser::parse_citation_markers`.
 * Only matches explicit `[A1]`, `[B2]`, `[F1]`, `[A1, B2]`, `[^B1]` outside code blocks/spans.
 * Plain numbers like `[1]` and markdown links like `[A1](https://...)` are NEVER auto-linked.
 */
export function parseCitationMarkers(text: string): ParsedCitationMarker[] {
  const markers: ParsedCitationMarker[] = []
  let i = 0
  let inFence = false
  let atLineStart = true
  let inlineTicks = 0

  while (i < text.length) {
    if (inlineTicks === 0 && atLineStart && text.startsWith('```', i)) {
      inFence = !inFence
      i += 3
      atLineStart = false
      continue
    }
    const ch = text[i]
    if (ch === '\n') {
      atLineStart = true
      i += 1
      continue
    }
    if (inFence) {
      atLineStart = atLineStart && /\s/.test(ch)
      i += 1
      continue
    }
    if (ch === '`') {
      let count = 0
      while (i + count < text.length && text[i + count] === '`') count += 1
      if (inlineTicks === 0) inlineTicks = count
      else if (inlineTicks === count) inlineTicks = 0
      i += count
      atLineStart = false
      continue
    }
    if (inlineTicks === 0 && ch === '[') {
      const close = text.indexOf(']', i + 1)
      if (close > i + 1 && close - i <= 64 && text[close + 1] !== '(') {
        const inner = text.slice(i + 1, close).trim().replace(/^\^/, '').trim()
        const parts = inner.split(',').map((p) => p.trim().replace(/^\^/, '').trim())
        if (parts.length > 0 && parts.every((p) => VALID_LABEL_RE.test(p))) {
          for (const label of parts) {
            markers.push({ label, start: i, end: close + 1 })
          }
          i = close + 1
          atLineStart = false
          continue
        }
      }
    }
    atLineStart = atLineStart && /\s/.test(ch)
    i += 1
  }
  return markers
}

export function resolveCitationMarkers(
  text: string,
  bindings: readonly SourceBindingView[],
): ResolvedCitationMarker[] {
  const byLabel = new Map<string, SourceBindingView>()
  for (const b of bindings) byLabel.set(b.localLabel, b)
  return parseCitationMarkers(text).map((m) => {
    const found = byLabel.get(m.label) ?? null
    return {
      ...m,
      bound: found !== null,
      fallbackText: found ? null : UNVERIFIED_LABEL_TEXT,
      binding: found,
    }
  })
}

export function snippetBasisLabel(basis: SnippetBasis): string {
  switch (basis) {
    case 'searchSnippet':
      return '根据搜索摘要'
    case 'webPageBody':
      return '已读取网页正文'
    case 'linkLeadOnly':
      return '仅链接线索'
    case 'attachmentExcerpt':
      return '本地附件摘录'
    case 'tableRow':
      return '本地表格数据'
    case 'manualEntry':
      return '手动附加来源'
  }
}

export function verificationStatusLabel(status: SourceVerificationStatus): string {
  switch (status) {
    case 'verified':
      return '已绑定快照'
    case 'linkLeadOnly':
      return '仅链接线索（不作事实支撑）'
    case 'assetMissing':
      return '原附件已移除'
    case 'unverified':
      return UNVERIFIED_LABEL_TEXT
  }
}

export function warningLabel(code: string): string {
  switch (code) {
    case 'truncated':
      return '摘要已截断'
    case 'emptySnippet':
      return '无摘要文本'
    case 'linkLeadOnly':
      return '仅链接线索，不参与事实支撑'
    case 'possibleRepublication':
      return '可能转载（不计为独立证据）'
    case 'invalidDate':
      return '发布日期格式无法核实'
    case 'assetMissing':
      return '原附件已移除（保留快照哈希）'
    case 'promptInjectionDetected':
      return '含可疑指令文本（已按不可信文本隔离）'
    default:
      return code
  }
}

export function previewUnsupportedFilters(
  kind: SearchProviderKind,
  language: string | null,
  strictLanguageFilter: boolean,
): string[] {
  const unsupported: string[] = []
  if (kind === 'exa') {
    if (language) unsupported.push('language')
    if (strictLanguageFilter) unsupported.push('filterByLanguage')
  } else if (kind === 'brave' && strictLanguageFilter) {
    unsupported.push('filterByLanguage')
  } else if (kind === 'tavily' && strictLanguageFilter && !language) {
    unsupported.push('filterByLanguage')
  }
  return unsupported
}

export function formatLocatorSummary(locator: Record<string, unknown> | null | undefined): string | null {
  if (!locator) return null
  const parts: string[] = []
  if (typeof locator.sheetName === 'string' && locator.sheetName) parts.push(`工作表 ${locator.sheetName}`)
  if (typeof locator.pageStart === 'number') {
    const end = typeof locator.pageEnd === 'number' && locator.pageEnd !== locator.pageStart ? `–${locator.pageEnd}` : ''
    parts.push(`第 ${locator.pageStart}${end} 页`)
  }
  if (typeof locator.rowStart === 'number') {
    const end = typeof locator.rowEnd === 'number' && locator.rowEnd !== locator.rowStart ? `–${locator.rowEnd}` : ''
    parts.push(`第 ${locator.rowStart}${end} 行`)
  }
  if (typeof locator.lineStart === 'number') {
    const end = typeof locator.lineEnd === 'number' && locator.lineEnd !== locator.lineStart ? `–${locator.lineEnd}` : ''
    parts.push(`第 ${locator.lineStart}${end} 行`)
  }
  return parts.length > 0 ? parts.join(' · ') : null
}

/** Counts independent factual sources (excluding link leads, duplicates, and possible republications). */
export function countIndependentEvidence(bindings: readonly SourceBindingView[]): number {
  return bindings.filter(
    (b) =>
      b.snapshot.supportsFacts &&
      !b.snapshot.duplicateOfSourceId &&
      !b.snapshot.republicationOfSourceId,
  ).length
}
