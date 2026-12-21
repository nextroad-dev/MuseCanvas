/**
 * Pure TypeScript source locator helpers for targeted Artifact edit proposals ("让 AI 修改").
 *
 * Guarantees:
 * - Preserves multi-byte UTF-8 characters (CJK, emoji) and CRLF/LF line endings accurately.
 * - Disambiguates duplicate Markdown paragraphs with both 1-based line ranges and 0-based `occurrenceIndex`.
 * - Computes canonical JSON strings with sorted keys matching Rust's `serde_json::to_string` (`BTreeMap`).
 * - Computes lowercase hex SHA-256 of UTF-8 text via Web Crypto (`crypto.subtle`) without Node-only imports.
 */
import type { ArtifactType } from '@/lib/contract'
import type { CompositionNode, CompositionSpec } from './spec'

export interface MarkdownBlockTarget {
  index: number
  kind: 'heading' | 'paragraph' | 'code' | 'blockquote' | 'list' | 'table' | 'rule'
  startLine: number
  endLine: number
  occurrenceIndex: number
  rawText: string
  preview: string
  headingPath?: string
}

export interface CodeLineSelection {
  startLine: number
  endLine: number
  rawText: string
  label: string
}

export interface LocalEditTargetRef {
  conversationId: string
  artifactId: string
  artifactTitle: string
  artifactType: ArtifactType
  baseVersionId: string
  baseVersionNumber: number
  kind: 'markdownParagraph' | 'codeLines' | 'compositionNode' | 'wholeArtifact'
  startLine?: number
  endLine?: number
  occurrenceIndex?: number
  nodeId?: string
  nodeType?: string
  label: string
  originalText: string
  originalHash: string
}

interface LineSpan {
  start: number
  end: number
  contentEnd: number
  line: number
  text: string
  raw: string
}

function splitLineSpans(content: string): LineSpan[] {
  const spans: LineSpan[] = []
  let pos = 0
  let line = 1
  while (pos < content.length) {
    const lf = content.indexOf('\n', pos)
    if (lf === -1) {
      const hasCr = content.endsWith('\r') && content.length > pos
      const contentEnd = hasCr ? content.length - 1 : content.length
      spans.push({
        start: pos,
        end: content.length,
        contentEnd,
        line,
        text: content.slice(pos, contentEnd),
        raw: content.slice(pos),
      })
      break
    }
    const contentEnd = lf > pos && content[lf - 1] === '\r' ? lf - 1 : lf
    spans.push({
      start: pos,
      end: lf + 1,
      contentEnd,
      line,
      text: content.slice(pos, contentEnd),
      raw: content.slice(pos, lf + 1),
    })
    pos = lf + 1
    line += 1
  }
  if (spans.length === 0) {
    spans.push({ start: 0, end: 0, contentEnd: 0, line: 1, text: '', raw: '' })
  }
  return spans
}

function normalizeEol(text: string): string {
  return text.replace(/\r\n/g, '\n')
}

function summarizeText(raw: string, maxChars = 28): string {
  const collapsed = raw.replace(/\s+/g, ' ').trim()
  const chars = Array.from(collapsed)
  if (chars.length <= maxChars) return collapsed
  return `${chars.slice(0, maxChars).join('')}…`
}

function detectFenceOpen(line: string): { char: '`' | '~'; len: number } | null {
  const match = /^[ \t]{0,3}(`{3,}|~{3,})/.exec(line)
  if (!match) return null
  const seq = match[1]
  return { char: seq[0] === '~' ? '~' : '`', len: seq.length }
}

function isFenceClose(line: string, fence: { char: '`' | '~'; len: number }): boolean {
  const trimmed = line.replace(/^[ \t]{0,3}/, '')
  if (!trimmed.startsWith(fence.char.repeat(fence.len))) return false
  const rest = trimmed.replace(new RegExp(`^\\${fence.char}+`), '')
  return rest.trim().length === 0
}

function classifyBlock(firstLine: string, lines: string[]): MarkdownBlockTarget['kind'] {
  if (/^[ \t]{0,3}(`{3,}|~{3,})/.test(firstLine)) return 'code'
  if (/^[ \t]{0,3}#{1,6}\s+/.test(firstLine)) return 'heading'
  if (/^[ \t]{0,3}(?:[-*_][ \t]*){3,}$/.test(firstLine)) return 'rule'
  if (/^[ \t]{0,3}>/.test(firstLine)) return 'blockquote'
  if (/^[ \t]{0,3}(?:[-+*]|\d+[.)])\s+/.test(firstLine)) return 'list'
  if (lines.length >= 2 && lines[0].includes('|') && /^[\s|:-]+$/.test(lines[1])) return 'table'
  return 'paragraph'
}

/**
 * Splits a Markdown document into source-mapped top-level blocks with accurate 1-based line
 * ranges, exact original substring (preserving CRLF/LF), and 0-based `occurrenceIndex` for
 * duplicate paragraphs/blocks.
 */
export function splitMarkdownBlocks(content: string): MarkdownBlockTarget[] {
  const spans = splitLineSpans(content)
  const blocks: MarkdownBlockTarget[] = []
  const seenCounts = new Map<string, number>()
  let currentHeading: string | undefined
  let i = 0

  while (i < spans.length) {
    if (spans[i].text.trim().length === 0) {
      i += 1
      continue
    }

    const startIdx = i
    const fence = detectFenceOpen(spans[i].text)
    if (fence) {
      i += 1
      while (i < spans.length && !isFenceClose(spans[i].text, fence)) {
        i += 1
      }
      if (i < spans.length) i += 1
    } else if (/^[ \t]{0,3}#{1,6}\s+/.test(spans[i].text)) {
      currentHeading = spans[i].text.replace(/^[ \t]{0,3}#{1,6}\s+/, '').trim()
      i += 1
    } else if (/^[ \t]{0,3}(?:[-*_][ \t]*){3,}$/.test(spans[i].text)) {
      i += 1
    } else {
      i += 1
      while (i < spans.length && spans[i].text.trim().length > 0 && !detectFenceOpen(spans[i].text)) {
        if (/^[ \t]{0,3}#{1,6}\s+/.test(spans[i].text)) break
        i += 1
      }
    }

    const endIdx = i - 1
    const startOffset = spans[startIdx].start
    const endOffset = spans[endIdx].contentEnd
    const rawText = content.slice(startOffset, endOffset)
    const blockLines = spans.slice(startIdx, endIdx + 1).map((s) => s.text)
    const kind = classifyBlock(blockLines[0], blockLines)
    const normKey = normalizeEol(rawText)
    const occurrenceIndex = seenCounts.get(normKey) ?? 0
    seenCounts.set(normKey, occurrenceIndex + 1)

    blocks.push({
      index: blocks.length,
      kind,
      startLine: spans[startIdx].line,
      endLine: spans[endIdx].line,
      occurrenceIndex,
      rawText,
      preview: summarizeText(rawText),
      headingPath: kind === 'heading' ? undefined : currentHeading,
    })
  }

  return blocks
}

/**
 * Extracts exact text for a 1-based inclusive line range `[startLine, endLine]`,
 * preserving original line endings inside the range.
 */
export function extractCodeLineRange(content: string, rawStart: number, rawEnd: number): CodeLineSelection | null {
  const spans = splitLineSpans(content)
  if (spans.length === 0) return null
  const startLine = Math.max(1, Math.min(Math.min(rawStart, rawEnd), spans.length))
  const endLine = Math.max(startLine, Math.min(Math.max(rawStart, rawEnd), spans.length))
  const startOffset = spans[startLine - 1].start
  const endOffset = spans[endLine - 1].contentEnd
  const rawText = content.slice(startOffset, endOffset)
  const label = startLine === endLine ? `第 ${startLine} 行` : `第 ${startLine}–${endLine} 行`
  return { startLine, endLine, rawText, label }
}

/** Recursively finds a CompositionNode by its stable `id`. */
export function findCompositionNodeById(spec: CompositionSpec, nodeId: string): CompositionNode | null {
  function walk(node: CompositionNode): CompositionNode | null {
    if (node.id === nodeId) return node
    if ('children' in node && Array.isArray(node.children)) {
      for (const child of node.children) {
        const hit = walk(child)
        if (hit) return hit
      }
    }
    return null
  }
  return walk(spec.root)
}

/**
 * Returns true if moving `nodeId` under `newParentId` would create a cycle
 * (moving a node into itself or any of its descendants).
 */
export function detectCircularNesting(
  root: CompositionNode,
  nodeId: string,
  newParentId: string,
): boolean {
  if (nodeId === newParentId) return true
  function findNode(node: CompositionNode, targetId: string): CompositionNode | null {
    if (node.id === targetId) return node
    if ('children' in node && Array.isArray(node.children)) {
      for (const child of node.children) {
        const hit = findNode(child, targetId)
        if (hit) return hit
      }
    }
    return null
  }
  const subtree = findNode(root, nodeId)
  if (!subtree) return false
  return findNode(subtree, newParentId) !== null
}

/** Human-readable label for a composition node. */
export function compositionNodeLabel(node: CompositionNode): string {
  const typeLabels: Record<CompositionNode['type'], string> = {
    Page: '页面',
    Section: '章节',
    Grid: '网格',
    Stack: '容器',
    Divider: '分隔线',
    Heading: '标题',
    Text: '文本',
    Markdown: 'Markdown 块',
    Callout: '提示框',
    Quote: '引用',
    Code: '代码',
    Icon: '图标',
    Badge: '徽章',
    List: '列表',
    Timeline: '时间线',
    Steps: '步骤',
    Metric: '指标',
    Progress: '进度条',
    Table: '表格',
    Chart: '图表',
    Svg: 'SVG 图形',
    Chat: '作品助手',
    Html: 'HTML 区块',
    ChatSnapshot: '对话摘录',
  }
  const base = typeLabels[node.type]
  let detail = ''
  if ('title' in node && typeof node.title === 'string' && node.title.trim()) {
    detail = node.title.trim()
  } else if ('label' in node && typeof node.label === 'string' && node.label.trim()) {
    detail = node.label.trim()
  } else if ('text' in node && typeof node.text === 'string' && node.text.trim()) {
    detail = summarizeText(node.text, 20)
  } else if (node.type === 'Chart' && node.spec.title) {
    detail = node.spec.title
  } else if (node.type === 'Table' && node.caption) {
    detail = node.caption
  }
  return detail ? `${base} · ${detail} (${node.id})` : `${base} (${node.id})`
}

/**
 * Produces deterministic compact JSON with recursively sorted object keys to match Rust's
 * `serde_json::to_string` (`BTreeMap`-backed `serde_json::Map`).
 */
export function canonicalJson(value: unknown): string {
  if (value === null || typeof value !== 'object') {
    return JSON.stringify(value)
  }
  if (Array.isArray(value)) {
    return `[${value.map((item) => canonicalJson(item)).join(',')}]`
  }
  const record = value as Record<string, unknown>
  const keys = Object.keys(record).filter((k) => record[k] !== undefined).sort()
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalJson(record[k])}`).join(',')}}`
}

/** Computes lowercase hex SHA-256 of UTF-8 encoded text using standard Web Crypto API. */
export async function sha256Hex(text: string): Promise<string> {
  const data = new TextEncoder().encode(text)
  const digest = await crypto.subtle.digest('SHA-256', data)
  const bytes = new Uint8Array(digest)
  let out = ''
  for (let i = 0; i < bytes.length; i += 1) {
    out += bytes[i].toString(16).padStart(2, '0')
  }
  return out
}

/**
 * Extracts footnote definition blocks (`[^label]: ...`) so individually rendered Markdown
 * paragraphs can still display inline citations cleanly.
 */
export function extractFootnoteDefinitions(content: string): string {
  const defs: string[] = []
  const lines = content.split(/\r?\n/)
  for (const line of lines) {
    if (/^\[\^[^\]]+\]:/.test(line.trim())) {
      defs.push(line)
    }
  }
  return defs.join('\n')
}
