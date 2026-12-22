/**
 * Trusted, on-demand Apache ECharts renderer for `ChartSpec` v1.
 *
 * Security & resource invariants:
 * - Only registers required chart/component modules via `echarts/core` + `CanvasRenderer`.
 * - Never accepts arbitrary ECharts `option`, JS callbacks, formatter strings, links, or HTML tooltips.
 * - Colors are sampled from `globals.css` CSS variables and updated when theme/palette changes.
 * - Observes container size via `ResizeObserver` and cleanly calls `chart.dispose()` on unmount.
 */
import { useEffect, useMemo, useRef, useState } from 'react'
import * as echarts from 'echarts/core'
import {
  BarChart,
  HeatmapChart,
  LineChart,
  PieChart,
  RadarChart,
  ScatterChart,
} from 'echarts/charts'
import {
  DataZoomComponent,
  GridComponent,
  LegendComponent,
  TitleComponent,
  TooltipComponent,
  VisualMapComponent,
} from 'echarts/components'
import { CanvasRenderer } from 'echarts/renderers'
import { ChartBarIcon, TableIcon } from '@/components/icons/muse'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import { iconSize } from '@/components/ui/size'
import type { ChartDataBinding } from '@/lib/contract'
import { notifyArtifactDataChanged, subscribeArtifactDataChanged } from './artifact-data-events'
import type { ChartSpec } from './spec'

echarts.use([
  LineChart,
  BarChart,
  PieChart,
  ScatterChart,
  RadarChart,
  HeatmapChart,
  TitleComponent,
  TooltipComponent,
  LegendComponent,
  GridComponent,
  VisualMapComponent,
  DataZoomComponent,
  CanvasRenderer,
])

interface ChartTheme {
  foreground: string
  muted: string
  border: string
  surface: string
  tonal: string
  palette: string[]
  fontSans: string
}

function readCssVar(styles: CSSStyleDeclaration, name: string): string {
  return styles.getPropertyValue(name).trim()
}

function readChartTheme(host: Element = document.documentElement): ChartTheme {
  const styles = getComputedStyle(host)
  const fallbackFg = getComputedStyle(document.body).color || 'currentColor'
  const fallbackBg = getComputedStyle(document.body).backgroundColor || 'transparent'
  const foreground = readCssVar(styles, '--color-foreground') || fallbackFg
  const muted = readCssVar(styles, '--color-muted-foreground') || foreground
  const border = readCssVar(styles, '--color-border') || muted
  const surface = readCssVar(styles, '--color-surface') || fallbackBg
  const tonal = readCssVar(styles, '--color-tonal') || surface
  const accent = readCssVar(styles, '--color-accent')
  const info = readCssVar(styles, '--color-info')
  const warning = readCssVar(styles, '--color-warning')
  const primary = readCssVar(styles, '--color-primary')
  const danger = readCssVar(styles, '--color-danger')
  const neutral = readCssVar(styles, '--color-neutral-status')
  const palette = [accent, info, primary, warning, danger, neutral].filter(Boolean)
  return {
    foreground,
    muted,
    border,
    surface,
    tonal,
    fontSans: readCssVar(styles, '--font-sans') || 'system-ui, sans-serif',
    palette: palette.length > 0 ? palette : [foreground],
  }
}

function buildOption(spec: ChartSpec, theme: ChartTheme): echarts.EChartsCoreOption {
  const unitSuffix = spec.unit ? ` ${spec.unit}` : ''
  const showLegend = spec.showLegend ?? !('series' in spec && spec.series.length === 1 && spec.title?.includes(spec.series[0].name))
  const baseText = { color: theme.foreground, fontFamily: theme.fontSans }
  const tooltipBase = {
    renderMode: 'richText' as const,
    confine: true,
    backgroundColor: theme.surface,
    borderColor: theme.border,
    borderWidth: 1,
    textStyle: { color: theme.foreground, fontFamily: theme.fontSans, fontSize: 12 },
  }
  const legendBase = showLegend
    ? {
        show: true,
        bottom: 0,
        textStyle: { color: theme.muted, fontFamily: theme.fontSans, fontSize: 12 },
      }
    : { show: false }

  switch (spec.kind) {
    case 'line':
    case 'area':
    case 'bar':
    case 'stackedBar': {
      const isArea = spec.kind === 'area'
      const isBar = spec.kind === 'bar' || spec.kind === 'stackedBar'
      const isStacked = spec.kind === 'stackedBar'
      const useZoom = spec.showZoom ?? spec.categories.length > 16
      return {
        animation: false,
        color: theme.palette,
        textStyle: baseText,
        tooltip: {
          ...tooltipBase,
          trigger: 'axis',
          axisPointer: { type: isBar ? 'shadow' : 'line' },
          valueFormatter: (value: unknown) => (value === null || value === undefined ? '—' : `${String(value)}${unitSuffix}`),
        },
        legend: legendBase,
        grid: {
          left: 12,
          right: 16,
          top: 20,
          bottom: (showLegend ? 32 : 12) + (useZoom ? 28 : 0),
          outerBoundsMode: 'same',
          outerBoundsContain: 'axisLabel',
        },
        xAxis: {
          type: 'category',
          data: spec.categories,
          axisLine: { lineStyle: { color: theme.border } },
          axisLabel: { color: theme.muted, fontSize: 11 },
        },
        yAxis: {
          type: 'value',
          name: spec.unit ?? '',
          nameTextStyle: { color: theme.muted, fontSize: 11 },
          axisLabel: { color: theme.muted, fontSize: 11 },
          splitLine: { lineStyle: { color: theme.border, type: 'solid', opacity: 0.55 } },
        },
        dataZoom: useZoom ? [{ type: 'inside' }, { type: 'slider', bottom: showLegend ? 24 : 4, height: 18 }] : undefined,
        series: spec.series.map((s) => ({
          name: s.name,
          type: isBar ? 'bar' : 'line',
          stack: isStacked ? 'total' : undefined,
          smooth: !isBar,
          barMaxWidth: 32,
          itemStyle: isBar ? { borderRadius: isStacked ? 0 : [4, 4, 0, 0] } : undefined,
          areaStyle: isArea ? { opacity: 0.18 } : undefined,
          data: s.values,
        })),
      }
    }
    case 'pie':
    case 'donut': {
      const isDonut = spec.kind === 'donut'
      return {
        animation: false,
        color: theme.palette,
        textStyle: baseText,
        tooltip: {
          ...tooltipBase,
          trigger: 'item',
          valueFormatter: (value: unknown) => `${String(value)}${unitSuffix}`,
        },
        legend: legendBase,
        series: [
          {
            name: spec.title ?? '占比',
            type: 'pie',
            radius: isDonut ? ['52%', '70%'] : '70%',
            center: ['50%', showLegend ? '43%' : '50%'],
            avoidLabelOverlap: true,
            itemStyle: { borderColor: theme.surface, borderWidth: 2, borderRadius: 4 },
            label: { show: false },
            emphasis: { label: { show: false } },
            data: spec.data,
          },
        ],
      }
    }
    case 'scatter': {
      const useZoom = spec.showZoom ?? false
      return {
        animation: false,
        color: theme.palette,
        textStyle: baseText,
        tooltip: {
          ...tooltipBase,
          trigger: 'item',
          valueFormatter: (value: unknown) => (Array.isArray(value) ? `(${String(value[0])}, ${String(value[1])})` : String(value)),
        },
        legend: legendBase,
        grid: {
          left: 16,
          right: 20,
          top: 24,
          bottom: (showLegend ? 32 : 16) + (useZoom ? 28 : 0),
          outerBoundsMode: 'same',
          outerBoundsContain: 'axisLabel',
        },
        xAxis: {
          type: 'value',
          name: spec.xAxisLabel ?? '',
          nameTextStyle: { color: theme.muted, fontSize: 11 },
          axisLabel: { color: theme.muted, fontSize: 11 },
          splitLine: { lineStyle: { color: theme.border, type: 'solid', opacity: 0.55 } },
        },
        yAxis: {
          type: 'value',
          name: spec.yAxisLabel ?? '',
          nameTextStyle: { color: theme.muted, fontSize: 11 },
          axisLabel: { color: theme.muted, fontSize: 11 },
          splitLine: { lineStyle: { color: theme.border, type: 'solid', opacity: 0.55 } },
        },
        dataZoom: useZoom ? [{ type: 'inside', xAxisIndex: 0 }, { type: 'inside', yAxisIndex: 0 }] : undefined,
        series: spec.series.map((s) => ({
          name: s.name,
          type: 'scatter',
          symbolSize: 10,
          data: s.points,
        })),
      }
    }
    case 'radar': {
      return {
        animation: false,
        color: theme.palette,
        textStyle: baseText,
        tooltip: { ...tooltipBase, trigger: 'item' },
        legend: legendBase,
        radar: {
          center: ['50%', showLegend ? '46%' : '50%'],
          radius: '64%',
          indicator: spec.indicators,
          axisName: { color: theme.foreground, fontSize: 11 },
          splitLine: { lineStyle: { color: theme.border } },
          splitArea: { areaStyle: { color: [theme.surface, theme.tonal] } },
          axisLine: { lineStyle: { color: theme.border } },
        },
        series: [
          {
            type: 'radar',
            data: spec.series.map((s) => ({
              value: s.values,
              name: s.name,
              areaStyle: { opacity: 0.14 },
            })),
          },
        ],
      }
    }
    case 'heatmap': {
      const nums = spec.values.map(([, , v]) => v).filter((v): v is number => typeof v === 'number')
      const min = nums.length > 0 ? Math.min(...nums) : 0
      const max = nums.length > 0 ? Math.max(...nums) : 100
      return {
        animation: false,
        textStyle: baseText,
        tooltip: {
          ...tooltipBase,
          position: 'top',
          valueFormatter: (value: unknown) => {
            if (Array.isArray(value)) return value[2] === null ? '—' : `${String(value[2])}${unitSuffix}`
            return String(value)
          },
        },
        grid: {
          left: 16,
          right: 16,
          top: 16,
          bottom: 52,
          outerBoundsMode: 'same',
          outerBoundsContain: 'axisLabel',
        },
        xAxis: {
          type: 'category',
          data: spec.xCategories,
          axisLabel: { color: theme.muted, fontSize: 11 },
          splitArea: { show: true },
        },
        yAxis: {
          type: 'category',
          data: spec.yCategories,
          axisLabel: { color: theme.muted, fontSize: 11 },
          splitArea: { show: true },
        },
        visualMap: {
          min,
          max: max === min ? min + 1 : max,
          text: [String(max === min ? min + 1 : max), String(min)],
          orient: 'horizontal',
          left: 'center',
          bottom: 4,
          calculable: false,
          itemWidth: 12,
          itemHeight: 120,
          textStyle: { color: theme.muted, fontSize: 11 },
          inRange: { color: [theme.tonal, theme.palette[0]] },
        },
        series: [
          {
            name: spec.title ?? '热力值',
            type: 'heatmap',
            data: spec.values.map(([x, y, v]) => [x, y, v ?? '-']),
            label: {
              show: spec.values.length <= 64,
              fontSize: 11,
              color: theme.foreground,
              backgroundColor: theme.surface,
              borderRadius: 3,
              padding: [1, 4],
            },
          },
        ],
      }
    }
  }
}

function formatNumberCell(value: unknown): string {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—'
  return value.toLocaleString()
}

export function ChartDataTable({ spec }: { spec: ChartSpec }) {
  const unitSuffix = spec.unit ? ` (${spec.unit})` : ''
  if (spec.kind === 'line' || spec.kind === 'area' || spec.kind === 'bar' || spec.kind === 'stackedBar') {
    const categories = Array.isArray(spec.categories) ? spec.categories : []
    const series = Array.isArray(spec.series) ? spec.series : []
    return (
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-xs">
          <thead>
            <tr className="border-b border-border text-muted-foreground">
              <th className="px-2.5 py-2 text-left font-medium">分类</th>
              {series.map((s, si) => (
                <th key={`${s.name}-${si}`} className="px-2.5 py-2 text-right font-medium">
                  {s.name}{unitSuffix}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {categories.map((cat, idx) => (
              <tr key={`${cat}-${idx}`} className="border-b border-border/70 last:border-b-0">
                <td className="px-2.5 py-1.5 text-foreground">{cat}</td>
                {series.map((s, si) => {
                  const raw = Array.isArray(s.values) ? s.values[idx] : null
                  return (
                    <td key={`${s.name}-${si}`} className="px-2.5 py-1.5 text-right font-mono tabular-nums text-foreground">
                      {formatNumberCell(raw)}
                    </td>
                  )
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    )
  }
  if (spec.kind === 'pie' || spec.kind === 'donut') {
    const data = Array.isArray(spec.data) ? spec.data : []
    const total = data.reduce((sum, item) => sum + (typeof item.value === 'number' && Number.isFinite(item.value) ? item.value : 0), 0)
    return (
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-xs">
          <thead>
            <tr className="border-b border-border text-muted-foreground">
              <th className="px-2.5 py-2 text-left font-medium">项</th>
              <th className="px-2.5 py-2 text-right font-medium">数值{unitSuffix}</th>
              <th className="px-2.5 py-2 text-right font-medium">占比</th>
            </tr>
          </thead>
          <tbody>
            {data.map((d, i) => (
              <tr key={`${d.name}-${i}`} className="border-b border-border/70 last:border-b-0">
                <td className="px-2.5 py-1.5 text-foreground">{d.name}</td>
                <td className="px-2.5 py-1.5 text-right font-mono tabular-nums">{formatNumberCell(d.value)}</td>
                <td className="px-2.5 py-1.5 text-right font-mono tabular-nums text-muted-foreground">
                  {total > 0 && typeof d.value === 'number' && Number.isFinite(d.value)
                    ? `${((d.value / total) * 100).toFixed(1)}%`
                    : '—'}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    )
  }
  if (spec.kind === 'scatter') {
    const series = Array.isArray(spec.series) ? spec.series : []
    return (
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-xs">
          <thead>
            <tr className="border-b border-border text-muted-foreground">
              <th className="px-2.5 py-2 text-left font-medium">系列</th>
              <th className="px-2.5 py-2 text-right font-medium">{spec.xAxisLabel || 'X'}</th>
              <th className="px-2.5 py-2 text-right font-medium">{spec.yAxisLabel || 'Y'}</th>
            </tr>
          </thead>
          <tbody>
            {series.flatMap((s, si) =>
              (Array.isArray(s.points) ? s.points : []).map((pt, i) => (
                <tr key={`${s.name}-${si}-${i}`} className="border-b border-border/70 last:border-b-0">
                  <td className="px-2.5 py-1.5">{s.name}</td>
                  <td className="px-2.5 py-1.5 text-right font-mono tabular-nums">{formatNumberCell(Array.isArray(pt) ? pt[0] : null)}</td>
                  <td className="px-2.5 py-1.5 text-right font-mono tabular-nums">{formatNumberCell(Array.isArray(pt) ? pt[1] : null)}</td>
                </tr>
              )),
            )}
          </tbody>
        </table>
      </div>
    )
  }
  if (spec.kind === 'radar') {
    const indicators = Array.isArray(spec.indicators) ? spec.indicators : []
    const series = Array.isArray(spec.series) ? spec.series : []
    return (
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-xs">
          <thead>
            <tr className="border-b border-border text-muted-foreground">
              <th className="px-2.5 py-2 text-left font-medium">维度（满分）</th>
              {series.map((s, si) => (
                <th key={`${s.name}-${si}`} className="px-2.5 py-2 text-right font-medium">{s.name}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {indicators.map((ind, idx) => (
              <tr key={`${ind.name}-${idx}`} className="border-b border-border/70 last:border-b-0">
                <td className="px-2.5 py-1.5">{ind.name}（{formatNumberCell(ind.max)}）</td>
                {series.map((s, si) => (
                  <td key={`${s.name}-${si}`} className="px-2.5 py-1.5 text-right font-mono tabular-nums">
                    {formatNumberCell(Array.isArray(s.values) ? s.values[idx] : null)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    )
  }
  if (spec.kind === 'heatmap') {
    const xCategories = Array.isArray(spec.xCategories) ? spec.xCategories : []
    const yCategories = Array.isArray(spec.yCategories) ? spec.yCategories : []
    const values = Array.isArray(spec.values) ? spec.values : []
    return (
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-xs">
          <thead>
            <tr className="border-b border-border text-muted-foreground">
              <th className="px-2.5 py-2 text-left font-medium">Y / X</th>
              {xCategories.map((x, xi) => (
                <th key={`${x}-${xi}`} className="px-2.5 py-2 text-right font-medium">{x}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {yCategories.map((y, yi) => (
              <tr key={`${y}-${yi}`} className="border-b border-border/70 last:border-b-0">
                <td className="px-2.5 py-1.5 font-medium">{y}</td>
                {xCategories.map((x, xi) => {
                  const match = values.find((triple) => Array.isArray(triple) && triple[0] === xi && triple[1] === yi)
                  return (
                    <td key={`${x}-${xi}`} className="px-2.5 py-1.5 text-right font-mono tabular-nums">
                      {match ? formatNumberCell(match[2]) : '—'}
                    </td>
                  )
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    )
  }
  return null
}

export interface EChartsRendererProps {
  spec: ChartSpec
  height?: number
  className?: string
  /** Rendered on the left of the caption row (before the title). */
  headerSlot?: React.ReactNode
  onReload?: () => void
  conversationId?: string
  artifactId?: string
  /** Changes when the chart artifact version/content updates, forcing a binding refetch. */
  refreshKey?: string | number
}

export function renderChartSpecToPngDataUrl(
  spec: ChartSpec,
  width = 960,
  height = 540,
  pixelRatio = 2,
): string {
  const safeW = Math.min(2048, Math.max(240, Math.round(width)))
  const safeH = Math.min(2048, Math.max(180, Math.round(height)))
  const safeRatio = Math.min(2, Math.max(1, pixelRatio))
  const host = document.createElement('div')
  host.style.position = 'fixed'
  host.style.left = '-99999px'
  host.style.top = '0'
  host.style.width = `${safeW}px`
  host.style.height = `${safeH}px`
  host.style.pointerEvents = 'none'
  document.body.appendChild(host)
  const theme = readChartTheme()
  const instance = echarts.init(host, undefined, { renderer: 'canvas' })
  try {
    instance.setOption(buildOption(spec, theme), { notMerge: true })
    return instance.getDataURL({
      type: 'png',
      pixelRatio: safeRatio,
      backgroundColor: theme.surface || getComputedStyle(document.body).backgroundColor,
    })
  } finally {
    instance.dispose()
    host.remove()
  }
}

export function EChartsRenderer({
  spec,
  height = 280,
  className,
  headerSlot,
  onReload,
  conversationId,
  artifactId,
  refreshKey,
}: EChartsRendererProps) {
  const containerRef = useRef<HTMLDivElement>(null)
  const chartRef = useRef<echarts.ECharts | null>(null)
  const [mode, setMode] = useState<'chart' | 'table'>('chart')
  const [themeVersion, setThemeVersion] = useState(0)
  const [renderError, setRenderError] = useState<string | null>(null)
  const [retryCount, setRetryCount] = useState(0)

  // Repaint automatically when theme/palette attributes or OS color scheme change.
  useEffect(() => {
    const bump = () => setThemeVersion((v) => v + 1)
    const observer = new MutationObserver(bump)
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme', 'data-palette'],
    })
    const mql = typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-color-scheme: dark)')
      : null
    mql?.addEventListener('change', bump)
    return () => {
      observer.disconnect()
      mql?.removeEventListener('change', bump)
    }
  }, [])

  const option = useMemo(() => {
    void themeVersion
    void retryCount
    return () => buildOption(spec, readChartTheme(containerRef.current ?? document.documentElement))
  }, [spec, themeVersion, retryCount])

  // Manage ECharts lifecycle strictly inside a dedicated host node (never shared with React children).
  useEffect(() => {
    if (mode !== 'chart') {
      setRenderError(null)
      return
    }
    const el = containerRef.current
    if (!el) return

    let disposed = false
    const ensureAndRender = () => {
      if (disposed || !el || el.clientWidth === 0 || el.clientHeight === 0) return
      try {
        if (!chartRef.current) {
          chartRef.current = echarts.getInstanceByDom(el) ?? echarts.init(el, undefined, { renderer: 'canvas' })
        }
        chartRef.current.setOption(option(), { notMerge: true })
        chartRef.current.resize()
        setRenderError(null)
      } catch (err) {
        setRenderError(err instanceof Error ? err.message : '图表渲染失败')
      }
    }

    ensureAndRender()
    let resizeRaf: number | null = null
    const ro = new ResizeObserver(() => {
      if (disposed || resizeRaf !== null) return
      resizeRaf = requestAnimationFrame(() => {
        resizeRaf = null
        if (disposed || !el || el.clientWidth === 0 || el.clientHeight === 0) return
        try {
          if (!chartRef.current) {
            chartRef.current = echarts.getInstanceByDom(el) ?? echarts.init(el, undefined, { renderer: 'canvas' })
            chartRef.current.setOption(option(), { notMerge: true })
          } else {
            chartRef.current.resize()
          }
          setRenderError(null)
        } catch (err) {
          setRenderError(err instanceof Error ? err.message : '图表渲染失败')
        }
      })
    })
    ro.observe(el)

    return () => {
      disposed = true
      if (resizeRaf !== null) {
        cancelAnimationFrame(resizeRaf)
        resizeRaf = null
      }
      ro.disconnect()
      if (chartRef.current) {
        try {
          if (!chartRef.current.isDisposed()) {
            chartRef.current.dispose()
          }
        } catch {
          /* ignore dispose errors on detached DOM nodes */
        }
        chartRef.current = null
      }
    }
  }, [mode, option])

  const [recomputing, setRecomputing] = useState(false)
  const [recomputeNote, setRecomputeNote] = useState<string | null>(null)
  const datasetBindingId = spec.datasetBindingId
  const [bindingState, setBindingState] = useState<ChartDataBinding | null>(null)
  const [bindingError, setBindingError] = useState<string | null>(null)
  const [bindingRefreshSeq, setBindingRefreshSeq] = useState(0)

  // Sibling sheet updates / chart artifact updates are observable in-app, so refetch
  // the live binding instead of keeping a stale closure over the initial binding state.
  useEffect(() => {
    return subscribeArtifactDataChanged((detail) => {
      if (detail.conversationId && conversationId && detail.conversationId !== conversationId) return
      const touchesBinding =
        detail.kind === 'datasetUpdated' ||
        (detail.kind === 'artifactUpdated' &&
          (!detail.artifactId || !artifactId || detail.artifactId === artifactId))
      if (!touchesBinding) return
      if (detail.kind === 'datasetUpdated') {
        setBindingState((prev) =>
          prev && (!detail.datasetArtifactId || prev.datasetArtifactId === detail.datasetArtifactId)
            ? { ...prev, stale: true }
            : prev,
        )
      }
      setBindingRefreshSeq((seq) => seq + 1)
    })
  }, [conversationId, artifactId])

  useEffect(() => {
    if (!datasetBindingId) {
      setBindingState(null)
      setBindingError(null)
      return
    }
    let cancelled = false
    setBindingError(null)
    void api
      .chartDataBindingGet(datasetBindingId)
      .then((binding) => {
        if (cancelled) return
        setBindingState(binding)
      })
      .catch((error: unknown) => {
        if (cancelled) return
        setBindingState((prev) =>
          prev && prev.id === datasetBindingId ? { ...prev, stale: true } : null,
        )
        setBindingError(error instanceof Error ? error.message : '无法读取图表数据绑定')
      })
    return () => {
      cancelled = true
    }
  }, [datasetBindingId, refreshKey, bindingRefreshSeq])

  const handleRecomputeBinding = async () => {
    if (!datasetBindingId) return
    setRecomputing(true)
    setRecomputeNote(null)
    try {
      const updated = await api.chartRecomputeBinding(datasetBindingId, null, null)
      setBindingState(updated)
      setRecomputeNote(`数据绑定已按最新数据源重算 (${updated.datasetVersion})`)
      // Refresh after recompute so any concurrent source update is reflected too.
      setBindingRefreshSeq((seq) => seq + 1)
      if (artifactId) {
        notifyArtifactDataChanged({
          kind: 'artifactUpdated',
          conversationId,
          artifactId,
          datasetArtifactId: updated.datasetArtifactId ?? undefined,
        })
      }
      onReload?.()
    } catch (e) {
      setRecomputeNote(e instanceof Error ? e.message : '数据绑定重算失败')
      setBindingRefreshSeq((seq) => seq + 1)
    } finally {
      setRecomputing(false)
    }
  }

  return (
    <figure className={cn('group/chart m-0 flex min-w-0 flex-col gap-3', className)}>
      <figcaption className="flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          {spec.title && <div className="text-module text-foreground break-words">{spec.title}</div>}
          {spec.subtitle && <div className="text-xs text-muted-foreground break-words">{spec.subtitle}</div>}
        </div>
        <div className="flex shrink-0 items-center gap-1 transition-opacity pointer-fine:opacity-0 group-hover/chart:opacity-100 focus-within:opacity-100">
          {datasetBindingId && (
            <button
              type="button"
              disabled={recomputing}
              onClick={() => void handleRecomputeBinding()}
              className="rounded-control border border-border bg-tonal px-2 py-0.5 text-xs text-foreground hover:bg-tonal-hover"
            >
              {recomputing
                ? '重算中…'
                : bindingState?.stale
                  ? '数据源已更新 · 重算绑定'
                  : '重算绑定'}
            </button>
          )}
          {recomputeNote && <span className="text-xs text-muted-foreground">{recomputeNote}</span>}
          {headerSlot && <div className="shrink-0">{headerSlot}</div>}
          <div role="group" aria-label="图表视图切换" className="flex shrink-0 items-center gap-0.5 rounded-control bg-tonal p-0.5">
          <button
            type="button"
            onClick={() => setMode('chart')}
            aria-pressed={mode === 'chart'}
            className={cn(
              'inline-flex h-6 items-center gap-1 rounded-sm px-2 text-xs motion-press',
              mode === 'chart' ? 'bg-selected-surface text-foreground shadow-soft' : 'text-muted-foreground hover:text-foreground',
            )}
          >
            <ChartBarIcon className={iconSize.xs} aria-hidden="true" />
            <span className="sr-only">图表</span>
          </button>
          <button
            type="button"
            onClick={() => setMode('table')}
            aria-pressed={mode === 'table'}
            className={cn(
              'inline-flex h-6 items-center gap-1 rounded-sm px-2 text-xs motion-press',
              mode === 'table' ? 'bg-selected-surface text-foreground shadow-soft' : 'text-muted-foreground hover:text-foreground',
            )}
          >
            <TableIcon className={iconSize.xs} aria-hidden="true" />
            <span className="sr-only">数据表</span>
          </button>
          </div>
        </div>
      </figcaption>
      {datasetBindingId && bindingState?.stale && !recomputing && (
        <div role="status" className="rounded-control bg-warning-soft px-2.5 py-1 text-xs text-warning">
          数据源已更新，图表绑定需重算以同步最新数据。
        </div>
      )}
      {datasetBindingId && bindingError && (
        <div role="alert" className="rounded-control bg-warning-soft px-2.5 py-1 text-xs text-warning">
          图表数据绑定读取失败：{bindingError}
        </div>
      )}
      {mode === 'chart' ? (
        renderError ? (
          <div
            key="echarts-error"
            role="alert"
            className="flex flex-col items-start gap-2 rounded-control border border-warning-border bg-warning-soft p-3 text-xs text-warning"
          >
            <span>图表画布渲染异常：{renderError}</span>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => setMode('table')}
                className="rounded-sm bg-surface px-2 py-1 text-foreground hover:bg-tonal-hover"
              >
                查看数据表
              </button>
              <button
                type="button"
                onClick={() => {
                  setRenderError(null)
                  setRetryCount((c) => c + 1)
                }}
                className="rounded-sm px-2 py-1 text-foreground underline hover:bg-tonal-hover"
              >
                重试渲染
              </button>
            </div>
          </div>
        ) : (
          <div
            key="echarts-host"
            ref={containerRef}
            role="img"
            aria-label={spec.title ?? '数据图表'}
            style={{ height: `${height}px` }}
            className="w-full min-w-0"
          />
        )
      ) : (
        <div key="echarts-table" className="rounded-control border border-border bg-surface p-1">
          <ChartDataTable spec={spec} />
        </div>
      )}
    </figure>
  )
}
