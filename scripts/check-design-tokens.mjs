#!/usr/bin/env bun
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'

const ROOT = process.cwd()
const GLOBALS_PATH = join(ROOT, 'src', 'styles', 'globals.css')
const SRC_DIR = join(ROOT, 'src')

function collectDefinedTokens(cssText) {
  const tokens = new Set()
  const re = /(--[a-zA-Z0-9_-]+)\s*:/g
  let m
  while ((m = re.exec(cssText)) !== null) {
    tokens.add(m[1])
  }
  return tokens
}

function walkFiles(dir, out = []) {
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry)
    const st = statSync(full)
    if (st.isDirectory()) {
      walkFiles(full, out)
    } else if (/\.(ts|tsx|css)$/.test(entry)) {
      out.push(full)
    }
  }
  return out
}

function isIconExempt(relPath) {
  const norm = relPath.replace(/\\/g, '/')
  return norm === 'src/components/brand-icons.tsx' || norm.startsWith('src/components/icons/')
}

const globalsCss = readFileSync(GLOBALS_PATH, 'utf8')
const definedTokens = collectDefinedTokens(globalsCss)
const files = walkFiles(SRC_DIR)

const violations = []

function report(rel, line, rule, detail) {
  violations.push({ rel, line, rule, detail })
}

const RAW_PALETTE_RE =
  /\b(?:bg|text|border|ring|fill|stroke)-(?:white|black|(?:slate|gray|zinc|neutral|stone|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose)(?:-\d{2,3})?)(?:\/\d{1,3})?(?![-\w])/g
const RAW_COLOR_FN_RE = /#[0-9a-fA-F]{3,8}\b|\b(?:rgb|rgba|hsl|hsla)\s*\(/g
const BARE_DURATION_RE = /\bduration-\d+\b/g
const OFF_EASING_RE = /\bease-\[(?!var\(--ease-)[^\]]+\]|\bease-linear\b/g
const HAND_SIZE_PAIR_RE = /\b(?:h-(\d+)\s+w-\1|w-(\d+)\s+h-\2|size-\d+)\b/g
const VAR_REF_RE = /var\(\s*(--[a-zA-Z0-9_-]+)\s*([,)])/g

for (const file of files) {
  const rel = relative(ROOT, file).replace(/\\/g, '/')
  const isGlobals = rel === 'src/styles/globals.css'
  const iconExempt = isIconExempt(rel)
  const content = readFileSync(file, 'utf8')
  const lines = content.split(/\r?\n/)

  lines.forEach((lineText, idx) => {
    const lineNo = idx + 1

    // 1. Undefined CSS var(--*)
    let m
    VAR_REF_RE.lastIndex = 0
    while ((m = VAR_REF_RE.exec(lineText)) !== null) {
      const token = m[1]
      const hasFallback = m[2] === ','
      if (!hasFallback && !token.startsWith('--tw-') && !definedTokens.has(token)) {
        report(rel, lineNo, 'undefined-var', `Undefined CSS variable ${token}`)
      }
    }

    if (isGlobals) return

    // 2. Raw colors & raw Tailwind palette classes (exempt brand/provider icons)
    if (!iconExempt && !rel.endsWith('.css')) {
      RAW_COLOR_FN_RE.lastIndex = 0
      while ((m = RAW_COLOR_FN_RE.exec(lineText)) !== null) {
        report(rel, lineNo, 'raw-color', `Raw color literal "${m[0]}"`)
      }
      RAW_PALETTE_RE.lastIndex = 0
      while ((m = RAW_PALETTE_RE.exec(lineText)) !== null) {
        report(rel, lineNo, 'raw-palette', `Raw Tailwind palette class "${m[0]}"`)
      }
    }

    // 3. Bare numeric duration-*
    BARE_DURATION_RE.lastIndex = 0
    while ((m = BARE_DURATION_RE.exec(lineText)) !== null) {
      report(rel, lineNo, 'bare-duration', `Use motion token instead of "${m[0]}"`)
    }

    // 4. Off-scale easings
    OFF_EASING_RE.lastIndex = 0
    while ((m = OFF_EASING_RE.exec(lineText)) !== null) {
      report(rel, lineNo, 'off-easing', `Use design-system easing token instead of "${m[0]}"`)
    }

    // 5. Hand-written icon/control square size pairs
    if (!iconExempt) {
      HAND_SIZE_PAIR_RE.lastIndex = 0
      while ((m = HAND_SIZE_PAIR_RE.exec(lineText)) !== null) {
        report(rel, lineNo, 'hand-size', `Use iconSize/controlSquare token instead of "${m[0]}"`)
      }
    }
  })
}

if (violations.length > 0) {
  console.error(`Found ${violations.length} design-token violation(s):\n`)
  for (const v of violations) {
    console.error(`${v.rel}:${v.line}: [${v.rule}] ${v.detail}`)
  }
  process.exit(1)
}

console.log(`check:tokens passed (${files.length} files scanned, ${definedTokens.size} tokens loaded).`)
