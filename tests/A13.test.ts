/**
 * RA13 · 主动截图标注并提问（行为测试）
 * 覆盖规格 A13：框选双屏区域、打码标注画布与撤销、确认才扁平化附加、取消清临时图且拒绝二次提交。
 */
import { describe, expect, test } from 'bun:test'
import {
  buildScreenCaptureRegion,
  createEmptyCaptureOverlayState,
  pushCaptureRedaction,
  pushCaptureStroke,
  undoLastCaptureOverlay,
} from '@/features/chat/capture-helpers'
import { createMockApi } from '@/lib/mock-api'
import { KNOWN_2X2_PNG_BASE64 } from './helpers/workspace-082'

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

  test('3) 框选暂存 -> 标注打码确认扁平化附加，已提交临时图禁止二次提交', async () => {
    const api = createMockApi()
    const staged = await api.captureScreenRegion({
      region: buildScreenCaptureRegion({ displayId: 'secondary', x: 1920, y: 120, width: 900, height: 500 }),
      pngBase64: KNOWN_2X2_PNG_BASE64,
    })
    expect(staged.tempId).toBeTruthy()
    expect(staged.width).toBe(900)
    expect(staged.height).toBe(500)

    const committed = await api.captureCommitAnnotated(
      {
        tempId: staged.tempId,
        strokes: [{ points: [[4, 4], [40, 20]], color: '#ff0000', width: 2 }],
        redactions: [{ x: 8, y: 8, width: 48, height: 24 }],
      },
      KNOWN_2X2_PNG_BASE64,
    )
    expect(committed.attachmentId).toBeTruthy()
    expect(committed.sha256).toBeTruthy()

    await expect(
      api.captureCommitAnnotated({ tempId: staged.tempId, strokes: [], redactions: [] }),
    ).rejects.toThrow()
  })

  test('4) 取消路径彻底清理临时截图且拒绝后续提交', async () => {
    const api = createMockApi()
    const stagedCancel = await api.captureScreenRegion({
      region: buildScreenCaptureRegion({ displayId: 'primary', x: 0, y: 0, width: 320, height: 200 }),
      pngBase64: KNOWN_2X2_PNG_BASE64,
    })
    const cancelled = await api.captureCancelTemp(stagedCancel.tempId)
    expect(cancelled).toBe(true)
    await expect(
      api.captureCommitAnnotated({
        tempId: stagedCancel.tempId,
        strokes: [],
        redactions: [{ x: 0, y: 0, width: 10, height: 10 }],
      }),
    ).rejects.toThrow()
  })
})
