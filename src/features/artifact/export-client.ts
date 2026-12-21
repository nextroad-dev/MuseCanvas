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

/** Strips script/event/external-active content before offscreen HTML rendering (A05). */
export function sanitizeHtmlForCapture(html: string): string {
  return html
    .replace(/<script[\s\S]*?<\/script>/gi, '')
    .replace(/<(iframe|object|embed|base|meta|link)\b[^>]*>[\s\S]*?<\/\1>/gi, '')
    .replace(/<(iframe|object|embed|base|meta|link)\b[^>]*\/?>/gi, '')
    .replace(/\son[a-z]+\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi, '')
    .replace(/(href|src)\s*=\s*(["'])\s*javascript:[^"']*\2/gi, '$1=$2about:blank$2')
}

/** Collects local (non-http/data) asset references so export preview can distinguish present/missing files. */
export function collectLocalAssetRefs(content: string): string[] {
  if (!content) return []
  const refs = new Set<string>()
  const re = /(?:src|href)\s*=\s*["']([^"']+)["']/gi
  let match: RegExpExecArray | null
  while ((match = re.exec(content)) !== null) {
    const value = match[1].trim()
    if (
      !value ||
      value.startsWith('#') ||
      value.startsWith('data:') ||
      value.startsWith('blob:') ||
      /^https?:/i.test(value) ||
      value.startsWith('//')
    ) {
      continue
    }
    refs.add(value)
  }
  return [...refs]
}

function encodeSvgDataUrl(svg: string): string {
  const bytes = new TextEncoder().encode(svg)
  let binary = ''
  const chunk = 0x8000
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk))
  }
  return `data:image/svg+xml;base64,${btoa(binary)}`
}

/**
 * Rasterizes an app-generated SVG capture frame (e.g. `<foreignObject>` HTML tile) without
 * passing it through `sanitizeArtifact`, which strips `<foreignObject>` and produced blank PNGs.
 * The HTML payload must already be sanitized via `sanitizeHtmlForCapture`; loading as an `<img>`
 * guarantees scripts and external resources never execute.
 */
async function rasterizeTrustedSvgWrapper(svg: string, outW: number, outH: number): Promise<string> {
  const img = await new Promise<HTMLImageElement>((resolve, reject) => {
    const image = new Image()
    image.decoding = 'sync'
    image.referrerPolicy = 'no-referrer'
    image.onload = () => resolve(image)
    image.onerror = () => reject(new Error('HTML 离屏渲染失败'))
    image.src = encodeSvgDataUrl(svg)
  })
  const canvas = document.createElement('canvas')
  canvas.width = Math.max(1, outW)
  canvas.height = Math.max(1, outH)
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('浏览器画布上下文不可用')
  ctx.fillStyle = readSurfaceBackground()
  ctx.fillRect(0, 0, canvas.width, canvas.height)
  ctx.drawImage(img, 0, 0, canvas.width, canvas.height)
  return dataUrlToBase64(canvas.toDataURL('image/png'))
}

/**
 * Measures HTML layout in a real hidden offscreen iframe (sanitized, scripts disabled) when a DOM is
 * available, falling back to `measureHtmlLayoutFromMarkup` in headless environments.
 */
export async function measureHtmlLayoutWithDom(
  html: string,
  viewportWidth: number,
  viewportHeight: number,
): Promise<{ fullHeight: number; elements: MeasuredElementRect[] }> {
  if (typeof document === 'undefined') {
    return measureHtmlLayoutFromMarkup(html, viewportWidth, viewportHeight)
  }
  const safeW = Math.max(1, Math.round(viewportWidth))
  const safeH = Math.max(1, Math.round(viewportHeight))
  const clean = sanitizeHtmlForCapture(html)
  return await new Promise((resolve) => {
    const iframe = document.createElement('iframe')
    iframe.setAttribute('sandbox', 'allow-same-origin')
    iframe.setAttribute('aria-hidden', 'true')
    iframe.style.cssText = `position:fixed;left:-100000px;top:0;width:${safeW}px;height:${safeH}px;border:0;visibility:hidden;pointer-events:none;`
    let settled = false
    const finish = (result: { fullHeight: number; elements: MeasuredElementRect[] }) => {
      if (settled) return
      settled = true
      try {
        iframe.remove()
      } catch {
        // ignore removal failures
      }
      resolve(result)
    }
    const timer = setTimeout(() => {
      finish(measureHtmlLayoutFromMarkup(html, viewportWidth, viewportHeight))
    }, 1500)
    iframe.onload = () => {
      try {
        const doc = iframe.contentDocument
        if (!doc || !doc.documentElement) throw new Error('offscreen document unavailable')
        const root = doc.documentElement
        const fullHeight = Math.max(
          safeH,
          Math.ceil(root.scrollHeight || 0),
          Math.ceil(doc.body?.scrollHeight || 0),
        )
        const elements: MeasuredElementRect[] = []
        doc.querySelectorAll('*').forEach((el) => {
          const rect = el.getBoundingClientRect()
          if (rect.width <= 0 && rect.height <= 0) return
          const tag = el.tagName.toLowerCase()
          const firstClass = el.classList.length > 0 ? `.${el.classList[0]}` : ''
          const selector = el.id
            ? `#${el.id}`
            : firstClass
              ? `${tag}${firstClass}`
              : `${tag}@${elements.length}`
          elements.push({
            selector,
            left: Math.round(rect.left * 100) / 100,
            right: Math.round(rect.right * 100) / 100,
            top: Math.round(rect.top * 100) / 100,
            height: Math.round(rect.height * 100) / 100,
          })
        })
        clearTimeout(timer)
        finish({ fullHeight, elements })
      } catch {
        clearTimeout(timer)
        finish(measureHtmlLayoutFromMarkup(html, viewportWidth, viewportHeight))
      }
    }
    iframe.onerror = () => {
      clearTimeout(timer)
      finish(measureHtmlLayoutFromMarkup(html, viewportWidth, viewportHeight))
    }
    iframe.srcdoc = `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; font-src data:"><style>html,body{margin:0;padding:0;}</style></head><body>${clean}</body></html>`
    document.body.appendChild(iframe)
  })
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
  const stripped = sanitizeHtmlForCapture(html)
  const tileSvgs = plan.tiles.map(
    (tile) =>
      `<svg xmlns="http://www.w3.org/2000/svg" width="${plan.viewportWidth}" height="${tile.height}"><foreignObject width="100%" height="100%"><div xmlns="http://www.w3.org/1999/xhtml" style="width:${plan.viewportWidth}px;transform:translateY(-${tile.y}px)">${stripped}</div></foreignObject></svg>`,
  )
  return { requiresTiling: plan.requiresTiling, plan, tileSvgs }
}

export interface HtmlLongScreenshotRenderResult {
  pngBase64: string | null
  pngTilesBase64: string[]
  plan: FullPageCapturePlan
  tiledWarning: string | null
  tiled: boolean
}

const MAX_STITCH_EDGE = 16384
const MAX_STITCH_AREA = 64_000_000

/**
 * Renders HTML full-page / tiled long screenshot into real PNG pixels covering every tile
 * from y=0 through the final row. Tiles are rendered at native resolution (never downscaled to
 * fit one image); when the stitched full-height image exceeds safe canvas limits, the caller
 * receives per-tile PNGs for multi-part export instead of a truncated/scaled single image.
 */
export async function renderHtmlLongScreenshotToPngBase64(
  html: string,
  viewport: { width: number; height: number },
  fullHeight: number,
  options: { maxSingleHeight?: number; allowTiled?: boolean } = {},
): Promise<HtmlLongScreenshotRenderResult> {
  const built = buildHtmlLongScreenshotTiles(html, viewport, fullHeight, options)
  const tilePngs: string[] = []
  for (let i = 0; i < built.tileSvgs.length; i += 1) {
    const tile = built.plan.tiles[i]
    tilePngs.push(
      await rasterizeTrustedSvgWrapper(built.tileSvgs[i], built.plan.viewportWidth, tile.height),
    )
  }
  if (tilePngs.length === 1) {
    return {
      pngBase64: tilePngs[0],
      pngTilesBase64: [tilePngs[0]],
      plan: built.plan,
      tiledWarning: null,
      tiled: false,
    }
  }
  const fullW = built.plan.viewportWidth
  const fullH = built.plan.totalHeight
  if (fullW <= MAX_STITCH_EDGE && fullH <= MAX_STITCH_EDGE && fullW * fullH <= MAX_STITCH_AREA) {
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
    const canvas = document.createElement('canvas')
    canvas.width = fullW
    canvas.height = fullH
    const ctx = canvas.getContext('2d')
    if (!ctx) throw new Error('浏览器画布上下文不可用')
    ctx.fillStyle = readSurfaceBackground()
    ctx.fillRect(0, 0, fullW, fullH)
    let drawY = 0
    for (let i = 0; i < images.length; i += 1) {
      ctx.drawImage(images[i], 0, drawY)
      drawY += built.plan.tiles[i].height
    }
    return {
      pngBase64: dataUrlToBase64(canvas.toDataURL('image/png')),
      pngTilesBase64: [],
      plan: built.plan,
      tiledWarning: `已按 ${built.plan.tiles.length} 片离屏渲染并无缩放拼接整页长图（${fullW}×${fullH}，覆盖 0..${fullH}px）`,
      tiled: true,
    }
  }
  return {
    pngBase64: null,
    pngTilesBase64: tilePngs,
    plan: built.plan,
    tiledWarning: `长图总高 ${fullH}px 超出单画布安全上限，已按 ${tilePngs.length} 片原分辨率导出（覆盖 0..${fullH}px，拒绝截断或压缩）`,
    tiled: true,
  }
}

const VOID_HTML_TAGS = new Set([
  'area',
  'base',
  'br',
  'col',
  'embed',
  'hr',
  'img',
  'input',
  'link',
  'meta',
  'param',
  'source',
  'track',
  'wbr',
])

function pageBreakMarker(bp: number, index: number): string {
  return `<div data-page-break="${bp}" data-page-index="${index + 1}" style="break-after:page;page-break-after:always;height:0;overflow:hidden"></div>`
}

function splitTopLevelHtmlBlocks(html: string): string[] {
  const blocks: string[] = []
  const len = html.length
  const lower = html.toLowerCase()
  let i = 0
  let depth = 0
  let blockStart = 0
  while (i < len) {
    const lt = html.indexOf('<', i)
    if (lt === -1) break
    if (html.startsWith('<!--', lt)) {
      const end = html.indexOf('-->', lt + 4)
      i = end === -1 ? len : end + 3
      continue
    }
    const gt = html.indexOf('>', lt + 1)
    if (gt === -1) break
    const inner = html.slice(lt + 1, gt).trim()
    if (inner.startsWith('!') || inner.startsWith('?')) {
      i = gt + 1
      continue
    }
    const closing = inner.startsWith('/')
    const nameMatch = /^\/?\s*([a-zA-Z][a-zA-Z0-9-]*)/.exec(inner)
    const tag = nameMatch ? nameMatch[1].toLowerCase() : ''
    const selfClosing = inner.endsWith('/') || VOID_HTML_TAGS.has(tag)
    if ((tag === 'script' || tag === 'style') && !closing) {
      const closeIdx = lower.indexOf(`</${tag}>`, gt + 1)
      const end = closeIdx === -1 ? len : closeIdx + tag.length + 3
      if (depth === 0) {
        blocks.push(html.slice(blockStart, end))
        blockStart = end
      }
      i = end
      continue
    }
    if (closing) {
      depth = Math.max(0, depth - 1)
    } else if (!selfClosing) {
      depth += 1
    }
    i = gt + 1
    if (depth === 0 && i > blockStart) {
      blocks.push(html.slice(blockStart, i))
      blockStart = i
    }
  }
  if (blockStart < len) {
    const rest = html.slice(blockStart)
    if (rest.trim()) {
      if (blocks.length > 0) blocks[blocks.length - 1] += rest
      else blocks.push(rest)
    }
  }
  return blocks.length > 0 ? blocks : [html]
}

function estimateHtmlBlockHeight(block: string): number {
  const trimmed = block.trimStart()
  const openEnd = trimmed.indexOf('>')
  const openTag = openEnd === -1 ? trimmed : trimmed.slice(0, openEnd + 1)
  const heightMatch = /(?:min-)?height\s*:\s*(\d+(?:\.\d+)?)px/i.exec(openTag)
  if (heightMatch) return Math.max(1, Number(heightMatch[1]))
  const text = block.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim()
  if (!text) return 8
  return Math.max(24, Math.ceil(text.length / 28) * 24 + 8)
}

function insertBreaksIntoHtmlBody(html: string, breaks: number[]): string {
  const blocks = splitTopLevelHtmlBlocks(html)
  let out = ''
  let cumulative = 0
  let bi = 0
  for (const block of blocks) {
    while (bi < breaks.length && cumulative >= breaks[bi]) {
      out += pageBreakMarker(breaks[bi], bi)
      bi += 1
    }
    out += block
    cumulative += estimateHtmlBlockHeight(block)
  }
  while (bi < breaks.length) {
    out += pageBreakMarker(breaks[bi], bi)
    bi += 1
  }
  return out
}

function insertBreaksIntoMarkdownBody(content: string, breaks: number[]): string {
  const lines = content.split('\n')
  const sections: string[] = []
  let current: string[] = []
  let bi = 0
  const lineHeight = 24
  const buildArticle = (chunk: string[]) =>
    `<article style="white-space:pre-wrap;font-family:sans-serif;line-height:1.6">${escapeHtmlText(chunk.join('\n'))}</article>`
  for (let idx = 0; idx < lines.length; idx += 1) {
    while (bi < breaks.length && idx * lineHeight >= breaks[bi]) {
      if (current.length > 0) {
        sections.push(buildArticle(current))
        current = []
      }
      sections.push(pageBreakMarker(breaks[bi], bi))
      bi += 1
    }
    current.push(lines[idx])
  }
  if (current.length > 0 || sections.length === 0) {
    sections.push(buildArticle(current))
  }
  while (bi < breaks.length) {
    sections.push(pageBreakMarker(breaks[bi], bi))
    bi += 1
  }
  return sections.join('')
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

  const body =
    doc.type === 'markdown'
      ? insertBreaksIntoMarkdownBody(doc.content, sortedBreaks)
      : insertBreaksIntoHtmlBody(sanitizeHtmlForCapture(doc.content), sortedBreaks)

  return {
    html: `<!doctype html><html><head><meta charset="utf-8"><title>${escapeHtmlText(doc.title)}</title><style>@page{margin:16mm;}</style></head><body>${body}</body></html>`,
    pageCount: sortedBreaks.length + 1,
  }
}
