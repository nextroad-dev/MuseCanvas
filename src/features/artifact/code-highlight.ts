/**
 * Lightweight, zero-dependency, XSS-safe local tokenizer for Code Artifacts.
 * Emits plain token spans (never HTML strings) so unknown languages cleanly fall back
 * to plain text without external CDN scripts or heavy highlighting bundles.
 */

export type TokenKind = 'plain' | 'keyword' | 'string' | 'number' | 'comment' | 'type' | 'punct'

export interface CodeToken {
  kind: TokenKind
  text: string
}

const C_LIKE_KEYWORDS = new Set([
  'as', 'async', 'await', 'break', 'case', 'catch', 'class', 'const', 'continue', 'default',
  'delete', 'do', 'else', 'enum', 'export', 'extends', 'false', 'finally', 'fn', 'for', 'from',
  'func', 'function', 'if', 'impl', 'import', 'in', 'interface', 'let', 'loop', 'match', 'mod',
  'mut', 'new', 'null', 'package', 'pub', 'return', 'self', 'Self', 'static', 'struct', 'switch',
  'throw', 'trait', 'true', 'try', 'type', 'typeof', 'undefined', 'use', 'var', 'void', 'where',
  'while', 'yield',
])

const PY_KEYWORDS = new Set([
  'and', 'as', 'assert', 'async', 'await', 'break', 'class', 'continue', 'def', 'del', 'elif',
  'else', 'except', 'False', 'finally', 'for', 'from', 'global', 'if', 'import', 'in', 'is',
  'lambda', 'None', 'nonlocal', 'not', 'or', 'pass', 'raise', 'return', 'True', 'try', 'while',
  'with', 'yield',
])

const SQL_KEYWORDS = new Set([
  'add', 'all', 'alter', 'and', 'as', 'asc', 'between', 'by', 'case', 'check', 'column', 'create',
  'default', 'delete', 'desc', 'distinct', 'drop', 'else', 'end', 'exists', 'foreign', 'from',
  'group', 'having', 'in', 'index', 'inner', 'insert', 'into', 'is', 'join', 'key', 'left', 'like',
  'limit', 'not', 'null', 'on', 'or', 'order', 'outer', 'primary', 'references', 'rename', 'right',
  'select', 'set', 'table', 'then', 'to', 'union', 'unique', 'update', 'values', 'when', 'where',
])

const HASH_COMMENT_LANGS = new Set(['py', 'python', 'sh', 'bash', 'zsh', 'yaml', 'yml', 'toml', 'sql'])

function normalizeLang(lang: string | null | undefined): string {
  return (lang ?? '').trim().toLowerCase()
}

export function tokenizeCodeLine(line: string, rawLang: string | null | undefined): CodeToken[] {
  const lang = normalizeLang(rawLang)
  if (!lang || lang === 'text' || lang === 'txt' || lang === 'plain') {
    return [{ kind: 'plain', text: line }]
  }

  const isJson = lang === 'json'
  const isSql = lang === 'sql'
  const isPy = lang === 'py' || lang === 'python'
  const isMarkup = lang === 'html' || lang === 'htm' || lang === 'xml' || lang === 'svg'
  const isHashComment = HASH_COMMENT_LANGS.has(lang) && !isSql
  const keywords = isPy ? PY_KEYWORDS : isSql ? SQL_KEYWORDS : C_LIKE_KEYWORDS

  const tokens: CodeToken[] = []
  let i = 0
  const push = (kind: TokenKind, text: string) => {
    if (!text) return
    const prev = tokens[tokens.length - 1]
    if (prev && prev.kind === kind) prev.text += text
    else tokens.push({ kind, text })
  }

  while (i < line.length) {
    const ch = line[i]
    const next = line[i + 1]

    // Comments
    if ((!isJson && !isMarkup && ch === '/' && next === '/') || (isHashComment && ch === '#') || (isSql && ch === '-' && next === '-')) {
      push('comment', line.slice(i))
      break
    }
    if (isMarkup && line.startsWith('<!--', i)) {
      const end = line.indexOf('-->', i + 4)
      const sliceEnd = end === -1 ? line.length : end + 3
      push('comment', line.slice(i, sliceEnd))
      i = sliceEnd
      continue
    }
    if (ch === '/' && next === '*') {
      const end = line.indexOf('*/', i + 2)
      const sliceEnd = end === -1 ? line.length : end + 2
      push('comment', line.slice(i, sliceEnd))
      i = sliceEnd
      continue
    }

    // Strings
    if (ch === '"' || ch === "'" || ch === '`') {
      const quote = ch
      let j = i + 1
      while (j < line.length) {
        if (line[j] === '\\' && j + 1 < line.length) {
          j += 2
          continue
        }
        if (line[j] === quote) {
          j += 1
          break
        }
        j += 1
      }
      push('string', line.slice(i, j))
      i = j
      continue
    }

    // Markup tags
    if (isMarkup && ch === '<') {
      const match = /^<\/?[A-Za-z_][\w.:-]*/.exec(line.slice(i))
      if (match) {
        push('keyword', match[0])
        i += match[0].length
        continue
      }
    }

    // Numbers
    if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z_]/.test(line[i - 1]))) {
      const match = /^[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/.exec(line.slice(i))
      if (match) {
        push('number', match[0])
        i += match[0].length
        continue
      }
    }

    // Identifiers / keywords
    if (/[A-Za-z_]/.test(ch)) {
      const match = /^[A-Za-z_][A-Za-z0-9_-]*/.exec(line.slice(i))
      if (match) {
        const word = match[0]
        if (isJson) {
          push(word === 'true' || word === 'false' || word === 'null' ? 'keyword' : 'plain', word)
        } else if (isSql ? SQL_KEYWORDS.has(word.toLowerCase()) : keywords.has(word)) {
          push('keyword', word)
        } else if (!isMarkup && /^[A-Z][A-Za-z0-9_]+$/.test(word)) {
          push('type', word)
        } else {
          push('plain', word)
        }
        i += word.length
        continue
      }
    }

    push(/[{}()[\].,;:=<>+\-*/&|!?]/.test(ch) ? 'punct' : 'plain', ch)
    i += 1
  }

  return tokens
}

export const TOKEN_CLASS_MAP: Record<TokenKind, string> = {
  plain: 'text-foreground',
  keyword: 'text-info font-medium',
  string: 'text-success',
  number: 'text-warning',
  comment: 'text-muted-foreground italic',
  type: 'text-accent-strong dark:text-accent',
  punct: 'text-muted-foreground',
}
