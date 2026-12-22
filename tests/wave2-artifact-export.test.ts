import { describe, expect, test } from 'bun:test'
import {
  base64ToBlob,
  renderChartToPngBase64,
  renderSvgToPngBase64,
  triggerBrowserDownload,
} from '@/features/artifact/export-client'
import type { ChartSpec } from '@/features/artifact/spec'

const PNG_DATA_URL = 'data:image/png;base64,aGVsbG8='

describe('export-client pure helpers', () => {
  test('base64ToBlob decodes bytes and sets mime', async () => {
    const blob = base64ToBlob('aGVsbG8=', 'text/plain')
    expect(blob.type).toBe('text/plain')
    expect(blob.size).toBe(5)
    expect(await new Response(blob).text()).toBe('hello')
    const empty = base64ToBlob('', 'image/png')
    expect(empty.size).toBe(0)
    expect(empty.type).toBe('image/png')
  })

  test('triggerBrowserDownload creates, clicks, removes anchor and revokes object URL', async () => {
    const created: string[] = []
    const revoked: string[] = []
    const originalCreate = URL.createObjectURL
    const originalRevoke = URL.revokeObjectURL
    const originalClick = HTMLAnchorElement.prototype.click
    const clicks: HTMLAnchorElement[] = []
    URL.createObjectURL = () => {
      const url = 'blob:mock-url'
      created.push(url)
      return url
    }
    URL.revokeObjectURL = (url: string) => {
      revoked.push(url)
    }
    HTMLAnchorElement.prototype.click = function click(this: HTMLAnchorElement) {
      clicks.push(this)
      expect(this.isConnected).toBe(true)
    }
    try {
      const blob = new Blob(['x'], { type: 'text/plain' })
      triggerBrowserDownload(blob, 'report.md')
      expect(created).toEqual(['blob:mock-url'])
      expect(clicks.length).toBe(1)
      expect(clicks[0].download).toBe('report.md')
      expect(clicks[0].rel).toBe('noopener noreferrer')
      expect(clicks[0].href).toBe('blob:mock-url')
      expect(clicks[0].isConnected).toBe(false)
      await new Promise((resolve) => setTimeout(resolve, 1100))
      expect(revoked).toEqual(['blob:mock-url'])
    } finally {
      URL.createObjectURL = originalCreate
      URL.revokeObjectURL = originalRevoke
      HTMLAnchorElement.prototype.click = originalClick
    }
  })
})

interface CanvasHarness {
  restore: () => void
  images: FakeImage[]
  contexts: FakeContext[]
  canvases: HTMLCanvasElement[]
}

interface FakeImage {
  decoding: string
  referrerPolicy: string
  onload: (() => void) | null
  onerror: (() => void) | null
  src: string
}

interface FakeContext {
  fillStyle: string
  fillRect: (...args: number[]) => void
  drawImage: (...args: unknown[]) => void
  canvas?: HTMLCanvasElement
  measureText?: (text: string) => { width: number }
}

function createCanvasHarness(options: {
  mode?: 'success' | 'no-context' | 'bad-data-url'
  imageMode?: 'load' | 'error'
  surfaceColor?: string
} = {}): CanvasHarness {
  const mode = options.mode ?? 'success'
  const imageMode = options.imageMode ?? 'load'
  const images: FakeImage[] = []
  const contexts: FakeContext[] = []
  const canvases: HTMLCanvasElement[] = []

  const originalImage = globalThis.Image
  const originalGetContext = HTMLCanvasElement.prototype.getContext
  const originalToDataURL = HTMLCanvasElement.prototype.toDataURL
  const originalCreateElement = document.createElement.bind(document)

  class MockImage implements FakeImage {
    decoding = ''
    referrerPolicy = ''
    onload: (() => void) | null = null
    onerror: (() => void) | null = null
    private _src = ''
    get src(): string {
      return this._src
    }
    set src(value: string) {
      this._src = value
      images.push(this)
      queueMicrotask(() => {
        if (imageMode === 'error') this.onerror?.()
        else this.onload?.()
      })
    }
  }

  const ctx: FakeContext = {
    fillStyle: '',
    fillRect() {},
    drawImage() {},
  }
  contexts.push(ctx)

  // @ts-expect-error test replacement for DOM Image
  globalThis.Image = MockImage

  HTMLCanvasElement.prototype.getContext = function getContext(this: HTMLCanvasElement) {
    ctx.canvas = this
    return mode === 'no-context' ? null : (ctx as unknown as CanvasRenderingContext2D)
  } as typeof HTMLCanvasElement.prototype.getContext

  HTMLCanvasElement.prototype.toDataURL = function toDataURL(this: HTMLCanvasElement) {
    canvases.push(this)
    return mode === 'bad-data-url' ? 'invalid-data' : PNG_DATA_URL
  }

  // capture canvas creation so sizes can be asserted
  document.createElement = function patchedCreateElement(tag: string, opts?: ElementCreationOptions) {
    const el = originalCreateElement(tag, opts)
    if (tag.toLowerCase() === 'canvas') canvases.push(el as HTMLCanvasElement)
    return el
  } as typeof document.createElement

  if (options.surfaceColor) {
    document.documentElement.style.setProperty('--color-surface', options.surfaceColor)
  }

  return {
    images,
    contexts,
    canvases,
    restore: () => {
      globalThis.Image = originalImage
      HTMLCanvasElement.prototype.getContext = originalGetContext
      HTMLCanvasElement.prototype.toDataURL = originalToDataURL
      document.createElement = originalCreateElement
      if (options.surfaceColor) {
        document.documentElement.style.removeProperty('--color-surface')
      }
    },
  }
}

describe('renderSvgToPngBase64', () => {
  test('sanitizes SVG, loads via data URL, clamps dimensions and paints background', async () => {
    const harness = createCanvasHarness({ surfaceColor: '#fafafa' })
    try {
      const svg = '<svg width="200" height="100" viewBox="0 0 200 100"><script>alert(1)</script><rect width="200" height="100" fill="#123"/></svg>'
      const result = await renderSvgToPngBase64(svg, 2)
      expect(result).toBe('aGVsbG8=')
      expect(harness.images.length).toBe(1)
      expect(harness.images[0].decoding).toBe('sync')
      expect(harness.images[0].referrerPolicy).toBe('no-referrer')
      expect(harness.images[0].src.startsWith('data:image/svg+xml;base64,')).toBe(true)
      const decoded = new TextDecoder().decode(
        Uint8Array.from(atob(harness.images[0].src.split(',')[1]), (c) => c.charCodeAt(0)),
      )
      expect(decoded).not.toContain('<script')
      expect(harness.canvases[0].width).toBe(400)
      expect(harness.canvases[0].height).toBe(200)
      expect(harness.contexts[0].fillStyle).toBe('#fafafa')
    } finally {
      harness.restore()
    }
  })

  test('falls back to body background when surface token is empty and clamps max edge', async () => {
    const harness = createCanvasHarness()
    try {
      const svg = '<svg width="4000" height="1000" viewBox="0 0 4000 1000"><rect width="10" height="10"/></svg>'
      const result = await renderSvgToPngBase64(svg, 2)
      expect(result).toBe('aGVsbG8=')
      expect(harness.canvases[0].width).toBe(4096)
      expect(harness.canvases[0].height).toBe(1024)
    } finally {
      harness.restore()
    }
  })

  test('clamps tall/edge and minimum dimensions at 1px', async () => {
    const harness = createCanvasHarness()
    try {
      const tall = '<svg width="10" height="4000" viewBox="0 0 10 4000"><rect /></svg>'
      await renderSvgToPngBase64(tall, 2)
      expect(harness.canvases[0].width).toBe(10)
      expect(harness.canvases[0].height).toBe(4096)

      // extreme tall ratio: width clamps up to at least 1px while height hits 4096
      const before = harness.canvases.length
      const extreme = '<svg width="1" height="100000"><rect /></svg>'
      await renderSvgToPngBase64(extreme, 1)
      expect(harness.canvases[before].width).toBe(1)
      expect(harness.canvases[before].height).toBe(4096)
    } finally {
      harness.restore()
    }
  })

  test('rejects non-SVG content, image load errors, missing canvas context, and invalid data urls', async () => {
    await expect(renderSvgToPngBase64('<div>not svg</div>')).rejects.toThrow('SVG 无法安全解析')
    const errorHarness = createCanvasHarness({ imageMode: 'error' })
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow('SVG 图像渲染失败')
    } finally {
      errorHarness.restore()
    }
    const noCtx = createCanvasHarness({ mode: 'no-context' })
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow('浏览器画布上下文不可用')
    } finally {
      noCtx.restore()
    }
    const badUrl = createCanvasHarness({ mode: 'bad-data-url' })
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow('无效的 PNG 数据')
    } finally {
      badUrl.restore()
    }
    // sanitized markup lacks the expected data URL marker -> snapshot failure
    const harness = createCanvasHarness()
    const originalExec = RegExp.prototype.exec
    RegExp.prototype.exec = function patchedExec(this: RegExp, input: string) {
      if (this.source.includes('base64') && this.source.includes('svg')) return null
      return originalExec.call(this, input)
    } as typeof RegExp.prototype.exec
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow('SVG 安全快照生成失败')
    } finally {
      RegExp.prototype.exec = originalExec
      harness.restore()
    }
  })
})

describe('renderChartToPngBase64', () => {
  test('renders chart through echarts renderer and decodes base64', async () => {
    const originalGetContext = HTMLCanvasElement.prototype.getContext
    const originalToDataURL = HTMLCanvasElement.prototype.toDataURL
    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    const originalClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
    const noop = () => {}
    const gradient = { addColorStop: noop }
    const fake2d = new Proxy(
      {
        canvas: null as unknown,
        measureText: (text: string) => ({ width: text.length * 6 }),
        createLinearGradient: () => gradient,
        createRadialGradient: () => gradient,
        createPattern: () => ({}),
        getImageData: () => ({ data: new Uint8ClampedArray(4) }),
        setLineDash: noop,
        save: noop,
        restore: noop,
        beginPath: noop,
        closePath: noop,
        moveTo: noop,
        lineTo: noop,
        arc: noop,
        rect: noop,
        fill: noop,
        stroke: noop,
        fillRect: noop,
        strokeRect: noop,
        clearRect: noop,
        fillText: noop,
        strokeText: noop,
        translate: noop,
        scale: noop,
        rotate: noop,
        setTransform: noop,
        transform: noop,
        clip: noop,
        drawImage: noop,
        putImageData: noop,
        isPointInPath: () => false,
      },
      {
        get(target, prop) {
          if (prop in target) return (target as Record<PropertyKey, unknown>)[prop]
          return noop
        },
        set(target, prop, value) {
          ;(target as Record<PropertyKey, unknown>)[prop] = value
          return true
        },
      },
    )

    HTMLCanvasElement.prototype.getContext = function getContext() {
      return fake2d as unknown as CanvasRenderingContext2D
    } as typeof HTMLCanvasElement.prototype.getContext
    HTMLCanvasElement.prototype.toDataURL = () => PNG_DATA_URL
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get() {
        return Number.parseFloat((this as HTMLElement).style?.width || '960') || 960
      },
    })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
      configurable: true,
      get() {
        return Number.parseFloat((this as HTMLElement).style?.height || '540') || 540
      },
    })
    try {
      const spec: ChartSpec = {
        schemaVersion: 1,
        kind: 'line',
        title: 'T',
        categories: ['A', 'B'],
        series: [{ name: 'S', values: [1, 2] }],
      }
      const result = await renderChartToPngBase64(spec)
      expect(result).toBe('aGVsbG8=')

      const specs: ChartSpec[] = [
        {
          schemaVersion: 1,
          kind: 'area',
          title: 'S 趋势',
          categories: ['A'],
          series: [{ name: 'S', values: [1] }],
        },
        {
          schemaVersion: 1,
          kind: 'stackedBar',
          showLegend: true,
          showZoom: true,
          unit: '元',
          categories: Array.from({ length: 17 }, (_, i) => `c${i}`),
          series: [{ name: 'S', values: Array.from({ length: 17 }, (_, i) => i) }],
        },
        {
          schemaVersion: 1,
          kind: 'bar',
          showLegend: false,
          categories: ['A'],
          series: [{ name: 'S', values: [2] }],
        },
        {
          schemaVersion: 1,
          kind: 'pie',
          title: '饼图',
          unit: '个',
          showLegend: true,
          data: [{ name: 'A', value: 1 }],
        },
        {
          schemaVersion: 1,
          kind: 'donut',
          data: [{ name: 'A', value: 1 }],
        },
        {
          schemaVersion: 1,
          kind: 'scatter',
          showZoom: true,
          showLegend: true,
          xAxisLabel: 'X',
          yAxisLabel: 'Y',
          series: [{ name: 'S', points: [[1, 2]] }],
        },
        {
          schemaVersion: 1,
          kind: 'scatter',
          series: [{ name: 'S', points: [[1, 2]] }],
        },
        {
          schemaVersion: 1,
          kind: 'radar',
          showLegend: true,
          indicators: [
            { name: 'A', max: 10 },
            { name: 'B', max: 20 },
            { name: 'C', max: 30 },
          ],
          series: [{ name: 'S', values: [1, 2, 3] }],
        },
        {
          schemaVersion: 1,
          kind: 'radar',
          indicators: [
            { name: 'A', max: 10 },
            { name: 'B', max: 20 },
            { name: 'C', max: 30 },
          ],
          series: [{ name: 'S', values: [1, 2, 3] }],
        },
        {
          schemaVersion: 1,
          kind: 'heatmap',
          title: '热力',
          xCategories: ['x1', 'x2'],
          yCategories: ['y1', 'y2'],
          values: [
            [0, 0, 1],
            [1, 1, 5],
            [0, 1, null],
          ],
        },
        {
          schemaVersion: 1,
          kind: 'heatmap',
          xCategories: ['x'],
          yCategories: ['y'],
          values: [[0, 0, 2]],
        },
        {
          schemaVersion: 1,
          kind: 'heatmap',
          xCategories: ['x'],
          yCategories: ['y'],
          values: [[0, 0, null]],
        },
      ]
      for (const chartSpec of specs) {
        expect(await renderChartToPngBase64(chartSpec, 300, 200, 1)).toBe('aGVsbG8=')
      }
    } finally {
      HTMLCanvasElement.prototype.getContext = originalGetContext
      HTMLCanvasElement.prototype.toDataURL = originalToDataURL
      if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientWidth')
      if (originalClientHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalClientHeight)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
    }
  })
})
