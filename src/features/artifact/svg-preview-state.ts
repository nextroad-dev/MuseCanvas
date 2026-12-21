/**
 * Pure SVG root-dimension validation and viewport zoom state (specs/001-preview-recovery).
 *
 * Zero DOM dependencies so it runs identically in Bun unit tests and desktop WebViews.
 * Preserves `parseSvgDimensions` in `svg-preview.tsx` for legacy callers/tests while
 * strictly validating the root `<svg>` element for FR-04 / FR-05.
 */

export const SVG_ZOOM_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3] as const
export const SVG_VIEWPORT_PADDING = 32
export const SVG_FIT_LABEL = '适应'
export const SVG_MISSING_DIMENSIONS_MESSAGE = '无法确定 SVG 画布尺寸，请查看源码'

export type SvgZoomMode = 'fit' | number

export type SvgDimensionResult =
  | {
      valid: true
      width: number
      height: number
      source: 'viewBox' | 'attributes'
    }
  | {
      valid: false
      reason: string
      message: string
    }

export interface SvgViewportMetrics {
  width: number
  height: number
}

export interface SvgToolbarState {
  zoom: SvgZoomMode
  label: string
  fitPressed: boolean
  scale: number | null
  autoFit: boolean
  awaitingLayout: boolean
  scrollable: boolean
  showDimensionError: boolean
  dimensionMessage: string | null
  canViewSource: boolean
  iframeWidthPx: number | null
  iframeHeightPx: number | null
}

const NUM_PATTERN = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/

function parseAbsoluteSvgLength(raw: string): number | null {
  const match = /^\s*([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)\s*(px|pt|pc|cm|mm|in)?\s*$/i.exec(raw)
  if (!match) return null
  const num = Number(match[1])
  if (!Number.isFinite(num) || num <= 0) return null
  const unit = (match[2] ?? 'px').toLowerCase()
  const scale =
    unit === 'pt'
      ? 96 / 72
      : unit === 'pc'
        ? 16
        : unit === 'cm'
          ? 96 / 2.54
          : unit === 'mm'
            ? 96 / 25.4
            : unit === 'in'
              ? 96
              : 1
  const px = num * scale
  return Number.isFinite(px) && px > 0 ? px : null
}

function stripLeadingProlog(content: string): string {
  let text = content.replace(/^\uFEFF/, '')
  let changed = true
  while (changed) {
    changed = false
    const trimmed = text.trimStart()
    if (trimmed !== text) {
      text = trimmed
    }
    if (text.startsWith('<!--')) {
      const end = text.indexOf('-->')
      if (end === -1) return ''
      text = text.slice(end + 3)
      changed = true
      continue
    }
    if (text.startsWith('<?')) {
      const end = text.indexOf('?>')
      if (end === -1) return ''
      text = text.slice(end + 2)
      changed = true
      continue
    }
    if (/^<!doctype\b/i.test(text)) {
      const end = text.indexOf('>')
      if (end === -1) return ''
      text = text.slice(end + 1)
      changed = true
    }
  }
  return text
}

/**
 * Extracts only the root `<svg ...>` opening tag, ignoring XML comments/declarations and
 * respecting quoted attribute values. Never descends into nested `<svg>` elements.
 */
function extractRootSvgAttributes(content: string): Map<string, string> | null {
  const cleaned = stripLeadingProlog(content)
  // Match the first `<svg` element start tag in the document (root only).
  const openMatch = /^<svg(?=[\s/>])/i.exec(cleaned)
  if (!openMatch) {
    // Allow leading wrapper whitespace or harmless non-SVG preamble? Only if the first tag is `<svg`.
    const firstTag = /<([a-zA-Z][\w:-]*)(?=[\s/>])/.exec(cleaned)
    if (!firstTag || firstTag[1].toLowerCase() !== 'svg') return null
    const startIdx = firstTag.index + 4
    return parseAttributesUntilTagEnd(cleaned, startIdx)
  }
  return parseAttributesUntilTagEnd(cleaned, openMatch[0].length)
}

function parseAttributesUntilTagEnd(source: string, startIdx: number): Map<string, string> | null {
  const attrs = new Map<string, string>()
  let i = startIdx
  const len = source.length

  while (i < len) {
    while (i < len && /\s/.test(source[i])) i += 1
    if (i >= len) return null
    if (source[i] === '>') return attrs
    if (source[i] === '/' && source[i + 1] === '>') return attrs

    const nameStart = i
    while (i < len && !/[\s=/>]/.test(source[i])) i += 1
    const name = source.slice(nameStart, i).toLowerCase()
    if (!name) {
      i += 1
      continue
    }

    while (i < len && /\s/.test(source[i])) i += 1
    if (source[i] !== '=') {
      attrs.set(name, '')
      continue
    }
    i += 1
    while (i < len && /\s/.test(source[i])) i += 1
    if (i >= len) return null

    const quote = source[i]
    let value = ''
    if (quote === '"' || quote === "'") {
      i += 1
      const valStart = i
      while (i < len && source[i] !== quote) i += 1
      value = source.slice(valStart, i)
      if (i < len) i += 1
    } else {
      const valStart = i
      while (i < len && !/[\s/>]/.test(source[i])) i += 1
      value = source.slice(valStart, i)
    }
    if (!attrs.has(name)) {
      attrs.set(name, value.trim())
    }
  }
  return null
}

function parseViewBox(raw: string): { width: number; height: number } | null {
  const parts = raw.trim().split(/[\s,]+/).filter(Boolean)
  if (parts.length !== 4) return null
  if (!parts.every((p) => NUM_PATTERN.test(p))) return null
  const [minX, minY, w, h] = parts.map(Number)
  if (!Number.isFinite(minX) || !Number.isFinite(minY) || !Number.isFinite(w) || !Number.isFinite(h)) {
    return null
  }
  if (w <= 0 || h <= 0) return null
  return { width: w, height: h }
}

/**
 * Validates root `<svg>` dimensions strictly:
 * 1. Prefers a valid root `viewBox` (4 finite numbers with width > 0 and height > 0).
 * 2. Otherwise requires BOTH finite positive absolute `width` and `height` attributes on the root.
 * 3. Rejects missing, zero, negative, non-finite, percentage-only, or nested-only dimensions.
 */
export function inspectSvgDimensions(content: string): SvgDimensionResult {
  const attrs = extractRootSvgAttributes(content)
  if (!attrs) {
    return {
      valid: false,
      reason: '找不到 SVG 根元素',
      message: SVG_MISSING_DIMENSIONS_MESSAGE,
    }
  }

  const rawViewBox = attrs.get('viewbox')
  if (rawViewBox !== undefined) {
    const parsedVb = parseViewBox(rawViewBox)
    if (parsedVb) {
      return {
        valid: true,
        width: parsedVb.width,
        height: parsedVb.height,
        source: 'viewBox',
      }
    }
  }

  const rawWidth = attrs.get('width')
  const rawHeight = attrs.get('height')
  const parsedWidth = rawWidth !== undefined ? parseAbsoluteSvgLength(rawWidth) : null
  const parsedHeight = rawHeight !== undefined ? parseAbsoluteSvgLength(rawHeight) : null

  if (parsedWidth !== null && parsedHeight !== null) {
    return {
      valid: true,
      width: parsedWidth,
      height: parsedHeight,
      source: 'attributes',
    }
  }

  let reason = '根元素缺少有效的 viewBox 或成对的正绝对宽高'
  if (rawViewBox !== undefined) {
    reason = '根元素 viewBox 无效，且缺少有效的正绝对宽高'
  } else if (rawWidth === undefined && rawHeight === undefined) {
    reason = '根元素缺少 viewBox 与 width/height 属性'
  } else if (rawWidth === undefined || rawHeight === undefined) {
    reason = '根元素缺少成对的 width 与 height 属性'
  } else if (rawWidth.includes('%') || rawHeight.includes('%')) {
    reason = '根元素仅使用百分比尺寸，缺少有效的 viewBox'
  } else if (/nan|infinity/i.test(rawWidth) || /nan|infinity/i.test(rawHeight)) {
    reason = '根元素宽高包含非有限数值'
  } else {
    reason = '根元素宽高必须为大于 0 的有限绝对尺寸'
  }

  return {
    valid: false,
    reason,
    message: SVG_MISSING_DIMENSIONS_MESSAGE,
  }
}

/**
 * Steps manual zoom within [0.5, 3], matching `svg-preview.tsx` button behavior.
 */
export function stepSvgZoom(current: SvgZoomMode, dir: -1 | 1): SvgZoomMode {
  if (current === 'fit') {
    return dir < 0 ? 0.75 : 1.25
  }
  const idx = SVG_ZOOM_STEPS.findIndex((s) => s >= current)
  const base = idx === -1 ? SVG_ZOOM_STEPS.length - 1 : idx
  const next = Math.min(Math.max(base + dir, 0), SVG_ZOOM_STEPS.length - 1)
  return SVG_ZOOM_STEPS[next]
}

/**
 * Computes SVG toolbar display state, aspect-preserving fit scale, and dimension errors.
 * Zero-sized containers (`width <= 0` or `height <= 0`) wait for layout instead of failing.
 */
export function resolveSvgViewportState(
  content: string,
  zoom: SvgZoomMode,
  container: SvgViewportMetrics,
): SvgToolbarState {
  const dims = inspectSvgDimensions(content)
  const isFit = zoom === 'fit'

  if (!dims.valid) {
    return {
      zoom,
      label: isFit ? SVG_FIT_LABEL : `${Math.round(zoom * 100)}%`,
      fitPressed: isFit,
      scale: null,
      autoFit: isFit,
      awaitingLayout: false,
      scrollable: false,
      showDimensionError: true,
      dimensionMessage: dims.message,
      canViewSource: true,
      iframeWidthPx: null,
      iframeHeightPx: null,
    }
  }

  if (isFit) {
    const innerW = container.width - SVG_VIEWPORT_PADDING
    const innerH = container.height - SVG_VIEWPORT_PADDING
    if (
      !Number.isFinite(container.width) ||
      !Number.isFinite(container.height) ||
      container.width <= 0 ||
      container.height <= 0 ||
      innerW <= 0 ||
      innerH <= 0
    ) {
      return {
        zoom,
        label: SVG_FIT_LABEL,
        fitPressed: true,
        scale: null,
        autoFit: true,
        awaitingLayout: true,
        scrollable: false,
        showDimensionError: false,
        dimensionMessage: null,
        canViewSource: false,
        iframeWidthPx: null,
        iframeHeightPx: null,
      }
    }

    const scale = Math.min(innerW / dims.width, innerH / dims.height)
    return {
      zoom,
      label: SVG_FIT_LABEL,
      fitPressed: true,
      scale,
      autoFit: true,
      awaitingLayout: false,
      scrollable: false,
      showDimensionError: false,
      dimensionMessage: null,
      canViewSource: false,
      iframeWidthPx: null,
      iframeHeightPx: null,
    }
  }

  const minZoom = SVG_ZOOM_STEPS[0]
  const maxZoom = SVG_ZOOM_STEPS[SVG_ZOOM_STEPS.length - 1]
  const numericZoom = Math.min(Math.max(zoom, minZoom), maxZoom)
  return {
    zoom: numericZoom,
    label: `${Math.round(numericZoom * 100)}%`,
    fitPressed: false,
    scale: numericZoom,
    autoFit: false,
    awaitingLayout: false,
    scrollable: true,
    showDimensionError: false,
    dimensionMessage: null,
    canViewSource: false,
    iframeWidthPx: Math.round(dims.width * numericZoom) + SVG_VIEWPORT_PADDING,
    iframeHeightPx: Math.round(dims.height * numericZoom) + SVG_VIEWPORT_PADDING,
  }
}
