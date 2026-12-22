/**
 * RA05 · 截长图并定位溢出（行为测试 · 覆盖正常、分片、拒绝截断、溢出定位与真实生产函数）
 * 覆盖规格 A05：三屏页导出含末行、超宽 20px 标横向位置、超限提示分片、不输出截断成功。
 */
import { describe, expect, test } from 'bun:test'
import {
  buildHtmlLongScreenshotTiles,
  detectHorizontalOverflow,
  measureHtmlLayoutFromMarkup,
  planFullPageCaptureTiles,
} from '@/features/artifact/export-client'
import { exportDialogSupportsMode } from '@/features/artifact/export-dialog'

describe('RA05 · 长截图与横向溢出检测（行为测试）', () => {
  test('1) 正常路径：三屏长页 (390×2532) 完整覆盖至末行，超宽 20px 元素标出精确横向溢出位置', () => {
    const html = `
      <main style="height:2532px">
        <section class="normal" style="width:360px;height:120px">正常区块</section>
        <section id="wide-card" style="width:410px;height:120px">超宽区块</section>
        <footer id="last-row" style="height:60px">末行标识</footer>
      </main>
    `
    const measured = measureHtmlLayoutFromMarkup(html, 390, 844)
    expect(measured.fullHeight).toBe(2532)
    const overflows = detectHorizontalOverflow(390, measured.elements)
    expect(overflows.length).toBe(1)
    expect(overflows[0]?.overflowPx).toBe(20)
    expect(overflows[0]?.selector).toContain('wide-card')

    const plan = planFullPageCaptureTiles({ width: 390, height: 844 }, measured.fullHeight, 4096)
    expect(plan.requiresTiling).toBe(false)
    expect(plan.tiles.length).toBe(1)
    expect(plan.tiles[0]).toEqual({ y: 0, height: 2532 })

    const built = buildHtmlLongScreenshotTiles(html, { width: 390, height: 844 }, measured.fullHeight, {
      maxSingleHeight: 4096,
      allowTiled: false,
    })
    expect(built.requiresTiling).toBe(false)
    expect(built.tileSvgs.length).toBe(1)
    expect(built.tileSvgs[0]).toContain('末行标识')
  })

  test('2) 失败/拒绝路径：超限页面 (18000px > 4096px) 未确认分片时必须拒绝导出，严禁静默截断成功', () => {
    const oversizedHtml = '<div style="width:390px;height:18000px"><p>页首</p><p>末行内容</p></div>'
    expect(() =>
      buildHtmlLongScreenshotTiles(oversizedHtml, { width: 390, height: 844 }, 18000, {
        maxSingleHeight: 4096,
        allowTiled: false,
      }),
    ).toThrow(/分片|超限/)
  })

  test('3) 分片路径：用户确认分片后，按 planFullPageCaptureTiles 生成覆盖 0..18000px 全部切片且移除了内联脚本', () => {
    const oversizedHtml = '<div style="width:390px;height:18000px"><script>alert(1)</script><p>末行内容</p></div>'
    const built = buildHtmlLongScreenshotTiles(oversizedHtml, { width: 390, height: 844 }, 18000, {
      maxSingleHeight: 4096,
      allowTiled: true,
    })
    expect(built.requiresTiling).toBe(true)
    expect(built.plan.tiles.length).toBe(5)
    expect(built.plan.tiles.reduce((acc, t) => acc + t.height, 0)).toBe(18000)
    expect(built.tileSvgs.length).toBe(5)
    expect(built.tileSvgs.every((svg) => !svg.includes('<script>'))).toBe(true)
    expect(built.tileSvgs[4]).toContain('translateY(-16384px)')
  })

  test('4) 导出入口与真实布局测量：ExportDialog 对 html 开放 png 长图导出，测量精确返回分片数与横向溢出量', () => {
    expect(exportDialogSupportsMode('html', 'png')).toBe(true)
    expect(exportDialogSupportsMode('image', 'png')).toBe(true)
    const html = '<div style="width:410px;height:12000px">末行内容</div>'
    const measured = measureHtmlLayoutFromMarkup(html, 390, 844)
    expect(measured.fullHeight).toBe(12000)
    const overflows = detectHorizontalOverflow(390, measured.elements)
    expect(overflows.length).toBe(1)
    expect(overflows[0]?.overflowPx).toBe(20)

    const plan = planFullPageCaptureTiles({ width: 390, height: 844 }, measured.fullHeight, 4096)
    expect(plan.requiresTiling).toBe(true)
    expect(plan.tiles.length).toBe(3)
    expect(plan.tiles.reduce((acc, tile) => acc + tile.height, 0)).toBe(12000)

    // 用户确认分片后生成覆盖 0..12000px 的全部切片且保留末行内容
    const built = buildHtmlLongScreenshotTiles(html, { width: 390, height: 844 }, measured.fullHeight, {
      maxSingleHeight: 4096,
      allowTiled: true,
    })
    expect(built.requiresTiling).toBe(true)
    expect(built.tileSvgs.length).toBe(3)
    expect(built.tileSvgs[2]).toContain('末行内容')
    expect(() =>
      buildHtmlLongScreenshotTiles(html, { width: 390, height: 844 }, measured.fullHeight, {
        maxSingleHeight: 4096,
        allowTiled: false,
      }),
    ).toThrow(/分片|超限/)
  })
})
