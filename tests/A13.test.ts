/**
 * RA13 · 主动截图标注并提问（行为测试）
 * 覆盖规格 A13：框选双屏区域、打码标注画布与撤销、本地扁平化绘制顺序、取消清空临时叠加层。
 */
import { describe, expect, test } from 'bun:test'
import {
  buildScreenCaptureRegion,
  createEmptyCaptureOverlayState,
  drawCaptureOverlays,
  pushCaptureRedaction,
  pushCaptureStroke,
  resolveCaptureBackdropColor,
  resolveCaptureStrokeColor,
  undoLastCaptureOverlay,
  type CaptureOverlayState,
} from '@/features/chat/capture-helpers'

describe('RA13 · 主动截图标注、本地打码扁平化与临时图清理（行为测试）', () => {
  test('1) 支持双屏坐标与自定义尺寸框选（主屏与副屏偏移坐标），拒绝非法零宽高区域', () => {
    const primary = buildScreenCaptureRegion({ displayId: 'primary', x: 120, y: 80, width: 800, height: 480 })
    expect(primary).toEqual({ displayId: 'primary', x: 120, y: 80, width: 800, height: 480 })

    // 副屏可能位于负 X 或 >1920 偏移位置
    const secondary = buildScreenCaptureRegion({ displayId: 'secondary', x: 1960, y: 40, width: 1024, height: 640 })
    expect(secondary.displayId).toBe('secondary')
    expect(secondary.x).toBe(1960)
    expect(secondary.width).toBe(1024)

    expect(() =>
      buildScreenCaptureRegion({ displayId: 'primary', x: 0, y: 0, width: 0, height: 200 }),
    ).toThrow()
  })

  test('2) 标注画布支持画笔轨迹与矩形打码叠加，并按操作顺序精准撤销上一笔', () => {
    let state = createEmptyCaptureOverlayState()
    state = pushCaptureStroke(state, { points: [[10, 10], [80, 40]], color: '#ef4444', width: 3 })
    state = pushCaptureRedaction(state, { x: 20, y: 20, width: 100, height: 32 })
    expect(state.strokes.length).toBe(1)
    expect(state.redactions.length).toBe(1)

    // 撤销应先撤回最后一步打码框，保留之前的画笔
    state = undoLastCaptureOverlay(state)
    expect(state.redactions.length).toBe(0)
    expect(state.strokes.length).toBe(1)

    // 再撤回画笔
    state = undoLastCaptureOverlay(state)
    expect(state.strokes.length).toBe(0)
  })

  test('3) 本地画布扁平化先绘制画笔轨迹再覆盖不透明打码，且无 DOM 令牌时使用安全默认色', () => {
    const calls: Array<{ method: string; args: unknown[] }> = []
    const ctxState: Record<string, unknown> = {}
    const ctx = new Proxy({} as CanvasRenderingContext2D, {
      get(_target, prop: string) {
        if (prop in ctxState) return ctxState[prop]
        return (...args: unknown[]) => {
          calls.push({ method: prop, args })
        }
      },
      set(_target, prop: string, value) {
        ctxState[prop] = value
        calls.push({ method: `set ${prop}`, args: [value] })
        return true
      },
    })

    let state = createEmptyCaptureOverlayState()
    state = pushCaptureStroke(state, { points: [[10, 10], [80, 40], [120, 60]], color: '#ef4444', width: 3 })
    state = pushCaptureRedaction(state, { x: 20, y: 20, width: 100, height: 32 })
    drawCaptureOverlays(ctx, state)

    expect(resolveCaptureStrokeColor()).toBe('crimson')
    expect(resolveCaptureBackdropColor()).toBe('canvas')

    const indexOf = (method: string) => calls.findIndex((call) => call.method === method)
    expect(indexOf('moveTo')).toBeGreaterThanOrEqual(0)
    expect(indexOf('lineTo')).toBeGreaterThan(indexOf('moveTo'))
    expect(indexOf('stroke')).toBeGreaterThan(indexOf('lineTo'))
    expect(indexOf('fillRect')).toBeGreaterThan(indexOf('stroke'))
    expect(calls).toContainEqual({ method: 'moveTo', args: [10, 10] })
    expect(calls).toContainEqual({ method: 'lineTo', args: [120, 60] })
    expect(calls).toContainEqual({ method: 'fillRect', args: [20, 20, 100, 32] })
    expect(calls).toContainEqual({ method: 'set strokeStyle', args: ['#ef4444'] })
    expect(calls).toContainEqual({ method: 'set lineWidth', args: [3] })
    expect(calls).toContainEqual({ method: 'set fillStyle', args: ['black'] })
    expect(calls.filter((call) => call.method === 'save').length).toBe(2)
    expect(calls.filter((call) => call.method === 'restore').length).toBe(2)
  })

  test('4) 取消/撤销临时标注只清空叠加层状态而不修改原状态，空尺寸打码与单点画笔被忽略且负尺寸打码归一化', () => {
    const empty = createEmptyCaptureOverlayState()
    expect(undoLastCaptureOverlay(empty)).toBe(empty)

    let state = pushCaptureStroke(empty, { points: [[5, 5]], color: '#000', width: 2 })
    expect(state).toBe(empty)
    state = pushCaptureRedaction(state, { x: 10, y: 10, width: 0, height: 30 })
    expect(state).toBe(empty)

    const withMark = pushCaptureRedaction(empty, { x: 100, y: 80, width: -40, height: -20 })
    expect(withMark.redactions).toEqual([{ x: 60, y: 60, width: 40, height: 20 }])
    expect(empty.redactions).toEqual([])
    expect(empty.strokes).toEqual([])

    const withStroke: CaptureOverlayState = pushCaptureStroke(
      withMark,
      { points: [[0, 0], [10, 10]], color: '', width: 0 },
    )
    expect(withStroke.history).toEqual(['redaction', 'stroke'])
    expect(withMark.history).toEqual(['redaction'])
    expect(undoLastCaptureOverlay(withStroke).strokes).toEqual([])
    expect(undoLastCaptureOverlay(withStroke).redactions).toEqual([{ x: 60, y: 60, width: 40, height: 20 }])

    // 取消暂存截图即重置为全新的空叠加层，不复用旧历史
    const cancelled = createEmptyCaptureOverlayState()
    expect(cancelled).toEqual({ strokes: [], redactions: [], history: [] })
    expect(withStroke.strokes.length).toBe(1)
    expect(withStroke.history.length).toBe(2)
  })
})
