#!/usr/bin/env bun
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs'
import { basename, dirname, join, relative, resolve } from 'node:path'

const DEFAULT_LCOV_PATH = 'src-tauri/rust-lcov.info'
const DEFAULT_SRC_ROOT = 'src-tauri/src'
const DEFAULT_MIN_LINES = 70
const PYTHON_WORKER_REL = 'bin/musecanvas_pyworker.rs'

function usage() {
  return `Usage: bun scripts/check-rust-coverage.mjs [lcov-path] [options]

Options:
  --src-root=<dir>  Rust source root to scan (default: ${DEFAULT_SRC_ROOT})
  --min-lines=<n>   Minimum weighted line coverage percentage (default: ${DEFAULT_MIN_LINES})
  --help            Show this help`
}

function fail(message) {
  console.error(`check-rust-coverage: ${message}`)
  process.exit(1)
}

function parseThreshold(raw, flag) {
  const value = Number(raw)
  if (raw === '' || !Number.isFinite(value) || value < 0 || value > 100) {
    fail(`${flag} must be a number between 0 and 100 (got "${raw}")`)
  }
  return value
}

function parseArgs(argv) {
  let lcovPath = DEFAULT_LCOV_PATH
  let lcovPathSet = false
  let srcRoot = DEFAULT_SRC_ROOT
  let minLines = DEFAULT_MIN_LINES

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]
    if (arg === '--help' || arg === '-h') {
      console.log(usage())
      process.exit(0)
    }
    if (arg === '--src-root' || arg.startsWith('--src-root=')) {
      const raw = arg.includes('=') ? arg.slice(arg.indexOf('=') + 1) : argv[++i]
      if (raw === undefined || raw === '') fail('--src-root requires a directory')
      srcRoot = raw
      continue
    }
    if (arg === '--min-lines' || arg.startsWith('--min-lines=')) {
      const raw = arg.includes('=') ? arg.slice(arg.indexOf('=') + 1) : argv[++i]
      if (raw === undefined) fail('--min-lines requires a value')
      minLines = parseThreshold(raw, '--min-lines')
      continue
    }
    if (arg.startsWith('-')) {
      fail(`unknown option "${arg}"\n${usage()}`)
    }
    if (lcovPathSet) {
      fail(`unexpected extra argument "${arg}"`)
    }
    lcovPath = arg
    lcovPathSet = true
  }

  return { lcovPath, srcRoot, minLines }
}

function toPosix(value) {
  return value.replace(/\\/g, '/')
}

function collectRustSources(rootDir) {
  const files = new Map()

  const walk = (dir) => {
    for (const entry of readdirSync(dir)) {
      const full = join(dir, entry)
      const st = statSync(full)
      if (st.isDirectory()) {
        walk(full)
      } else if (entry.endsWith('.rs')) {
        const rel = toPosix(relative(rootDir, full))
        if (isExcludedProductionPath(rel)) continue
        files.set(rel, full)
      }
    }
  }

  walk(rootDir)
  return files
}

function isExcludedProductionPath(relPath) {
  if (basename(relPath) === 'tests.rs') return true
  if (relPath === PYTHON_WORKER_REL) return true
  if (relPath.endsWith('/bin/musecanvas_pyworker.rs')) return true
  return false
}

function parseLcov(text) {
  const records = []
  let current = null

  const finish = () => {
    if (current) {
      records.push(current)
      current = null
    }
  }

  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim()
    if (line.startsWith('SF:')) {
      finish()
      current = { sf: line.slice(3), lines: new Map() }
      continue
    }
    if (!current) continue

    if (line.startsWith('DA:')) {
      const body = line.slice(3)
      const comma = body.indexOf(',')
      if (comma === -1) continue
      const lineNo = Number.parseInt(body.slice(0, comma), 10)
      const hits = Number(body.slice(comma + 1).split(',')[0])
      if (Number.isFinite(lineNo) && lineNo > 0) {
        current.lines.set(lineNo, (current.lines.get(lineNo) ?? 0) + (Number.isFinite(hits) ? hits : 0))
      }
    } else if (line === 'end_of_record') {
      finish()
    }
  }
  finish()

  return records
}

function resolveSourceRelPath(sf, rootAbs, sourceMap, lowerKeyMap) {
  const normalized = toPosix(sf).replace(/^\.\//, '')
  const byKey = (candidate) => {
    const clean = candidate.replace(/^\/+/, '')
    if (sourceMap.has(clean)) return clean
    const lower = clean.toLowerCase()
    if (lowerKeyMap.has(lower)) return lowerKeyMap.get(lower)
    return null
  }

  // Resolve directly against the configured source root (works for relative and
  // absolute lcov paths on the same host).
  const direct = byKey(toPosix(relative(rootAbs, resolve(sf))))
  if (direct) return direct

  // Fall back to matching the `/src/` or leading `src/` suffix, which handles
  // lcov paths generated on another host or with different path prefixes.
  const marker = normalized.lastIndexOf('/src/')
  if (marker !== -1) {
    const candidate = byKey(normalized.slice(marker + '/src/'.length))
    if (candidate) return candidate
  }
  if (normalized.startsWith('src/')) {
    const candidate = byKey(normalized.slice('src/'.length))
    if (candidate) return candidate
  }
  return null
}

function isIdentifierStart(ch) {
  return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || ch === '_' || ch.charCodeAt(0) > 127
}

function isIdentifierPart(ch) {
  return isIdentifierStart(ch) || (ch >= '0' && ch <= '9')
}

function tokenizeRust(source) {
  const tokens = []
  const len = source.length
  let i = 0
  let line = 1

  const advanceNewlines = (from, toExclusive) => {
    for (let k = from; k < toExclusive; k++) {
      if (source[k] === '\n') line += 1
    }
  }

  while (i < len) {
    const ch = source[i]

    if (ch === '\n') {
      line += 1
      i += 1
      continue
    }
    if (ch === ' ' || ch === '\t' || ch === '\r') {
      i += 1
      continue
    }

    // Line comment.
    if (ch === '/' && source[i + 1] === '/') {
      i += 2
      while (i < len && source[i] !== '\n') i += 1
      continue
    }

    // Nested block comment.
    if (ch === '/' && source[i + 1] === '*') {
      let depth = 1
      i += 2
      while (i < len && depth > 0) {
        if (source[i] === '\n') {
          line += 1
          i += 1
        } else if (source[i] === '/' && source[i + 1] === '*') {
          depth += 1
          i += 2
        } else if (source[i] === '*' && source[i + 1] === '/') {
          depth -= 1
          i += 2
        } else {
          i += 1
        }
      }
      continue
    }

    // Raw string literal: r"..." / r#"..."# / br#"..."# / cr#"..."#.
    let rawStringStart = -1
    let rawStringHashes = 0
    if (ch === 'r') {
      rawStringStart = i
    } else if ((ch === 'b' || ch === 'c') && source[i + 1] === 'r') {
      rawStringStart = i + 1
    }
    if (rawStringStart !== -1) {
      let k = rawStringStart + 1
      while (source[k] === '#') {
        rawStringHashes += 1
        k += 1
      }
      if (source[k] === '"') {
        const tokenLine = line
        const start = i
        k += 1
        while (k < len) {
          if (source[k] === '"') {
            let hashes = 0
            while (hashes < rawStringHashes && source[k + 1 + hashes] === '#') hashes += 1
            if (hashes === rawStringHashes) {
              k += 1 + rawStringHashes
              break
            }
          }
          k += 1
        }
        advanceNewlines(start, k)
        tokens.push({ type: 'literal', value: '', line: tokenLine })
        i = k
        continue
      }
      rawStringHashes = 0
    }

    // Regular string literal (optional b/c prefix).
    const stringStart =
      ch === '"' ? i : (ch === 'b' || ch === 'c') && source[i + 1] === '"' ? i + 1 : -1
    if (stringStart !== -1) {
      const tokenLine = line
      const start = i
      let k = stringStart + 1
      while (k < len) {
        if (source[k] === '\\') {
          k += 2
          continue
        }
        if (source[k] === '"') {
          k += 1
          break
        }
        k += 1
      }
      if (k > len) k = len
      advanceNewlines(start, k)
      tokens.push({ type: 'literal', value: '', line: tokenLine })
      i = k
      continue
    }

    // Char literal (skip) vs lifetime apostrophe (keep as punctuation).
    if (ch === "'") {
      const tokenLine = line
      const next = source[i + 1]
      if (next === '\\') {
        let k = i + 3
        while (k < len && source[k] !== "'" && source[k] !== '\n' && k - i <= 16) k += 1
        if (source[k] === "'") {
          advanceNewlines(i, k + 1)
          tokens.push({ type: 'literal', value: '', line: tokenLine })
          i = k + 1
          continue
        }
      } else if (next !== undefined && next !== '\n' && source[i + 2] === "'") {
        advanceNewlines(i, i + 3)
        tokens.push({ type: 'literal', value: '', line: tokenLine })
        i += 3
        continue
      }
      tokens.push({ type: 'punct', value: "'", line })
      i += 1
      continue
    }

    if (isIdentifierStart(ch)) {
      const tokenLine = line
      let k = i + 1
      while (k < len && isIdentifierPart(source[k])) k += 1
      tokens.push({ type: 'ident', value: source.slice(i, k), line: tokenLine })
      i = k
      continue
    }

    if (ch >= '0' && ch <= '9') {
      const tokenLine = line
      let k = i + 1
      while (k < len && /[A-Za-z0-9_]/.test(source[k])) k += 1
      tokens.push({ type: 'literal', value: '', line: tokenLine })
      i = k
      continue
    }

    tokens.push({ type: 'punct', value: ch, line })
    i += 1
  }

  return tokens
}

function isCfgTestAttributeAt(tokens, index) {
  const t = (offset) => tokens[index + offset]
  return (
    t(0)?.value === '#' &&
    t(1)?.value === '[' &&
    t(2)?.type === 'ident' &&
    t(2)?.value === 'cfg' &&
    t(3)?.value === '(' &&
    t(4)?.type === 'ident' &&
    t(4)?.value === 'test' &&
    t(5)?.value === ')' &&
    t(6)?.value === ']'
  )
}

function findMatchingBrace(tokens, openIndex) {
  let depth = 0
  for (let k = openIndex; k < tokens.length; k++) {
    if (tokens[k].value === '{') depth += 1
    else if (tokens[k].value === '}') {
      depth -= 1
      if (depth === 0) return k
    }
  }
  return tokens.length - 1
}

function skipBalanced(tokens, openIndex, open, close) {
  let depth = 0
  for (let k = openIndex; k < tokens.length; k++) {
    if (tokens[k].value === open) depth += 1
    else if (tokens[k].value === close) {
      depth -= 1
      if (depth === 0) return k
    }
  }
  return tokens.length - 1
}

function computeCfgTestRanges(source) {
  const tokens = tokenizeRust(source)
  const ranges = []

  for (let i = 0; i < tokens.length; i++) {
    if (!isCfgTestAttributeAt(tokens, i)) continue

    const startLine = tokens[i].line
    let afterAttr = i + 7
    let endLine = tokens[afterAttr - 1].line
    let itemEndIndex = afterAttr - 1

    // Skip any further outer attributes attached to the same item.
    while (tokens[afterAttr]?.value === '#' && tokens[afterAttr + 1]?.value === '[') {
      const close = skipBalanced(tokens, afterAttr + 1, '[', ']')
      itemEndIndex = close
      afterAttr = close + 1
    }

    let parenDepth = 0
    let bracketDepth = 0
    let foundEnd = false

    for (let j = afterAttr; j < tokens.length; j++) {
      const value = tokens[j].value
      if (value === '(') parenDepth += 1
      else if (value === ')') parenDepth = Math.max(0, parenDepth - 1)
      else if (value === '[') bracketDepth += 1
      else if (value === ']') bracketDepth = Math.max(0, bracketDepth - 1)

      if (parenDepth !== 0 || bracketDepth !== 0) continue

      if (value === '{') {
        const close = findMatchingBrace(tokens, j)
        itemEndIndex = close
        if (tokens[close + 1]?.value === ';') itemEndIndex = close + 1
        endLine = tokens[itemEndIndex].line
        foundEnd = true
        break
      }
      if (value === ';' || value === ',' || value === '}') {
        itemEndIndex = j
        endLine = tokens[j].line
        foundEnd = true
        break
      }
    }

    if (!foundEnd) {
      // Unterminated or unusual item: exclude through the end of the token stream.
      itemEndIndex = tokens.length - 1
      endLine = tokens[itemEndIndex]?.line ?? startLine
    }

    if (endLine >= startLine) {
      ranges.push({ start: startLine, end: endLine })
    }
    i = Math.max(i, itemEndIndex)
  }

  return mergeRanges(ranges)
}

function mergeRanges(ranges) {
  if (ranges.length === 0) return []
  const sorted = [...ranges].sort((a, b) => a.start - b.start || a.end - b.end)
  const merged = [sorted[0]]
  for (let i = 1; i < sorted.length; i++) {
    const last = merged[merged.length - 1]
    const range = sorted[i]
    if (range.start <= last.end + 1) {
      last.end = Math.max(last.end, range.end)
    } else {
      merged.push({ ...range })
    }
  }
  return merged
}

function buildExcludedLineSet(ranges) {
  const excluded = new Set()
  let lineCount = 0
  for (const range of ranges) {
    lineCount += range.end - range.start + 1
    for (let line = range.start; line <= range.end; line++) excluded.add(line)
  }
  return { excluded, lineCount }
}

function findMissingProductionSources(sourceMap, coveredSources, sourceInfo) {
  const testOnlySources = new Set()

  // Out-of-line test modules inherit cfg(test) from their declaration. They can
  // have any name, so excluding only files named tests.rs is insufficient.
  for (const [rel] of sourceMap) {
    const { tokens, excluded } = sourceInfo(rel)
    if (tokens[0]?.value === '#' && tokens[1]?.value === '!' &&
        isCfgTestAttributeAt([tokens[0], ...tokens.slice(2)], 0)) {
      testOnlySources.add(rel)
    }
    for (let i = 0; i < tokens.length - 2; i++) {
      if (!excluded.has(tokens[i].line) || tokens[i].value !== 'mod' ||
          tokens[i + 1].type !== 'ident' || tokens[i + 2].value !== ';') continue
      const parent = ['lib.rs', 'main.rs', 'mod.rs'].includes(basename(rel))
        ? dirname(rel) : rel.slice(0, -3)
      const module = join(parent, tokens[i + 1].value)
      for (const candidate of [module + '.rs', join(module, 'mod.rs')]) {
        const normalized = toPosix(candidate)
        if (sourceMap.has(normalized)) testOnlySources.add(normalized)
      }
    }
  }

  const missing = []
  for (const [rel] of sourceMap) {
    if (coveredSources.has(rel) || testOnlySources.has(rel)) continue
    const { tokens, excluded } = sourceInfo(rel)
    // Module re-exports, type declarations and trait signatures do not produce
    // executable coverage lines. A function body does, even when it is never
    // called or its entire coverage record was dropped from the report.
    for (let i = 0; i < tokens.length - 1; i++) {
      if (excluded.has(tokens[i].line) || tokens[i].value !== 'fn' ||
          tokens[i + 1].type !== 'ident') continue
      let parens = 0
      let brackets = 0
      let hasBody = false
      for (let j = i + 2; j < tokens.length; j++) {
        const value = tokens[j].value
        if (value === '(') parens += 1
        else if (value === ')') parens -= 1
        else if (value === '[') brackets += 1
        else if (value === ']') brackets -= 1
        if (parens !== 0 || brackets !== 0) continue
        if (value === ';') break
        if (value === '{') { hasBody = true; break }
      }
      if (hasBody) { missing.push(rel); break }
    }
  }
  return missing.sort()
}

function percentage(covered, total) {
  if (total <= 0) return 0
  return (covered / total) * 100
}

function formatPercent(value) {
  return `${value.toFixed(2)}%`
}

function main() {
  const { lcovPath, srcRoot, minLines } = parseArgs(process.argv.slice(2))

  if (!existsSync(lcovPath)) {
    fail(`lcov file not found: ${lcovPath}`)
  }
  if (!existsSync(srcRoot) || !statSync(srcRoot).isDirectory()) {
    fail(`src root not found: ${srcRoot}`)
  }

  const rootAbs = resolve(srcRoot)
  const sourceMap = collectRustSources(rootAbs)
  const lowerKeyMap = new Map()
  for (const rel of sourceMap.keys()) {
    const lower = rel.toLowerCase()
    if (!lowerKeyMap.has(lower)) lowerKeyMap.set(lower, rel)
  }

  const records = parseLcov(readFileSync(lcovPath, 'utf8'))
  const rangeCache = new Map()
  const coveredSources = new Set()
  const sourceInfo = (rel) => {
    if (!rangeCache.has(rel)) {
      const source = readFileSync(sourceMap.get(rel), 'utf8')
      const ranges = computeCfgTestRanges(source)
      rangeCache.set(rel, { ...buildExcludedLineSet(ranges), ranges, tokens: tokenizeRust(source) })
    }
    return rangeCache.get(rel)
  }

  let productionFiles = 0
  let totalLines = 0
  let hitLines = 0
  let excludedDaLines = 0
  let excludedSourceLines = 0
  let cfgTestRangeCount = 0
  let ignoredRecords = 0
  const perFile = []

  for (const record of records) {
    const rel = resolveSourceRelPath(record.sf, rootAbs, sourceMap, lowerKeyMap)
    if (!rel) {
      ignoredRecords += 1
      continue
    }
    if (isExcludedProductionPath(rel)) {
      ignoredRecords += 1
      continue
    }

    const rangeInfo = sourceInfo(rel)

    productionFiles += 1
    excludedSourceLines += rangeInfo.lineCount
    cfgTestRangeCount += rangeInfo.ranges.length

    let fileTotal = 0
    let fileHit = 0
    for (const [lineNo, hits] of record.lines) {
      if (rangeInfo.excluded.has(lineNo)) {
        excludedDaLines += 1
        continue
      }
      fileTotal += 1
      if (hits > 0) fileHit += 1
    }

    totalLines += fileTotal
    hitLines += fileHit
    if (fileTotal > 0) coveredSources.add(rel)
    perFile.push({ rel, total: fileTotal, hit: fileHit })
  }

  if (productionFiles === 0 || totalLines === 0) {
    fail(
      `no local production Rust coverage lines found in ${lcovPath} for source root ${srcRoot}`,
    )
  }

  const missingSources = findMissingProductionSources(sourceMap, coveredSources, sourceInfo)
  if (missingSources.length > 0) {
    fail(`missing production Rust coverage records for ${missingSources.length} source(s):\n${missingSources.map((rel) => `  ${rel}`).join('\n')}\nRegenerate coverage for all production sources; merge platform reports when necessary.`)
  }

  const linePct = percentage(hitLines, totalLines)
  const pass = linePct >= minLines

  console.log('Rust coverage summary (src-tauri/src/**/*.rs; excludes baseline tests.rs and bin/musecanvas_pyworker.rs)')
  console.log(`  Production files:    ${productionFiles} (with coverage data, ${sourceMap.size} production sources scanned)`)
  console.log(`  Lines:               ${hitLines}/${totalLines} (${formatPercent(linePct)})`)
  console.log(`  Threshold (lines):   ${formatPercent(minLines)} ${pass ? 'PASS' : 'FAIL'}`)
  console.log(
    `  Excluded cfg(test):  ${excludedDaLines} DA lines (${excludedSourceLines} source lines across ${cfgTestRangeCount} range(s))`,
  )

  const lowest = perFile
    .filter((file) => file.total > 0)
    .sort(
      (a, b) =>
        percentage(a.hit, a.total) - percentage(b.hit, b.total) ||
        b.total - a.total ||
        a.rel.localeCompare(b.rel),
    )
    .slice(0, 10)

  if (lowest.length > 0) {
    console.log(`\nLowest line coverage production files (top ${lowest.length}):`)
    for (const file of lowest) {
      const pct = percentage(file.hit, file.total)
      console.log(
        `  ${formatPercent(pct).padStart(7)}  ${`${file.hit}/${file.total}`.padStart(11)}  src-tauri/src/${file.rel}`,
      )
    }
  }

  if (!pass) {
    fail(
      `line coverage ${formatPercent(linePct)} is below threshold ${formatPercent(minLines)}`,
    )
  }

  console.log('\nRust coverage gate passed.')
}

main()
