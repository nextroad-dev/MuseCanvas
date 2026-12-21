/**
 * RA13 · 主动截图标注并提问（行为测试）
 * 覆盖规格 A13：框选区域暂存预览、打码确认后才生成附件、取消清临时图且不可再次提交。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'
import { KNOWN_2X2_PNG_BASE64 } from './helpers/workspace-082'

describe('RA13 · 主动截图标注、本地打码扁平化与临时图清理（行为测试）', () => {
  test('框选暂存 -> 标注打码确认生成附件；取消路径彻底清理临时图且拒绝二次提交', async () => {
    const api = createMockApi()

    // 1. 正常确认路径
    const staged = await api.captureScreenRegion({
      region: { x: 100, y: 120, width: 640, height: 360, monitorId: 'primary' },
      pngBase64: KNOWN_2X2_PNG_BASE64,
    })
    expect(staged.tempId).toBeTruthy()
    expect(staged.width).toBe(640)
    expect(staged.height).toBe(360)

    const committed = await api.captureCommitAnnotated({
      tempId: staged.tempId,
      strokes: [{ points: [{ x: 4, y: 4 }, { x: 40, y: 20 }], color: '#ff0000', width: 2 }],
      redactions: [{ x: 8, y: 8, width: 48, height: 24 }],
    })
    expect(committed.attachmentId).toBeTruthy()
    expect(committed.sha256).toBeTruthy()

    // 已提交的临时图不得重复提交
    await expect(
      api.captureCommitAnnotated({
        tempId: staged.tempId,
        strokes: [],
        redactions: [],
      }),
    ).rejects.toThrow()

    // 2. 取消路径：临时截图立即清理且无法提交
    const stagedCancel = await api.captureScreenRegion({
      region: { x: 0, y: 0, width: 320, height: 200, monitorId: null },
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
