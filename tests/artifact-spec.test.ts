import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { parseChartSpec, parseCompositionSpec } from '../src/features/artifact/spec'
import { monthlyReportJson, monthlyReportBarJson } from '../src/lib/monthly-report-demo'
import { tokenizeCodeLine } from '../src/features/artifact/code-highlight'
import { ARTIFACT_ICON_MAP, resolveArtifactIcon } from '../src/features/artifact/icon-map'

const FIXTURE_DIR = resolve(import.meta.dir, '../src-tauri/tests/fixtures/artifact')

function loadFixture(name: string): string {
  return readFileSync(resolve(FIXTURE_DIR, name), 'utf8')
}

test('demo report versions are valid and change only the trend chart kind', () => {
  expect(parseCompositionSpec(monthlyReportJson).ok).toBe(true)
  expect(parseCompositionSpec(monthlyReportBarJson).ok).toBe(true)
  expect(monthlyReportJson.replace('"kind":"line"', '"kind":"bar"')).toBe(monthlyReportBarJson)
})

describe('artifact spec shared fixtures (TS <-> Rust parity)', () => {
  test('validates monthly report v1 (line) and v2 (bar)', () => {
    const v1 = parseCompositionSpec(loadFixture('monthly_report.json'))
    expect(v1.ok).toBe(true)
    const v2 = parseCompositionSpec(loadFixture('monthly_report_bar.json'))
    expect(v2.ok).toBe(true)
  })

  test('validates all 9 supported chart kinds', () => {
    const charts = JSON.parse(loadFixture('chart_all_kinds.json')) as unknown[]
    expect(charts.length).toBe(9)
    for (const chart of charts) {
      const res = parseChartSpec(JSON.stringify(chart))
      expect(res.ok).toBe(true)
    }
  })

  test('rejects all shared negative fixtures with field paths', () => {
    const cases = JSON.parse(loadFixture('invalid_specs.json')) as Array<{
      name: string
      kind: 'chart' | 'composition'
      content: unknown
    }>
    expect(cases.length).toBeGreaterThanOrEqual(10)
    for (const item of cases) {
      const json = JSON.stringify(item.content)
      const res = item.kind === 'chart' ? parseChartSpec(json) : parseCompositionSpec(json)
      expect(res.ok, `expected ${item.name} to fail`).toBe(false)
    }
  })

  test('rejects dangerous __proto__ key in raw JSON text', () => {
    const raw = '{"schemaVersion":1,"root":{"id":"r","type":"Page","children":[{"id":"t","type":"Text","text":"ok","__proto__":{"x":1}}]}}'
    const res = parseCompositionSpec(raw)
    expect(res.ok).toBe(false)
    if (!res.ok) expect(res.error).toContain('__proto__')
  })
})

describe('code syntax tokenizer & icon allowlist', () => {
  test('tokenizes keywords, strings, comments, numbers cleanly', () => {
    const tokens = tokenizeCodeLine('export const total = 42 // demo', 'ts')
    expect(tokens.some((t) => t.kind === 'keyword' && t.text === 'export')).toBe(true)
    expect(tokens.some((t) => t.kind === 'number' && t.text === '42')).toBe(true)
    expect(tokens.some((t) => t.kind === 'comment')).toBe(true)
  })

  test('falls back to plain text when language is absent', () => {
    const tokens = tokenizeCodeLine('hello world', null)
    expect(tokens).toEqual([{ kind: 'plain', text: 'hello world' }])
  })

  test('maps known icon keys and falls back cleanly for unknown keys', () => {
    expect(Object.keys(ARTIFACT_ICON_MAP).length).toBeGreaterThanOrEqual(50)
    expect(resolveArtifactIcon('wallet')).toBe(ARTIFACT_ICON_MAP.wallet)
    const fallback = resolveArtifactIcon('does-not-exist')
    expect(fallback).toBeDefined()
    expect(fallback).not.toBe(ARTIFACT_ICON_MAP.wallet)
  })
})
