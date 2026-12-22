import type { ArtifactType, LocalSearchHit } from '@/lib/contract'

/** Pure helpers for local search rendering, filtering, JSON snippet sanitization, and grouping. */

export interface HighlightSegment {
  text: string
  matched: boolean
}

export type TimeRangePreset = 'all' | '24h' | '7d' | '30d' | '90d'

export type SearchResultEntry =
  | {
      kind: 'artifact'
      key: string
      hit: LocalSearchHit
    }
  | {
      kind: 'messageGroup'
      key: string
      conversationId: string
      conversationTitle: string
      projectName: string | null
      latestTimestamp: number
      messages: LocalSearchHit[]
    }

const MS_PER_HOUR = 3_600_000
const MS_PER_DAY = 86_400_000
const MAX_READABLE_PARTS = 6
const MAX_READABLE_CHARS = 160

const READABLE_JSON_KEYS = [
  'title',
  'name',
  'label',
  'subtitle',
  'heading',
  'content',
  'text',
  'description',
  'summary',
  'caption',
  'body',
  'message',
  'note',
] as const

const READABLE_JSON_KEY_PATTERN = new RegExp(
  `"(?:${READABLE_JSON_KEYS.join('|')})"\\s*:\\s*"((?:[^"\\\\]|\\\\.)*)"`,
  'gi',
)

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
const LONG_HEX_RE = /^[0-9a-f]{16,}$/i
const JSON_KEY_VALUE_RE = /"[a-zA-Z0-9_-]{1,48}"\s*:\s*(?:\{|\[|"|-?\d|true|false|null)/
const JSON_STRUCTURAL_RE = /(?:\{\s*"[^"]+"\s*:|\[\s*\{|"\s*:\s*[\[{]|"\s*,\s*"[^"]+"\s*:)/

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

function normalizeReadableText(raw: string): string {
  return raw.replace(/\s+/g, ' ').trim()
}

function isReadableValue(value: string): boolean {
  const text = normalizeReadableText(value)
  if (!text) return false
  if (UUID_RE.test(text) || LONG_HEX_RE.test(text)) return false
  if (text.startsWith('data:')) return false
  if ((text.startsWith('{') || text.startsWith('[')) && JSON_KEY_VALUE_RE.test(text)) return false
  return true
}

function pushReadablePart(value: string, out: string[]): void {
  if (out.length >= MAX_READABLE_PARTS) return
  const text = normalizeReadableText(value)
  if (!isReadableValue(text)) return
  if (!out.includes(text)) out.push(text)
}

function collectReadableFromJson(value: unknown, out: string[], depth = 0): void {
  if (out.length >= MAX_READABLE_PARTS || depth > 12 || value == null || typeof value !== 'object') {
    return
  }
  if (Array.isArray(value)) {
    for (const item of value) {
      if (out.length >= MAX_READABLE_PARTS) return
      if (typeof item === 'object' && item !== null) {
        collectReadableFromJson(item, out, depth + 1)
      }
    }
    return
  }
  const record = value as Record<string, unknown>
  for (const key of READABLE_JSON_KEYS) {
    const field = record[key]
    if (typeof field === 'string') {
      pushReadablePart(field, out)
      if (out.length >= MAX_READABLE_PARTS) return
    }
  }
  for (const child of Object.values(record)) {
    if (out.length >= MAX_READABLE_PARTS) return
    if (child && typeof child === 'object') {
      collectReadableFromJson(child, out, depth + 1)
    }
  }
}

function decodeJsonStringFragment(raw: string): string {
  try {
    const parsed: unknown = JSON.parse(`"${raw}"`)
    if (typeof parsed === 'string') return parsed
  } catch {
    // Fall back to lightweight escape replacement for truncated fragments.
  }
  return raw
    .replace(/\\"/g, '"')
    .replace(/\\\\/g, '\\')
    .replace(/\\n/g, ' ')
    .replace(/\\r/g, ' ')
    .replace(/\\t/g, ' ')
}

function stripOuterEllipses(text: string): string {
  return text.replace(/^(?:…|\.\.\.)+/, '').replace(/(?:…|\.\.\.)+$/, '').trim()
}

function looksLikeJsonSnippet(trimmed: string, artifactType?: ArtifactType | null): boolean {
  const core = stripOuterEllipses(trimmed)
  if (!core) return false
  const startsWithContainer = core.startsWith('{') || core.startsWith('[')
  if (startsWithContainer && JSON_KEY_VALUE_RE.test(core)) return true
  if (JSON_STRUCTURAL_RE.test(core)) return true
  if (
    (artifactType === 'composition' || artifactType === 'chart') &&
    (startsWithContainer || JSON_KEY_VALUE_RE.test(core))
  ) {
    return true
  }
  return false
}

function joinReadableParts(parts: readonly string[]): string {
  if (parts.length === 0) return ''
  const joined = parts.join(' · ')
  if (joined.length <= MAX_READABLE_CHARS) return joined
  return `${joined.slice(0, MAX_READABLE_CHARS - 1).trimEnd()}…`
}

/**
 * Safely formats a search snippet so raw JSON (including 160-char truncated JSON fragments
 * from structured artifacts such as `composition` and `chart`) is never exposed in the UI.
 * Returns `''` when a JSON snippet contains no extractable human-readable text.
 */
export function extractReadableSnippet(
  snippet: string,
  artifactType?: ArtifactType | null,
): string {
  const trimmed = snippet.trim()
  if (!trimmed) return ''

  // 1. Complete JSON object or array
  if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
    try {
      const parsed: unknown = JSON.parse(trimmed)
      if (parsed !== null && typeof parsed === 'object') {
        const parts: string[] = []
        collectReadableFromJson(parsed, parts)
        return joinReadableParts(parts)
      }
    } catch {
      // May be a truncated JSON snippet; handled below.
    }
  }

  // 2. Truncated / ellipsized JSON fragments
  if (looksLikeJsonSnippet(trimmed, artifactType)) {
    const parts: string[] = []
    READABLE_JSON_KEY_PATTERN.lastIndex = 0
    let match: RegExpExecArray | null
    while ((match = READABLE_JSON_KEY_PATTERN.exec(trimmed)) !== null) {
      if (parts.length >= MAX_READABLE_PARTS) break
      const decoded = decodeJsonStringFragment(match[1])
      pushReadablePart(decoded, parts)
    }
    return joinReadableParts(parts)
  }

  return trimmed
}

/**
 * Groups message hits belonging to the same conversation while preserving the rank order
 * of artifacts and each conversation's first appearance.
 */
export function groupSearchHits(hits: readonly LocalSearchHit[]): SearchResultEntry[] {
  const entries: SearchResultEntry[] = []
  const messageGroups = new Map<string, Extract<SearchResultEntry, { kind: 'messageGroup' }>>()

  for (const hit of hits) {
    if (hit.entityKind === 'artifact') {
      entries.push({ kind: 'artifact', key: hit.docId, hit })
      continue
    }
    const existing = messageGroups.get(hit.conversationId)
    if (existing) {
      if (!existing.messages.some((m) => m.docId === hit.docId)) {
        existing.messages.push(hit)
      }
      if (hit.timestamp > existing.latestTimestamp) {
        existing.latestTimestamp = hit.timestamp
      }
    } else {
      const group: Extract<SearchResultEntry, { kind: 'messageGroup' }> = {
        kind: 'messageGroup',
        key: `conv:${hit.conversationId}`,
        conversationId: hit.conversationId,
        conversationTitle: hit.conversationTitle || hit.title,
        projectName: hit.projectName,
        latestTimestamp: hit.timestamp,
        messages: [hit],
      }
      messageGroups.set(hit.conversationId, group)
      entries.push(group)
    }
  }

  return entries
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
    case 'image':
      return '图片'
    case 'sheet':
      return '表格'
    case 'slides':
      return '演示文稿'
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
