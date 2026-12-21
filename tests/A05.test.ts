/**
 * RA05 · 截长图并定位溢出（行为测试）
 * 覆盖规格 A05：三屏页导出含末行、超宽 20px 标横向位置、超限提示分片、不输出截断成功。
 */
import { describe, expect, test } from 'bun:test'
import {
  detectHorizontalOverflow,
  planFullPageCaptureTiles,
} from '@/features/artifact/export-client'
import { createMockApi } from '@/lib/mock-api'

describe('RA05 · 长截图与横向溢出检测（行为测试）', () => {
  test('三屏页完整覆盖至末行，超限页明确提示分片，超宽 20px 元素标出横向溢出位置', async () => {
    const rects = detectHorizontalOverflow(390, [
      { selector: '.normal', left: 0, right: 360, top: 20, height: 40 },
      { selector: '.wide', left: 0, right: 410, top: 120, height: 40 },
    ])
    expect(rects.length).toBe(1)
    expect(rects[0]?.selector).toBe('.wide')
    expect(rects[0]?.overflowPx).toBe(20)

    const threeScreens = planFullPageCaptureTiles({ width: 390, height: 844 }, 2532, 4096)
    expect(threeScreens.requiresTiling).toBe(false)
    expect(threeScreens.tiles.reduce((acc, t) => acc + t.height, 0)).toBe(2532)

    const oversized = planFullPageCaptureTiles({ width: 390, height: 844 }, 18000, 4096)
    expect(oversized.requiresTiling).toBe(true)
    expect(oversized.tiles.length).toBeGreaterThan(1)
    expect(oversized.tiles.reduce((acc, t) => acc + t.height, 0)).toBe(18000)

    const api = createMockApi()
    const measured = await api.artifactPreviewMeasure(
      '<div style="width:410px;height:12000px">末行内容</div>',
      390,
      844,
      4096,
    )
    expect(measured.requiresTiling).toBe(true)
    expect(measured.tileCount).toBe(3)
    expect(measured.overflowRects.length).toBe(1)
    expect(measured.overflowRects[0]?.overflowPx).toBe(20)
  })
})
