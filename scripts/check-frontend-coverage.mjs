#!/usr/bin/env bun
import { existsSync, readFileSync } from 'node:fs'

const DEFAULT_LCOV_PATH = 'coverage/lcov.info'
const DEFAULT_MIN_LINES = 100
const DEFAULT_MIN_FUNCS = 100
const TOP_LOW_FILES = 10

function usage() {
  return `Usage: bun scripts/check-frontend-coverage.mjs [lcov-path] [options]

Options:
  --min-lines=<n>   Minimum weighted line coverage percentage (default: ${DEFAULT_MIN_LINES})
  --min-funcs=<n>   Minimum weighted function coverage percentage (default: ${DEFAULT_MIN_FUNCS})
  --help            Show this help`
}

function fail(message) {
  console.error(`check-frontend-coverage: ${message}`)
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
  let minLines = DEFAULT_MIN_LINES
  let minFuncs = DEFAULT_MIN_FUNCS

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]
    if (arg === '--help' || arg === '-h') {
      console.log(usage())
      process.exit(0)
    }
    if (arg === '--min-lines' || arg.startsWith('--min-lines=')) {
      const raw = arg.includes('=') ? arg.slice(arg.indexOf('=') + 1) : argv[++i]
      if (raw === undefined) fail('--min-lines requires a value')
      minLines = parseThreshold(raw, '--min-lines')
      continue
    }
    if (arg === '--min-funcs' || arg.startsWith('--min-funcs=')) {
      const raw = arg.includes('=') ? arg.slice(arg.indexOf('=') + 1) : argv[++i]
      if (raw === undefined) fail('--min-funcs requires a value')
      minFuncs = parseThreshold(raw, '--min-funcs')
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

  return { lcovPath, minLines, minFuncs }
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
      current = {
        sf: line.slice(3),
        lf: null,
        lh: null,
        fnf: null,
        fnh: null,
        daTotal: 0,
        daHit: 0,
      }
      continue
    }
    if (!current) continue

    if (line.startsWith('LF:')) {
      current.lf = Number.parseInt(line.slice(3), 10)
    } else if (line.startsWith('LH:')) {
      current.lh = Number.parseInt(line.slice(3), 10)
    } else if (line.startsWith('FNF:')) {
      current.fnf = Number.parseInt(line.slice(4), 10)
    } else if (line.startsWith('FNH:')) {
      current.fnh = Number.parseInt(line.slice(4), 10)
    } else if (line.startsWith('DA:')) {
      const [lineNo, hits] = line.slice(3).split(',')
      if (lineNo !== undefined) {
        current.daTotal += 1
        if (Number(hits) > 0) current.daHit += 1
      }
    } else if (line === 'end_of_record') {
      finish()
    }
  }
  finish()

  return records
}

function normalizeSourcePath(sf) {
  let normalized = sf.replace(/\\/g, '/').replace(/^\.\//, '')

  // Exclude tests/ and node_modules/ before extracting a src/ suffix so a
  // fixture under tests/src/... is never mistaken for application source.
  if (
    normalized.startsWith('tests/') ||
    normalized.includes('/tests/') ||
    normalized.startsWith('node_modules/') ||
    normalized.includes('/node_modules/')
  ) {
    return null
  }

  // Absolute or repo-prefixed paths: keep only the portion starting at src/.
  if (!normalized.startsWith('src/')) {
    const marker = normalized.lastIndexOf('/src/')
    if (marker === -1) return null
    normalized = normalized.slice(marker + 1)
  }

  return normalized.startsWith('src/') ? normalized : null
}

function shouldSkip(relPath) {
  if (!/\.(ts|tsx)$/.test(relPath)) return true
  if (relPath === 'src/lib/mock-api.ts') return true
  if (relPath.startsWith('tests/') || relPath.includes('/tests/')) return true
  return false
}

function percentage(covered, total) {
  if (total <= 0) return 0
  return (covered / total) * 100
}

function formatPercent(value) {
  return `${value.toFixed(2)}%`
}

function main() {
  const { lcovPath, minLines, minFuncs } = parseArgs(process.argv.slice(2))

  if (!existsSync(lcovPath)) {
    fail(`lcov file not found: ${lcovPath}`)
  }

  const records = parseLcov(readFileSync(lcovPath, 'utf8'))
  const files = []

  for (const record of records) {
    const rel = normalizeSourcePath(record.sf)
    if (!rel || shouldSkip(rel)) continue

    const lf = Number.isFinite(record.lf) ? record.lf : record.daTotal
    const lh = Number.isFinite(record.lh) ? record.lh : record.daHit
    const fnf = Number.isFinite(record.fnf) ? record.fnf : 0
    const fnh = Number.isFinite(record.fnh) ? record.fnh : 0

    files.push({ rel, lf, lh, fnf, fnh })
  }

  if (files.length === 0) {
    fail(`no matching src/**/*.ts(x) coverage records found in ${lcovPath}`)
  }

  let totalLf = 0
  let totalLh = 0
  let totalFnf = 0
  let totalFnh = 0
  for (const file of files) {
    totalLf += file.lf
    totalLh += file.lh
    totalFnf += file.fnf
    totalFnh += file.fnh
  }

  const linePct = percentage(totalLh, totalLf)
  const funcPct = percentage(totalFnh, totalFnf)
  const linePass = linePct >= minLines
  const funcPass = funcPct >= minFuncs

  console.log('Frontend coverage summary (src/**/*.ts, src/**/*.tsx; excludes src/lib/mock-api.ts and tests/)')
  console.log(`  Files:      ${files.length}`)
  console.log(
    `  Lines:      ${totalLh}/${totalLf} (${formatPercent(linePct)}) — threshold ${formatPercent(minLines)} ${linePass ? 'PASS' : 'FAIL'}`,
  )
  console.log(
    `  Functions:  ${totalFnh}/${totalFnf} (${formatPercent(funcPct)}) — threshold ${formatPercent(minFuncs)} ${funcPass ? 'PASS' : 'FAIL'}`,
  )

  const lowest = [...files]
    .filter((file) => file.lf > 0)
    .sort((a, b) => percentage(a.lh, a.lf) - percentage(b.lh, b.lf) || b.lf - a.lf || a.rel.localeCompare(b.rel))
    .slice(0, TOP_LOW_FILES)

  if (lowest.length > 0) {
    console.log(`\nLowest line coverage files (top ${lowest.length}):`)
    for (const file of lowest) {
      const pct = percentage(file.lh, file.lf)
      console.log(
        `  ${formatPercent(pct).padStart(7)}  ${`${file.lh}/${file.lf}`.padStart(11)}  ${file.rel}`,
      )
    }
  }

  if (!linePass || !funcPass) {
    const failures = []
    if (!linePass) {
      failures.push(
        `line coverage ${formatPercent(linePct)} is below threshold ${formatPercent(minLines)}`,
      )
    }
    if (!funcPass) {
      failures.push(
        `function coverage ${formatPercent(funcPct)} is below threshold ${formatPercent(minFuncs)}`,
      )
    }
    fail(failures.join('; '))
  }

  console.log('\nFrontend coverage gate passed.')
}

main()
