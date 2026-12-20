/** Pure helpers for local search rendering, filtering, and provenance labels. */

export interface HighlightSegment {
  text: string
  matched: boolean
}

export type TimeRangePreset = 'all' | '24h' | '7d' | '30d' | '90d'

const MS_PER_HOUR = 3_600_000
const MS_PER_DAY = 86_400_000

/** Converts a time-range preset into a lower-bound Unix millisecond timestamp. */
export function timeRangeStartMs(preset: TimeRangePreset, nowMs: number = Date.now()): number | null {
  switch (preset) {
    case 'all':
      return null
    case '24h':
      return nowMs - 24 * MS_PER_HOUR
    case '7d':
      return nowMs - 7 * MS_PER_DAY
    case '30d':
      return nowMs - 30 * MS_PER_DAY
    case '90d':
      return nowMs - 90 * MS_PER_DAY
  }
}

/** Splits a plain query into unique non-empty literal terms (capped at 8). */
export function splitSearchTerms(rawQuery: string): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const part of rawQuery.trim().split(/\s+/)) {
    if (!part) continue
    const key = part.toLowerCase()
    if (seen.has(key)) continue
    seen.add(key)
    out.push(part)
    if (out.length >= 8) break
  }
  return out
}

/**
 * Splits plain text into literal matched/unmatched segments for safe React rendering
 * (never uses dangerouslySetInnerHTML or unescaped regexes).
 */
export function highlightTextSegments(text: string, rawQuery: string): HighlightSegment[] {
  const terms = splitSearchTerms(rawQuery)
  if (!text || terms.length === 0) {
    return [{ text, matched: false }]
  }
  const lower = text.toLowerCase()
  const lowerTerms = terms.map((t) => t.toLowerCase()).sort((a, b) => b.length - a.length)
  const ranges: Array<[number, number]> = []

  for (const needle of lowerTerms) {
    let cursor = 0
    while (cursor <= lower.length - needle.length) {
      const idx = lower.indexOf(needle, cursor)
      if (idx === -1) break
      ranges.push([idx, idx + needle.length])
      cursor = idx + needle.length
    }
  }
  if (ranges.length === 0) {
    return [{ text, matched: false }]
  }
  ranges.sort((a, b) => (a[0] !== b[0] ? a[0] - b[0] : b[1] - a[1]))
  const merged: Array<[number, number]> = []
  for (const [start, end] of ranges) {
    const last = merged[merged.length - 1]
    if (last && start <= last[1]) {
      last[1] = Math.max(last[1], end)
    } else {
      merged.push([start, end])
    }
  }

  const segments: HighlightSegment[] = []
  let pos = 0
  for (const [start, end] of merged) {
    if (start > pos) {
      segments.push({ text: text.slice(pos, start), matched: false })
    }
    segments.push({ text: text.slice(start, end), matched: true })
    pos = end
  }
  if (pos < text.length) {
    segments.push({ text: text.slice(pos), matched: false })
  }
  return segments
}

/** Formats a Unix millisecond timestamp concisely for search hits and library lists. */
export function formatShortTimestamp(ms: number): string {
  const d = new Date(ms)
  if (Number.isNaN(d.getTime())) return ''
  const year = d.getFullYear()
  const month = String(d.getMonth() + 1).padStart(2, '0')
  const day = String(d.getDate()).padStart(2, '0')
  const hour = String(d.getHours()).padStart(2, '0')
  const minute = String(d.getMinutes()).padStart(2, '0')
  return `${year}-${month}-${day} ${hour}:${minute}`
}

/** Human-readable label for each artifact type (matching existing Artifact panel wording). */
export function artifactTypeLabel(type: string): string {
  switch (type) {
    case 'markdown':
      return 'Markdown'
    case 'code':
      return '代码'
    case 'html':
      return 'HTML'
    case 'svg':
      return 'SVG'
    case 'chart':
      return '图表'
    case 'composition':
      return '组合页面'
    default:
      return type
  }
}

/** Formats cross-session / cross-project source badge text. */
export function formatSourceOrigin(
  projectName: string | null | undefined,
  conversationTitle: string,
  versionNumber?: number | null,
): string {
  const scope = projectName ? `${projectName} / ${conversationTitle}` : `独立会话 / ${conversationTitle}`
  return versionNumber && versionNumber > 0 ? `${scope} · v${versionNumber}` : scope
}
