/**
 * RA05 · 截长图并定位溢出
 * 覆盖规格 A05：三屏页导出含末行、超宽 20px 标横向位置、超限提示分片、不输出截断成功。
 */
import { describe, expect, test } from 'bun:test'
import * as exportClient from '@/features/artifact/export-client'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA05 · 长截图与横向溢出检测', () => {
  test('[GREEN regression] export-client 已有 SVG/Chart PNG 导出工具与安全尺寸上限', () => {
    expect(typeof exportClient.renderSvgToPngBase64).toBe('function')
    expect(typeof exportClient.renderChartToPngBase64).toBe('function')
    expect(typeof exportClient.base64ToBlob).toBe('function')
  })

  test('[RED gap] export-client 须提供长截图分片计划 (viewport/fullHeight) 与横向溢出检测 (overflowRects)', () => {
    const mod = exportClient as Record<string, unknown>
    expect(typeof mod.planFullPageCaptureTiles).toBe('function')
    expect(typeof mod.detectHorizontalOverflow).toBe('function')

    if (typeof mod.detectHorizontalOverflow === 'function') {
      const detect = mod.detectHorizontalOverflow as (
        viewportWidth: number,
        elements: Array<{ selector: string; left: number; right: number; top: number; height: number }>,
      ) => Array<{ selector: string; overflowPx: number }>
      const rects = detect(390, [{ selector: '.wide', left: 0, right: 410, top: 120, height: 40 }])
      expect(rects.length).toBe(1)
      expect(rects[0]?.overflowPx).toBe(20)
    }

    if (typeof mod.planFullPageCaptureTiles === 'function') {
      const plan = mod.planFullPageCaptureTiles as (
        viewport: { width: number; height: number },
        fullHeight: number,
        maxSingleHeight: number,
      ) => { requiresTiling: boolean; tiles: Array<{ y: number; height: number }> }
      // 三屏页 (844 * 3 = 2532) 可完整覆盖至末行；超限 (18000px) 必须明确提示分片而非静默截断
      const threeScreens = plan({ width: 390, height: 844 }, 2532, 4096)
      expect(threeScreens.requiresTiling).toBe(false)
      expect(threeScreens.tiles.reduce((acc, t) => acc + t.height, 0)).toBe(2532)
      const oversized = plan({ width: 390, height: 844 }, 18000, 4096)
      expect(oversized.requiresTiling).toBe(true)
      expect(oversized.tiles.length).toBeGreaterThan(1)
    }
  })

  test('[RED gap] 契约与后端须支持 HTML 长截图测量与溢出报告', () => {
    expect(contractDeclaresField('HtmlCaptureMetrics', 'fullHeight')).toBe(true)
    expect(contractDeclaresField('HtmlCaptureMetrics', 'overflowRects')).toBe(true)
    expect(rustContractDeclares('HtmlCaptureMetrics', 'overflow_rects')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_preview_measure')
    expect(hasApiMethod('artifactPreviewMeasure')).toBe(true)
  })
})
