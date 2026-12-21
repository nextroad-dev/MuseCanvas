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
