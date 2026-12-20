/**
 * Self-contained offline print HTML builder for `composition` Artifact PDF exports.
 *
 * Security & fidelity invariants:
 * - Zero scripts, zero external network requests, zero interactive form inputs.
 * - Pre-renders every `Chart` node via local ECharts `CanvasRenderer` into a 2x PNG data URL
 *   (falling back cleanly to a static data table if canvas rendering is unavailable).
 * - Sanitizes embedded `Svg` and `Html` nodes before inlining; Rust backend also enforces
 *   `safe_static::sanitize_print_html` + zero-script CSP before offscreen printing.
 * - Reuses `MarkdownView`, `tokenizeCodeLine`, and `resolveArtifactIcon` so PDF typography
 *   and structure match the live canvas preview.
 */
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import type { SourceBindingView } from '@/lib/contract'
import { MarkdownView } from '@/features/chat/markdown'
import { tokenizeCodeLine } from './code-highlight'
import { resolveArtifactIcon } from './icon-map'
import { escapeArtifactText, sanitizeArtifact } from './sanitize'
import type { ChartSpec, CompositionNode, CompositionSpec } from './spec'

export interface ComponentChatTurn {
  question: string
  answer: string
}

export interface CompositionPrintOptions {
  title?: string
  versionNumber?: number
  sources?: SourceBindingView[]
  chatHistories?: Record<string, ComponentChatTurn[]>
  renderChart?: (spec: ChartSpec) => Promise<string | null> | string | null
}

function decodeBase64Utf8(base64: string): string {
  const binary = atob(base64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i)
  }
  return new TextDecoder('utf-8').decode(bytes)
}

function extractSanitizedSvgMarkup(rawSvg: string): string | null {
  const sanitized = sanitizeArtifact(rawSvg, 'svg')
  if (!sanitized.safe) return null
  const match = /src="data:image\/svg\+xml;base64,([^"]+)"/.exec(sanitized.srcDoc)
  if (!match) return null
  try {
    return decodeBase64Utf8(match[1])
  } catch {
    return null
  }
}

function extractSanitizedHtmlBody(rawHtml: string): string {
  const sanitized = sanitizeArtifact(rawHtml, 'html')
  if (!sanitized.safe) {
    return `<pre class="mc-code-pre">${escapeArtifactText(rawHtml)}</pre>`
  }
  const bodyMatch = /<body[^>]*>([\s\S]*?)<\/body>/i.exec(sanitized.srcDoc)
  return bodyMatch ? bodyMatch[1] : sanitized.srcDoc
}

function renderIconSvg(name: string, sizePx: number, className = ''): string {
  const Icon = resolveArtifactIcon(name)
  const sizeClass = `mc-icon-${sizePx}`
  return renderToStaticMarkup(
    createElement(Icon, {
      className: className ? `mc-icon ${sizeClass} ${className}` : `mc-icon ${sizeClass}`,
      'aria-hidden': true,
    }),
  )
}

function renderMarkdownHtml(markdown: string): string {
  return renderToStaticMarkup(createElement(MarkdownView, { text: markdown }))
}

function renderChartFallbackTable(spec: ChartSpec): string {
  const unitSuffix = spec.unit ? ` (${escapeArtifactText(spec.unit)})` : ''
  if (spec.kind === 'line' || spec.kind === 'area' || spec.kind === 'bar' || spec.kind === 'stackedBar') {
    const head = ['<th>分类</th>', ...spec.series.map((s) => `<th class="num">${escapeArtifactText(s.name)}${unitSuffix}</th>`)].join('')
    const rows = spec.categories
      .map((cat, idx) => {
        const cells = spec.series
          .map((s) => {
            const v = s.values[idx]
            return `<td class="num">${typeof v === 'number' && Number.isFinite(v) ? escapeArtifactText(v.toLocaleString()) : '—'}</td>`
          })
          .join('')
        return `<tr><td>${escapeArtifactText(cat)}</td>${cells}</tr>`
      })
      .join('')
    return `<table class="mc-table"><thead><tr>${head}</tr></thead><tbody>${rows}</tbody></table>`
  }
  if (spec.kind === 'pie' || spec.kind === 'donut') {
    const total = spec.data.reduce((sum, item) => sum + (Number.isFinite(item.value) ? item.value : 0), 0)
    const rows = spec.data
      .map((d) => {
        const pct = total > 0 ? `${((d.value / total) * 100).toFixed(1)}%` : '—'
        return `<tr><td>${escapeArtifactText(d.name)}</td><td class="num">${escapeArtifactText(d.value.toLocaleString())}</td><td class="num">${pct}</td></tr>`
      })
      .join('')
    return `<table class="mc-table"><thead><tr><th>项</th><th class="num">数值${unitSuffix}</th><th class="num">占比</th></tr></thead><tbody>${rows}</tbody></table>`
  }
  if (spec.kind === 'radar') {
    const head = ['<th>维度</th>', ...spec.series.map((s) => `<th class="num">${escapeArtifactText(s.name)}</th>`)].join('')
    const rows = spec.indicators
      .map((ind, idx) => {
        const cells = spec.series
          .map((s) => `<td class="num">${escapeArtifactText((s.values[idx] ?? 0).toLocaleString())}</td>`)
          .join('')
        return `<tr><td>${escapeArtifactText(ind.name)} (${escapeArtifactText(ind.max.toLocaleString())})</td>${cells}</tr>`
      })
      .join('')
    return `<table class="mc-table"><thead><tr>${head}</tr></thead><tbody>${rows}</tbody></table>`
  }
  return `<div class="mc-muted-note">图表数据（${escapeArtifactText(spec.kind)}）</div>`
}

async function defaultRenderChart(spec: ChartSpec): Promise<string | null> {
  if (typeof document === 'undefined') return null
  try {
    const { renderChartSpecToPngDataUrl } = await import('./echarts-renderer')
    return renderChartSpecToPngDataUrl(spec, 880, 340, 2)
  } catch {
    return null
  }
}

export function collectChatNodeIds(node: CompositionNode): string[] {
  if (node.type === 'Chat') return [node.id]
  if ('children' in node) {
    return node.children.flatMap(collectChatNodeIds)
  }
  return []
}

async function renderNodeHtml(
  node: CompositionNode,
  opts: {
    chatHistories: Record<string, ComponentChatTurn[]>
    renderChart: (spec: ChartSpec) => Promise<string | null> | string | null
  },
): Promise<string> {
  switch (node.type) {
    case 'Page': {
      const childrenHtml = (await Promise.all(node.children.map((c) => renderNodeHtml(c, opts)))).join('')
      const headerHtml =
        node.title || node.subtitle
          ? `<header class="mc-page-header">
              ${node.title ? `<h1 class="mc-page-title">${escapeArtifactText(node.title)}</h1>` : ''}
              ${node.subtitle ? `<p class="mc-page-subtitle">${escapeArtifactText(node.subtitle)}</p>` : ''}
            </header>`
          : ''
      return `<article class="mc-page">${headerHtml}${childrenHtml}</article>`
    }
    case 'Section': {
      const childrenHtml = (await Promise.all(node.children.map((c) => renderNodeHtml(c, opts)))).join('')
      const head =
        node.title || node.description
          ? `<div class="mc-section-head">
              ${node.title ? `<h2 class="mc-section-title">${escapeArtifactText(node.title)}</h2>` : ''}
              ${node.description ? `<p class="mc-section-desc">${escapeArtifactText(node.description)}</p>` : ''}
            </div>`
          : ''
      return `<section class="mc-section">${head}${childrenHtml}</section>`
    }
    case 'Grid': {
      const childrenHtml = (await Promise.all(node.children.map((c) => renderNodeHtml(c, opts)))).join('')
      const gap = node.gap ?? 'md'
      return `<div class="mc-grid mc-grid-${node.columns} mc-gap-${gap}">${childrenHtml}</div>`
    }
    case 'Stack': {
      const childrenHtml = (await Promise.all(node.children.map((c) => renderNodeHtml(c, opts)))).join('')
      const dir = node.direction === 'horizontal' ? 'row' : 'col'
      const gap = node.gap ?? 'md'
      const align = node.align ?? 'stretch'
      return `<div class="mc-stack mc-stack-${dir} mc-align-${align} mc-gap-${gap}">${childrenHtml}</div>`
    }
    case 'Divider':
      return node.label
        ? `<div class="mc-divider-labeled"><span></span><em>${escapeArtifactText(node.label)}</em><span></span></div>`
        : '<hr class="mc-divider" />'
    case 'Heading': {
      const level = node.level ?? 2
      const tag = `h${level}`
      return `<${tag} class="mc-heading mc-h${level}">${escapeArtifactText(node.text)}</${tag}>`
    }
    case 'Text':
      return `<p class="mc-text mc-tone-${node.tone ?? 'default'} mc-size-${node.size ?? 'base'}">${escapeArtifactText(node.text)}</p>`
    case 'Markdown':
      return `<div class="mc-markdown">${renderMarkdownHtml(node.content)}</div>`
    case 'Callout': {
      const tone = node.tone ?? 'neutral'
      const iconName =
        node.icon ??
        (tone === 'warning' ? 'warning' : tone === 'danger' ? 'error' : tone === 'success' ? 'check-circle' : 'info')
      return `<aside class="mc-callout mc-callout-${tone} mc-avoid-break">
        <span class="mc-callout-icon">${renderIconSvg(iconName, 16)}</span>
        <div class="mc-callout-body">
          ${node.title ? `<div class="mc-callout-title">${escapeArtifactText(node.title)}</div>` : ''}
          <p class="mc-callout-text">${escapeArtifactText(node.text)}</p>
        </div>
      </aside>`
    }
    case 'Quote':
      return `<blockquote class="mc-quote mc-avoid-break">
        <p>${escapeArtifactText(node.text)}</p>
        ${node.author ? `<footer>— ${escapeArtifactText(node.author)}</footer>` : ''}
      </blockquote>`
    case 'Code': {
      const lines = node.code.split(/\r?\n/)
      const rows = lines
        .map((line, idx) => {
          const tokens = tokenizeCodeLine(line, node.language)
            .map((t) => `<span class="tok-${t.kind}">${escapeArtifactText(t.text)}</span>`)
            .join('')
          return `<tr><td class="mc-code-ln">${idx + 1}</td><td class="mc-code-src">${tokens || ' '}</td></tr>`
        })
        .join('')
      const caption = `${node.title ? `${node.title} · ` : ''}${node.language || 'text'}`
      return `<div class="mc-code mc-avoid-break">
        <div class="mc-code-head">${escapeArtifactText(caption)}</div>
        <div class="mc-code-body"><table class="mc-code-table"><tbody>${rows}</tbody></table></div>
      </div>`
    }
    case 'Icon': {
      const px = node.size === 'sm' ? 14 : node.size === 'lg' ? 22 : 18
      return `<span class="mc-inline-icon mc-tone-${node.tone ?? 'default'}">
        ${renderIconSvg(node.name, px)}
        ${node.label ? `<span>${escapeArtifactText(node.label)}</span>` : ''}
      </span>`
    }
    case 'Badge':
      return `<span class="mc-badge mc-badge-${node.tone ?? 'neutral'}">
        ${node.icon ? renderIconSvg(node.icon, 12) : ''}
        <span>${escapeArtifactText(node.text)}</span>
      </span>`
    case 'List': {
      const tag = node.ordered ? 'ol' : 'ul'
      const itemsHtml = node.items
        .map((item) => {
          if (typeof item === 'string') {
            return `<li><span>${escapeArtifactText(item)}</span></li>`
          }
          const iconHtml = item.icon ? `<span class="mc-list-icon">${renderIconSvg(item.icon, 14)}</span>` : ''
          return `<li class="mc-list-rich">${iconHtml}<div><div class="mc-list-main">${escapeArtifactText(item.text)}</div>${item.detail ? `<div class="mc-list-detail">${escapeArtifactText(item.detail)}</div>` : ''}</div></li>`
        })
        .join('')
      return `<${tag} class="mc-list ${node.ordered ? 'mc-list-ordered' : 'mc-list-bullet'}">${itemsHtml}</${tag}>`
    }
    case 'Timeline': {
      const itemsHtml = node.items
        .map((item) => {
          const status = item.status ?? 'upcoming'
          return `<li class="mc-timeline-item mc-avoid-break">
            <span class="mc-timeline-dot mc-dot-${status}"></span>
            <div class="mc-timeline-head">
              <span class="mc-timeline-time">${escapeArtifactText(item.time)}</span>
              <span class="mc-timeline-title">${escapeArtifactText(item.title)}</span>
            </div>
            ${item.description ? `<p class="mc-timeline-desc">${escapeArtifactText(item.description)}</p>` : ''}
          </li>`
        })
        .join('')
      return `<ol class="mc-timeline">${itemsHtml}</ol>`
    }
    case 'Steps': {
      const itemsHtml = node.items
        .map((item, idx) => {
          const status = item.status ?? 'upcoming'
          return `<li class="mc-step-item mc-avoid-break">
            <span class="mc-step-num mc-step-${status}">${idx + 1}</span>
            <div class="mc-step-body">
              <div class="mc-step-title">${escapeArtifactText(item.title)}</div>
              ${item.description ? `<div class="mc-step-desc">${escapeArtifactText(item.description)}</div>` : ''}
            </div>
          </li>`
        })
        .join('')
      return `<ol class="mc-steps">${itemsHtml}</ol>`
    }
    case 'Metric': {
      const formattedVal = typeof node.value === 'number' ? node.value.toLocaleString() : node.value
      const deltaTone = node.deltaTone ?? 'neutral'
      return `<div class="mc-metric mc-avoid-break">
        <div class="mc-metric-label">
          ${node.icon ? renderIconSvg(node.icon, 13) : ''}
          <span>${escapeArtifactText(node.label)}</span>
        </div>
        <div class="mc-metric-val-row">
          <span class="mc-metric-value">${escapeArtifactText(formattedVal)}</span>
          ${node.unit ? `<span class="mc-metric-unit">${escapeArtifactText(node.unit)}</span>` : ''}
          ${node.delta ? `<span class="mc-metric-delta mc-delta-${deltaTone}">${escapeArtifactText(node.delta)}</span>` : ''}
        </div>
        ${node.description ? `<p class="mc-metric-desc">${escapeArtifactText(node.description)}</p>` : ''}
      </div>`
    }
    case 'Progress': {
      const max = node.max ?? 100
      const pct = Math.min(100, Math.max(0, (node.value / max) * 100))
      const valueText =
        (node.showValue ?? true)
          ? `<span class="mc-progress-val">${escapeArtifactText(node.value.toLocaleString())}/${escapeArtifactText(max.toLocaleString())}${node.unit ? ` ${escapeArtifactText(node.unit)}` : ''} (${pct.toFixed(0)}%)</span>`
          : ''
      return `<div class="mc-progress mc-avoid-break">
        <div class="mc-progress-head">
          <span class="mc-progress-label">${escapeArtifactText(node.label)}</span>
          ${valueText}
        </div>
        <div class="mc-progress-track">
          <div class="mc-progress-fill mc-fill-${node.tone ?? 'accent'}" style="width:${pct.toFixed(2)}%"></div>
        </div>
      </div>`
    }
    case 'Table': {
      const caption = node.caption ? `<caption>${escapeArtifactText(node.caption)}</caption>` : ''
      const ths = node.columns
        .map(
          (col) =>
            `<th class="align-${col.align ?? 'left'}">${escapeArtifactText(col.label)}</th>`,
        )
        .join('')
      const trs = node.rows
        .map((row) => {
          const tds = node.columns
            .map((col) => {
              const cell = row[col.key]
              const display =
                cell === null || cell === undefined
                  ? '—'
                  : typeof cell === 'number'
                    ? cell.toLocaleString()
                    : typeof cell === 'boolean'
                      ? cell
                        ? '是'
                        : '否'
                      : cell
              return `<td class="align-${col.align ?? 'left'}">${escapeArtifactText(display)}</td>`
            })
            .join('')
          return `<tr>${tds}</tr>`
        })
        .join('')
      return `<div class="mc-table-wrap"><table class="mc-table">${caption}<thead><tr>${ths}</tr></thead><tbody>${trs}</tbody></table></div>`
    }
    case 'Chart': {
      const pngDataUrl = await opts.renderChart(node.spec)
      const head =
        node.spec.title || node.spec.subtitle
          ? `<figcaption class="mc-chart-head">
              ${node.spec.title ? `<div class="mc-chart-title">${escapeArtifactText(node.spec.title)}</div>` : ''}
              ${node.spec.subtitle ? `<div class="mc-chart-subtitle">${escapeArtifactText(node.spec.subtitle)}</div>` : ''}
            </figcaption>`
          : ''
      const visual = pngDataUrl
        ? `<img class="mc-chart-img" alt="${escapeArtifactText(node.spec.title ?? '数据图表')}" src="${escapeArtifactText(pngDataUrl)}" />`
        : renderChartFallbackTable(node.spec)
      return `<figure class="mc-chart mc-avoid-break">${head}${visual}</figure>`
    }
    case 'Svg': {
      const svgMarkup = extractSanitizedSvgMarkup(node.content)
      const cap = node.title ? `<figcaption class="mc-svg-title">${escapeArtifactText(node.title)}</figcaption>` : ''
      const body = svgMarkup
        ? `<div class="mc-svg-box">${svgMarkup}</div>`
        : `<div class="mc-muted-note">SVG 图形（${escapeArtifactText(node.title ?? '插图')}）</div>`
      return `<figure class="mc-svg mc-avoid-break">${cap}${body}</figure>`
    }
    case 'Html': {
      const safeBody = extractSanitizedHtmlBody(node.content)
      return `<div class="mc-html-block mc-avoid-break">${safeBody}</div>`
    }
    case 'Chat': {
      const turns = opts.chatHistories[node.id] ?? []
      if (turns.length === 0) {
        return `<section class="mc-chat-snapshot mc-avoid-break">
          <h3 class="mc-chat-title">${escapeArtifactText(node.title)}</h3>
          <p class="mc-muted-note">暂无对话记录</p>
        </section>`
      }
      const turnsHtml = turns
        .map(
          (t) =>
            `<div class="mc-chat-turn"><div class="mc-chat-msg"><strong>用户</strong><span>${escapeArtifactText(t.question)}</span></div><div class="mc-chat-msg"><strong>助手</strong><span>${escapeArtifactText(t.answer)}</span></div></div>`,
        )
        .join('')
      return `<section class="mc-chat-snapshot mc-avoid-break">
        <h3 class="mc-chat-title">${escapeArtifactText(node.title)}</h3>
        ${turnsHtml}
      </section>`
    }
    case 'ChatSnapshot': {
      const msgs = node.messages
        .map(
          (m) =>
            `<div class="mc-chat-msg"><strong>${m.role === 'user' ? '用户' : '助手'}</strong><span>${escapeArtifactText(m.text)}</span></div>`,
        )
        .join('')
      return `<section class="mc-chat-snapshot mc-avoid-break">
        <h3 class="mc-chat-title">对话摘录</h3>
        ${msgs}
      </section>`
    }
  }
}

function buildSourcesHtml(sources: SourceBindingView[]): string {
  if (sources.length === 0) return ''
  const items = sources
    .map((src) => {
      const meta: string[] = []
      if (src.snapshot.domain) meta.push(src.snapshot.domain)
      if (src.snapshot.safeUrl) meta.push(src.snapshot.safeUrl)
      if (src.verificationStatus === 'assetMissing') meta.push('附件缺失')
      if (src.verificationStatus === 'unverified') meta.push('待核实')
      return `<li><strong>[${escapeArtifactText(src.localLabel)}]</strong> ${escapeArtifactText(src.snapshot.title)}${meta.length ? ` <span class="mc-source-meta">(${escapeArtifactText(meta.join(' · '))})</span>` : ''}</li>`
    })
    .join('')
  return `<footer class="mc-sources-footer mc-avoid-break">
    <h3>参考来源</h3>
    <ul>${items}</ul>
  </footer>`
}

interface PrintTokenSpec {
  varName: string
  fallback: string
}

const PRINT_TOKENS: readonly PrintTokenSpec[] = [
  { varName: '--color-surface', fallback: 'Canvas' },
  { varName: '--color-canvas', fallback: 'Canvas' },
  { varName: '--color-tonal', fallback: 'ButtonFace' },
  { varName: '--color-foreground', fallback: 'CanvasText' },
  { varName: '--color-muted-foreground', fallback: 'GrayText' },
  { varName: '--color-border', fallback: 'ButtonBorder' },
  { varName: '--color-border-strong', fallback: 'GrayText' },
  { varName: '--color-border-control', fallback: 'GrayText' },
  { varName: '--color-primary', fallback: 'CanvasText' },
  { varName: '--color-on-primary', fallback: 'Canvas' },
  { varName: '--color-accent', fallback: 'Highlight' },
  { varName: '--color-accent-strong', fallback: 'Highlight' },
  { varName: '--color-accent-soft', fallback: 'ButtonFace' },
  { varName: '--color-success', fallback: 'CanvasText' },
  { varName: '--color-success-soft', fallback: 'ButtonFace' },
  { varName: '--color-success-border', fallback: 'ButtonBorder' },
  { varName: '--color-warning', fallback: 'CanvasText' },
  { varName: '--color-warning-soft', fallback: 'ButtonFace' },
  { varName: '--color-warning-border', fallback: 'ButtonBorder' },
  { varName: '--color-danger', fallback: 'CanvasText' },
  { varName: '--color-danger-soft', fallback: 'ButtonFace' },
  { varName: '--color-danger-border', fallback: 'ButtonBorder' },
  { varName: '--color-info', fallback: 'Highlight' },
  { varName: '--color-info-soft', fallback: 'ButtonFace' },
  { varName: '--color-info-border', fallback: 'ButtonBorder' },
  { varName: '--color-neutral-status', fallback: 'GrayText' },
  { varName: '--color-neutral-soft', fallback: 'ButtonFace' },
  { varName: '--color-positive', fallback: 'CanvasText' },
  { varName: '--color-negative', fallback: 'CanvasText' },
]

function readPrintRootTokens(accentOverride?: string): string {
  const styles =
    typeof document !== 'undefined' && typeof getComputedStyle === 'function'
      ? getComputedStyle(document.documentElement)
      : null
  const decls: string[] = []
  for (const token of PRINT_TOKENS) {
    let val = styles ? styles.getPropertyValue(token.varName).trim() : ''
    if (token.varName === '--color-accent' && accentOverride) {
      val = accentOverride
    }
    decls.push(`${token.varName}: ${val || token.fallback};`)
  }
  return `:root {\n  ${decls.join('\n  ')}\n}`
}

function buildPrintCss(theme?: Record<string, string>): string {
  const accentOverride = theme?.accent && /^#[a-fA-F0-9]{6}$/.test(theme.accent) ? theme.accent : undefined
  const isSerif = theme?.font === 'serif'
  const isCompact = theme?.spacing === 'compact'
  const isSquare = theme?.radius === 'square'
  const isNarrow = theme?.width === 'narrow'
  const radius = isSquare ? '0px' : '8px'
  const pageGap = isCompact ? '14px' : '22px'
  const fontFamily = isSerif
    ? '"Songti SC", "Noto Serif SC", "SimSun", Georgia, serif'
    : '"PingFang SC", "Microsoft YaHei", "Segoe UI", system-ui, -apple-system, sans-serif'

  return `
${readPrintRootTokens(accentOverride)}
@page {
  size: A4 portrait;
  margin: 12mm;
}
*, *::before, *::after {
  box-sizing: border-box;
  -webkit-print-color-adjust: exact;
  print-color-adjust: exact;
}
html, body {
  margin: 0;
  padding: 0;
  background: var(--color-surface);
  color: var(--color-foreground);
  font-family: ${fontFamily};
  font-size: 13px;
  line-height: 1.6;
}
.mc-print-root {
  width: 100%;
  max-width: ${isNarrow ? '600px' : '740px'};
  margin: 0 auto;
  padding: 4px 2px 16px;
  ${accentOverride ? 'border-top: 3px solid var(--color-accent); padding-top: 14px;' : ''}
}
.mc-page {
  display: flex;
  flex-direction: column;
  gap: ${pageGap};
}
.mc-page-header {
  border-bottom: 1px solid var(--color-border);
  padding-bottom: 14px;
}
.mc-page-title {
  margin: 0 0 6px;
  font-size: 22px;
  font-weight: 600;
  line-height: 1.3;
  color: var(--color-foreground);
}
.mc-page-subtitle {
  margin: 0;
  font-size: 13px;
  color: var(--color-muted-foreground);
}
.mc-section {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.mc-section-head {
  break-after: avoid;
}
.mc-section-title {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
  color: var(--color-foreground);
}
.mc-section-desc {
  margin: 2px 0 0;
  font-size: 12px;
  color: var(--color-muted-foreground);
}
.mc-grid {
  display: grid;
}
.mc-grid-1 { grid-template-columns: minmax(0, 1fr); }
.mc-grid-2 { grid-template-columns: repeat(2, minmax(0, 1fr)); }
.mc-grid-3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
.mc-grid-4 { grid-template-columns: repeat(4, minmax(0, 1fr)); }
.mc-stack { display: flex; }
.mc-stack-col { flex-direction: column; }
.mc-stack-row { flex-direction: row; flex-wrap: wrap; }
.mc-align-start { align-items: flex-start; }
.mc-align-center { align-items: center; }
.mc-align-end { align-items: flex-end; }
.mc-align-stretch { align-items: stretch; }
.mc-gap-sm { gap: 8px; }
.mc-gap-md { gap: 14px; }
.mc-gap-lg { gap: 20px; }
.mc-divider {
  border: 0;
  border-top: 1px solid var(--color-border);
  margin: 4px 0;
}
.mc-divider-labeled {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 11px;
  color: var(--color-muted-foreground);
}
.mc-divider-labeled span { flex: 1; height: 1px; background: var(--color-border); }
.mc-divider-labeled em { font-style: normal; }
.mc-heading { margin: 0; color: var(--color-foreground); break-after: avoid; }
.mc-h1 { font-size: 19px; font-weight: 600; }
.mc-h2 { font-size: 16px; font-weight: 600; }
.mc-h3 { font-size: 14px; font-weight: 600; }
.mc-h4 { font-size: 13px; font-weight: 600; }
.mc-text { margin: 0; white-space: pre-wrap; }
.mc-size-sm { font-size: 12px; }
.mc-size-base { font-size: 13px; }
.mc-size-lg { font-size: 15px; }
.mc-tone-default { color: var(--color-foreground); }
.mc-tone-muted { color: var(--color-muted-foreground); }
.mc-tone-accent { color: var(--color-accent-strong); }
.mc-tone-success { color: var(--color-success); }
.mc-tone-warning { color: var(--color-warning); }
.mc-tone-danger { color: var(--color-danger); }
.mc-markdown { font-size: 13px; color: var(--color-foreground); }
.mc-markdown p { margin: 0 0 8px; }
.mc-markdown p:last-child { margin-bottom: 0; }
.mc-markdown h1, .mc-markdown h2, .mc-markdown h3, .mc-markdown h4 {
  margin: 12px 0 6px;
  font-weight: 600;
  break-after: avoid;
}
.mc-markdown ul, .mc-markdown ol { margin: 0 0 8px; padding-left: 20px; }
.mc-markdown blockquote {
  margin: 8px 0;
  padding-left: 12px;
  border-left: 2px solid var(--color-border-strong);
  color: var(--color-muted-foreground);
}
.mc-markdown code {
  font-family: ui-monospace, SFMono-Regular, Consolas, monospace;
  font-size: 12px;
  background: var(--color-tonal);
  padding: 1px 4px;
  border-radius: 4px;
}
.mc-markdown pre {
  background: var(--color-tonal);
  padding: 10px 12px;
  border-radius: ${radius};
  overflow-x: auto;
  font-size: 11.5px;
}
.mc-markdown table {
  width: 100%;
  border-collapse: collapse;
  margin: 8px 0;
  font-size: 12px;
}
.mc-markdown th, .mc-markdown td {
  border-bottom: 1px solid var(--color-border);
  padding: 6px 8px;
  text-align: left;
}
.mc-callout {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  border: 1px solid var(--color-border);
  border-radius: ${radius};
  padding: 10px 12px;
}
.mc-callout-neutral { background: var(--color-tonal); border-color: var(--color-border); color: var(--color-foreground); }
.mc-callout-info { background: var(--color-info-soft); border-color: var(--color-info-border); color: var(--color-info); }
.mc-callout-success { background: var(--color-success-soft); border-color: var(--color-success-border); color: var(--color-success); }
.mc-callout-warning { background: var(--color-warning-soft); border-color: var(--color-warning-border); color: var(--color-warning); }
.mc-callout-danger { background: var(--color-danger-soft); border-color: var(--color-danger-border); color: var(--color-danger); }
.mc-callout-icon { flex-shrink: 0; margin-top: 2px; }
.mc-callout-title { font-weight: 600; font-size: 13px; margin-bottom: 2px; }
.mc-callout-text { margin: 0; font-size: 12px; }
.mc-quote {
  margin: 0;
  border-left: 2px solid var(--color-border-strong);
  padding-left: 14px;
  color: var(--color-foreground);
}
.mc-quote p { margin: 0; font-style: italic; }
.mc-quote footer { margin-top: 4px; font-size: 12px; color: var(--color-muted-foreground); }
.mc-code {
  border: 1px solid var(--color-border);
  border-radius: ${radius};
  background: var(--color-canvas);
  overflow: hidden;
}
.mc-code-head {
  padding: 5px 10px;
  border-bottom: 1px solid var(--color-border);
  font-family: ui-monospace, SFMono-Regular, Consolas, monospace;
  font-size: 11px;
  color: var(--color-muted-foreground);
  background: var(--color-tonal);
}
.mc-code-body {
  padding: 8px 0;
  font-family: ui-monospace, SFMono-Regular, Consolas, monospace;
  font-size: 11px;
  line-height: 1.5;
}
.mc-code-table { width: 100%; border-collapse: collapse; }
.mc-code-ln {
  width: 34px;
  padding: 0 10px;
  text-align: right;
  color: var(--color-muted-foreground);
  vertical-align: top;
}
.mc-code-src {
  padding-right: 12px;
  white-space: pre-wrap;
  word-break: break-all;
}
.tok-keyword { color: var(--color-info); font-weight: 500; }
.tok-string { color: var(--color-success); }
.tok-number { color: var(--color-warning); }
.tok-comment { color: var(--color-muted-foreground); font-style: italic; }
.tok-type { color: var(--color-accent-strong); }
.tok-plain { color: var(--color-foreground); }
.mc-icon { display: inline-block; flex-shrink: 0; vertical-align: middle; }
.mc-icon-12 { width: 12px; height: 12px; }
.mc-icon-13 { width: 13px; height: 13px; }
.mc-icon-14 { width: 14px; height: 14px; }
.mc-icon-16 { width: 16px; height: 16px; }
.mc-icon-18 { width: 18px; height: 18px; }
.mc-icon-22 { width: 22px; height: 22px; }
.mc-inline-icon { display: inline-flex; align-items: center; gap: 5px; font-size: 12px; }
.mc-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  width: fit-content;
  border-radius: 999px;
  padding: 2px 9px;
  font-size: 11px;
  font-weight: 500;
}
.mc-badge-neutral { background: var(--color-neutral-soft); color: var(--color-neutral-status); }
.mc-badge-accent { background: var(--color-accent-soft); color: var(--color-accent-strong); }
.mc-badge-success { background: var(--color-success-soft); color: var(--color-success); }
.mc-badge-warning { background: var(--color-warning-soft); color: var(--color-warning); }
.mc-badge-danger { background: var(--color-danger-soft); color: var(--color-danger); }
.mc-badge-info { background: var(--color-info-soft); color: var(--color-info); }
.mc-list { margin: 0; padding-left: 18px; display: flex; flex-direction: column; gap: 5px; }
.mc-list-bullet { list-style: disc; }
.mc-list-ordered { list-style: decimal; }
.mc-list-rich { display: flex; align-items: flex-start; gap: 7px; list-style: none; margin-left: -18px; }
.mc-list-icon { color: var(--color-muted-foreground); margin-top: 2px; flex-shrink: 0; }
.mc-list-main { color: var(--color-foreground); }
.mc-list-detail { font-size: 12px; color: var(--color-muted-foreground); }
.mc-timeline {
  margin: 0;
  padding-left: 16px;
  list-style: none;
  border-left: 1px solid var(--color-border);
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.mc-timeline-item { position: relative; }
.mc-timeline-dot {
  position: absolute;
  left: -21px;
  top: 5px;
  width: 9px;
  height: 9px;
  border-radius: 999px;
  border: 2px solid var(--color-surface);
}
.mc-dot-done { background: var(--color-accent); }
.mc-dot-current { background: var(--color-info); }
.mc-dot-warning { background: var(--color-warning); }
.mc-dot-danger { background: var(--color-danger); }
.mc-dot-upcoming { background: var(--color-border-control); }
.mc-timeline-head { display: flex; gap: 8px; align-items: baseline; flex-wrap: wrap; }
.mc-timeline-time { font-family: ui-monospace, monospace; font-size: 11px; color: var(--color-muted-foreground); }
.mc-timeline-title { font-weight: 600; font-size: 13px; color: var(--color-foreground); }
.mc-timeline-desc { margin: 2px 0 0; font-size: 12px; color: var(--color-muted-foreground); }
.mc-steps { margin: 0; padding: 0; list-style: none; display: flex; flex-direction: column; gap: 8px; }
.mc-step-item { display: flex; align-items: flex-start; gap: 10px; }
.mc-step-num {
  width: 20px;
  height: 20px;
  border-radius: 999px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 11px;
  font-weight: 600;
  flex-shrink: 0;
  margin-top: 1px;
}
.mc-step-done { background: var(--color-accent-soft); color: var(--color-accent-strong); }
.mc-step-current { background: var(--color-primary); color: var(--color-on-primary); }
.mc-step-upcoming { background: var(--color-tonal); color: var(--color-muted-foreground); }
.mc-step-title { font-weight: 600; font-size: 13px; color: var(--color-foreground); }
.mc-step-desc { font-size: 12px; color: var(--color-muted-foreground); }
.mc-metric {
  border: 1px solid var(--color-border);
  border-radius: ${radius};
  padding: 10px 12px;
  background: var(--color-canvas);
}
.mc-metric-label {
  display: flex;
  align-items: center;
  gap: 5px;
  font-size: 11.5px;
  color: var(--color-muted-foreground);
}
.mc-metric-val-row {
  display: flex;
  align-items: baseline;
  gap: 6px;
  margin-top: 4px;
  flex-wrap: wrap;
}
.mc-metric-value { font-size: 21px; font-weight: 600; line-height: 1.2; font-variant-numeric: tabular-nums; }
.mc-metric-unit { font-size: 11.5px; color: var(--color-muted-foreground); }
.mc-metric-delta { font-size: 11.5px; font-weight: 600; }
.mc-delta-positive { color: var(--color-positive); }
.mc-delta-negative { color: var(--color-negative); }
.mc-delta-neutral { color: var(--color-muted-foreground); }
.mc-metric-desc { margin: 4px 0 0; font-size: 11.5px; color: var(--color-muted-foreground); }
.mc-progress { display: flex; flex-direction: column; gap: 5px; }
.mc-progress-head { display: flex; justify-content: space-between; gap: 8px; font-size: 12.5px; }
.mc-progress-label { font-weight: 500; }
.mc-progress-val { font-size: 11.5px; color: var(--color-muted-foreground); font-variant-numeric: tabular-nums; }
.mc-progress-track { height: 6px; border-radius: 999px; background: var(--color-tonal); overflow: hidden; }
.mc-progress-fill { height: 100%; border-radius: 999px; }
.mc-fill-default { background: var(--color-primary); }
.mc-fill-accent { background: var(--color-accent); }
.mc-fill-success { background: var(--color-success); }
.mc-fill-warning { background: var(--color-warning); }
.mc-fill-danger { background: var(--color-danger); }
.mc-table-wrap { width: 100%; }
.mc-table { width: 100%; border-collapse: collapse; font-size: 12px; }
.mc-table caption { text-align: left; font-weight: 600; font-size: 13px; padding-bottom: 6px; color: var(--color-foreground); }
.mc-table th {
  border-bottom: 1.5px solid var(--color-border-strong);
  padding: 6px 8px;
  color: var(--color-muted-foreground);
  font-weight: 600;
  white-space: nowrap;
}
.mc-table td {
  border-bottom: 1px solid var(--color-border);
  padding: 6px 8px;
  color: var(--color-foreground);
}
.mc-table tr { break-inside: avoid; }
.mc-table .align-left { text-align: left; }
.mc-table .align-center { text-align: center; }
.mc-table .align-right, .mc-table .num { text-align: right; font-variant-numeric: tabular-nums; }
.mc-chart {
  margin: 0;
  border: 1px solid var(--color-border);
  border-radius: ${radius};
  padding: 12px;
  background: var(--color-surface);
}
.mc-chart-head { margin-bottom: 8px; }
.mc-chart-title { font-size: 13.5px; font-weight: 600; color: var(--color-foreground); }
.mc-chart-subtitle { font-size: 11.5px; color: var(--color-muted-foreground); }
.mc-chart-img { display: block; width: 100%; height: auto; max-height: 320px; object-fit: contain; }
.mc-svg {
  margin: 0;
  border: 1px solid var(--color-border);
  border-radius: ${radius};
  padding: 12px;
  background: var(--color-surface);
}
.mc-svg-title { font-size: 12px; color: var(--color-muted-foreground); margin-bottom: 8px; font-weight: 500; }
.mc-svg-box { display: flex; justify-content: center; align-items: center; }
.mc-svg-box svg { max-width: 100%; max-height: 360px; height: auto; }
.mc-html-block {
  border: 1px solid var(--color-border);
  border-radius: ${radius};
  padding: 12px;
  background: var(--color-surface);
}
.mc-chat-snapshot {
  border-left: 2px solid var(--color-border);
  padding-left: 12px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.mc-chat-title { margin: 0; font-size: 12.5px; font-weight: 600; color: var(--color-muted-foreground); }
.mc-chat-turn { display: flex; flex-direction: column; gap: 4px; }
.mc-chat-msg { font-size: 12.5px; white-space: pre-wrap; word-break: break-word; }
.mc-chat-msg strong { margin-right: 8px; color: var(--color-foreground); }
.mc-muted-note { margin: 0; font-size: 12px; color: var(--color-muted-foreground); }
.mc-sources-footer {
  margin-top: 22px;
  padding-top: 12px;
  border-top: 1px solid var(--color-border);
  font-size: 11.5px;
  color: var(--color-muted-foreground);
}
.mc-sources-footer h3 { margin: 0 0 6px; font-size: 12px; color: var(--color-foreground); }
.mc-sources-footer ul { margin: 0; padding-left: 16px; display: flex; flex-direction: column; gap: 3px; }
.mc-source-meta { color: var(--color-muted-foreground); }
.mc-avoid-break { break-inside: avoid; page-break-inside: avoid; }
`
}

/**
 * Renders a validated `CompositionSpec` into a self-contained, zero-script print HTML document
 * ready for offscreen WebView PDF printing.
 */
export async function renderCompositionToPrintHtml(
  spec: CompositionSpec,
  options: CompositionPrintOptions = {},
): Promise<string> {
  const renderChart = options.renderChart ?? defaultRenderChart
  const chatHistories = options.chatHistories ?? {}
  const bodyHtml = await renderNodeHtml(spec.root, { chatHistories, renderChart })
  const sourcesHtml = buildSourcesHtml(options.sources ?? [])
  const docTitle = options.title ?? spec.root.title ?? '组合页面'
  const css = buildPrintCss(spec.theme)

  return `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <title>${escapeArtifactText(docTitle)}</title>
  <style>${css}</style>
</head>
<body>
  <main class="mc-print-root">
    ${bodyHtml}
    ${sourcesHtml}
  </main>
</body>
</html>`
}
