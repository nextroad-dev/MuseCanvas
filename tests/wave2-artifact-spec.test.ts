import { describe, expect, test } from 'bun:test'
import {
  MAX_ARTIFACT_SPEC_BYTES,
  MAX_NODES,
  MAX_SVG_BYTES,
  parseChartSpec,
  parseCompositionSpec,
} from '@/features/artifact/spec'

const lineChart = {
  schemaVersion: 1,
  kind: 'line',
  title: 'T',
  categories: ['A', 'B'],
  series: [{ name: 'S', values: [1, null] }],
}

function chart(input: unknown): boolean {
  return parseChartSpec(typeof input === 'string' ? input : JSON.stringify(input)).ok
}

function chartError(input: unknown): string {
  const res = parseChartSpec(typeof input === 'string' ? input : JSON.stringify(input))
  return res.ok ? '' : res.error
}

function comp(input: unknown): { ok: boolean; error?: string } {
  const res = parseCompositionSpec(typeof input === 'string' ? input : JSON.stringify(input))
  return res.ok ? { ok: true } : { ok: false, error: res.error }
}

function page(children: unknown[], extra: Record<string, unknown> = {}) {
  return {
    schemaVersion: 1,
    root: { id: 'page', type: 'Page', children, ...extra },
  }
}

function node(id: string, type: string, extra: Record<string, unknown> = {}) {
  return { id, type, ...extra }
}

describe('spec parseJsonSafe boundaries', () => {
  test('rejects empty, malformed, oversized payloads and dangerous keys', () => {
    expect(chartError('')).toContain('cannot be empty')
    expect(chartError('   ')).toContain('cannot be empty')
    expect(chartError('{bad')).toContain('JSON')
    expect(chartError('{"schemaVersion":1,"kind":"line","constructor":{}}')).toContain('constructor')
    expect(chartError('{"schemaVersion":1,"kind":"line","root":{"prototype":1}}')).toContain('prototype')
    const huge = ' '.repeat(MAX_ARTIFACT_SPEC_BYTES + 1)
    expect(chartError(huge)).toContain('exceeds 2 MiB')
    expect(comp('[]').error).toContain('expected JSON object')
    expect(comp('null').error).toContain('expected JSON object')
  })

  test('stringifies non-Error throws', () => {
    const original = globalThis.TextEncoder
    class BrokenEncoder {
      encode(): Uint8Array {
        throw 'string-failure'
      }
    }
    // @ts-expect-error temporary stub to exercise non-Error catch branch
    globalThis.TextEncoder = BrokenEncoder
    try {
      expect(parseChartSpec('{}')).toEqual({ ok: false, error: 'string-failure' })
      expect(parseCompositionSpec('{}')).toEqual({ ok: false, error: 'string-failure' })
    } finally {
      globalThis.TextEncoder = original
    }
  })
})

describe('parseChartSpec validation branches', () => {
  test('base fields and unknown properties', () => {
    expect(chart(lineChart)).toBe(true)
    expect(chart({ ...lineChart, schemaVersion: 2 })).toBe(false)
    expect(chart({ ...lineChart, schemaVersion: -1 })).toBe(false)
    expect(chart({ ...lineChart, schemaVersion: 1.5 })).toBe(false)
    expect(chart({ ...lineChart, kind: 'unknown' })).toBe(false)
    expect(chart({ ...lineChart, extra: 1 })).toBe(false)
    expect(chart({ ...lineChart, showLegend: 'yes' })).toBe(false)
    expect(chart({ ...lineChart, showZoom: 1 })).toBe(false)
    expect(chart({ ...lineChart, title: 'a\0b' })).toBe(false)
    expect(chart({ ...lineChart, title: 'a'.repeat(121) })).toBe(false)
    expect(chart({ ...lineChart, subtitle: 'a'.repeat(201) })).toBe(false)
    expect(chart({ ...lineChart, unit: 'a'.repeat(33) })).toBe(false)
    expect(chart({ ...lineChart, kind: 5 })).toBe(false)
    expect(chart({ kind: 'line' })).toBe(false)
    expect(chart([])).toBe(false)
    expect(chart('123')).toBe(false)
    expect(chart({ ...lineChart, showLegend: true, showZoom: true, subtitle: 'sub', unit: 'u' })).toBe(true)
  })

  test('cartesian chart constraints', () => {
    expect(chart({ ...lineChart, categories: [] })).toBe(false)
    expect(chart({ ...lineChart, categories: Array.from({ length: 501 }, (_, i) => String(i)) })).toBe(false)
    expect(chart({ ...lineChart, categories: ['A', ''] })).toBe(false)
    expect(chart({ ...lineChart, categories: ['A', 0] })).toBe(false)
    expect(chart({ ...lineChart, categories: ['A', 'x'.repeat(81)] })).toBe(false)
    expect(chart({ ...lineChart, series: [] })).toBe(false)
    expect(chart({ ...lineChart, series: 'nope' })).toBe(false)
    expect(chart({ ...lineChart, series: [null] })).toBe(false)
    expect(chart({ ...lineChart, series: [{ name: 'S', values: [1] }] })).toBe(false)
    expect(chart({ ...lineChart, series: [{ name: 'S', values: [1, 'x'] }] })).toBe(false)
    expect(chart('{"schemaVersion":1,"kind":"line","categories":["A","B"],"series":[{"name":"S","values":[1,1e999]}]}')).toBe(false)
    expect(chart({ ...lineChart, series: [{ name: 'S' }] })).toBe(false)
    expect(chart({ ...lineChart, series: [{ values: [1, 2] }] })).toBe(false)
    expect(chart({ ...lineChart, series: [{ name: '', values: [1, 2] }] })).toBe(false)
    expect(chart({ ...lineChart, categories: 'bad' })).toBe(false)
    expect(chart({ ...lineChart, categories: ['A', 'B'], series: [{ name: 'S', values: [1, 2] }] })).toBe(true)
    for (const kind of ['area', 'bar', 'stackedBar']) {
      expect(chart({ ...lineChart, kind })).toBe(true)
    }
  })

  test('pie and donut constraints', () => {
    const pie = { schemaVersion: 1, kind: 'pie', data: [{ name: 'A', value: 1 }] }
    expect(chart(pie)).toBe(true)
    expect(chart({ ...pie, kind: 'donut' })).toBe(true)
    expect(chart({ ...pie, data: [] })).toBe(false)
    expect(chart({ ...pie, data: Array.from({ length: 51 }, (_, i) => ({ name: `n${i}`, value: 1 })) })).toBe(false)
    expect(chart({ ...pie, data: 'x' })).toBe(false)
    expect(chart({ ...pie, data: [null] })).toBe(false)
    expect(chart({ ...pie, data: [{ name: 'A', value: -1 }] })).toBe(false)
    expect(chart({ ...pie, data: [{ name: 'A', value: 'x' }] })).toBe(false)
    expect(chart({ ...pie, data: [{ name: '', value: 1 }] })).toBe(false)
    expect(chart({ ...pie, data: [{ name: 'A', value: 1, extra: 1 }] })).toBe(false)
  })

  test('scatter constraints', () => {
    const scatter = { schemaVersion: 1, kind: 'scatter', series: [{ name: 'S', points: [[1, 2]] }] }
    expect(chart(scatter)).toBe(true)
    expect(chart({ ...scatter, xAxisLabel: 'X', yAxisLabel: 'Y', showZoom: true })).toBe(true)
    expect(chart({ ...scatter, ex: 1 })).toBe(false)
    expect(chart({ ...scatter, xAxisLabel: 1 })).toBe(false)
    expect(chart({ ...scatter, series: [] })).toBe(false)
    expect(chart({ ...scatter, series: 'x' })).toBe(false)
    expect(chart({ ...scatter, series: [null] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S', points: [] }] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S' }] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S', points: [[1]] }] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S', points: [[1, 2, 3]] }] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S', points: [[1, 'a']] }] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S', points: [null] }] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S', points: 'x' }] })).toBe(false)
    expect(chart({ ...scatter, series: [{ name: 'S', points: [[0.5, 2]] }] })).toBe(true)
  })

  test('radar constraints', () => {
    const radar = {
      schemaVersion: 1,
      kind: 'radar',
      indicators: [
        { name: 'A', max: 10 },
        { name: 'B', max: 10 },
        { name: 'C', max: 10 },
      ],
      series: [{ name: 'S', values: [1, 2, 3] }],
    }
    expect(chart(radar)).toBe(true)
    expect(chart({ ...radar, indicators: 'x' })).toBe(false)
    expect(chart({ ...radar, indicators: radar.indicators.slice(0, 2) })).toBe(false)
    expect(
      chart({
        ...radar,
        indicators: Array.from({ length: 21 }, (_, i) => ({ name: `i${i}`, max: 1 })),
      }),
    ).toBe(false)
    expect(chart({ ...radar, indicators: [{ name: 'A', max: 10 }, null, { name: 'C', max: 2 }] })).toBe(false)
    expect(chart({ ...radar, indicators: [{ name: 'A', max: 0 }, { name: 'B', max: 2 }, { name: 'C', max: 2 }] })).toBe(false)
    expect(chart({ ...radar, indicators: [{ name: 'A', max: 'x' }, { name: 'B', max: 2 }, { name: 'C', max: 2 }] })).toBe(false)
    expect(chart({ ...radar, indicators: [{ name: 'A', max: 1, extra: 1 }, { name: 'B', max: 2 }, { name: 'C', max: 2 }] })).toBe(false)
    expect(chart({ ...radar, indicators: [{ name: '', max: 1 }, { name: 'B', max: 2 }, { name: 'C', max: 2 }] })).toBe(false)
    expect(chart({ ...radar, series: [] })).toBe(false)
    expect(chart({ ...radar, series: 'x' })).toBe(false)
    expect(
      chart({
        ...radar,
        series: Array.from({ length: 11 }, (_, i) => ({ name: `s${i}`, values: [1, 2, 3] })),
      }),
    ).toBe(false)
    expect(chart({ ...radar, series: [null] })).toBe(false)
    expect(chart({ ...radar, series: [{ name: 'S', values: [1, 2] }] })).toBe(false)
    expect(chart({ ...radar, series: [{ name: 'S', values: [1, -1, 2] }] })).toBe(false)
    expect(chart({ ...radar, series: [{ name: 'S', values: [1, 'x', 2] }] })).toBe(false)
    expect(chart({ ...radar, series: [{ name: 'S' }] })).toBe(false)
    expect(chart({ ...radar, series: [{ name: '', values: [1, 2, 3] }] })).toBe(false)
    expect(chart({ ...radar, series: [{ name: 'S', values: [1, 2, 3], extra: 1 }] })).toBe(false)
    expect(chart({ ...radar, indicators: [] })).toBe(false)
  })

  test('heatmap constraints', () => {
    const heat = {
      schemaVersion: 1,
      kind: 'heatmap',
      xCategories: ['x1', 'x2'],
      yCategories: ['y1', 'y2'],
      values: [
        [0, 0, 1],
        [1, 1, null],
      ],
    }
    expect(chart(heat)).toBe(true)
    expect(chart({ ...heat, xCategories: [] })).toBe(false)
    expect(chart({ ...heat, xCategories: Array.from({ length: 61 }, (_, i) => `x${i}`) })).toBe(false)
    expect(chart({ ...heat, yCategories: [] })).toBe(false)
    expect(chart({ ...heat, yCategories: Array.from({ length: 61 }, (_, i) => `y${i}`) })).toBe(false)
    expect(chart({ ...heat, xCategories: ['x1', ''] })).toBe(false)
    expect(chart({ ...heat, yCategories: ['y1', 2] })).toBe(false)
    expect(chart({ ...heat, values: 'x' })).toBe(false)
    expect(chart({ ...heat, values: [[0, 0]] })).toBe(false)
    expect(chart({ ...heat, values: [[-1, 0, 1]] })).toBe(false)
    expect(chart({ ...heat, values: [[0.5, 0, 1]] })).toBe(false)
    expect(chart({ ...heat, values: [[0, 2, 1]] })).toBe(false)
    expect(chart({ ...heat, values: [[2, 0, 1]] })).toBe(false)
    expect(chart({ ...heat, values: [[0, 0, 'x']] })).toBe(false)
    expect(chart('{"schemaVersion":1,"kind":"heatmap","xCategories":["x"],"yCategories":["y"],"values":[[0,0,1e999]]}')).toBe(false)
  })

  test('chart count and data point limits are enforced through composition', () => {
    const bigChart = {
      schemaVersion: 1,
      kind: 'line',
      categories: Array.from({ length: 500 }, (_, i) => `c${i}`),
      series: Array.from({ length: 20 }, (_, i) => ({
        name: `S${i}`,
        values: Array.from({ length: 500 }, () => 1),
      })),
    }
    const chartNode = (id: string) => node(id, 'Chart', { spec: bigChart })
    // one chart fits
    expect(comp(page(Array.from({ length: 2 }, (_, i) => chartNode(`c${i}`)))).ok).toBe(true)
    // three charts exceed total 20,000 data points
    const overPoints = comp(page(Array.from({ length: 3 }, (_, i) => chartNode(`c${i}`))))
    expect(overPoints.ok).toBe(false)
    expect(overPoints.error).toContain('data points')
    // 13 tiny charts exceed MAX_CHARTS (12)
    const tiny = { schemaVersion: 1, kind: 'pie', data: [{ name: 'A', value: 1 }] }
    const overCharts = comp(
      page(Array.from({ length: 13 }, (_, i) => node(`w${i}`, 'Chart', { spec: tiny }))),
    )
    expect(overCharts.ok).toBe(false)
    expect(overCharts.error).toContain('chart count')
    expect(comp(page(Array.from({ length: 12 }, (_, i) => node(`w${i}`, 'Chart', { spec: tiny })))).ok).toBe(true)
  })
})

describe('parseCompositionSpec v1 nodes and validation', () => {
  test('root and schema errors', () => {
    expect(comp({}).ok).toBe(false)
    expect(comp({ schemaVersion: 3, root: {} }).error).toContain('unsupported schemaVersion')
    expect(comp({ schemaVersion: -1, root: {} }).ok).toBe(false)
    expect(comp({ schemaVersion: 1 }).error).toContain('missing required field')
    expect(comp({ schemaVersion: 1, root: null }).ok).toBe(false)
    expect(comp({ schemaVersion: 1, root: { id: 'r', type: 'Section' } }).error).toContain('root node must have type')
    expect(comp({ schemaVersion: 1, root: { type: 'Page' } }).ok).toBe(false)
    expect(comp(page([], { extra: true })).ok).toBe(false)
    expect(comp(page([node('', 'Divider')])).ok).toBe(false)
    expect(comp(page([node('bad id', 'Divider')])).ok).toBe(false)
    expect(comp(page([node('a', 'Divider'), node('a', 'Divider')])).ok).toBe(false)
    expect(comp(page([node('a', 'Unknown')])).error).toContain('unsupported component type')
    expect(comp(page([{ id: 'a', type: 'Divider', children: 'x' }])).ok).toBe(false)
  })

  test('depth and node count limits', () => {
    let child: unknown = node('leaf', 'Divider')
    let id = 0
    for (let i = 0; i < 9; i += 1) {
      child = node(`s${id++}`, 'Section', { children: [child] })
    }
    const deep = comp(page([child]))
    expect(deep.ok).toBe(false)
    expect(deep.error).toContain('depth')

    const many = Array.from({ length: MAX_NODES }, (_, i) => node(`n${i}`, 'Divider'))
    expect(comp(page(many)).error).toContain('node count')
    expect(comp(page(many.slice(0, MAX_NODES - 1))).ok).toBe(true)
  })

  test('validates every v1 node kind and option branches', () => {
    const valid = page([
      node('sec', 'Section', { title: 'S', description: 'D', children: [node('h', 'Heading', { text: 'H', level: 1 })] }),
      node('grid', 'Grid', { columns: 4, gap: 'lg', children: [node('h2', 'Heading', { text: 'H2', level: 2 })] }),
      node('stack', 'Stack', { direction: 'horizontal', gap: 'sm', align: 'center', children: [node('h3', 'Heading', { text: 'H3', level: 3 })] }),
      node('stack2', 'Stack', { children: [node('h4', 'Heading', { text: 'H4', level: 4 })] }),
      node('div', 'Divider', { label: 'label' }),
      node('text', 'Text', { text: 'T', tone: 'success', size: 'lg' }),
      node('md', 'Markdown', { content: '**x**' }),
      node('callout', 'Callout', { tone: 'warning', title: 'C', text: 'body', icon: 'warning' }),
      node('quote', 'Quote', { text: 'q', author: 'me' }),
      node('code', 'Code', { code: '', language: 'ts', title: 'code' }),
      node('icon', 'Icon', { name: 'wallet', label: 'W', size: 'sm', tone: 'accent' }),
      node('badge', 'Badge', { text: 'B', tone: 'info', icon: 'star' }),
      node('list', 'List', {
        ordered: true,
        items: ['plain', { text: 'rich', icon: 'star', detail: 'detail' }],
      }),
      node('list2', 'List', { items: [{ text: 'plain rich' }] }),
      node('timeline', 'Timeline', {
        items: [{ time: '2024', title: 'T', description: 'D', status: 'done', icon: 'clock' }],
      }),
      node('steps', 'Steps', { items: [{ title: 'S', description: 'D', status: 'current' }] }),
      node('metric', 'Metric', {
        label: 'M',
        value: '42',
        unit: 'u',
        delta: '+1',
        deltaTone: 'positive',
        description: 'd',
        icon: 'trend-up',
      }),
      node('metric2', 'Metric', { label: 'M2', value: 12.5 }),
      node('progress', 'Progress', { label: 'P', value: 40, max: 80, unit: '%', tone: 'danger', showValue: false }),
      node('progress2', 'Progress', { label: 'P2', value: 0 }),
      node('table', 'Table', {
        caption: 'Cap',
        columns: [
          { key: 'a', label: 'A', align: 'center' },
          { key: 'b', label: 'B', align: 'right' },
          { key: 'c', label: 'C' },
        ],
        rows: [{ a: 'x', b: 2, c: true }, { a: null, b: false, c: 1 }],
      }),
      node('chart', 'Chart', {
        spec: { schemaVersion: 1, kind: 'pie', title: 'P', data: [{ name: 'A', value: 1 }] },
      }),
      node('svg', 'Svg', { content: '<svg viewBox="0 0 10 10"></svg>', title: 's', height: 120 }),
      node('chat', 'Chat', { title: 'Chat' }),
      node('html', 'Html', { content: '<p>hi</p>' }),
      node('snap', 'ChatSnapshot', {
        messages: [
          { role: 'user', text: 'hi' },
          { role: 'assistant', text: 'yo' },
        ],
      }),
    ])
    expect(comp(valid)).toEqual({ ok: true })
  })

  test('rejects invalid option values across node types', () => {
    const bad: Array<Record<string, unknown>> = [
      node('a', 'Grid', { columns: 0 }),
      node('a', 'Grid', { columns: 5 }),
      node('a', 'Grid', { columns: 1.5 }),
      node('a', 'Grid', { columns: 1, gap: 'xl' }),
      node('a', 'Stack', { direction: 'diagonal' }),
      node('a', 'Stack', { gap: 'xl' }),
      node('a', 'Stack', { align: 'justify' }),
      node('a', 'Heading', { text: 'x', level: 0 }),
      node('a', 'Heading', { text: 'x', level: 5 }),
      node('a', 'Heading', { text: '' }),
      node('a', 'Text', { text: 'x', tone: 'bad' }),
      node('a', 'Text', { text: 'x', size: 'xl' }),
      node('a', 'Chat', { title: '' }),
      node('a', 'Html', { content: '' }),
      node('a', 'Html', { content: 'x'.repeat(256_001) }),
      node('a', 'ChatSnapshot', { messages: [] }),
      node('a', 'ChatSnapshot', { messages: Array.from({ length: 101 }, () => ({ role: 'user', text: 'x' })) }),
      node('a', 'ChatSnapshot', { messages: 'x' }),
      node('a', 'ChatSnapshot', { messages: [null] }),
      node('a', 'ChatSnapshot', { messages: [{ role: 'system', text: 'x' }] }),
      node('a', 'ChatSnapshot', { messages: [{ role: 'user', text: 'x', extra: 1 }] }),
      node('a', 'Markdown', { content: 'x'.repeat(64_001) }),
      node('a', 'Callout', { text: 'x', tone: 'bad' }),
      node('a', 'Callout', { text: 'x', icon: 'BAD ICON' }),
      node('a', 'Quote', { text: 'x', author: 5 }),
      node('a', 'Code', { code: 5 }),
      node('a', 'Icon', { name: 'Wallet' }),
      node('a', 'Icon', { name: 'wallet', size: 'xl' }),
      node('a', 'Icon', { name: 'wallet', tone: 'bad' }),
      node('a', 'Badge', { text: 'x', tone: 'bad' }),
      node('a', 'Badge', { text: 'x', icon: 'UPPER' }),
      node('a', 'List', { items: [] }),
      node('a', 'List', { items: Array.from({ length: 101 }, () => 'x') }),
      node('a', 'List', { items: 'x' }),
      node('a', 'List', { items: [null] }),
      node('a', 'List', { items: [{ text: 'x', extra: 1 }] }),
      node('a', 'List', { items: [{ text: '' }] }),
      node('a', 'List', { items: [{ text: 'x', icon: 'BAD' }] }),
      node('a', 'List', { items: [{ text: 'x', detail: 1 }] }),
      node('a', 'Timeline', { items: [] }),
      node('a', 'Timeline', { items: Array.from({ length: 101 }, () => ({ time: 't', title: 'x' })) }),
      node('a', 'Timeline', { items: 'x' }),
      node('a', 'Timeline', { items: [null] }),
      node('a', 'Timeline', { items: [{ time: 't', title: 'x', extra: 1 }] }),
      node('a', 'Timeline', { items: [{ time: '', title: 'x' }] }),
      node('a', 'Timeline', { items: [{ time: 't', title: '' }] }),
      node('a', 'Timeline', { items: [{ time: 't', title: 'x', status: 'bad' }] }),
      node('a', 'Timeline', { items: [{ time: 't', title: 'x', icon: 'BAD' }] }),
      node('a', 'Steps', { items: [] }),
      node('a', 'Steps', { items: Array.from({ length: 25 }, () => ({ title: 'x' })) }),
      node('a', 'Steps', { items: 'x' }),
      node('a', 'Steps', { items: [null] }),
      node('a', 'Steps', { items: [{ title: 'x', extra: 1 }] }),
      node('a', 'Steps', { items: [{ title: '', description: 'd' }] }),
      node('a', 'Steps', { items: [{ title: 'x', description: 1 }] }),
      node('a', 'Steps', { items: [{ title: 'x', status: 'warning' }] }),
      node('a', 'Metric', { label: 'x', value: '' }),
      node('a', 'Metric', { label: 'x', value: Number.NaN }),
      node('a', 'Metric', { label: 'x', value: 1, unit: 'u'.repeat(25) }),
      node('a', 'Metric', { label: 'x', value: 1, deltaTone: 'up' }),
      node('a', 'Metric', { label: 'x', value: 1, description: 5 }),
      node('a', 'Metric', { label: 'x', value: 1, icon: 'BAD' }),
      node('a', 'Progress', { label: 'x', value: -1 }),
      node('a', 'Progress', { label: 'x', value: 1, max: 0 }),
      node('a', 'Progress', { label: 'x', value: 1, max: 'x' }),
      node('a', 'Progress', { label: 'x', value: 1, tone: 'bad' }),
      node('a', 'Progress', { label: 'x', value: 1, showValue: 'yes' }),
      node('a', 'Progress', { label: 'x', value: 1, unit: 5 }),
      node('a', 'Table', { columns: [], rows: [] }),
      node('a', 'Table', { columns: Array.from({ length: 51 }, (_, i) => ({ key: `k${i}`, label: 'L' })), rows: [] }),
      node('a', 'Table', { columns: 'x', rows: [] }),
      node('a', 'Table', { columns: [null], rows: [] }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A', extra: 1 }], rows: [] }),
      node('a', 'Table', { columns: [{ key: '', label: 'A' }], rows: [] }),
      node('a', 'Table', { columns: [{ key: 'a', label: '' }], rows: [] }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A', align: 'justify' }], rows: [] }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A' }, { key: 'a', label: 'B' }], rows: [] }),
      node('a', 'Table', { columns: [{ key: '__proto__', label: 'A' }], rows: [] }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A' }], rows: Array.from({ length: 501 }, () => ({ a: 'x' })) }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A' }], rows: 'x' }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A' }], rows: [null] }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A' }], rows: [{ b: 1 }] }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A' }], rows: [{ a: 'x'.repeat(501) }] }),
      node('a', 'Table', { columns: [{ key: 'a', label: 'A' }], rows: [{ a: [1] }] }),
      node('a', 'Chart', { spec: { schemaVersion: 1, kind: 'pie', data: [] } }),
      node('a', 'Svg', { content: '<div></div>' }),
      node('a', 'Svg', { content: '<svg></svg>', title: 'x'.repeat(161) }),
      node('a', 'Svg', { content: '<svg></svg>', height: 39 }),
      node('a', 'Svg', { content: '<svg></svg>', height: 1601 }),
      node('a', 'Svg', { content: `<svg>${'中'.repeat(200_000)}</svg>` }),
      node('a', 'Svg', { content: 5 }),
    ]
    for (const [index, badNode] of bad.entries()) {
      const res = comp(page([badNode]))
      expect(res.ok, `bad node ${index}: ${JSON.stringify(badNode).slice(0, 140)}`).toBe(false)
    }
  })

  test('table dangerous row key is rejected', () => {
    const spec = page([
      node('t', 'Table', {
        columns: [{ key: 'a', label: 'A' }],
        rows: [JSON.parse('{"__proto__": 1, "a": "x"}')],
      }),
    ])
    const res = comp(JSON.stringify(spec))
    expect(res.ok).toBe(false)
    const nonFinite = '{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"id":"t","type":"Table","columns":[{"key":"a","label":"A"}],"rows":[{"a":1e999}]}]}}'
    expect(parseCompositionSpec(nonFinite).ok).toBe(false)
  })

  test('validates page title/subtitle and svg boundary sizes', () => {
    expect(
      comp(
        page([node('svg', 'Svg', { content: '<svg></svg>', height: 40 })]),
      ).ok,
    ).toBe(true)
    expect(
      comp(
        page([node('svg', 'Svg', { content: '<svg></svg>', height: 1600 })]),
      ).ok,
    ).toBe(true)
    const longSvg = `<svg>${'a'.repeat(MAX_SVG_BYTES - 5)}</svg>`
    expect(comp(page([node('svg', 'Svg', { content: longSvg })])).error).toContain('exceeds')
    expect(comp(page([], { title: 'a'.repeat(161) })).ok).toBe(false)
    expect(comp(page([], { subtitle: 'a'.repeat(281) })).ok).toBe(false)
  })
})

describe('parseCompositionSpec v2 pool layout variants and theme', () => {
  const refA = '0190f0e0-0000-7000-8000-000000000001'
  const refB = '0190f0e0-0000-7000-8000-000000000002'
  const refC = '0190f0e0-0000-7000-8000-000000000003'
  const refD = '0190f0e0-0000-7000-8000-000000000004'
  const refE = '0190f0e0-0000-7000-8000-000000000005'
  const refF = '0190f0e0-0000-7000-8000-000000000006'
  const refG = '0190f0e0-0000-7000-8000-000000000007'

  function baseV2(overrides: Record<string, unknown> = {}) {
    return {
      schemaVersion: 2,
      components: {
        [refA]: { name: '标题', type: 'Heading', props: { text: 'Hello', level: 1 } },
        [refB]: { name: '文本', type: 'Text', props: { text: 'Body' } },
        [refC]: { name: '助手', type: 'Chat', props: { title: '问答' } },
      },
      layout: {
        id: 'layout-page',
        type: 'Page',
        title: '页面',
        children: [
          { ref: refA },
          { id: 'sec', type: 'Section', children: [{ ref: refB }] },
          { id: 'stack', type: 'Stack', direction: 'horizontal', children: [] },
          { id: 'grid', type: 'Grid', columns: 2, children: [] },
        ],
      },
      tray: [refC],
      ...overrides,
    }
  }

  test('accepts valid v2 pool, nested containers, tray, theme and variants', () => {
    const variant = {
      theme: { mode: 'dark', spacing: 'compact', font: 'serif', width: 'narrow', radius: 'square', accent: '#aabbcc' },
      layout: {
        id: 'variant-page',
        type: 'Page',
        children: [{ ref: refA }, { ref: refB }],
      },
      tray: [refC],
    }
    const spec = baseV2({
      theme: { mode: 'light', spacing: 'relaxed', font: 'sans', width: 'wide', radius: 'round', accent: '#112233' },
      variants: { 暗色: variant, light: { ...variant, layout: { id: 'vp2', type: 'Page', children: [{ ref: refA }, { ref: refB }] } } },
    })
    const res = parseCompositionSpec(JSON.stringify(spec))
    expect(res.ok).toBe(true)
    if (res.ok) {
      expect(res.value.schemaVersion).toBe(2)
      expect(res.value.root.type).toBe('Page')
      expect(res.value.theme?.accent).toBe('#112233')
      expect(res.value.variants?.size).toBe(2)
      expect(res.value.variants?.get('暗色')?.theme?.mode).toBe('dark')
    }
    // Variant with unplaced refC fails because pool includes refC but variant layout/tray doesn't place it.
    const unplacedVariant = baseV2({
      variants: {
        broken: {
          layout: { id: 'vp', type: 'Page', children: [{ ref: refA }, { ref: refB }] },
          tray: [],
        },
      },
    })
    expect(parseCompositionSpec(JSON.stringify(unplacedVariant)).ok).toBe(false)
  })

  test('rejects invalid v2 structures', () => {
    const cases: Array<Record<string, unknown>> = [
      baseV2({ components: null }),
      baseV2({ components: [] }),
      baseV2({ extra: true }),
      baseV2({
        layout: { id: 'p', type: 'Page', children: [{ ref: 'not-a-uuid' }] },
      }),
      baseV2({
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }, { ref: refA }] },
      }),
      baseV2({
        layout: { id: 'p', type: 'Page', children: [{ ref: '0190f0e0-0000-7000-8000-000000000099' }] },
      }),
      baseV2({
        layout: { id: 'p', type: 'Page', children: [{ ref: refA, extra: 1 }] },
      }),
      baseV2({
        components: { [refA]: null },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      baseV2({
        components: { [refA]: { name: 'x', type: 'Heading', props: { text: 'x' }, extra: 1 } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      baseV2({
        components: { [refA]: { name: '', type: 'Heading', props: { text: 'x' } } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      baseV2({
        components: { [refA]: { name: 'x', type: 'Heading', props: null } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      baseV2({
        components: { [refA]: { name: 'x', type: 'Heading', props: { id: 'bad', text: 'x' } } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      baseV2({
        components: { [refA]: { name: 'x', type: 'Heading', props: { type: 'Text', text: 'x' } } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      baseV2({
        components: { [refA]: { name: 'x', type: 'Heading', props: { children: [], text: 'x' } } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      baseV2({
        layout: { id: 'p', type: 'Section', children: [] },
        components: {},
        tray: [],
      }),
      baseV2({
        layout: { id: 'p', type: 'Divider' },
        components: {},
        tray: [],
      }),
      baseV2({
        layout: { id: 'p', type: 'Page', children: 'x' },
        components: {},
        tray: [],
      }),
      baseV2({
        layout: { id: 'p', type: 'Page' },
        components: {},
        tray: [],
      }),
      baseV2({ tray: 'x' }),
      baseV2({ tray: ['bad-id'] }),
      // unplaced pool component
      baseV2({
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      // layout depth > 8
      baseV2({
        components: {},
        tray: [],
        layout: (() => {
          let current: Record<string, unknown> = { id: 'leaf', type: 'Divider' }
          // Wait: leaf must be a container to nest; use ref to a divider component instead
          current = { ref: refA }
          for (let i = 0; i < 9; i += 1) {
            current = { id: `n${i}`, type: 'Section', children: [current] }
          }
          return { id: 'root-page', type: 'Page', children: [current] }
        })(),
      }),
      // component props invalid content
      baseV2({
        components: { [refA]: { name: 'x', type: 'Heading', props: { text: '' } } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
      // component name too long
      baseV2({
        components: { [refA]: { name: 'n'.repeat(161), type: 'Heading', props: { text: 'x' } } },
        layout: { id: 'p', type: 'Page', children: [{ ref: refA }] },
        tray: [],
      }),
    ]
    for (const item of cases) {
      expect(parseCompositionSpec(JSON.stringify(item)).ok).toBe(false)
    }
  })

  test('rejects invalid theme and variants', () => {
    const themeCases: Array<Record<string, unknown>> = [
      { accent: 'red' },
      { accent: '#12345' },
      { mode: 'sepia' },
      { spacing: 'huge' },
      { font: 'mono' },
      { width: 'full' },
      { radius: 'pill' },
      { unknown: 'x' },
      { mode: 1 },
    ]
    for (const theme of themeCases) {
      const spec = baseV2({ theme })
      expect(parseCompositionSpec(JSON.stringify(spec)).ok).toBe(false)
    }
    expect(parseCompositionSpec(JSON.stringify(baseV2({ theme: 'x' }))).ok).toBe(false)

    const variantBase = {
      layout: { id: 'vp', type: 'Page', children: [{ ref: refA }, { ref: refB }] },
      tray: [],
    }
    expect(parseCompositionSpec(JSON.stringify(baseV2({ variants: 'x' }))).ok).toBe(false)
    expect(
      parseCompositionSpec(
        JSON.stringify(
          baseV2({
            variants: Object.fromEntries(
              Array.from({ length: 7 }, (_, i) => [`v${i}`, variantBase]),
            ),
          }),
        ),
      ).ok,
    ).toBe(false)
    expect(
      parseCompositionSpec(
        JSON.stringify(baseV2({ variants: { '   ': variantBase } })),
      ).ok,
    ).toBe(false)
    expect(
      parseCompositionSpec(
        JSON.stringify(baseV2({ variants: { ['n'.repeat(97)]: variantBase } })),
      ).ok,
    ).toBe(false)
    expect(
      parseCompositionSpec(
        JSON.stringify(
          baseV2({
            variants: {
              ok: { ...variantBase, extra: 1 },
            },
          }),
        ),
      ).ok,
    ).toBe(false)
    expect(
      parseCompositionSpec(
        JSON.stringify(
          baseV2({
            variants: { ok: { layout: 'x', tray: [] } },
          }),
        ),
      ).ok,
    ).toBe(false)
    expect(
      parseCompositionSpec(
        JSON.stringify(baseV2({ variants: { ok: variantBase } })).replace(
          '"schemaVersion":2',
          '"__proto__":{"x":1},"schemaVersion":2',
        ),
      ).ok,
    ).toBe(false)
  })

  test('allows components pool to contain a single container ref in props and validates tray components', () => {
    const spec = baseV2({
      components: {
        ...baseV2().components,
        [refD]: { name: '指标', type: 'Metric', props: { label: 'M', value: 3 } },
      },
      layout: {
        id: 'p',
        type: 'Page',
        children: [{ ref: refA }, { ref: refB }, { ref: refD }],
      },
    })
    expect(parseCompositionSpec(JSON.stringify(spec)).ok).toBe(true)
    const unmatchedVariant = baseV2({
      variants: {
        v: {
          layout: { id: 'vp', type: 'Page', children: [{ ref: refA }, { ref: refB }, { ref: refD }] },
          tray: [],
        },
      },
    })
    expect(parseCompositionSpec(JSON.stringify(unmatchedVariant)).ok).toBe(false)
  })
})
