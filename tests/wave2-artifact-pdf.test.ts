import { describe, expect, test } from 'bun:test'
import {
  collectChatNodeIds,
  renderCompositionToPrintHtml,
} from '@/features/artifact/composition-pdf'
import type { CompositionNode, CompositionSpec, ChartSpec } from '@/features/artifact/spec'

function spec(root: CompositionNode, extra: Partial<CompositionSpec> = {}): CompositionSpec {
  return { schemaVersion: 1, root: root as never, ...extra }
}

function page(children: CompositionNode[]): CompositionSpec {
  return spec({ id: 'page', type: 'Page', children })
}

describe('composition-pdf node rendering', () => {
  test('renders pages, sections, grids, stacks, divider, headings, text and markdown', async () => {
    const root: CompositionNode[] = [
      {
        id: 'sec',
        type: 'Section',
        title: '章节',
        description: '描述',
        children: [
          { id: 'sec-empty', type: 'Section', children: [] },
        ],
      },
      { id: 'grid', type: 'Grid', columns: 2, gap: 'sm', children: [{ id: 'd1', type: 'Divider', label: '分隔' }] },
      { id: 'grid2', type: 'Grid', columns: 4, children: [{ id: 'd2', type: 'Divider' }] },
      {
        id: 'stack',
        type: 'Stack',
        direction: 'horizontal',
        gap: 'lg',
        align: 'center',
        children: [{ id: 'h1', type: 'Heading', text: 'H1', level: 1 }],
      },
      {
        id: 'stack2',
        type: 'Stack',
        children: [
          { id: 'h2', type: 'Heading', text: 'H2' },
          { id: 'h3', type: 'Heading', text: 'H3', level: 3 },
          { id: 'h4', type: 'Heading', text: 'H4', level: 4 },
          { id: 't1', type: 'Text', text: '文本一', tone: 'danger', size: 'sm' },
          { id: 't2', type: 'Text', text: '文本二' },
          { id: 'md', type: 'Markdown', content: '# 标题\n\n**粗体** 与列表\n\n- a\n- b' },
        ],
      },
    ]
    const html = await renderCompositionToPrintHtml(page(root), { renderChart: () => null })
    expect(html).toContain('mc-section-title')
    expect(html).toContain('mc-section-desc')
    expect(html).toContain('mc-grid-2 mc-gap-sm')
    expect(html).toContain('mc-stack-row mc-align-center mc-gap-lg')
    expect(html).toContain('mc-divider-labeled')
    expect(html).toContain('<hr class="mc-divider" />')
    expect(html).toContain('mc-h1')
    expect(html).toContain('mc-h4')
    expect(html).toContain('mc-tone-danger mc-size-sm')
    expect(html).toContain('mc-size-base')
    expect(html).toContain('<strong>粗体</strong>')

    const subtitleOnly = await renderCompositionToPrintHtml(
      spec({ id: 'p', type: 'Page', subtitle: '仅副标题', children: [] }),
    )
    const bodyOf = (html: string) => html.slice(html.indexOf('</style>'))
    expect(bodyOf(subtitleOnly)).toContain('mc-page-subtitle')
    expect(bodyOf(subtitleOnly)).not.toContain('mc-page-title')
    const titleOnly = await renderCompositionToPrintHtml(
      spec({ id: 'p', type: 'Page', title: '仅标题', children: [] }),
    )
    expect(bodyOf(titleOnly)).toContain('mc-page-title')
    expect(bodyOf(titleOnly)).not.toContain('mc-page-subtitle')
    const bare = await renderCompositionToPrintHtml(spec({ id: 'p', type: 'Page', children: [] }))
    expect(bare).toContain('组合页面')
    expect(bodyOf(bare)).not.toContain('mc-page-header')
  })

  test('renders callouts, quotes, code, icons, badges, lists, timeline, steps, metrics and progress variants', async () => {
    const root: CompositionNode[] = [
      { id: 'c1', type: 'Callout', text: 'warning text', tone: 'warning' },
      { id: 'c2', type: 'Callout', text: 'danger', tone: 'danger', title: '危险' },
      { id: 'c3', type: 'Callout', text: 'success', tone: 'success' },
      { id: 'c4', type: 'Callout', text: 'info', tone: 'info', icon: 'star' },
      { id: 'c5', type: 'Callout', text: 'neutral', tone: 'neutral' },
      { id: 'q1', type: 'Quote', text: '引用', author: '作者' },
      { id: 'q2', type: 'Quote', text: '无作者' },
      {
        id: 'code1',
        type: 'Code',
        title: '示例',
        language: 'ts',
        code: 'export const a = 1\n// 注释\n\nconst s = "hi"',
      },
      { id: 'code2', type: 'Code', code: 'plain text' },
      { id: 'code3', type: 'Code', code: '' },
      { id: 'i1', type: 'Icon', name: 'wallet', label: '钱包', size: 'sm' },
      { id: 'i2', type: 'Icon', name: 'star', size: 'lg' },
      { id: 'i3', type: 'Icon', name: 'clock' },
      { id: 'b1', type: 'Badge', text: '徽章', icon: 'star', tone: 'success' },
      { id: 'b2', type: 'Badge', text: '无图标' },
      {
        id: 'l1',
        type: 'List',
        ordered: true,
        items: ['一', { text: '二', icon: 'star', detail: '详情' }, { text: '三' }],
      },
      { id: 'l2', type: 'List', items: ['甲', { text: '乙' }] },
      {
        id: 'tl',
        type: 'Timeline',
        items: [
          { time: '1', title: 'done', status: 'done', description: '说明', icon: 'clock' },
          { time: '2', title: 'current', status: 'current' },
          { time: '3', title: 'warning', status: 'warning' },
          { time: '4', title: 'danger', status: 'danger' },
          { time: '5', title: 'upcoming' },
        ],
      },
      {
        id: 'st',
        type: 'Steps',
        items: [
          { title: 'done', status: 'done', description: 'd' },
          { title: 'current', status: 'current' },
          { title: 'upcoming' },
        ],
      },
      {
        id: 'm1',
        type: 'Metric',
        label: '数值',
        value: 12345,
        icon: 'trend-up',
        unit: '元',
        delta: '+5%',
        deltaTone: 'positive',
        description: '说明',
      },
      { id: 'm2', type: 'Metric', label: '字符串', value: '42', delta: '-1', deltaTone: 'negative' },
      { id: 'm3', type: 'Metric', label: '无变化', value: 0 },
      { id: 'p1', type: 'Progress', label: '进度', value: 30, max: 60, unit: '个', tone: 'success' },
      { id: 'p2', type: 'Progress', label: '隐藏', value: 150, showValue: false, tone: 'default' },
      { id: 'p3', type: 'Progress', label: '默认', value: -5 },
      {
        id: 'tbl',
        type: 'Table',
        caption: '表格标题',
        columns: [
          { key: 'a', label: '左', align: 'left' },
          { key: 'b', label: '中', align: 'center' },
          { key: 'c', label: '右', align: 'right' },
          { key: 'd', label: '空' },
        ],
        rows: [
          { a: '文本', b: 1234, c: true, d: null } as never,
          { a: 'missing', b: 0, c: false } as never,
        ],
      },
      {
        id: 'tbl2',
        type: 'Table',
        columns: [{ key: 'a', label: 'A' }],
        rows: [{ a: 'x' }],
      },
    ]
    const html = await renderCompositionToPrintHtml(page(root), { renderChart: () => null })
    expect(html).toContain('mc-callout-warning')
    expect(html).toContain('mc-callout-danger')
    expect(html).toContain('mc-callout-success')
    expect(html).toContain('mc-callout-info')
    expect(html).toContain('mc-callout-neutral')
    expect(html).toContain('mc-quote')
    expect(html).toContain('— 作者')
    expect(html).toContain('mc-code-head')
    expect(html).toContain('tok-keyword')
    expect(html).toContain('tok-comment')
    expect(html).toContain('tok-string')
    expect(html).toContain('mc-muted-note') // no caption? actually code3 empty row uses space
    expect(html).toContain('mc-inline-icon')
    expect(html).toContain('mc-badge-success')
    expect(html).toContain('mc-badge-neutral')
    expect(html).toContain('mc-list-ordered')
    expect(html).toContain('mc-list-rich')
    expect(html).toContain('mc-list-detail')
    expect(html).toContain('mc-list-bullet')
    expect(html).toContain('mc-dot-done')
    expect(html).toContain('mc-dot-current')
    expect(html).toContain('mc-dot-warning')
    expect(html).toContain('mc-dot-danger')
    expect(html).toContain('mc-dot-upcoming')
    expect(html).toContain('mc-step-done')
    expect(html).toContain('mc-step-current')
    expect(html).toContain('mc-step-upcoming')
    expect(html).toContain('12,345')
    expect(html).toContain('mc-delta-positive')
    expect(html).toContain('mc-delta-negative')
    expect(html).toContain('mc-delta-neutral')
    expect(html).toContain('mc-progress-fill mc-fill-success')
    expect(html).toContain('mc-progress-fill mc-fill-default')
    expect(html).toContain('mc-progress-fill mc-fill-accent')
    expect(html).not.toContain('mc-progress-val">150')
    expect(html).toContain('<caption>表格标题</caption>')
    expect(html).toContain('align-center')
    expect(html).toContain('align-right')
    expect(html).toContain('>—</td>')
    expect(html).toContain('>是</td>')
    expect(html).toContain('>否</td>')
    expect(html).toContain('1,234')
  })

  test('renders charts with PNG and static fallbacks for every chart kind', async () => {
    const charts: ChartSpec[] = [
      {
        schemaVersion: 1,
        kind: 'line',
        title: '折线',
        subtitle: '副标题',
        unit: '元',
        categories: ['A', 'B'],
        series: [{ name: 'S', values: [1, null] }],
      },
      {
        schemaVersion: 1,
        kind: 'area',
        categories: ['A'],
        series: [{ name: 'S', values: [2] }],
      },
      { schemaVersion: 1, kind: 'bar', categories: ['A'], series: [{ name: 'S', values: [3] }] },
      { schemaVersion: 1, kind: 'stackedBar', categories: ['A'], series: [{ name: 'S', values: [4] }] },
      {
        schemaVersion: 1,
        kind: 'donut',
        title: '环图',
        unit: '个',
        data: [
          { name: 'A', value: 1 },
          { name: 'B', value: 3 },
        ],
      },
      {
        schemaVersion: 1,
        kind: 'pie',
        data: [
          { name: 'X', value: 0 },
          { name: 'Y', value: 0 },
        ],
      },
      {
        schemaVersion: 1,
        kind: 'radar',
        indicators: [
          { name: 'A', max: 10 },
          { name: 'B', max: 20 },
          { name: 'C', max: 30 },
        ],
        series: [{ name: 'S', values: [1, 2, 3] }],
      },
      {
        schemaVersion: 1,
        kind: 'scatter',
        title: '散点',
        series: [{ name: 'S', points: [[1, 2]] }],
      },
      {
        schemaVersion: 1,
        kind: 'heatmap',
        title: '热力',
        xCategories: ['x'],
        yCategories: ['y'],
        values: [[0, 0, 5]],
      },
    ]
    const nodes = charts.map((c, i) => ({ id: `c${i}`, type: 'Chart', spec: c }) as CompositionNode)
    const fallback = await renderCompositionToPrintHtml(page(nodes), { renderChart: () => null })
    expect(fallback).toContain('折线')
    expect(fallback).toContain('副标题')
    expect(fallback).toContain('mc-table')
    expect(fallback).toContain('图表数据（scatter）')
    expect(fallback).toContain('图表数据（heatmap）')
    expect(fallback).toContain('25.0%')
    expect(fallback).toContain('75.0%')
    expect(fallback).toContain('>—</td>')
    expect(fallback).toContain('(元)')

    // Non-finite pie values are ignored in totals.
    const nanChart: ChartSpec = {
      schemaVersion: 1,
      kind: 'pie',
      data: [
        { name: 'NaN', value: Number.NaN },
        { name: 'Inf', value: Number.POSITIVE_INFINITY },
      ],
    }
    const nanHtml = await renderCompositionToPrintHtml(page([{ id: 'n', type: 'Chart', spec: nanChart }]), {
      renderChart: () => null,
    })
    expect(nanHtml).toContain('NaN')

    const png = 'data:image/png;base64,AAAA'
    const withPng = await renderCompositionToPrintHtml(
      page([
        { id: 'c', type: 'Chart', spec: charts[0] },
        { id: 'c2', type: 'Chart', spec: { ...charts[2], title: undefined } },
      ]),
      { renderChart: () => png },
    )
    expect(withPng).toContain('mc-chart-img')
    expect(withPng).toContain(`src="${png}"`)
    expect(withPng).toContain('alt="数据图表"')

    // Async renderer result
    const asyncPng = await renderCompositionToPrintHtml(page([{ id: 'c', type: 'Chart', spec: charts[0] }]), {
      renderChart: async () => png,
    })
    expect(asyncPng).toContain(png)
  })

  test('renders sanitized SVG and HTML blocks, including fallbacks', async () => {
    const svg = '<svg viewBox="0 0 20 10"><script>alert(1)</script><rect width="20" height="10" fill="red"/></svg>'
    const html = await renderCompositionToPrintHtml(
      page([
        { id: 's1', type: 'Svg', content: svg, title: '矢量图' },
        { id: 's2', type: 'Svg', content: svg },
        { id: 's3', type: 'Svg', content: '<div>not svg</div>', title: '坏图' },
        { id: 's4', type: 'Svg', content: '<div>no title</div>' },
        {
          id: 'h1',
          type: 'Html',
          content: '<!doctype html><html><head><style>.x{color:red}</style></head><body><p>safe story</p><script>x()</script></body></html>',
        },
        { id: 'h2', type: 'Html', content: '<div>fragment</div>' },
      ]),
    )
    expect(html).toContain('mc-svg-box')
    expect(html).toContain('<svg')
    expect(html).not.toContain('<script')
    expect(html).toContain('red')
    expect(html).toContain('mc-svg-title')
    expect(html).toContain('SVG 图形（坏图）')
    expect(html).toContain('SVG 图形（插图）')
    expect(html).toContain('safe story')
    expect(html).toContain('fragment')
    expect(html).toContain('mc-html-block')

    // atob failure while decoding sanitized SVG -> fallback note
    const originalAtob = globalThis.atob
    globalThis.atob = () => {
      throw new Error('decode failed')
    }
    try {
      const failed = await renderCompositionToPrintHtml(
        page([{ id: 's', type: 'Svg', content: svg, title: '解码失败' }]),
      )
      expect(failed).toContain('SVG 图形（解码失败）')
    } finally {
      globalThis.atob = originalAtob
    }

    // DOMParser failure -> sanitizeArtifact safe=false for Html node -> escaped pre fallback
    const originalParser = globalThis.DOMParser
    class BrokenParser {
      parseFromString(): never {
        throw new Error('parse failed')
      }
    }
    // @ts-expect-error temporary stub
    globalThis.DOMParser = BrokenParser
    try {
      const failed = await renderCompositionToPrintHtml(
        page([{ id: 'h', type: 'Html', content: '<b>raw & html</b>' }]),
      )
      expect(failed).toContain('mc-code-pre')
      expect(failed).toContain('&lt;b&gt;raw &amp; html&lt;/b&gt;')
    } finally {
      globalThis.DOMParser = originalParser
    }
  })

  test('renders chat histories, chat snapshots and collects nested chat ids', async () => {
    const root: CompositionNode[] = [
      { id: 'sec', type: 'Section', children: [{ id: 'chat1', type: 'Chat', title: '未记录' }] } as CompositionNode,
      { id: 'chat2', type: 'Chat', title: '有记录' },
      {
        id: 'snap',
        type: 'ChatSnapshot',
        messages: [
          { role: 'user', text: '问' },
          { role: 'assistant', text: '答' },
        ],
      },
    ]
    expect(collectChatNodeIds(root[0])).toEqual(['chat1'])
    expect(collectChatNodeIds(root[1])).toEqual(['chat2'])
    expect(collectChatNodeIds(root[2])).toEqual([])

    const html = await renderCompositionToPrintHtml(page(root), {
      chatHistories: {
        chat2: [
          { question: '问题一', answer: '回答一' },
          { question: '问题二', answer: '回答二' },
        ],
      },
    })
    expect(html).toContain('暂无对话记录')
    expect(html).toContain('有记录')
    expect(html).toContain('问题一')
    expect(html).toContain('回答二')
    expect(html).toContain('对话摘录')
    expect(html).toContain('<strong>用户</strong>')
    expect(html).toContain('<strong>助手</strong>')
  })

  test('renders sources footer combinations and theme CSS branches', async () => {
    const sources: Array<Record<string, unknown>> = [
      {
        bindingId: 'b1',
        localLabel: 'A1',
        labelGroup: 'autoBatch',
        position: 0,
        anchor: null,
        verificationStatus: 'verified',
        snapshot: { title: '有域名', domain: 'example.com', safeUrl: 'https://example.com/x' },
      },
      {
        bindingId: 'b2',
        localLabel: 'A2',
        labelGroup: 'autoBatch',
        position: 1,
        anchor: null,
        verificationStatus: 'assetMissing',
        snapshot: { title: '缺失附件', domain: null, safeUrl: null },
      },
      {
        bindingId: 'b3',
        localLabel: 'A3',
        labelGroup: 'autoBatch',
        position: 2,
        anchor: null,
        verificationStatus: 'unverified',
        snapshot: { title: '待核实', domain: 'x.test', safeUrl: null },
      },
      {
        bindingId: 'b4',
        localLabel: 'A4',
        labelGroup: 'autoBatch',
        position: 3,
        anchor: null,
        verificationStatus: 'verified',
        snapshot: { title: '纯标题', domain: null, safeUrl: null },
      },
    ]
    const html = await renderCompositionToPrintHtml(
      page([{ id: 't', type: 'Text', text: '正文' }]),
      { sources: sources as never, title: '标题 <x>' },
    )
    expect(html).toContain('参考来源')
    expect(html).toContain('example.com')
    expect(html).toContain('https://example.com/x')
    expect(html).toContain('附件缺失')
    expect(html).toContain('待核实')
    expect(html).toContain('纯标题')
    expect(html).toContain('标题 &lt;x&gt;')

    const noSources = await renderCompositionToPrintHtml(page([]), { sources: [] })
    expect(noSources).not.toContain('参考来源')

    const fullTheme = await renderCompositionToPrintHtml(
      spec({ id: 'p', type: 'Page', children: [] }, {
        theme: { mode: 'dark', accent: '#aAbBcC', font: 'serif', spacing: 'compact', radius: 'square', width: 'narrow' },
      }),
    )
    expect(fullTheme).toContain('Songti SC')
    expect(fullTheme).toContain('max-width: 600px')
    expect(fullTheme).toContain('border-radius: 0px')
    expect(fullTheme).toContain('gap: 14px')
    expect(fullTheme).toContain('border-top: 3px solid var(--color-accent)')
    expect(fullTheme).toContain('--color-accent: #aAbBcC')

    const invalidAccent = await renderCompositionToPrintHtml(
      spec({ id: 'p', type: 'Page', children: [] }, { theme: { accent: 'blue' } }),
    )
    expect(invalidAccent).not.toContain('--color-accent: blue')
    expect(invalidAccent).toContain('max-width: 740px')
    expect(invalidAccent).toContain('PingFang SC')
    expect(invalidAccent).toContain('border-radius: 8px')
    expect(invalidAccent).toContain('gap: 22px')

    // Simulate missing getComputedStyle to hit fallback token branch
    const originalGCS = globalThis.getComputedStyle
    // @ts-expect-error temporary removal
    globalThis.getComputedStyle = undefined
    try {
      const noStyle = await renderCompositionToPrintHtml(page([]))
      expect(noStyle).toContain('--color-surface: Canvas;')
    } finally {
      globalThis.getComputedStyle = originalGCS
    }
  })

  test('default chart renderer returns markdown without throwing', async () => {
    const html = await renderCompositionToPrintHtml(
      page([
        {
          id: 'c',
          type: 'Chart',
          spec: { schemaVersion: 1, kind: 'bar', categories: ['A'], series: [{ name: 'S', values: [1] }] },
        },
      ]),
    )
    expect(html).toContain('mc-chart')
    expect(html).toContain('A')
  })
})
