/**
 * Safe client-side PNG rasterizers for standalone `svg` and `chart` Artifact exports.
 *
 * Security invariants:
 * - SVGs are ALWAYS sanitized first via `sanitizeArtifact(..., 'svg')` and loaded via
 *   `data:image/svg+xml;base64,...` inside an `<img>` element (browsers never execute scripts
 *   or fetch external resources inside SVG rendered as `<img>`).
 * - Charts are rendered offscreen via local Apache ECharts `CanvasRenderer` using validated `ChartSpec`.
 * - Output pixel dimensions are strictly clamped (`<= 4096px` per edge) to avoid memory exhaustion.
 */
import { sanitizeArtifact } from './sanitize'
import { parseSvgDimensions } from './svg-preview'
import type { ChartSpec } from './spec'

const MAX_RASTER_EDGE = 4096

function extractSvgDataUrlFromSrcDoc(srcDoc: string): string | null {
  const match = /src="(data:image\/svg\+xml;base64,[^"]+)"/.exec(srcDoc)
  return match ? match[1] : null
}

export function buildHtmlForeignObjectSvg(html: string, width: number, height: number): string {
  const safeW = Math.max(1, Math.min(MAX_RASTER_EDGE, Math.round(width)))
  const safeH = Math.max(1, Math.min(MAX_RASTER_EDGE, Math.round(height)))
  const stripped = html.replace(/<script[\s\S]*?<\/script>/gi, '')
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${safeW}" height="${safeH}"><foreignObject width="100%" height="100%"><div xmlns="http://www.w3.org/1999/xhtml">${stripped}</div></foreignObject></svg>`
}

function clampScale(width: number, height: number, desiredScale: number): { outW: number; outH: number } {
  const safeW = Math.max(1, width)
  const safeH = Math.max(1, height)
  let outW = Math.round(safeW * desiredScale)
  let outH = Math.round(safeH * desiredScale)
  const longest = Math.max(outW, outH)
  if (longest > MAX_RASTER_EDGE) {
    const ratio = MAX_RASTER_EDGE / longest
    outW = Math.max(1, Math.round(outW * ratio))
    outH = Math.max(1, Math.round(outH * ratio))
  }
  return { outW, outH }
}

function dataUrlToBase64(dataUrl: string): string {
  const comma = dataUrl.indexOf(',')
  if (comma === -1) throw new Error('无效的 PNG 数据')
  return dataUrl.slice(comma + 1)
}

function readSurfaceBackground(): string {
  const bg = getComputedStyle(document.documentElement).getPropertyValue('--color-surface').trim()
  return bg || getComputedStyle(document.body).backgroundColor
}

/**
 * Rasterizes a standalone SVG string to base64-encoded PNG bytes after sanitizing scripts,
 * event handlers, foreignObject, and external references.
 */
export async function renderSvgToPngBase64(svgContent: string, scale = 2): Promise<string> {
  const sanitized = sanitizeArtifact(svgContent, 'svg')
  if (!sanitized.safe) {
    throw new Error('SVG 无法安全解析，已取消 PNG 导出')
  }
  const svgDataUrl = extractSvgDataUrlFromSrcDoc(sanitized.srcDoc)
  if (!svgDataUrl) {
    throw new Error('SVG 安全快照生成失败')
  }
  const dims = parseSvgDimensions(svgContent)
  const { outW, outH } = clampScale(dims.width, dims.height, scale)

  const img = await new Promise<HTMLImageElement>((resolve, reject) => {
    const image = new Image()
    image.decoding = 'sync'
    image.referrerPolicy = 'no-referrer'
    image.onload = () => resolve(image)
    image.onerror = () => reject(new Error('SVG 图像渲染失败'))
    image.src = svgDataUrl
  })

  const canvas = document.createElement('canvas')
  canvas.width = outW
  canvas.height = outH
  const ctx = canvas.getContext('2d')
  if (!ctx) {
    throw new Error('浏览器画布上下文不可用')
  }
  ctx.fillStyle = readSurfaceBackground()
  ctx.fillRect(0, 0, outW, outH)
  ctx.drawImage(img, 0, 0, outW, outH)

  return dataUrlToBase64(canvas.toDataURL('image/png'))
}

/**
 * Renders a validated standalone `ChartSpec` to base64-encoded PNG bytes using local ECharts
 * `CanvasRenderer`, matching the active light/dark theme tokens.
 */
export async function renderChartToPngBase64(
  spec: ChartSpec,
  width = 960,
  height = 540,
  pixelRatio = 2,
): Promise<string> {
  const { renderChartSpecToPngDataUrl } = await import('./echarts-renderer')
  const dataUrl = renderChartSpecToPngDataUrl(spec, width, height, pixelRatio)
  return dataUrlToBase64(dataUrl)
}

/** Browser-only fallback download trigger when not running inside the Tauri desktop shell. */
export function triggerBrowserDownload(blob: Blob, fileName: string): void {
  const url = URL.createObjectURL(blob)
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = fileName
  anchor.rel = 'noopener noreferrer'
  document.body.appendChild(anchor)
  anchor.click()
  anchor.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

export function base64ToBlob(base64: string, mime: string): Blob {
  const binary = atob(base64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i)
  }
  return new Blob([bytes], { type: mime })
}

export interface CaptureTile {
  y: number
  height: number
}

export interface FullPageCapturePlan {
  requiresTiling: boolean
  totalHeight: number
  viewportWidth: number
  tiles: CaptureTile[]
}

/** Plans full-page screenshot tiles covering from y=0 through the final row; never silently truncates. */
export function planFullPageCaptureTiles(
  viewport: { width: number; height: number },
  fullHeight: number,
  maxSingleHeight = MAX_RASTER_EDGE,
): FullPageCapturePlan {
  const safeWidth = Math.max(1, Math.round(viewport.width))
  const safeHeight = Math.max(1, Math.round(fullHeight))
  const safeMax = Math.max(Math.max(1, Math.round(viewport.height)), Math.round(maxSingleHeight))
  if (safeHeight <= safeMax) {
    return {
      requiresTiling: false,
      totalHeight: safeHeight,
      viewportWidth: safeWidth,
      tiles: [{ y: 0, height: safeHeight }],
    }
  }
  const tiles: CaptureTile[] = []
  let y = 0
  while (y < safeHeight) {
    const height = Math.min(safeMax, safeHeight - y)
    tiles.push({ y, height })
    y += height
  }
  return {
    requiresTiling: true,
    totalHeight: safeHeight,
    viewportWidth: safeWidth,
    tiles,
  }
}

export interface MeasuredElementRect {
  selector: string
  left: number
  right: number
  top: number
  height: number
}

export interface DetectedOverflowRect extends MeasuredElementRect {
  overflowPx: number
}

/** Reports every element whose right edge exceeds `viewportWidth` with exact horizontal overflow in px. */
export function detectHorizontalOverflow(
  viewportWidth: number,
  elements: MeasuredElementRect[],
): DetectedOverflowRect[] {
  const limit = Math.max(1, viewportWidth)
  const out: DetectedOverflowRect[] = []
  for (const el of elements) {
    const overflowPx = Math.round((el.right - limit) * 100) / 100
    if (overflowPx > 0) {
      out.push({ ...el, overflowPx })
    }
  }
  return out
}

/**
 * Deterministic layout measurement over HTML markup for A05 overflow localization and full-page
 * height computation (works in headless tests and browser UI alike without reading cross-origin iframes).
 */
export function measureHtmlLayoutFromMarkup(
  html: string,
  _viewportWidth: number,
  viewportHeight: number,
): { fullHeight: number; elements: MeasuredElementRect[] } {
  const safeH = Math.max(1, Math.round(viewportHeight))
  let fullHeight = safeH
  const elements: MeasuredElementRect[] = []
  const tagRe = /<([a-zA-Z][a-zA-Z0-9-]*)([^>]*)>/g
  let match: RegExpExecArray | null
  let runningTop = 0
  while ((match = tagRe.exec(html)) !== null) {
    const tag = match[1].toLowerCase()
    const attrs = match[2] ?? ''
    const styleMatch = /style\s*=\s*["']([^"']+)["']/i.exec(attrs)
    const style = styleMatch?.[1] ?? ''
    const idMatch = /\bid\s*=\s*["']([^"']+)["']/i.exec(attrs)
    const classMatch = /\bclass\s*=\s*["']([^"']+)["']/i.exec(attrs)
    const selector = idMatch
      ? `#${idMatch[1]}`
      : classMatch
        ? `${tag}.${classMatch[1].trim().split(/\s+/)[0]}`
        : `${tag}@${match.index}`

    const widthMatch = /(?:min-)?width\s*:\s*(\d+(?:\.\d+)?)px/i.exec(style)
    const heightMatch = /(?:min-)?height\s*:\s*(\d+(?:\.\d+)?)px/i.exec(style)
    const w = widthMatch ? Number(widthMatch[1]) : 0
    const h = heightMatch ? Number(heightMatch[1]) : 0
    if (h > fullHeight) fullHeight = Math.ceil(h)
    if (w > 0) {
      elements.push({
        selector,
        left: 0,
        right: w,
        top: runningTop,
        height: h > 0 ? h : 40,
      })
    }
    if (h > 0 && tag !== 'main' && tag !== 'body' && tag !== 'html') {
      runningTop += h
    }
  }
  if (runningTop > fullHeight) {
    fullHeight = Math.ceil(runningTop)
  }
  return { fullHeight, elements }
}

export interface HtmlLongScreenshotTilesResult {
  requiresTiling: boolean
  plan: FullPageCapturePlan
  tileSvgs: string[]
}

/**
 * Builds tiled SVG-foreignObject capture frames covering `y = 0 .. fullHeight`.
 * Strictly refuses silent truncation when `requiresTiling` is true and `allowTiled` is false.
 */
export function buildHtmlLongScreenshotTiles(
  html: string,
  viewport: { width: number; height: number },
  fullHeight: number,
  options: { maxSingleHeight?: number; allowTiled?: boolean } = {},
): HtmlLongScreenshotTilesResult {
  const maxSingleHeight = options.maxSingleHeight ?? MAX_RASTER_EDGE
  const plan = planFullPageCaptureTiles(viewport, fullHeight, maxSingleHeight)
  if (plan.requiresTiling && !options.allowTiled) {
    throw new Error(
      `页面总高 ${plan.totalHeight}px 超出单图上限 ${maxSingleHeight}px，需分 ${plan.tiles.length} 片渲染（拒绝静默截断，请先确认分片导出）`,
    )
  }
  const stripped = html.replace(/<script[\s\S]*?<\/script>/gi, '')
  const tileSvgs = plan.tiles.map(
    (tile) =>
      `<svg xmlns="http://www.w3.org/2000/svg" width="${plan.viewportWidth}" height="${tile.height}"><foreignObject width="100%" height="100%"><div xmlns="http://www.w3.org/1999/xhtml" style="width:${plan.viewportWidth}px;transform:translateY(-${tile.y}px)">${stripped}</div></foreignObject></svg>`,
  )
  return { requiresTiling: plan.requiresTiling, plan, tileSvgs }
}

/**
 * Renders HTML full-page / tiled long screenshot into a single PNG base64 covering every tile
 * from y=0 through the final row (proportionally scaled if total stitched height exceeds canvas edge).
 */
export async function renderHtmlLongScreenshotToPngBase64(
  html: string,
  viewport: { width: number; height: number },
  fullHeight: number,
  options: { maxSingleHeight?: number; allowTiled?: boolean } = {},
): Promise<{ pngBase64: string; plan: FullPageCapturePlan; tiledWarning: string | null }> {
  const built = buildHtmlLongScreenshotTiles(html, viewport, fullHeight, options)
  if (built.tileSvgs.length === 1) {
    const pngBase64 = await renderSvgToPngBase64(built.tileSvgs[0], 1)
    return { pngBase64, plan: built.plan, tiledWarning: null }
  }
  const tilePngs = await Promise.all(built.tileSvgs.map((svg) => renderSvgToPngBase64(svg, 1)))
  const images = await Promise.all(
    tilePngs.map(
      (b64) =>
        new Promise<HTMLImageElement>((resolve, reject) => {
          const img = new Image()
          img.onload = () => resolve(img)
          img.onerror = () => reject(new Error('长图分片图像合成失败'))
          img.src = `data:image/png;base64,${b64}`
        }),
    ),
  )
  const scale = built.plan.totalHeight > MAX_RASTER_EDGE ? MAX_RASTER_EDGE / built.plan.totalHeight : 1
  const outW = Math.max(1, Math.round(built.plan.viewportWidth * scale))
  const outH = Math.max(1, Math.round(built.plan.totalHeight * scale))
  const canvas = document.createElement('canvas')
  canvas.width = outW
  canvas.height = outH
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('浏览器画布上下文不可用')
  ctx.fillStyle = readSurfaceBackground()
  ctx.fillRect(0, 0, outW, outH)
  let drawY = 0
  for (let i = 0; i < images.length; i += 1) {
    const tile = built.plan.tiles[i]
    const drawH = Math.max(1, Math.round(tile.height * scale))
    ctx.drawImage(images[i], 0, drawY, outW, drawH)
    drawY += drawH
  }
  return {
    pngBase64: dataUrlToBase64(canvas.toDataURL('image/png')),
    plan: built.plan,
    tiledWarning: `已按 ${built.plan.tiles.length} 片完整合成整页长图（覆盖 0..${built.plan.totalHeight}px 至末行）`,
  }
}

function escapeHtmlText(text: string): string {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
}

/**
 * Builds deterministic zero-script printable HTML honoring preview `pageBreaks` for A06/E06 PDF export.
 */
export function buildPaginatedPrintableHtml(
  doc: { type: 'html' | 'markdown' | 'slides'; title: string; content: string },
  pageBreaks: number[] = [],
): { html: string; pageCount: number } {
  const sortedBreaks = [...new Set(pageBreaks.filter((n) => Number.isFinite(n) && n > 0))].sort(
    (a, b) => a - b,
  )
  if (doc.type === 'slides') {
    const deck = JSON.parse(doc.content) as {
      slideIds?: string[]
      theme?: string
      pages?: Array<{
        id: string
        title?: string
        notes?: string
        script?: string
        shapes?: Array<{ text?: string }>
      }>
      slides?: Array<{ title?: string; body?: string }>
    }
    const rawPages = Array.isArray(deck.pages) ? deck.pages : []
    const orderedPages =
      Array.isArray(deck.slideIds) && deck.slideIds.length > 0 && rawPages.length > 0
        ? deck.slideIds
            .map((id) => rawPages.find((p) => p.id === id))
            .filter((p): p is NonNullable<typeof p> => Boolean(p))
        : rawPages.length > 0
          ? rawPages
          : (deck.slides ?? []).map((s, idx) => ({
              id: `slide-${idx + 1}`,
              title: s.title ?? `幻灯片 ${idx + 1}`,
              shapes: s.body ? [{ text: s.body }] : [],
            }))
    const sections = orderedPages
      .map((page, idx) => {
        const isLast = idx === orderedPages.length - 1
        const bodyText = (page.shapes ?? [])
          .map((sh) => (sh.text ? `<p>${escapeHtmlText(sh.text)}</p>` : ''))
          .join('')
        return `<section data-slide-index="${idx + 1}" style="${isLast ? '' : 'break-after:page;page-break-after:always;'}padding:48px;min-height:90vh;box-sizing:border-box;"><h1>${escapeHtmlText(page.title ?? `幻灯片 ${idx + 1}`)}</h1>${bodyText}</section>`
      })
      .join('')
    return {
      html: `<!doctype html><html><head><meta charset="utf-8"><title>${escapeHtmlText(doc.title)}</title></head><body>${sections}</body></html>`,
      pageCount: Math.max(1, orderedPages.length),
    }
  }

  const sanitizedBody =
    doc.type === 'markdown'
      ? `<article style="white-space:pre-wrap;font-family:sans-serif;line-height:1.6">${escapeHtmlText(doc.content)}</article>`
      : doc.content.replace(/<script[\s\S]*?<\/script>/gi, '')

  const breakMarkers = sortedBreaks
    .map(
      (bp, idx) =>
        `<div data-page-break="${bp}" data-page-index="${idx + 1}" style="break-after:page;page-break-after:always;height:0;overflow:hidden"></div>`,
    )
    .join('')

  return {
    html: `<!doctype html><html><head><meta charset="utf-8"><title>${escapeHtmlText(doc.title)}</title><style>@page{margin:16mm;}</style></head><body>${sanitizedBody}${breakMarkers}</body></html>`,
    pageCount: sortedBreaks.length + 1,
  }
}
