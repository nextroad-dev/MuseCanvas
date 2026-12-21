import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  SVG_FIT_LABEL,
  SVG_MISSING_DIMENSIONS_MESSAGE,
  SVG_VIEWPORT_PADDING,
  inspectSvgDimensions,
  resolveSvgViewportState,
  stepSvgZoom,
} from '@/features/artifact/svg-preview-state'
import {
  B01_TO_B06_CASES,
  SVG_PANEL_SIZES,
  SVG_SAMPLE_LANDSCAPE,
  SVG_SAMPLE_PORTRAIT,
  SVG_SAMPLE_VIEWBOX_ONLY,
} from './fixtures/preview-recovery-samples'

function computeExpectedFitScale(
  svgWidth: number,
  svgHeight: number,
  containerWidth: number,
  containerHeight: number,
): number {
  const innerW = containerWidth - SVG_VIEWPORT_PADDING
  const innerH = containerHeight - SVG_VIEWPORT_PADDING
  return Math.min(innerW / svgWidth, innerH / svgHeight)
}

describe('specs/001-preview-recovery · B01–B06 desktop sample fixtures & expected geometry', () => {
  for (const spec of B01_TO_B06_CASES) {
    it(`${spec.id}: validates ${spec.sample.id} sample (${spec.panel} ${spec.containerWidth}×${spec.containerHeight})`, () => {
      // Sample integrity: four inner corner markers + centered circle
      expect(spec.sample.svg).toContain('data-corner="tl"')
      expect(spec.sample.svg).toContain('data-corner="tr"')
      expect(spec.sample.svg).toContain('data-corner="bl"')
      expect(spec.sample.svg).toContain('data-corner="br"')
      expect(spec.sample.svg).toContain('<circle data-marker="center"')

      const dims = inspectSvgDimensions(spec.sample.svg)
      expect(dims.valid).toBe(true)
      if (!dims.valid) return
      expect(dims.width).toBeCloseTo(spec.sample.expectedWidth, 6)
      expect(dims.height).toBeCloseTo(spec.sample.expectedHeight, 6)
      if (spec.sample.id === 'viewBoxOnly') {
        expect(dims.source).toBe('viewBox')
      }

      // Note: Actual WebView corner visibility and <= 1 CSS px circle roundness require manual desktop verification (T09).
      const state = resolveSvgViewportState(spec.sample.svg, 'fit', {
        width: spec.containerWidth,
        height: spec.containerHeight,
      })
      const expectedScale = computeExpectedFitScale(
        spec.sample.expectedWidth,
        spec.sample.expectedHeight,
        spec.containerWidth,
        spec.containerHeight,
      )
      expect(state.label).toBe(SVG_FIT_LABEL)
      expect(state.fitPressed).toBe(true)
      expect(state.scale).not.toBeNull()
      expect(state.scale!).toBeCloseTo(expectedScale, 4)
    })
  }
})

describe('specs/001-preview-recovery · US2 viewport state & dimension checks (B07–B14)', () => {
  it('B07: keeps "适应" label, pressed state, and aspect-preserving fit across narrow → wide → narrow resize', () => {
    const seq = [SVG_PANEL_SIZES.narrow, SVG_PANEL_SIZES.wide, SVG_PANEL_SIZES.narrow]
    for (const box of seq) {
      const state = resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, 'fit', box)
      const expectedScale = computeExpectedFitScale(1600, 800, box.width, box.height)
      expect(state.label).toBe(SVG_FIT_LABEL)
      expect(state.fitPressed).toBe(true)
      expect(state.autoFit).toBe(true)
      expect(state.showDimensionError).toBe(false)
      expect(state.scale).not.toBeNull()
      expect(state.scale!).toBeCloseTo(expectedScale, 4)
    }
  })

  it('B08: distinguishes manual 100% from fit after zooming 125% → 100% and ignores pane resize', () => {
    const z125 = stepSvgZoom('fit', 1)
    expect(z125).toBe(1.25)
    const z100 = stepSvgZoom(z125, -1)
    expect(z100).toBe(1)

    const narrow = resolveSvgViewportState(SVG_SAMPLE_PORTRAIT.svg, z100, SVG_PANEL_SIZES.narrow)
    const wide = resolveSvgViewportState(SVG_SAMPLE_PORTRAIT.svg, z100, SVG_PANEL_SIZES.wide)

    expect(narrow.label).toBe('100%')
    expect(narrow.fitPressed).toBe(false)
    expect(narrow.autoFit).toBe(false)
    expect(narrow.scale).toBe(1)
    expect(wide.label).toBe('100%')
    expect(wide.scale).toBe(1)
    expect(wide.iframeWidthPx).toBe(narrow.iframeWidthPx)
    expect(wide.iframeHeightPx).toBe(narrow.iframeHeightPx)
  })

  it('B09: preserves manual 150% scale and scrollability across narrow → wide → narrow resize', () => {
    const expectedW = Math.round(SVG_SAMPLE_LANDSCAPE.expectedWidth * 1.5) + SVG_VIEWPORT_PADDING
    const expectedH = Math.round(SVG_SAMPLE_LANDSCAPE.expectedHeight * 1.5) + SVG_VIEWPORT_PADDING

    for (const box of [SVG_PANEL_SIZES.narrow, SVG_PANEL_SIZES.wide, SVG_PANEL_SIZES.narrow]) {
      const state = resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, 1.5, box)
      expect(state.label).toBe('150%')
      expect(state.fitPressed).toBe(false)
      expect(state.autoFit).toBe(false)
      expect(state.scale).toBe(1.5)
      expect(state.scrollable).toBe(true)
      expect(state.iframeWidthPx).toBe(expectedW)
      expect(state.iframeHeightPx).toBe(expectedH)
    }
  })

  it('B10: returns from manual 150% to automatic fit in one click and adapts on subsequent resize', () => {
    const before = resolveSvgViewportState(SVG_SAMPLE_VIEWBOX_ONLY.svg, 1.5, SVG_PANEL_SIZES.narrow)
    expect(before.label).toBe('150%')
    expect(before.autoFit).toBe(false)

    const fitted = resolveSvgViewportState(SVG_SAMPLE_VIEWBOX_ONLY.svg, 'fit', SVG_PANEL_SIZES.wide)
    const expectedWideScale = computeExpectedFitScale(1200, 900, SVG_PANEL_SIZES.wide.width, SVG_PANEL_SIZES.wide.height)
    expect(fitted.label).toBe(SVG_FIT_LABEL)
    expect(fitted.fitPressed).toBe(true)
    expect(fitted.autoFit).toBe(true)
    expect(fitted.scale!).toBeCloseTo(expectedWideScale, 4)
  })

  it('B11a: accepts root element with only a valid viewBox without missing-dimension notice', () => {
    const dims = inspectSvgDimensions('<svg viewBox="-10 -20 1200 900"></svg>')
    expect(dims).toEqual({ valid: true, width: 1200, height: 900, source: 'viewBox' })

    const state = resolveSvgViewportState('<svg viewBox="-10 -20 1200 900"></svg>', 'fit', SVG_PANEL_SIZES.wide)
    expect(state.showDimensionError).toBe(false)
    expect(state.dimensionMessage).toBeNull()
    expect(state.label).toBe(SVG_FIT_LABEL)
  })

  it('B11b: accepts root element with only absolute 2in and 100pt dimensions', () => {
    const dims = inspectSvgDimensions('<svg width="2in" height="100pt"></svg>')
    expect(dims.valid).toBe(true)
    if (!dims.valid) return
    expect(dims.source).toBe('attributes')
    expect(dims.width).toBeCloseTo(192, 6)
    expect(dims.height).toBeCloseTo((100 * 96) / 72, 6)

    const state = resolveSvgViewportState('<svg width="2in" height="100pt"></svg>', 'fit', SVG_PANEL_SIZES.narrow)
    expect(state.showDimensionError).toBe(false)
    expect(state.dimensionMessage).toBeNull()
  })

  const invalidDimensionCases: ReadonlyArray<{ name: string; svg: string }> = [
    { name: 'missing width (height only)', svg: '<svg height="200"></svg>' },
    { name: 'missing height (width only)', svg: '<svg width="300"></svg>' },
    { name: 'zero width and height', svg: '<svg width="0" height="0"></svg>' },
    { name: 'negative width and height', svg: '<svg width="-120" height="80"></svg>' },
    { name: 'non-finite width and height', svg: '<svg width="Infinity" height="NaN"></svg>' },
    { name: 'percentage-only width and height', svg: '<svg width="100%" height="100%"></svg>' },
    { name: 'nested element viewBox only', svg: '<svg><g><svg viewBox="0 0 100 100"></svg></g></svg>' },
    { name: 'root viewBox with zero width', svg: '<svg viewBox="0 0 0 100"></svg>' },
    { name: 'root viewBox with negative height', svg: '<svg viewBox="0 0 100 -50"></svg>' },
    { name: 'root viewBox with non-finite values', svg: '<svg viewBox="0 0 NaN Infinity"></svg>' },
  ]

  for (const item of invalidDimensionCases) {
    it(`B12 (${item.name}): reports missing dimension reason and source entry without fabricating 640×360`, () => {
      const dims = inspectSvgDimensions(item.svg)
      expect(dims.valid).toBe(false)
      if (dims.valid) return
      expect(dims.reason.length).toBeGreaterThan(0)
      expect(dims.message).toBe(SVG_MISSING_DIMENSIONS_MESSAGE)

      const state = resolveSvgViewportState(item.svg, 'fit', SVG_PANEL_SIZES.wide)
      expect(state.showDimensionError).toBe(true)
      expect(state.dimensionMessage).toBe(SVG_MISSING_DIMENSIONS_MESSAGE)
      expect(state.canViewSource).toBe(true)
    })
  }

  it('B13: does not misreport dimension error when hidden panel width is 0 and recovers fit when expanded', () => {
    const hidden = resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, 'fit', { width: 0, height: 0 })
    expect(hidden.showDimensionError).toBe(false)
    expect(hidden.dimensionMessage).toBeNull()
    expect(hidden.awaitingLayout).toBe(true)
    expect(hidden.scale).toBeNull()

    const expanded = resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, 'fit', { width: 480, height: 320 })
    const expectedScale = computeExpectedFitScale(1600, 800, 480, 320)
    expect(expanded.showDimensionError).toBe(false)
    expect(expanded.awaitingLayout).toBe(false)
    expect(expanded.label).toBe(SVG_FIT_LABEL)
    expect(expanded.scale).not.toBeNull()
    expect(expanded.scale!).toBeCloseTo(expectedScale, 4)
  })

  it('B14a: clamps repeated zoom-out at 50% and still returns to fit in one click', () => {
    let zoom: 'fit' | number = 1
    for (let i = 0; i < 6; i += 1) {
      zoom = stepSvgZoom(zoom, -1)
    }
    expect(zoom).toBe(0.5)
    expect(resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, zoom, SVG_PANEL_SIZES.narrow).label).toBe('50%')
    expect(resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, 'fit', SVG_PANEL_SIZES.narrow).label).toBe(SVG_FIT_LABEL)
  })

  it('B14b: clamps repeated zoom-in at 300% and still returns to fit in one click', () => {
    let zoom: 'fit' | number = 1
    for (let i = 0; i < 10; i += 1) {
      zoom = stepSvgZoom(zoom, 1)
    }
    expect(zoom).toBe(3)
    expect(resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, zoom, SVG_PANEL_SIZES.wide).label).toBe('300%')
    expect(resolveSvgViewportState(SVG_SAMPLE_LANDSCAPE.svg, 'fit', SVG_PANEL_SIZES.wide).label).toBe(SVG_FIT_LABEL)
  })

  it('wires the "适应" label and missing-dimension notice into svg-preview.tsx', () => {
    const svgSource = readFileSync(join(process.cwd(), 'src', 'features', 'artifact', 'svg-preview.tsx'), 'utf8')
    expect(svgSource).toContain("SVG_FIT_LABEL")
    expect(svgSource).toContain("SVG_MISSING_DIMENSIONS_MESSAGE")
  })
})
