import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { ArrowClockwiseIcon, CodeIcon, CornersOutIcon, MinusIcon, PlusIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { sanitizeArtifact } from './sanitize'
import {
  SVG_FIT_LABEL,
  SVG_MISSING_DIMENSIONS_MESSAGE,
  SVG_ZOOM_STEPS,
  resolveSvgViewportState,
  stepSvgZoom,
  type SvgViewportMetrics,
  type SvgZoomMode,
} from './svg-preview-state'

type CanvasBackdrop = 'plain' | 'dots' | 'checker' | 'dark'

const BACKDROP_OPTIONS: ReadonlyArray<{
  id: CanvasBackdrop
  label: string
  swatchClass: string
}> = [
  { id: 'plain', label: '纯白画布', swatchClass: 'canvas-bg-plain' },
  { id: 'dots', label: '点阵网格', swatchClass: 'canvas-bg-dots' },
  { id: 'checker', label: '透明棋盘格', swatchClass: 'canvas-bg-checker' },
  { id: 'dark', label: '暗色画布', swatchClass: 'canvas-bg-dark' },
]

function parseSvgLength(raw: string): number | null {
  const match = /^\s*([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)\s*(px|pt|pc|cm|mm|in)?\s*$/i.exec(raw)
  if (!match) return null
  const num = Number(match[1])
  if (!Number.isFinite(num) || num <= 0) return null
  const unit = (match[2] ?? 'px').toLowerCase()
  const scale = unit === 'pt' ? 96 / 72
    : unit === 'pc' ? 16
      : unit === 'cm' ? 96 / 2.54
        : unit === 'mm' ? 96 / 25.4
          : unit === 'in' ? 96
            : 1
  return num * scale
}

export function parseSvgDimensions(content: string): { width: number; height: number } {
  const numToken = '[+-]?(?:\\d+\\.?\\d*|\\.\\d+)(?:[eE][+-]?\\d+)?'
  const vbRe = new RegExp(
    `viewBox\\s*=\\s*["']\\s*${numToken}[\\s,]+${numToken}[\\s,]+(${numToken})[\\s,]+(${numToken})\\s*["']`,
    'i',
  )
  const vb = vbRe.exec(content)
  if (vb) {
    const w = Number(vb[1])
    const h = Number(vb[2])
    if (Number.isFinite(w) && Number.isFinite(h) && w > 0 && h > 0) {
      return { width: w, height: h }
    }
  }
  const svgTag = /<svg\b[^>]*>/i.exec(content)?.[0] ?? content
  const wAttr = /\bwidth\s*=\s*["']([^"']+)["']/i.exec(svgTag)
  const hAttr = /\bheight\s*=\s*["']([^"']+)["']/i.exec(svgTag)
  const w = wAttr ? parseSvgLength(wAttr[1]) : null
  const h = hAttr ? parseSvgLength(hAttr[1]) : null
  return {
    width: w ?? 640,
    height: h ?? 360,
  }
}

export interface SvgPreviewProps {
  title: string
  content: string
  compact?: boolean
  height?: number
  previewKey?: string | number
  onViewSource?: () => void
  onRetry?: () => void
  onLoad?: () => void
  onSanitizeError?: (reason: string) => void
}

/**
 * Isolated SVG preview with a bottom-right frosted-glass floating toolbar for
 * pure-frontend backdrop switching and zoom/fit controls.
 * Preserves internal `#id` gradients, clip paths, and masks inside `sandbox=""` iframe.
 */
export function SvgPreview({
  title,
  content,
  compact = false,
  height,
  previewKey,
  onViewSource,
  onRetry,
  onLoad,
  onSanitizeError,
}: SvgPreviewProps) {
  const [zoom, setZoom] = useState<SvgZoomMode>('fit')
  const [backdrop, setBackdrop] = useState<CanvasBackdrop>('plain')
  const [containerSize, setContainerSize] = useState<SvgViewportMetrics>({ width: 0, height: 0 })
  const viewportRef = useRef<HTMLDivElement>(null)
  const sanitized = useMemo(() => sanitizeArtifact(content, 'svg'), [content])
  const viewport = useMemo(
    () => resolveSvgViewportState(content, zoom, containerSize),
    [content, zoom, containerSize],
  )

  useEffect(() => {
    if (!sanitized.safe) {
      onSanitizeError?.('无法预览此 SVG，已切换为源码显示。')
    }
  }, [sanitized.safe, content, previewKey, onSanitizeError])

  useLayoutEffect(() => {
    const el = viewportRef.current
    if (!el) return
    const update = () => {
      const rect = el.getBoundingClientRect()
      setContainerSize((prev) =>
        Math.abs(prev.width - rect.width) < 0.5 && Math.abs(prev.height - rect.height) < 0.5
          ? prev
          : { width: rect.width, height: rect.height },
      )
    }
    update()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(update)
    observer.observe(el)
    return () => observer.disconnect()
  }, [sanitized.safe])

  if (!sanitized.safe) {
    return (
      <div className="flex h-full flex-col gap-3 p-4">
        <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-control bg-warning-soft px-3 py-2 text-xs text-warning">
          <span>无法预览此 SVG，已切换为源码显示。</span>
          {onRetry && (
            <button type="button" onClick={onRetry} className={buttonClass('tonal', 'sm', 'h-6 px-2 text-xs')}>
              <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
              重新预览
            </button>
          )}
        </div>
        <pre className="m-0 flex-1 overflow-auto rounded-control border border-border bg-surface p-3 font-mono text-sm whitespace-pre-wrap">
          {content}
        </pre>
      </div>
    )
  }

  const handleStepZoom = (dir: -1 | 1) => {
    setZoom((current) => stepSvgZoom(current, dir))
  }

  const minZoom = SVG_ZOOM_STEPS[0]
  const maxZoom = SVG_ZOOM_STEPS[SVG_ZOOM_STEPS.length - 1]
  const isFit = zoom === 'fit'

  const iframeStyle: React.CSSProperties =
    isFit || viewport.iframeWidthPx === null || viewport.iframeHeightPx === null
      ? { width: '100%', height: height ? `${height}px` : '100%' }
      : {
          width: `${viewport.iframeWidthPx}px`,
          height: `${viewport.iframeHeightPx}px`,
          flexShrink: 0,
        }

  const backdropClass = BACKDROP_OPTIONS.find((item) => item.id === backdrop)?.swatchClass ?? 'canvas-bg-plain'

  return (
    <div
      className="relative flex flex-col"
      style={compact ? { height: height ? `${height + 36}px` : '280px' } : { height: '100%' }}
    >
      {viewport.showDimensionError && (
        <div
          role="alert"
          className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-warning-border bg-warning-soft px-3 py-2 text-xs text-warning"
        >
          <span>{viewport.dimensionMessage ?? SVG_MISSING_DIMENSIONS_MESSAGE}</span>
          <div className="flex shrink-0 items-center gap-1.5">
            {onViewSource && (
              <button
                type="button"
                onClick={onViewSource}
                className={buttonClass('tonal', 'sm', 'h-6 px-2 text-xs')}
              >
                <CodeIcon className={iconSize.xs} aria-hidden="true" />
                查看源码
              </button>
            )}
            {onRetry && (
              <button
                type="button"
                onClick={onRetry}
                className={buttonClass('tonal', 'sm', 'h-6 px-2 text-xs')}
              >
                <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                重新预览
              </button>
            )}
          </div>
        </div>
      )}

      <div
        ref={viewportRef}
        className={cn(
          'flex min-h-0 flex-1 transition-colors',
          viewport.scrollable ? 'overflow-auto' : 'overflow-hidden',
          backdropClass,
        )}
      >
        <iframe
          key={previewKey}
          title={title}
          sandbox=""
          referrerPolicy="no-referrer"
          srcDoc={sanitized.srcDoc}
          onLoad={onLoad}
          style={iframeStyle}
          className="m-auto block min-h-0 min-w-0 border-0 bg-transparent"
        />
      </div>

      {/* Bottom-right frosted glass floating canvas toolbar */}
      <div
        role="toolbar"
        aria-label="画布视图控制"
        className="canvas-floating-bar absolute right-4 bottom-4 z-sticky flex items-center gap-1 rounded-pill px-2 py-1 text-xs text-muted-foreground"
      >
        <div className="flex items-center gap-1 pr-1" role="group" aria-label="画布底纹">
          {BACKDROP_OPTIONS.map((opt) => {
            const active = backdrop === opt.id
            return (
              <button
                key={opt.id}
                type="button"
                aria-label={opt.label}
                aria-pressed={active}
                title={opt.label}
                onClick={() => setBackdrop(opt.id)}
                className={cn(
                  'inline-flex items-center justify-center rounded-pill border transition-transform motion-press',
                  iconSize.md,
                  opt.swatchClass,
                  active
                    ? 'scale-105 border-foreground ring-1 ring-border-control/40'
                    : 'border-border-control/60 opacity-80 hover:opacity-100',
                )}
              />
            )
          })}
        </div>

        <span className="h-3.5 w-px bg-border" aria-hidden="true" />

        <div className="flex items-center gap-0.5 pl-0.5">
          <button
            type="button"
            disabled={typeof zoom === 'number' && zoom <= minZoom}
            onClick={() => handleStepZoom(-1)}
            aria-label="缩小画布"
            title="缩小"
            className={cn(
              'inline-flex items-center justify-center rounded-pill text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground disabled:cursor-not-allowed disabled:opacity-(--opacity-disabled)',
              iconSize.lg,
            )}
          >
            <MinusIcon className={iconSize.xs} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={() => setZoom(1)}
            aria-label={isFit ? `当前${SVG_FIT_LABEL}，点击重置为 100%` : '重置为 100%'}
            title={isFit ? `当前${SVG_FIT_LABEL}，点击重置为 100%` : '点击重置 100%'}
            className={cn(
              'inline-flex h-6 min-w-11 items-center justify-center rounded-pill px-1.5 font-mono text-xs tabular-nums motion-press hover:bg-tonal-hover hover:text-foreground',
              zoom === 1 && 'bg-tonal-selected font-medium text-foreground',
            )}
          >
            {viewport.label}
          </button>
          <button
            type="button"
            disabled={typeof zoom === 'number' && zoom >= maxZoom}
            onClick={() => handleStepZoom(1)}
            aria-label="放大画布"
            title="放大"
            className={cn(
              'inline-flex items-center justify-center rounded-pill text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground disabled:cursor-not-allowed disabled:opacity-(--opacity-disabled)',
              iconSize.lg,
            )}
          >
            <PlusIcon className={iconSize.xs} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={() => setZoom('fit')}
            aria-label="适应画布"
            title="适应画布"
            aria-pressed={viewport.fitPressed}
            className={cn(
              'inline-flex items-center justify-center rounded-pill text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground',
              iconSize.lg,
              viewport.fitPressed && 'bg-tonal-selected text-foreground',
            )}
          >
            <CornersOutIcon className={iconSize.xs} aria-hidden="true" />
          </button>
        </div>
      </div>
    </div>
  )
}
