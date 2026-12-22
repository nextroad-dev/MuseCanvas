/**
 * Pure helpers for A13 active dual-monitor region capture, stroke/redaction annotation state,
 * undo stack, and local canvas flattening (never auto-captures or leaks unredacted originals).
 */
import type { CaptureRedaction, CaptureRegion, CaptureStroke } from '@/lib/contract'

export interface CaptureOverlayState {
  strokes: CaptureStroke[]
  redactions: CaptureRedaction[]
  history: Array<'stroke' | 'redaction'>
}

export function createEmptyCaptureOverlayState(): CaptureOverlayState {
  return { strokes: [], redactions: [], history: [] }
}

export function buildScreenCaptureRegion(input: {
  displayId: string | null
  x: number
  y: number
  width: number
  height: number
}): CaptureRegion {
  const width = Math.round(input.width)
  const height = Math.round(input.height)
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
    throw new Error('截屏区域宽高必须大于 0')
  }
  return {
    displayId: input.displayId && input.displayId.trim() ? input.displayId.trim() : null,
    x: Math.round(Number.isFinite(input.x) ? input.x : 0),
    y: Math.round(Number.isFinite(input.y) ? input.y : 0),
    width,
    height,
  }
}

export function pushCaptureStroke(
  state: CaptureOverlayState,
  stroke: CaptureStroke,
): CaptureOverlayState {
  if (!stroke.points || stroke.points.length < 2) return state
  return {
    strokes: [
      ...state.strokes,
      { ...stroke, points: stroke.points.map(([px, py]): [number, number] => [px, py]) },
    ],
    redactions: state.redactions,
    history: [...state.history, 'stroke'],
  }
}

export function pushCaptureRedaction(
  state: CaptureOverlayState,
  rect: CaptureRedaction,
): CaptureOverlayState {
  const x = Math.round(Math.min(rect.x, rect.x + rect.width))
  const y = Math.round(Math.min(rect.y, rect.y + rect.height))
  const width = Math.round(Math.abs(rect.width))
  const height = Math.round(Math.abs(rect.height))
  if (width <= 0 || height <= 0) return state
  return {
    strokes: state.strokes,
    redactions: [...state.redactions, { x, y, width, height }],
    history: [...state.history, 'redaction'],
  }
}

export function undoLastCaptureOverlay(state: CaptureOverlayState): CaptureOverlayState {
  if (state.history.length === 0) return state
  const nextHistory = state.history.slice(0, -1)
  const last = state.history[state.history.length - 1]
  if (last === 'stroke') {
    return { strokes: state.strokes.slice(0, -1), redactions: state.redactions, history: nextHistory }
  }
  return { strokes: state.strokes, redactions: state.redactions.slice(0, -1), history: nextHistory }
}

function readCanvasToken(varName: string, fallback: string): string {
  if (typeof document === 'undefined' || typeof getComputedStyle === 'undefined') return fallback
  return getComputedStyle(document.documentElement).getPropertyValue(varName).trim() || fallback
}

export function resolveCaptureStrokeColor(): string {
  return readCanvasToken('--color-danger', 'crimson')
}

export function resolveCaptureBackdropColor(): string {
  return readCanvasToken('--color-surface', 'canvas')
}

/** Draws strokes and opaque redaction blocks onto a 2D canvas context using active design tokens. */
export function drawCaptureOverlays(
  ctx: CanvasRenderingContext2D,
  state: CaptureOverlayState,
): void {
  const defaultStroke = resolveCaptureStrokeColor()
  const redactionFill = readCanvasToken('--color-foreground', 'black')
  for (const stroke of state.strokes) {
    if (stroke.points.length < 2) continue
    ctx.save()
    ctx.strokeStyle = stroke.color || defaultStroke
    ctx.lineWidth = Math.max(1, stroke.width || 2)
    ctx.lineCap = 'round'
    ctx.lineJoin = 'round'
    ctx.beginPath()
    ctx.moveTo(stroke.points[0][0], stroke.points[0][1])
    for (let i = 1; i < stroke.points.length; i += 1) {
      ctx.lineTo(stroke.points[i][0], stroke.points[i][1])
    }
    ctx.stroke()
    ctx.restore()
  }
  for (const r of state.redactions) {
    ctx.save()
    ctx.fillStyle = redactionFill
    ctx.fillRect(r.x, r.y, r.width, r.height)
    ctx.restore()
  }
}
