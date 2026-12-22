/**
 * Built-in Composition renderer for MuseCanvas structured pages (21 components).
 * Renders purely trusted local React components driven by validated `CompositionSpec` v1 JSON.
 * Uses restrained editorial hierarchy (whitespace, hairline rules, tonal surfaces) rather than
 * heavy card-on-card nesting, and adapts grids to pane width via CSS container queries.
 */
import { createContext, lazy, Suspense, useContext, useRef, useState } from 'react'
import { CheckIcon, CopyIcon } from '@/components/icons/muse'
import { cn } from '@/lib/cn'
import { iconSize } from '@/components/ui/size'
import { MarkdownView } from '@/features/chat/markdown'
import { TOKEN_CLASS_MAP, tokenizeCodeLine } from './code-highlight'
import { resolveArtifactIcon } from './icon-map'
import type { CompositionNode, CompositionSpec } from './spec'
import type { CompositionVisualPatch, VisualNodeOperation } from '@/lib/contract'
import { ChatScope, ComponentChat } from './component-chat'
import { HTML_PREVIEW_SANDBOX, injectPreviewStyle, useHtmlPreview } from './html-preview'
import { SvgPreview } from './svg-preview'

const LazyEChartsRenderer = lazy(() =>
  import('./echarts-renderer').then((m) => ({ default: m.EChartsRenderer })),
)

const GAP_MAP = { sm: 'gap-2.5', md: 'gap-4', lg: 'gap-6' } as const
const TONE_TEXT = {
  default: 'text-foreground',
  muted: 'text-muted-foreground',
  accent: 'text-accent-strong dark:text-accent',
  success: 'text-success',
  warning: 'text-warning',
  danger: 'text-danger',
} as const
const BADGE_STYLE = {
  neutral: 'bg-neutral-soft text-neutral-status',
  accent: 'bg-accent-soft text-accent-strong dark:text-accent',
  success: 'bg-success-soft text-success',
  warning: 'bg-warning-soft text-warning',
  danger: 'bg-danger-soft text-danger',
  info: 'bg-info-soft text-info',
} as const
const CALLOUT_STYLE = {
  info: 'bg-info-soft text-info border-info-border',
  success: 'bg-success-soft text-success border-success-border',
  warning: 'bg-warning-soft text-warning border-warning-border',
  danger: 'bg-danger-soft text-danger border-danger-border',
  neutral: 'bg-tonal text-foreground border-border',
} as const
const PROGRESS_FILL = {
  default: 'bg-primary',
  accent: 'bg-accent',
  success: 'bg-success',
  warning: 'bg-warning',
  danger: 'bg-danger',
} as const

const GRID_COLS = {
  1: 'grid-cols-1',
  2: 'grid-cols-1 @[460px]:grid-cols-2',
  3: 'grid-cols-1 @[340px]:grid-cols-2 @[480px]:grid-cols-3',
  4: 'grid-cols-1 @[420px]:grid-cols-2 @[720px]:grid-cols-4',
} as const

export function CodeSnippet({
  code,
  language,
  title,
  fullHeight = false,
}: {
  code: string
  language?: string | null
  title?: string
  fullHeight?: boolean
}) {
  const [copied, setCopied] = useState(false)
  const lines = code.split(/\r?\n/)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(code)
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    } catch {
      /* clipboard unavailable */
    }
  }
  return (
    <div className={cn('flex min-w-0 flex-col overflow-hidden rounded-control bg-tonal', fullHeight && 'h-full rounded-none bg-surface')}>
      <div className="flex h-(--control-xs) shrink-0 items-center justify-between gap-2 border-b border-border/60 px-3">
        <span className="truncate font-mono text-xs text-muted-foreground">
          {title ? `${title} · ` : ''}{language || 'text'}
        </span>
        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            onClick={() => void copy()}
            aria-label={copied ? '已复制' : '复制代码'}
            className="inline-flex h-6 shrink-0 items-center gap-1 rounded-sm px-2 text-xs text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground"
          >
            {copied ? <CheckIcon className={iconSize.xs} aria-hidden="true" /> : <CopyIcon className={iconSize.xs} aria-hidden="true" />}
            {copied ? '已复制' : '复制'}
          </button>
        </div>
      </div>
      <div className={cn('overflow-auto py-3 font-mono text-xs leading-relaxed', fullHeight && 'min-h-0 flex-1')}>
        <table className="w-full border-collapse">
          <tbody>
            {lines.map((line, idx) => (
              <tr key={idx}>
                <td className="w-10 select-none pr-3 pl-3 text-right align-top tabular-nums text-muted-foreground/70">
                  {idx + 1}
                </td>
                <td className="pr-4 whitespace-pre">
                  {tokenizeCodeLine(line, language).map((token, ti) => (
                    <span key={ti} className={TOKEN_CLASS_MAP[token.kind]}>
                      {token.text}
                    </span>
                  ))}
                  {line.length === 0 && '\n'}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  )
}

function HtmlNodePreview({ html, className }: { html: string; className: string }) {
  const preview = useHtmlPreview(html)
  if (preview.error) {
    return (
      <pre className={cn(className, 'whitespace-pre-wrap')}>{html}</pre>
    )
  }
  if (!preview.ready || (!preview.src && !preview.srcDoc)) {
    return <div className={cn(className, 'bg-surface')} aria-busy="true" />
  }
  return (
    <iframe
      title="HTML 区块"
      sandbox={HTML_PREVIEW_SANDBOX}
      referrerPolicy="no-referrer"
      src={preview.src ?? undefined}
      srcDoc={preview.src ? undefined : (preview.srcDoc ?? undefined)}
      className={className}
    />
  )
}

const ArtworkTheme=createContext<Record<string,string>>({})

function RenderNode({ node }: { node: CompositionNode }) {
  const theme = useContext(ArtworkTheme)
  switch (node.type) {
    case 'Page':
      return (
        <article
          data-node-id={node.id}
          className="@container mx-auto flex w-full max-w-content flex-col gap-8 px-[5%] py-9"
        >
          {(node.title || node.subtitle) && (
            <header className="flex flex-col gap-2.5 border-b border-border pb-6">
              {node.title && <h1 className="text-[1.65rem] leading-snug font-semibold tracking-tight text-foreground">{node.title}</h1>}
              {node.subtitle && <p className="text-sm text-muted-foreground">{node.subtitle}</p>}
            </header>
          )}
          {node.children.map((child) => (
            <RenderNode key={child.id} node={child} />
          ))}
        </article>
      )
    case 'Section':
      return (
        <section data-node-id={node.id} className="flex min-w-0 flex-col gap-3">
          {(node.title || node.description) && (
            <div className="flex flex-col gap-0.5">
              {node.title && <h2 className="text-module text-foreground">{node.title}</h2>}
              {node.description && <p className="text-xs text-muted-foreground">{node.description}</p>}
            </div>
          )}
          {node.children.map((child) => (
            <RenderNode key={child.id} node={child} />
          ))}
        </section>
      )
    case 'Grid':
      return (
        <div
          data-node-id={node.id}
          className={cn('grid min-w-0', GRID_COLS[node.columns], GAP_MAP[node.gap ?? 'md'])}
        >
          {node.children.map((child) => (
            <RenderNode key={child.id} node={child} />
          ))}
        </div>
      )
    case 'Stack': {
      const horiz = node.direction === 'horizontal'
      const align = {
        start: 'items-start',
        center: 'items-center',
        end: 'items-end',
        stretch: 'items-stretch',
      }[node.align ?? 'stretch']
      return (
        <div
          data-node-id={node.id}
          className={cn(
            'flex min-w-0',
            horiz ? 'flex-row flex-wrap' : 'flex-col',
            align,
            GAP_MAP[node.gap ?? 'md'],
          )}
        >
          {node.children.map((child) => (
            <RenderNode key={child.id} node={child} />
          ))}
        </div>
      )
    }
    case 'Divider':
      return node.label ? (
        <div data-node-id={node.id} className="flex items-center gap-3 text-xs text-muted-foreground">
          <span className="h-px flex-1 bg-border" />
          <span>{node.label}</span>
          <span className="h-px flex-1 bg-border" />
        </div>
      ) : (
        <hr data-node-id={node.id} className="border-0 border-t border-border" />
      )
    case 'Heading': {
      const level = node.level ?? 2
      if (level === 1)
        return (
          <h1 data-node-id={node.id} className="text-section text-foreground">
            {node.text}
          </h1>
        )
      if (level === 3)
        return (
          <h3 data-node-id={node.id} className="text-module text-foreground">
            {node.text}
          </h3>
        )
      if (level === 4)
        return (
          <h4 data-node-id={node.id} className="text-sm font-medium text-foreground">
            {node.text}
          </h4>
        )
      return (
        <h2 data-node-id={node.id} className="text-subtitle text-foreground">
          {node.text}
        </h2>
      )
    }
    case 'Text':
      return (
        <p
          data-node-id={node.id}
          className={cn(
            'm-0 whitespace-pre-wrap',
            TONE_TEXT[node.tone ?? 'default'],
            node.size === 'sm' ? 'text-xs' : node.size === 'lg' ? 'text-base' : 'text-sm',
          )}
        >
          {node.text}
        </p>
      )
    case 'Markdown':
      return (
        <div data-node-id={node.id} className="min-w-0">
          <MarkdownView text={node.content} />
        </div>
      )
    case 'Callout': {
      const Icon = resolveArtifactIcon(
        node.icon ??
          (node.tone === 'warning'
            ? 'warning'
            : node.tone === 'danger'
              ? 'error'
              : node.tone === 'success'
                ? 'check-circle'
                : 'info'),
      )
      return (
        <aside
          data-node-id={node.id}
          className={cn(
            'flex items-start gap-3 rounded-control border px-3.5 py-3 text-sm',
            CALLOUT_STYLE[node.tone ?? 'neutral'],
          )}
        >
          <Icon className={cn(iconSize.sm, 'mt-0.5 shrink-0')} aria-hidden="true" />
          <div className="min-w-0 flex-1">
            {node.title && <div className="font-medium">{node.title}</div>}
            <p className={cn('m-0 text-xs', node.title && 'mt-0.5')}>{node.text}</p>
          </div>
        </aside>
      )
    }
    case 'Quote':
      return (
        <blockquote
          data-node-id={node.id}
          className="m-0 border-l-2 border-border-strong pl-4 text-sm text-foreground"
        >
          <p className="m-0 italic">{node.text}</p>
          {node.author && <footer className="mt-1 text-xs text-muted-foreground">— {node.author}</footer>}
        </blockquote>
      )
    case 'Code':
      return (
        <div data-node-id={node.id}>
          <CodeSnippet code={node.code} language={node.language} title={node.title} />
        </div>
      )
    case 'Icon': {
      const Icon = resolveArtifactIcon(node.name)
      const sz = node.size === 'sm' ? iconSize.sm : node.size === 'lg' ? iconSize.lg : iconSize.md
      return (
        <span
          data-node-id={node.id}
          className={cn('inline-flex items-center gap-1.5', TONE_TEXT[node.tone ?? 'default'])}
        >
          <Icon className={sz} aria-hidden={!node.label} />
          {node.label && <span className="text-xs">{node.label}</span>}
        </span>
      )
    }
    case 'Badge': {
      const Icon = node.icon ? resolveArtifactIcon(node.icon) : null
      return (
        <span
          data-node-id={node.id}
          className={cn(
            'inline-flex w-fit items-center gap-1 rounded-pill px-2.5 py-0.5 text-xs font-medium',
            BADGE_STYLE[node.tone ?? 'neutral'],
          )}
        >
          {Icon && <Icon className={iconSize.xs} aria-hidden="true" />}
          {node.text}
        </span>
      )
    }
    case 'List': {
      const Tag = node.ordered ? 'ol' : 'ul'
      return (
        <Tag
          data-node-id={node.id}
          className={cn(
            'm-0 flex flex-col gap-1.5 text-sm',
            node.ordered ? 'list-decimal pl-5' : 'list-none pl-0',
          )}
        >
          {node.items.map((item, idx) => {
            if (typeof item === 'string') {
              return (
                <li key={idx} className={cn(!node.ordered && 'flex items-start gap-2')}>
                  {!node.ordered && (
                    <span
                      className="mt-2 h-1.5 w-1.5 shrink-0 rounded-pill bg-muted-foreground"
                      aria-hidden="true"
                    />
                  )}
                  <span>{item}</span>
                </li>
              )
            }
            const Icon = item.icon ? resolveArtifactIcon(item.icon) : null
            return (
              <li key={idx} className="flex items-start gap-2">
                {Icon ? (
                  <Icon
                    className={cn(iconSize.xs, 'mt-1 shrink-0 text-muted-foreground')}
                    aria-hidden="true"
                  />
                ) : (
                  !node.ordered && (
                    <span
                      className="mt-2 h-1.5 w-1.5 shrink-0 rounded-pill bg-muted-foreground"
                      aria-hidden="true"
                    />
                  )
                )}
                <div className="min-w-0 flex-1">
                  <div className="text-foreground">{item.text}</div>
                  {item.detail && <div className="text-xs text-muted-foreground">{item.detail}</div>}
                </div>
              </li>
            )
          })}
        </Tag>
      )
    }
    case 'Timeline':
      return (
        <ol data-node-id={node.id} className="m-0 flex list-none flex-col gap-3 border-l border-border pl-4">
          {node.items.map((item, idx) => {
            const dotClass =
              item.status === 'done'
                ? 'bg-accent'
                : item.status === 'current'
                  ? 'bg-info'
                  : item.status === 'warning'
                    ? 'bg-warning'
                    : item.status === 'danger'
                      ? 'bg-danger'
                      : 'bg-border-control'
            return (
              <li key={idx} className="relative flex flex-col gap-0.5">
                <span
                  className={cn(
                    'absolute top-1.5 -left-[21px] h-2.5 w-2.5 rounded-pill ring-2 ring-surface',
                    dotClass,
                  )}
                  aria-hidden="true"
                />
                <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                  <span className="font-mono tabular-nums">{item.time}</span>
                  <span className="text-sm font-medium text-foreground">{item.title}</span>
                </div>
                {item.description && <p className="m-0 text-xs text-muted-foreground">{item.description}</p>}
              </li>
            )
          })}
        </ol>
      )
    case 'Steps':
      return (
        <ol data-node-id={node.id} className="m-0 flex list-none flex-col gap-2 pl-0">
          {node.items.map((item, idx) => (
            <li key={idx} className="flex items-start gap-3">
              <span
                className={cn(
                  'mt-0.5 inline-flex shrink-0 items-center justify-center rounded-pill text-xs font-medium tabular-nums',
                  iconSize.md,
                  item.status === 'done'
                    ? 'bg-accent-soft text-accent-strong dark:text-accent'
                    : item.status === 'current'
                      ? 'bg-primary text-on-primary'
                      : 'bg-tonal text-muted-foreground',
                )}
              >
                {idx + 1}
              </span>
              <div className="min-w-0 flex-1">
                <div className="text-sm font-medium text-foreground">{item.title}</div>
                {item.description && <div className="text-xs text-muted-foreground">{item.description}</div>}
              </div>
            </li>
          ))}
        </ol>
      )
    case 'Metric': {
      const Icon = node.icon ? resolveArtifactIcon(node.icon) : null
      const formattedValue = typeof node.value === 'number' ? node.value.toLocaleString() : node.value
      const deltaClass =
        node.deltaTone === 'positive'
          ? 'text-positive'
          : node.deltaTone === 'negative'
            ? 'text-negative'
            : 'text-muted-foreground'
      return (
        <div data-node-id={node.id} className="flex min-w-0 flex-col gap-1.5">
          <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
            {Icon && <Icon className={iconSize.xs} aria-hidden="true" />}
            <span className="truncate">{node.label}</span>
          </div>
          <div className="flex flex-wrap items-baseline gap-1.5">
            <span className="font-sans text-[1.65rem] leading-tight font-medium tracking-tight tabular-nums text-foreground">
              {formattedValue}
            </span>
            {node.unit && <span className="text-xs text-muted-foreground">{node.unit}</span>}
            {node.delta && (
              <span className={cn('ml-1 text-xs font-medium tabular-nums', deltaClass)}>{node.delta}</span>
            )}
          </div>
          {node.description && <p className="m-0 text-xs text-muted-foreground">{node.description}</p>}
        </div>
      )
    }
    case 'Progress': {
      const max = node.max ?? 100
      const pct = Math.min(100, Math.max(0, (node.value / max) * 100))
      return (
        <div data-node-id={node.id} className="flex min-w-0 flex-col gap-1.5">
          <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
            <span className="truncate font-medium text-foreground">{node.label}</span>
            {(node.showValue ?? true) && (
              <span className="text-xs tabular-nums text-muted-foreground">
                {node.value.toLocaleString()}/{max.toLocaleString()}
                {node.unit ? ` ${node.unit}` : ''} ({pct.toFixed(0)}%)
              </span>
            )}
          </div>
          <div
            role="progressbar"
            aria-label={node.label}
            aria-valuemin={0}
            aria-valuemax={max}
            aria-valuenow={node.value}
            className="h-1 w-full overflow-hidden rounded-pill bg-tonal"
          >
            <div
              className={cn('h-full rounded-pill transition-[width]', PROGRESS_FILL[node.tone ?? 'accent'])}
              style={{ width: `${pct}%` }}
            />
          </div>
        </div>
      )
    }
    case 'Table':
      return (
        <div data-node-id={node.id} className="min-w-0 overflow-x-auto">
          <table className="w-full border-collapse text-sm">
            {node.caption && (
              <caption className="pb-3 text-left text-module text-foreground">{node.caption}</caption>
            )}
            <thead>
              <tr className="border-b border-border text-xs text-muted-foreground">
                {node.columns.map((col) => (
                  <th
                    key={col.key}
                    className={cn(
                      'px-3 py-2 font-medium whitespace-nowrap',
                      col.align === 'right'
                        ? 'text-right'
                        : col.align === 'center'
                          ? 'text-center'
                          : 'text-left',
                    )}
                  >
                    {col.label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {node.rows.map((row, ri) => (
                <tr key={ri} className="border-b border-border/70 last:border-b-0">
                  {node.columns.map((col) => {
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
                    return (
                      <td
                        key={col.key}
                        className={cn(
                          'px-3 py-2',
                          col.align === 'right'
                            ? 'text-right tabular-nums'
                            : col.align === 'center'
                              ? 'text-center'
                              : 'text-left',
                        )}
                      >
                        {display}
                      </td>
                    )
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )
    case 'Chart':
      return (
        <div data-node-id={node.id} className="min-w-0 pt-1">
          <Suspense fallback={<div className="h-64 rounded-control bg-tonal/60" aria-busy="true" />}>
            <LazyEChartsRenderer spec={node.spec} height={205} />
          </Suspense>
        </div>
      )
    case 'Chat':
      return <ComponentChat key={node.id} id={node.id} title={node.title} />
    case 'Html': {
      const accent = theme.accent && /^#[a-fA-F0-9]{6}$/.test(theme.accent) ? theme.accent : 'inherit'
      const css =
        '<style>:root{--artifact-accent:' +
        accent +
        ';color-scheme:' +
        (theme.mode === 'dark' ? 'dark' : 'light') +
        '}</style>'
      return (
        <div data-node-id={node.id} className="min-w-0">
          <HtmlNodePreview html={injectPreviewStyle(node.content, css)} className="h-64 w-full border-0" />
        </div>
      )
    }
    case 'ChatSnapshot':
      return (
        <section data-node-id={node.id} className="space-y-3 border-l border-border pl-4">
          <h3 className="text-sm text-muted-foreground">对话摘录</h3>
          {node.messages.map((m, i) => (
            <div key={i} className="whitespace-pre-wrap break-words">
              <strong className="mr-3">{m.role === 'user' ? '用户' : '助手'}</strong>
              {m.text}
            </div>
          ))}
        </section>
      )
    case 'Svg':
      return (
        <div
          data-node-id={node.id}
          className="overflow-hidden rounded-control border border-border bg-surface"
        >
          <SvgPreview
            title={node.title ?? 'SVG 插图'}
            content={node.content}
            compact
            height={node.height ?? 240}
          />
        </div>
      )
  }
}

export interface MarqueeNodeBox {
  id: string
  left: number
  top: number
  right: number
  bottom: number
}

export interface MarqueeRect {
  x1: number
  y1: number
  x2: number
  y2: number
}

/**
 * Pure zoomed marquee hit-test (C01): returns IDs of all Composition nodes whose boxes intersect
 * the user's marquee selection rectangle under arbitrary canvas zoom (`scale > 0`).
 */
export function selectNodesInMarquee(
  boxes: MarqueeNodeBox[],
  marquee: MarqueeRect,
  zoom = 1,
  rootId?: string | null,
): string[] {
  const safeZoom = zoom > 0 ? zoom : 1
  const minX = Math.min(marquee.x1, marquee.x2) / safeZoom
  const maxX = Math.max(marquee.x1, marquee.x2) / safeZoom
  const minY = Math.min(marquee.y1, marquee.y2) / safeZoom
  const maxY = Math.max(marquee.y1, marquee.y2) / safeZoom
  const hits: string[] = []
  for (const b of boxes) {
    if (rootId && b.id === rootId) continue
    const bl = b.left / safeZoom
    const br = b.right / safeZoom
    const bt = b.top / safeZoom
    const bb = b.bottom / safeZoom
    if (br >= minX && bl <= maxX && bb >= minY && bt <= maxY) {
      hits.push(b.id)
    }
  }
  return hits
}

export interface CompositionRendererProps {
  spec: CompositionSpec
  selectedNodeIds?: string[]
  lockedNodeIds?: string[]
  stylePatch?: Record<string, unknown> | null
  onSelectionChange?: (nodeIds: string[]) => void
  onApplyVisualPatch?: (patch: CompositionVisualPatch) => void
  onNodeOp?: (op: VisualNodeOperation) => void
}

export function CompositionRenderer({
  spec,
  selectedNodeIds = [],
  lockedNodeIds = [],
  stylePatch = null,
  onSelectionChange,
  onNodeOp,
}: CompositionRendererProps) {
  const [variant, setVariant] = useState('')
  const [zoom, setZoom] = useState(1)
  const [marquee, setMarquee] = useState<MarqueeRect | null>(null)
  const [dragNodeId, setDragNodeId] = useState<string | null>(null)
  const canvasRef = useRef<HTMLDivElement>(null)
  const preview = spec.variants?.get(variant)
  const active = preview ?? spec
  const selectionAttr = selectedNodeIds.length > 0 ? selectedNodeIds.join(',') : undefined
  const patchTone =
    stylePatch && typeof stylePatch.tone === 'string' ? stylePatch.tone : undefined
  const primarySelectedId = selectedNodeIds[0] ?? null
  const primaryLocked = primarySelectedId ? lockedNodeIds.includes(primarySelectedId) : false

  const handleCanvasMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!onSelectionChange || e.button !== 0) return
    const target = (e.target as HTMLElement | null)?.closest<HTMLElement>('[data-node-id]')
    // The root Page wraps the whole canvas, so only non-root nodes block marquee selection.
    if (target && target.dataset.nodeId !== active.root.id) return
    const bounds = canvasRef.current?.getBoundingClientRect()
    if (!bounds) return
    const x = e.clientX - bounds.left
    const y = e.clientY - bounds.top
    setMarquee({ x1: x, y1: y, x2: x, y2: y })
  }

  const handleCanvasMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!marquee) return
    const bounds = canvasRef.current?.getBoundingClientRect()
    if (!bounds) return
    setMarquee((prev) => (prev ? { ...prev, x2: e.clientX - bounds.left, y2: e.clientY - bounds.top } : null))
  }

  const handleCanvasMouseUp = () => {
    if (!marquee || !onSelectionChange) {
      setMarquee(null)
      return
    }
    const container = canvasRef.current
    if (container && Math.abs(marquee.x2 - marquee.x1) >= 6 && Math.abs(marquee.y2 - marquee.y1) >= 6) {
      const cBounds = container.getBoundingClientRect()
      const els = Array.from(container.querySelectorAll<HTMLElement>('[data-node-id]'))
      const boxes: MarqueeNodeBox[] = els
        .map((el) => {
          const r = el.getBoundingClientRect()
          return {
            id: el.dataset.nodeId ?? '',
            left: r.left - cBounds.left,
            top: r.top - cBounds.top,
            right: r.right - cBounds.left,
            bottom: r.bottom - cBounds.top,
          }
        })
        .filter((b) => Boolean(b.id) && b.id !== active.root.id)
      const hits = selectNodesInMarquee(boxes, marquee, zoom, active.root.id)
      onSelectionChange(hits)
    }
    setMarquee(null)
  }

  const tree = (
    <div className="flex flex-col">
      {onSelectionChange && (
        <div
          role="toolbar"
          aria-label="画布缩放与节点操控"
          className="flex flex-wrap items-center justify-between gap-2 border-b border-border/60 bg-tonal/40 px-3 py-1.5 text-xs"
        >
          <div className="flex items-center gap-1.5">
            <span className="text-muted-foreground">画布缩放</span>
            <select
              aria-label="Composition 缩放比例"
              value={String(zoom)}
              onChange={(e) => setZoom(Number(e.target.value) || 1)}
              className="rounded-sm border border-border bg-surface px-1.5 py-0.5 text-xs text-foreground"
            >
              <option value="0.5">50%</option>
              <option value="0.75">75%</option>
              <option value="1">100%</option>
              <option value="1.25">125%</option>
              <option value="1.5">150%</option>
            </select>
            <span className="text-muted-foreground">
              {selectedNodeIds.length > 0
                ? `已选 ${selectedNodeIds.length} 个节点（Shift 多选 / 空白拖拽框选）`
                : '点选节点、Shift 多选或在空白处拖拽框选'}
            </span>
          </div>
          {primarySelectedId && onNodeOp && (
            <div className="flex items-center gap-1.5">
              {primaryLocked && (
                <span className="rounded-sm bg-warning-soft px-1.5 py-0.5 text-warning">已锁定</span>
              )}
              <button
                type="button"
                disabled={primaryLocked}
                aria-label="缩放所选节点尺寸"
                onClick={() =>
                  onNodeOp({
                    op: 'resize',
                    nodeId: primarySelectedId,
                    parentId: null,
                    index: null,
                    rect: { x: 0, y: 0, width: 420, height: 120 },
                    locked: null,
                  })
                }
                className="rounded-sm border border-border bg-surface px-1.5 py-0.5 text-foreground hover:bg-tonal-hover disabled:opacity-40"
              >
                缩放手柄 +
              </button>
            </div>
          )}
        </div>
      )}
      <div
        ref={canvasRef}
        data-selected-nodes={selectionAttr}
        data-style-patch-tone={patchTone}
        data-canvas-zoom={String(zoom)}
        onMouseDown={handleCanvasMouseDown}
        onMouseMove={handleCanvasMouseMove}
        onMouseUp={handleCanvasMouseUp}
        onDragStart={(e) => {
          if (!onNodeOp) return
          const target = (e.target as HTMLElement | null)?.closest<HTMLElement>('[data-node-id]')
          const id = target?.dataset.nodeId
          if (!id || lockedNodeIds.includes(id)) {
            e.preventDefault()
            return
          }
          setDragNodeId(id)
        }}
        onDragOver={(e) => {
          if (dragNodeId && onNodeOp) e.preventDefault()
        }}
        onDrop={(e) => {
          if (!dragNodeId || !onNodeOp) return
          const target = (e.target as HTMLElement | null)?.closest<HTMLElement>('[data-node-id]')
          const dropId = target?.dataset.nodeId
          setDragNodeId(null)
          if (dropId && dropId !== dragNodeId && !lockedNodeIds.includes(dragNodeId)) {
            onNodeOp({
              op: 'move',
              nodeId: dragNodeId,
              parentId: active.root.id,
              index: 0,
              rect: null,
              locked: null,
            })
          }
        }}
        onClick={(e) => {
          if (!onSelectionChange) return
          const target = (e.target as HTMLElement | null)?.closest<HTMLElement>('[data-node-id]')
          const id = target?.dataset.nodeId
          if (!id || id === active.root.id) return
          const next = e.shiftKey
            ? selectedNodeIds.includes(id)
              ? selectedNodeIds.filter((n) => n !== id)
              : [...selectedNodeIds, id]
            : [id]
          onSelectionChange(next)
        }}
        className="relative"
      >
        <div style={{ transform: `scale(${zoom})`, transformOrigin: '0 0' }}>
          <RenderNode node={active.root} />
        </div>
        {marquee && (
          <div
            aria-hidden="true"
            style={{
              left: `${Math.min(marquee.x1, marquee.x2)}px`,
              top: `${Math.min(marquee.y1, marquee.y2)}px`,
              width: `${Math.abs(marquee.x2 - marquee.x1)}px`,
              height: `${Math.abs(marquee.y2 - marquee.y1)}px`,
            }}
            className="pointer-events-none absolute border border-accent bg-accent-soft/30"
          />
        )}
      </div>
    </div>
  )
  const t = active.theme
  if (!t) return tree
  return (
    <>
      {!!spec.variants?.size && (
        <div className="flex items-center gap-2 border-b border-border p-3 text-sm">
          <label>
            预览方案{' '}
            <select
              value={preview ? variant : ''}
              onChange={(e) => setVariant(e.target.value)}
              className="rounded-control bg-tonal px-2 py-1"
            >
              <option value="">当前作品</option>
              {[...spec.variants.keys()].map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </select>
          </label>
          {preview && <span className="text-muted-foreground">在主对话中说「采用{variant}」</span>}
        </div>
      )}
      <ArtworkTheme.Provider value={t}>
        <div
          data-artwork=""
          data-theme={t.mode}
          className={cn(
            'bg-surface text-foreground',
            t.font === 'serif' && 'font-serif',
            t.width === 'narrow' && 'mx-auto max-w-prose',
            t.spacing === 'compact' && '[&>article]:gap-3',
            t.radius === 'square' && '[&_*]:rounded-none',
          )}
          style={{
            ...{ '--color-accent': t.accent },
            borderTop: t.accent ? '3px solid ' + t.accent : undefined,
          }}
        >
          {preview ? <ChatScope.Provider value={null}>{tree}</ChatScope.Provider> : tree}
        </div>
      </ArtworkTheme.Provider>
    </>
  )
}
