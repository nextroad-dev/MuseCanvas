import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  collectChatNodeIds,
  renderCompositionToPrintHtml,
} from '../src/features/artifact/composition-pdf'
import {
  defaultExportModeForType,
  defaultExtForMode,
  suggestedExportFileName,
} from '../src/features/artifact/export-dialog'
import type { CompositionSpec } from '../src/features/artifact/spec'

describe('artifact export mode and extension mapping', () => {
  it('defaults composition to pdf and never exposes JSON for composition', () => {
    expect(defaultExportModeForType('composition')).toBe('pdf')
    expect(defaultExtForMode('composition', 'pdf')).toBe('pdf')
    expect(defaultExtForMode('composition', 'raw')).toBe('json')
    expect(
      suggestedExportFileName(
        { title: '季度复盘', versionNumber: 3, type: 'composition', language: null },
        'pdf',
      ),
    ).toBe('季度复盘-v3.pdf')
  })

  it('keeps expected defaults for html, svg, markdown, code, and chart', () => {
    expect(defaultExportModeForType('html')).toBe('safeStatic')
    expect(defaultExportModeForType('svg')).toBe('safeStatic')
    expect(defaultExportModeForType('markdown')).toBe('raw')
    expect(defaultExportModeForType('code')).toBe('raw')
    expect(defaultExportModeForType('chart')).toBe('raw')

    expect(defaultExtForMode('svg', 'png')).toBe('png')
    expect(defaultExtForMode('chart', 'png')).toBe('png')
    expect(defaultExtForMode('chart', 'raw')).toBe('json')
    expect(defaultExtForMode('markdown', 'raw')).toBe('md')
    expect(defaultExtForMode('code', 'raw', 'rust')).toBe('rs')
  })

  it('only renders PDF mode for composition inside ExportDialog', () => {
    const dialogSrc = readFileSync(
      join(process.cwd(), 'src', 'features', 'artifact', 'export-dialog.tsx'),
      'utf8',
    )
    expect(dialogSrc).toContain('PDF 文档 (.pdf)')
    expect(dialogSrc).toContain('isComposition ? (')
    expect(dialogSrc).not.toContain("activeArtifact.type === 'chart' || activeArtifact.type === 'composition'")
  })
})

describe('composition PDF print HTML renderer', () => {
  const sampleSpec: CompositionSpec = {
    schemaVersion: 2,
    theme: { accent: '#2b6cb0', font: 'serif', spacing: 'compact', radius: 'square' },
    root: {
      id: 'page-1',
      type: 'Page',
      title: 'Q4 经营复盘报告',
      subtitle: '离线 PDF 导出样例',
      children: [
        {
          id: 'metrics-grid',
          type: 'Grid',
          columns: 2,
          children: [
            {
              id: 'm1',
              type: 'Metric',
              label: '总营收',
              value: 1280,
              unit: '万元',
              delta: '+18%',
              deltaTone: 'positive',
            },
            {
              id: 'p1',
              type: 'Progress',
              label: '年度目标进度',
              value: 86,
              max: 100,
              unit: '%',
            },
          ],
        },
        {
          id: 'md-1',
          type: 'Markdown',
          content: '核心结论：**增长稳健**，毛利率提升。',
        },
        {
          id: 'chart-1',
          type: 'Chart',
          spec: {
            schemaVersion: 1,
            kind: 'bar',
            title: '分季营收',
            categories: ['Q1', 'Q2'],
            series: [{ name: '收入', values: [300, 420] }],
          },
        },
        {
          id: 'table-1',
          type: 'Table',
          caption: '区域明细',
          columns: [
            { key: 'region', label: '区域' },
            { key: 'val', label: '金额', align: 'right' },
          ],
          rows: [{ region: '华东', val: 680 }],
        },
        {
          id: 'chat-1',
          type: 'Chat',
          title: '组件问答',
        },
        {
          id: 'code-1',
          type: 'Code',
          title: '计算公式',
          language: 'ts',
          code: 'export const margin = 0.42',
        },
      ],
    },
  }

  it('collects Chat node IDs recursively', () => {
    expect(collectChatNodeIds(sampleSpec.root)).toEqual(['chat-1'])
  })

  it('renders a self-contained zero-script A4 HTML document with charts, tables, theme, and chat snapshot', async () => {
    const fakePng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
    const html = await renderCompositionToPrintHtml(sampleSpec, {
      title: 'Q4 经营复盘报告',
      versionNumber: 2,
      chatHistories: {
        'chat-1': [{ question: '增长驱动力是什么？', answer: '主要来自华东区复购。' }],
      },
      renderChart: () => fakePng,
    })

    expect(html.startsWith('<!doctype html>')).toBe(true)
    expect(html).toContain('@page')
    expect(html).toContain('size: A4 portrait')
    expect(html).toContain('Q4 经营复盘报告')
    expect(html).toContain('1,280')
    expect(html).toContain('增长稳健')
    expect(html).toContain(fakePng)
    expect(html).toContain('华东')
    expect(html).toContain('增长驱动力是什么？')
    expect(html).toContain('主要来自华东区复购。')
    expect(html).toContain('#2b6cb0')
    expect(html).not.toMatch(/<script\b/i)
  })

  it('falls back to a static data table when chart canvas rendering returns null', async () => {
    const html = await renderCompositionToPrintHtml(sampleSpec, {
      renderChart: () => null,
    })
    expect(html).toContain('分季营收')
    expect(html).toContain('Q1')
    expect(html).toContain('420')
  })
})
