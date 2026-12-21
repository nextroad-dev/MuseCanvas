import { describe, expect, test } from 'bun:test'
import {
  canonicalJson,
  compositionNodeLabel,
  extractCodeLineRange,
  extractFootnoteDefinitions,
  findCompositionNodeById,
  sha256Hex,
  splitMarkdownBlocks,
} from '../src/features/artifact/target-locator'
import { parseSvgDimensions } from '../src/features/artifact/svg-preview'
import {
  SVG_MISSING_DIMENSIONS_MESSAGE,
  inspectSvgDimensions,
} from '../src/features/artifact/svg-preview-state'
import type { CompositionSpec } from '../src/features/artifact/spec'

describe('target-locator (multi-byte UTF-8, CRLF/LF, duplicates, composition nodes)', () => {
  test('splits Markdown blocks accurately with duplicate disambiguation and heading paths', () => {
    const md = [
      '# 季度经营复盘',
      '',
      '待补充说明 📊',
      '',
      '```ts',
      '# 注释不是标题',
      'const value = 42',
      '```',
      '',
      '待补充说明 📊',
    ].join('\r\n')

    const blocks = splitMarkdownBlocks(md)
    expect(blocks.length).toBe(4)
    expect(blocks[0].kind).toBe('heading')
    expect(blocks[0].startLine).toBe(1)
    expect(blocks[0].endLine).toBe(1)

    expect(blocks[1].kind).toBe('paragraph')
    expect(blocks[1].rawText).toBe('待补充说明 📊')
    expect(blocks[1].startLine).toBe(3)
    expect(blocks[1].occurrenceIndex).toBe(0)
    expect(blocks[1].headingPath).toBe('季度经营复盘')

    expect(blocks[2].kind).toBe('code')
    expect(blocks[2].startLine).toBe(5)
    expect(blocks[2].endLine).toBe(8)
    expect(blocks[2].rawText).toContain('const value = 42')
    expect(blocks[2].rawText).toContain('\r\n')

    expect(blocks[3].kind).toBe('paragraph')
    expect(blocks[3].startLine).toBe(10)
    expect(blocks[3].occurrenceIndex).toBe(1)
  })

  test('extracts code line ranges preserving CRLF inside range and trimming trailing EOL', () => {
    const code = '第一行\r\n第二行 🚀\r\n第三行\r\n第四行'
    const sel = extractCodeLineRange(code, 3, 2)
    expect(sel).not.toBeNull()
    expect(sel!.startLine).toBe(2)
    expect(sel!.endLine).toBe(3)
    expect(sel!.rawText).toBe('第二行 🚀\r\n第三行')
    expect(sel!.label).toBe('第 2–3 行')
  })

  test('finds composition nodes by stable ID and builds readable labels', () => {
    const spec: CompositionSpec = {
      schemaVersion: 1,
      root: {
        id: 'page',
        type: 'Page',
        title: '复盘报告',
        children: [
          {
            id: 'trend',
            type: 'Chart',
            spec: {
              schemaVersion: 1,
              kind: 'line',
              title: '收入趋势',
              categories: ['Q1', 'Q2'],
              series: [{ name: '收入', values: [10, 20] }],
            },
          },
        ],
      },
    }
    const node = findCompositionNodeById(spec, 'trend')
    expect(node).not.toBeNull()
    expect(node!.type).toBe('Chart')
    expect(compositionNodeLabel(node!)).toBe('图表 · 收入趋势 (trend)')
    expect(findCompositionNodeById(spec, 'missing')).toBeNull()
  })

  test('canonicalJson sorts keys recursively and matches SHA-256 hex digest', async () => {
    const a = { z: 1, a: { d: true, b: [2, 1] }, skip: undefined }
    const b = { a: { b: [2, 1], d: true }, z: 1 }
    expect(canonicalJson(a)).toBe('{"a":{"b":[2,1],"d":true},"z":1}')
    expect(canonicalJson(a)).toBe(canonicalJson(b))

    const digest = await sha256Hex('你好 MuseCanvas')
    expect(digest).toMatch(/^[0-9a-f]{64}$/)
    expect(digest).toBe(await sha256Hex('你好 MuseCanvas'))
  })

  test('extracts footnote definitions cleanly for paragraph rendering', () => {
    const md = '正文 [^A1] 和 [^F1]。\n\n[^A1]: 行业报告\n[^F1]: 季度表.csv'
    expect(extractFootnoteDefinitions(md)).toBe('[^A1]: 行业报告\n[^F1]: 季度表.csv')
  })
})

describe('parseSvgDimensions', () => {
  test('handles negative viewBox origins, commas, scientific notation, and CSS units', () => {
    expect(parseSvgDimensions('<svg viewBox="-10, -20, 6.4e2, 320"></svg>')).toEqual({
      width: 640,
      height: 320,
    })
    const parsed = parseSvgDimensions('<svg width="2in" height="100pt"></svg>')
    expect(parsed.width).toBeCloseTo(192, 6)
    expect(parsed.height).toBeCloseTo((100 * 96) / 72, 6)
    expect(parseSvgDimensions('<svg></svg>')).toEqual({ width: 640, height: 360 })
  })
})

describe('inspectSvgDimensions (B11–B12 root dimension validity)', () => {
  test('B11: accepts root viewBox-only and absolute CSS units (2in, 100pt)', () => {
    expect(inspectSvgDimensions('<svg viewBox="-10 -20 1200 900"></svg>')).toEqual({
      valid: true,
      width: 1200,
      height: 900,
      source: 'viewBox',
    })
    const units = inspectSvgDimensions('<svg width="2in" height="100pt"></svg>')
    expect(units.valid).toBe(true)
    if (!units.valid) return
    expect(units.source).toBe('attributes')
    expect(units.width).toBeCloseTo(192, 6)
    expect(units.height).toBeCloseTo((100 * 96) / 72, 6)
  })

  test('B12: rejects root elements missing valid dimensions instead of falling back to 640×360', () => {
    const cases = [
      '<svg></svg>',
      '<svg width="320"></svg>',
      '<svg height="180"></svg>',
      '<svg width="0" height="180"></svg>',
      '<svg width="-10" height="180"></svg>',
      '<svg width="NaN" height="Infinity"></svg>',
      '<svg width="100%" height="100%"></svg>',
      '<svg><g><svg viewBox="0 0 100 100"></svg></g></svg>',
    ]
    for (const svg of cases) {
      const result = inspectSvgDimensions(svg)
      expect(result.valid).toBe(false)
      if (!result.valid) {
        expect(result.message).toBe(SVG_MISSING_DIMENSIONS_MESSAGE)
      }
    }
  })
})
