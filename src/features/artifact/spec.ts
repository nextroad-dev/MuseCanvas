/**
 * Strict TypeScript discriminated unions & runtime guards for `ChartSpec` v1 and
 * `CompositionSpec` v1. Mirrors `src-tauri/src/artifact_spec.rs` line-for-line.
 */

export const MAX_ARTIFACT_SPEC_BYTES = 2 * 1024 * 1024
export const MAX_NODES = 200
export const MAX_DEPTH = 8
export const MAX_CHARTS = 12
export const MAX_TOTAL_POINTS = 20_000
export const MAX_SVG_BYTES = 512 * 1024
export const MAX_TABLE_COLS = 50
export const MAX_TABLE_ROWS = 500
export const MAX_LIST_ITEMS = 100
export const MAX_CATEGORIES = 500
export const MAX_SERIES = 20
export const MAX_PIE_ITEMS = 50
export const MAX_RADAR_INDICATORS = 20
export const MAX_RADAR_SERIES = 10
export const MAX_HEATMAP_AXIS = 60

const DANGEROUS_KEYS = new Set(['__proto__', 'constructor', 'prototype'])
const ID_RE = /^[A-Za-z0-9_-]{1,64}$/
const ICON_RE = /^[a-z0-9-]{1,48}$/

// ---- ChartSpec v1

export interface ChartBase {
  schemaVersion: 1
  /** Optional link to a sheet dataset binding; allowed on every chart kind (mirrors Rust `check_chart_keys`). */
  datasetBindingId?: string
  title?: string
  subtitle?: string
  unit?: string
  showLegend?: boolean
  showZoom?: boolean
}

export interface CartesianChartSpec extends ChartBase {
  kind: 'line' | 'area' | 'bar' | 'stackedBar'
  categories: string[]
  series: { name: string; values: (number | null)[] }[]
}

export interface PieChartSpec extends ChartBase {
  kind: 'pie' | 'donut'
  data: { name: string; value: number }[]
}

export interface ScatterChartSpec extends ChartBase {
  kind: 'scatter'
  xAxisLabel?: string
  yAxisLabel?: string
  series: { name: string; points: [number, number][] }[]
}

export interface RadarChartSpec extends ChartBase {
  kind: 'radar'
  indicators: { name: string; max: number }[]
  series: { name: string; values: number[] }[]
}

export interface HeatmapChartSpec extends ChartBase {
  kind: 'heatmap'
  xCategories: string[]
  yCategories: string[]
  values: [number, number, number | null][]
}

export type ChartSpec =
  | CartesianChartSpec
  | PieChartSpec
  | ScatterChartSpec
  | RadarChartSpec
  | HeatmapChartSpec

// ---- CompositionSpec v1 (21 built-in components)

export type Tone = 'default' | 'muted' | 'accent' | 'success' | 'warning' | 'danger'
export type CalloutTone = 'info' | 'success' | 'warning' | 'danger' | 'neutral'
export type BadgeTone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger' | 'info'
export type GapSize = 'sm' | 'md' | 'lg'
export type AlignMode = 'start' | 'center' | 'end' | 'stretch'
export type StatusStep = 'done' | 'current' | 'upcoming'
export type TimelineStatus = StatusStep | 'warning' | 'danger'

export interface PageNode {
  id: string
  type: 'Page'
  title?: string
  subtitle?: string
  children: CompositionNode[]
}

export interface SectionNode {
  id: string
  type: 'Section'
  title?: string
  description?: string
  children: CompositionNode[]
}

export interface GridNode {
  id: string
  type: 'Grid'
  columns: 1 | 2 | 3 | 4
  gap?: GapSize
  children: CompositionNode[]
}

export interface StackNode {
  id: string
  type: 'Stack'
  direction?: 'vertical' | 'horizontal'
  gap?: GapSize
  align?: AlignMode
  children: CompositionNode[]
}

export interface DividerNode {
  id: string
  type: 'Divider'
  label?: string
}

export interface HeadingNode {
  id: string
  type: 'Heading'
  text: string
  level?: 1 | 2 | 3 | 4
}

export interface TextNode {
  id: string
  type: 'Text'
  text: string
  tone?: Tone
  size?: 'sm' | 'base' | 'lg'
}

export interface MarkdownNode {
  id: string
  type: 'Markdown'
  content: string
}

export interface CalloutNode {
  id: string
  type: 'Callout'
  tone?: CalloutTone
  title?: string
  text: string
  icon?: string
}

export interface QuoteNode {
  id: string
  type: 'Quote'
  text: string
  author?: string
}

export interface CodeNode {
  id: string
  type: 'Code'
  code: string
  language?: string
  title?: string
}

export interface IconNode {
  id: string
  type: 'Icon'
  name: string
  label?: string
  size?: 'sm' | 'md' | 'lg'
  tone?: Tone
}

export interface BadgeNode {
  id: string
  type: 'Badge'
  text: string
  tone?: BadgeTone
  icon?: string
}

export interface ListNode {
  id: string
  type: 'List'
  ordered?: boolean
  items: (string | { text: string; icon?: string; detail?: string })[]
}

export interface TimelineNode {
  id: string
  type: 'Timeline'
  items: { time: string; title: string; description?: string; status?: TimelineStatus; icon?: string }[]
}

export interface StepsNode {
  id: string
  type: 'Steps'
  items: { title: string; description?: string; status?: StatusStep }[]
}

export interface MetricNode {
  id: string
  type: 'Metric'
  label: string
  value: number | string
  unit?: string
  delta?: string
  deltaTone?: 'positive' | 'negative' | 'neutral'
  description?: string
  icon?: string
}

export interface ProgressNode {
  id: string
  type: 'Progress'
  label: string
  value: number
  max?: number
  unit?: string
  tone?: 'default' | 'accent' | 'success' | 'warning' | 'danger'
  showValue?: boolean
}

export interface TableColumn {
  key: string
  label: string
  align?: 'left' | 'center' | 'right'
}

export interface TableNode {
  id: string
  type: 'Table'
  caption?: string
  columns: TableColumn[]
  rows: Record<string, string | number | boolean | null>[]
}

export interface ChartNode {
  id: string
  type: 'Chart'
  spec: ChartSpec
}

export interface SvgNode {
  id: string
  type: 'Svg'
  content: string
  title?: string
  height?: number
}

export type CompositionNode =
  | PageNode
  | SectionNode
  | GridNode
  | StackNode
  | DividerNode
  | HeadingNode
  | TextNode
  | MarkdownNode
  | CalloutNode
  | QuoteNode
  | CodeNode
  | IconNode
  | BadgeNode
  | ListNode
  | TimelineNode
  | StepsNode
  | MetricNode
  | ProgressNode
  | TableNode
  | ChartNode
  | SvgNode
  | { id: string; type:'Chat'; title:string }
  | { id: string; type:'Html'; content:string }
  | { id: string; type:'ChatSnapshot'; messages: {role:'user'|'assistant';text:string}[] }

export interface CompositionSpec {
  schemaVersion: 1 | 2
  theme?: Record<string,string>
  variants?: Map<string,CompositionSpec>
  root: PageNode
}

export type ParseResult<T> = { ok: true; value: T } | { ok: false; error: string }

// ---- Validation runtime

interface ValidationContext {
  ids: Set<string>
  nodes: number
  charts: number
  dataPoints: number
}

class SpecError extends Error {
  constructor(path: string, message: string) {
    super(`${path}: ${message}`)
  }
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}

function expectObject(v: unknown, path: string): Record<string, unknown> {
  if (!isPlainObject(v)) throw new SpecError(path, 'expected JSON object')
  return v
}

function expectArray(v: unknown, path: string): unknown[] {
  if (!Array.isArray(v)) throw new SpecError(path, 'expected JSON array')
  return v
}

function checkKeys(obj: Record<string, unknown>, allowed: readonly string[], path: string) {
  for (const key of Object.keys(obj)) {
    if (DANGEROUS_KEYS.has(key)) throw new SpecError(path, `forbidden object key "${key}"`)
    if (!allowed.includes(key)) throw new SpecError(path, `unknown property "${key}"`)
  }
}

function requireField(obj: Record<string, unknown>, key: string, path: string): unknown {
  if (!Object.prototype.hasOwnProperty.call(obj, key) || obj[key] === undefined) {
    throw new SpecError(`${path}.${key}`, 'missing required field')
  }
  return obj[key]
}

function checkStr(v: unknown, path: string, maxChars: number, allowEmpty: boolean): string {
  if (typeof v !== 'string') throw new SpecError(path, 'expected string')
  if (v.includes('\0')) throw new SpecError(path, 'null byte is not allowed')
  if (!allowEmpty && v.trim().length === 0) throw new SpecError(path, 'string must not be empty')
  if (Array.from(v).length > maxChars) throw new SpecError(path, `exceeds ${maxChars} characters`)
  return v
}

function requireStr(obj: Record<string, unknown>, key: string, path: string, maxChars: number, allowEmpty = false): string {
  return checkStr(requireField(obj, key, path), `${path}.${key}`, maxChars, allowEmpty)
}

function optStr(obj: Record<string, unknown>, key: string, path: string, maxChars: number, allowEmpty = true): string | undefined {
  if (!Object.prototype.hasOwnProperty.call(obj, key) || obj[key] === null || obj[key] === undefined) return undefined
  return checkStr(obj[key], `${path}.${key}`, maxChars, allowEmpty)
}

function optBool(obj: Record<string, unknown>, key: string, path: string): boolean | undefined {
  if (!Object.prototype.hasOwnProperty.call(obj, key) || obj[key] === undefined) return undefined
  if (typeof obj[key] !== 'boolean') throw new SpecError(`${path}.${key}`, 'expected boolean')
  return obj[key]
}

function requireFinite(v: unknown, path: string): number {
  if (typeof v !== 'number' || !Number.isFinite(v)) throw new SpecError(path, 'expected finite number')
  return v
}

function requireNonNegInt(v: unknown, path: string): number {
  const n = requireFinite(v, path)
  if (!Number.isInteger(n) || n < 0) throw new SpecError(path, 'expected non-negative integer')
  return n
}

function optEnum<T extends string>(obj: Record<string, unknown>, key: string, path: string, allowed: readonly T[]): T | undefined {
  if (!Object.prototype.hasOwnProperty.call(obj, key) || obj[key] === undefined) return undefined
  const s = checkStr(obj[key], `${path}.${key}`, 40, false)
  if (!allowed.includes(s as T)) throw new SpecError(`${path}.${key}`, `must be one of: ${allowed.join(', ')}`)
  return s as T
}

function checkIconKey(obj: Record<string, unknown>, key: string, path: string) {
  const icon = optStr(obj, key, path, 48, false)
  if (icon !== undefined && !ICON_RE.test(icon)) {
    throw new SpecError(`${path}.${key}`, 'icon key must contain only lowercase letters, digits, or hyphens')
  }
}

function recordPoints(ctx: ValidationContext, count: number, path: string) {
  ctx.dataPoints += count
  if (ctx.dataPoints > MAX_TOTAL_POINTS) {
    throw new SpecError(path, `total chart data points exceed limit of ${MAX_TOTAL_POINTS}`)
  }
}

function parseJsonSafe(content: string): unknown {
  const byteLen = new TextEncoder().encode(content).byteLength
  if (byteLen > MAX_ARTIFACT_SPEC_BYTES) {
    throw new SpecError('$', 'artifact content exceeds 2 MiB')
  }
  if (!content.trim()) throw new SpecError('$', 'artifact JSON content cannot be empty')
  // Guard dangerous keys directly via raw JSON reviver so `__proto__` is caught before JS drops it
  const parsed: unknown = JSON.parse(content, (key, value) => {
    if (DANGEROUS_KEYS.has(key)) throw new SpecError('$', `forbidden object key "${key}"`)
    return value
  })
  return parsed
}

/**
 * Mirrors Rust `check_chart_keys`: charts may carry an optional non-empty
 * `datasetBindingId` (max 128 chars) in addition to the kind whitelist.
 */
function checkChartKeys(obj: Record<string, unknown>, allowed: readonly string[], path: string) {
  if (Object.prototype.hasOwnProperty.call(obj, 'datasetBindingId')) {
    checkStr(obj.datasetBindingId, `${path}.datasetBindingId`, 128, false)
  }
  const rest: Record<string, unknown> = {}
  for (const [key, entry] of Object.entries(obj)) {
    if (key !== 'datasetBindingId') rest[key] = entry
  }
  checkKeys(rest, allowed, path)
}

function validateChartValue(value: unknown, path: string, ctx: ValidationContext): ChartSpec {
  ctx.charts += 1
  if (ctx.charts > MAX_CHARTS) throw new SpecError(path, `chart count exceeds limit of ${MAX_CHARTS}`)
  const obj = expectObject(value, path)
  const schemaVersion = requireNonNegInt(requireField(obj, 'schemaVersion', path), `${path}.schemaVersion`)
  if (schemaVersion !== 1) throw new SpecError(`${path}.schemaVersion`, `unsupported chart schemaVersion ${schemaVersion}; expected 1`)
  const kind = requireStr(obj, 'kind', path, 32)
  optStr(obj, 'title', path, 120)
  optStr(obj, 'subtitle', path, 200)
  optStr(obj, 'unit', path, 32)
  optBool(obj, 'showLegend', path)
  optBool(obj, 'showZoom', path)

  if (kind === 'line' || kind === 'area' || kind === 'bar' || kind === 'stackedBar') {
    checkChartKeys(obj, ['schemaVersion', 'kind', 'title', 'subtitle', 'unit', 'showLegend', 'showZoom', 'categories', 'series'], path)
    const categories = expectArray(requireField(obj, 'categories', path), `${path}.categories`)
    if (categories.length < 1 || categories.length > MAX_CATEGORIES) {
      throw new SpecError(`${path}.categories`, `must contain 1 to ${MAX_CATEGORIES} items`)
    }
    categories.forEach((c, i) => checkStr(c, `${path}.categories[${i}]`, 80, false))
    const series = expectArray(requireField(obj, 'series', path), `${path}.series`)
    if (series.length < 1 || series.length > MAX_SERIES) {
      throw new SpecError(`${path}.series`, `must contain 1 to ${MAX_SERIES} series`)
    }
    series.forEach((item, i) => {
      const sPath = `${path}.series[${i}]`
      const sObj = expectObject(item, sPath)
      checkChartKeys(sObj, ['name', 'values'], sPath)
      requireStr(sObj, 'name', sPath, 80)
      const values = expectArray(requireField(sObj, 'values', sPath), `${sPath}.values`)
      if (values.length !== categories.length) {
        throw new SpecError(`${sPath}.values`, `expected ${categories.length} items to match categories, got ${values.length}`)
      }
      values.forEach((v, j) => {
        if (v !== null) requireFinite(v, `${sPath}.values[${j}]`)
      })
      recordPoints(ctx, values.length, `${sPath}.values`)
    })
    return obj as unknown as CartesianChartSpec
  }

  if (kind === 'pie' || kind === 'donut') {
    checkChartKeys(obj, ['schemaVersion', 'kind', 'title', 'subtitle', 'unit', 'showLegend', 'showZoom', 'data'], path)
    const data = expectArray(requireField(obj, 'data', path), `${path}.data`)
    if (data.length < 1 || data.length > MAX_PIE_ITEMS) {
      throw new SpecError(`${path}.data`, `must contain 1 to ${MAX_PIE_ITEMS} slices`)
    }
    data.forEach((item, i) => {
      const dPath = `${path}.data[${i}]`
      const dObj = expectObject(item, dPath)
      checkChartKeys(dObj, ['name', 'value'], dPath)
      requireStr(dObj, 'name', dPath, 80)
      const v = requireFinite(requireField(dObj, 'value', dPath), `${dPath}.value`)
      if (v < 0) throw new SpecError(`${dPath}.value`, 'pie/donut value must be >= 0')
    })
    recordPoints(ctx, data.length, `${path}.data`)
    return obj as unknown as PieChartSpec
  }

  if (kind === 'scatter') {
    checkChartKeys(obj, ['schemaVersion', 'kind', 'title', 'subtitle', 'unit', 'showLegend', 'showZoom', 'xAxisLabel', 'yAxisLabel', 'series'], path)
    optStr(obj, 'xAxisLabel', path, 64)
    optStr(obj, 'yAxisLabel', path, 64)
    const series = expectArray(requireField(obj, 'series', path), `${path}.series`)
    if (series.length < 1 || series.length > MAX_SERIES) {
      throw new SpecError(`${path}.series`, `must contain 1 to ${MAX_SERIES} series`)
    }
    series.forEach((item, i) => {
      const sPath = `${path}.series[${i}]`
      const sObj = expectObject(item, sPath)
      checkChartKeys(sObj, ['name', 'points'], sPath)
      requireStr(sObj, 'name', sPath, 80)
      const points = expectArray(requireField(sObj, 'points', sPath), `${sPath}.points`)
      if (points.length < 1) throw new SpecError(`${sPath}.points`, 'must contain at least 1 point')
      points.forEach((pt, j) => {
        const ptPath = `${sPath}.points[${j}]`
        const pair = expectArray(pt, ptPath)
        if (pair.length !== 2) throw new SpecError(ptPath, 'expected [x, y] coordinate pair')
        requireFinite(pair[0], `${ptPath}[0]`)
        requireFinite(pair[1], `${ptPath}[1]`)
      })
      recordPoints(ctx, points.length, `${sPath}.points`)
    })
    return obj as unknown as ScatterChartSpec
  }

  if (kind === 'radar') {
    checkChartKeys(obj, ['schemaVersion', 'kind', 'title', 'subtitle', 'unit', 'showLegend', 'showZoom', 'indicators', 'series'], path)
    const indicators = expectArray(requireField(obj, 'indicators', path), `${path}.indicators`)
    if (indicators.length < 3 || indicators.length > MAX_RADAR_INDICATORS) {
      throw new SpecError(`${path}.indicators`, `must contain 3 to ${MAX_RADAR_INDICATORS} indicators`)
    }
    indicators.forEach((item, i) => {
      const iPath = `${path}.indicators[${i}]`
      const iObj = expectObject(item, iPath)
      checkChartKeys(iObj, ['name', 'max'], iPath)
      requireStr(iObj, 'name', iPath, 80)
      const max = requireFinite(requireField(iObj, 'max', iPath), `${iPath}.max`)
      if (max <= 0) throw new SpecError(`${iPath}.max`, 'indicator max must be > 0')
    })
    const series = expectArray(requireField(obj, 'series', path), `${path}.series`)
    if (series.length < 1 || series.length > MAX_RADAR_SERIES) {
      throw new SpecError(`${path}.series`, `must contain 1 to ${MAX_RADAR_SERIES} series`)
    }
    series.forEach((item, i) => {
      const sPath = `${path}.series[${i}]`
      const sObj = expectObject(item, sPath)
      checkChartKeys(sObj, ['name', 'values'], sPath)
      requireStr(sObj, 'name', sPath, 80)
      const values = expectArray(requireField(sObj, 'values', sPath), `${sPath}.values`)
      if (values.length !== indicators.length) {
        throw new SpecError(`${sPath}.values`, `expected ${indicators.length} values to match indicators, got ${values.length}`)
      }
      values.forEach((v, j) => {
        const n = requireFinite(v, `${sPath}.values[${j}]`)
        if (n < 0) throw new SpecError(`${sPath}.values[${j}]`, 'radar value must be >= 0')
      })
      recordPoints(ctx, values.length, `${sPath}.values`)
    })
    return obj as unknown as RadarChartSpec
  }

  if (kind === 'heatmap') {
    checkChartKeys(obj, ['schemaVersion', 'kind', 'title', 'subtitle', 'unit', 'showLegend', 'showZoom', 'xCategories', 'yCategories', 'values'], path)
    const xs = expectArray(requireField(obj, 'xCategories', path), `${path}.xCategories`)
    const ys = expectArray(requireField(obj, 'yCategories', path), `${path}.yCategories`)
    if (xs.length < 1 || xs.length > MAX_HEATMAP_AXIS) {
      throw new SpecError(`${path}.xCategories`, `must contain 1 to ${MAX_HEATMAP_AXIS} items`)
    }
    if (ys.length < 1 || ys.length > MAX_HEATMAP_AXIS) {
      throw new SpecError(`${path}.yCategories`, `must contain 1 to ${MAX_HEATMAP_AXIS} items`)
    }
    xs.forEach((x, i) => checkStr(x, `${path}.xCategories[${i}]`, 64, false))
    ys.forEach((y, i) => checkStr(y, `${path}.yCategories[${i}]`, 64, false))
    const values = expectArray(requireField(obj, 'values', path), `${path}.values`)
    values.forEach((item, i) => {
      const vPath = `${path}.values[${i}]`
      const triple = expectArray(item, vPath)
      if (triple.length !== 3) throw new SpecError(vPath, 'expected [xIndex, yIndex, value] triple')
      const xi = requireNonNegInt(triple[0], `${vPath}[0]`)
      const yi = requireNonNegInt(triple[1], `${vPath}[1]`)
      if (xi >= xs.length) throw new SpecError(`${vPath}[0]`, 'x index out of bounds')
      if (yi >= ys.length) throw new SpecError(`${vPath}[1]`, 'y index out of bounds')
      if (triple[2] !== null) requireFinite(triple[2], `${vPath}[2]`)
    })
    recordPoints(ctx, values.length, `${path}.values`)
    return obj as unknown as HeatmapChartSpec
  }

  throw new SpecError(`${path}.kind`, `unsupported chart kind "${kind}"`)
}

function validateChildren(obj: Record<string, unknown>, path: string, depth: number, ctx: ValidationContext) {
  const children = expectArray(requireField(obj, 'children', path), `${path}.children`)
  children.forEach((child, i) => validateNode(child, `${path}.children[${i}]`, depth + 1, ctx))
}

function validateNode(value: unknown, path: string, depth: number, ctx: ValidationContext): CompositionNode {
  if (depth > MAX_DEPTH) throw new SpecError(path, `nesting depth exceeds limit of ${MAX_DEPTH}`)
  ctx.nodes += 1
  if (ctx.nodes > MAX_NODES) throw new SpecError(path, `node count exceeds limit of ${MAX_NODES}`)

  const obj = expectObject(value, path)
  const id = requireStr(obj, 'id', path, 64)
  if (!ID_RE.test(id)) throw new SpecError(`${path}.id`, 'id must contain only ASCII letters, digits, underscores, or hyphens')
  if (ctx.ids.has(id)) throw new SpecError(`${path}.id`, `duplicate node id "${id}"`)
  ctx.ids.add(id)

  const nodeType = requireStr(obj, 'type', path, 40)
  switch (nodeType) {
    case 'Page':
      checkKeys(obj, ['id', 'type', 'title', 'subtitle', 'children'], path)
      optStr(obj, 'title', path, 160)
      optStr(obj, 'subtitle', path, 280)
      validateChildren(obj, path, depth, ctx)
      break
    case 'Section':
      checkKeys(obj, ['id', 'type', 'title', 'description', 'children'], path)
      optStr(obj, 'title', path, 160)
      optStr(obj, 'description', path, 400)
      validateChildren(obj, path, depth, ctx)
      break
    case 'Grid': {
      checkKeys(obj, ['id', 'type', 'columns', 'gap', 'children'], path)
      const cols = requireNonNegInt(requireField(obj, 'columns', path), `${path}.columns`)
      if (cols < 1 || cols > 4) throw new SpecError(`${path}.columns`, 'must be an integer between 1 and 4')
      optEnum(obj, 'gap', path, ['sm', 'md', 'lg'] as const)
      validateChildren(obj, path, depth, ctx)
      break
    }
    case 'Stack':
      checkKeys(obj, ['id', 'type', 'direction', 'gap', 'align', 'children'], path)
      optEnum(obj, 'direction', path, ['vertical', 'horizontal'] as const)
      optEnum(obj, 'gap', path, ['sm', 'md', 'lg'] as const)
      optEnum(obj, 'align', path, ['start', 'center', 'end', 'stretch'] as const)
      validateChildren(obj, path, depth, ctx)
      break
    case 'Divider':
      checkKeys(obj, ['id', 'type', 'label'], path)
      optStr(obj, 'label', path, 80)
      break
    case 'Heading': {
      checkKeys(obj, ['id', 'type', 'text', 'level'], path)
      requireStr(obj, 'text', path, 240)
      if (obj.level !== undefined) {
        const level = requireNonNegInt(obj.level, `${path}.level`)
        if (level < 1 || level > 4) throw new SpecError(`${path}.level`, 'must be 1, 2, 3, or 4')
      }
      break
    }
    case 'Text':
      checkKeys(obj, ['id', 'type', 'text', 'tone', 'size'], path)
      requireStr(obj, 'text', path, 16_000)
      optEnum(obj, 'tone', path, ['default', 'muted', 'accent', 'success', 'warning', 'danger'] as const)
      optEnum(obj, 'size', path, ['sm', 'base', 'lg'] as const)
      break
    case 'Chat':
      checkKeys(obj,['id','type','title'],path)
      requireStr(obj,'title',path,160)
      break
    case 'Html':
      checkKeys(obj,['type','id','content'],path)
      requireStr(obj,'content',path,256000)
      break
    case 'ChatSnapshot': {
      checkKeys(obj,['type','id','messages'],path)
      const messages=expectArray(obj.messages,path)
      if (!messages.length || messages.length>100) throw new SpecError(path,'invalid message count')
      for (const message of messages) {
        const row=expectObject(message,path)
        checkKeys(row,['role','text'],path)
        if (row.role!=='user' && row.role!=='assistant') throw new SpecError(path,'invalid role')
        requireStr(row,'text',path,64000)
      }
      break
    }
    case 'Markdown':
      checkKeys(obj, ['id', 'type', 'content'], path)
      requireStr(obj, 'content', path, 64_000)
      break
    case 'Callout':
      checkKeys(obj, ['id', 'type', 'tone', 'title', 'text', 'icon'], path)
      optEnum(obj, 'tone', path, ['info', 'success', 'warning', 'danger', 'neutral'] as const)
      optStr(obj, 'title', path, 160)
      requireStr(obj, 'text', path, 4_000)
      checkIconKey(obj, 'icon', path)
      break
    case 'Quote':
      checkKeys(obj, ['id', 'type', 'text', 'author'], path)
      requireStr(obj, 'text', path, 4_000)
      optStr(obj, 'author', path, 120)
      break
    case 'Code':
      checkKeys(obj, ['id', 'type', 'code', 'language', 'title'], path)
      requireStr(obj, 'code', path, 64_000, true)
      optStr(obj, 'language', path, 48)
      optStr(obj, 'title', path, 120)
      break
    case 'Icon': {
      checkKeys(obj, ['id', 'type', 'name', 'label', 'size', 'tone'], path)
      const name = requireStr(obj, 'name', path, 48)
      if (!ICON_RE.test(name)) throw new SpecError(`${path}.name`, 'icon name must contain only lowercase letters, digits, or hyphens')
      optStr(obj, 'label', path, 80)
      optEnum(obj, 'size', path, ['sm', 'md', 'lg'] as const)
      optEnum(obj, 'tone', path, ['default', 'muted', 'accent', 'success', 'warning', 'danger'] as const)
      break
    }
    case 'Badge':
      checkKeys(obj, ['id', 'type', 'text', 'tone', 'icon'], path)
      requireStr(obj, 'text', path, 48)
      optEnum(obj, 'tone', path, ['neutral', 'accent', 'success', 'warning', 'danger', 'info'] as const)
      checkIconKey(obj, 'icon', path)
      break
    case 'List': {
      checkKeys(obj, ['id', 'type', 'ordered', 'items'], path)
      optBool(obj, 'ordered', path)
      const items = expectArray(requireField(obj, 'items', path), `${path}.items`)
      if (items.length < 1 || items.length > MAX_LIST_ITEMS) throw new SpecError(`${path}.items`, `must contain 1 to ${MAX_LIST_ITEMS} items`)
      items.forEach((item, i) => {
        const iPath = `${path}.items[${i}]`
        if (typeof item === 'string') {
          checkStr(item, iPath, 600, false)
        } else {
          const iObj = expectObject(item, iPath)
          checkKeys(iObj, ['text', 'icon', 'detail'], iPath)
          requireStr(iObj, 'text', iPath, 600)
          checkIconKey(iObj, 'icon', iPath)
          optStr(iObj, 'detail', iPath, 600)
        }
      })
      break
    }
    case 'Timeline': {
      checkKeys(obj, ['id', 'type', 'items'], path)
      const items = expectArray(requireField(obj, 'items', path), `${path}.items`)
      if (items.length < 1 || items.length > MAX_LIST_ITEMS) throw new SpecError(`${path}.items`, `must contain 1 to ${MAX_LIST_ITEMS} items`)
      items.forEach((item, i) => {
        const iPath = `${path}.items[${i}]`
        const iObj = expectObject(item, iPath)
        checkKeys(iObj, ['time', 'title', 'description', 'status', 'icon'], iPath)
        requireStr(iObj, 'time', iPath, 64)
        requireStr(iObj, 'title', iPath, 160)
        optStr(iObj, 'description', iPath, 800)
        optEnum(iObj, 'status', iPath, ['done', 'current', 'upcoming', 'warning', 'danger'] as const)
        checkIconKey(iObj, 'icon', iPath)
      })
      break
    }
    case 'Steps': {
      checkKeys(obj, ['id', 'type', 'items'], path)
      const items = expectArray(requireField(obj, 'items', path), `${path}.items`)
      if (items.length < 1 || items.length > 24) throw new SpecError(`${path}.items`, 'must contain 1 to 24 steps')
      items.forEach((item, i) => {
        const iPath = `${path}.items[${i}]`
        const iObj = expectObject(item, iPath)
        checkKeys(iObj, ['title', 'description', 'status'], iPath)
        requireStr(iObj, 'title', iPath, 160)
        optStr(iObj, 'description', iPath, 600)
        optEnum(iObj, 'status', iPath, ['done', 'current', 'upcoming'] as const)
      })
      break
    }
    case 'Metric': {
      checkKeys(obj, ['id', 'type', 'label', 'value', 'unit', 'delta', 'deltaTone', 'description', 'icon'], path)
      requireStr(obj, 'label', path, 80)
      const val = requireField(obj, 'value', path)
      if (typeof val === 'string') checkStr(val, `${path}.value`, 40, false)
      else requireFinite(val, `${path}.value`)
      optStr(obj, 'unit', path, 24)
      optStr(obj, 'delta', path, 48)
      optEnum(obj, 'deltaTone', path, ['positive', 'negative', 'neutral'] as const)
      optStr(obj, 'description', path, 240)
      checkIconKey(obj, 'icon', path)
      break
    }
    case 'Progress': {
      checkKeys(obj, ['id', 'type', 'label', 'value', 'max', 'unit', 'tone', 'showValue'], path)
      requireStr(obj, 'label', path, 120)
      const val = requireFinite(requireField(obj, 'value', path), `${path}.value`)
      if (val < 0) throw new SpecError(`${path}.value`, 'progress value must be >= 0')
      if (obj.max !== undefined) {
        const max = requireFinite(obj.max, `${path}.max`)
        if (max <= 0) throw new SpecError(`${path}.max`, 'progress max must be > 0')
      }
      optStr(obj, 'unit', path, 24)
      optEnum(obj, 'tone', path, ['default', 'accent', 'success', 'warning', 'danger'] as const)
      optBool(obj, 'showValue', path)
      break
    }
    case 'Table': {
      checkKeys(obj, ['id', 'type', 'caption', 'columns', 'rows'], path)
      optStr(obj, 'caption', path, 160)
      const cols = expectArray(requireField(obj, 'columns', path), `${path}.columns`)
      if (cols.length < 1 || cols.length > MAX_TABLE_COLS) throw new SpecError(`${path}.columns`, `must contain 1 to ${MAX_TABLE_COLS} columns`)
      const colKeys = new Set<string>()
      cols.forEach((col, i) => {
        const cPath = `${path}.columns[${i}]`
        const cObj = expectObject(col, cPath)
        checkKeys(cObj, ['key', 'label', 'align'], cPath)
        const key = requireStr(cObj, 'key', cPath, 48)
        if (DANGEROUS_KEYS.has(key)) throw new SpecError(`${cPath}.key`, 'forbidden column key')
        if (colKeys.has(key)) throw new SpecError(`${cPath}.key`, `duplicate column key "${key}"`)
        colKeys.add(key)
        requireStr(cObj, 'label', cPath, 80)
        optEnum(cObj, 'align', cPath, ['left', 'center', 'right'] as const)
      })
      const rows = expectArray(requireField(obj, 'rows', path), `${path}.rows`)
      if (rows.length > MAX_TABLE_ROWS) throw new SpecError(`${path}.rows`, `must contain at most ${MAX_TABLE_ROWS} rows`)
      rows.forEach((row, i) => {
        const rPath = `${path}.rows[${i}]`
        const rObj = expectObject(row, rPath)
        for (const [k, v] of Object.entries(rObj)) {
          if (DANGEROUS_KEYS.has(k)) throw new SpecError(rPath, `forbidden key "${k}"`)
          if (!colKeys.has(k)) throw new SpecError(rPath, `unknown column key "${k}"`)
          if (v === null || typeof v === 'boolean') continue
          if (typeof v === 'string') {
            if (Array.from(v).length > 500) throw new SpecError(`${rPath}.${k}`, 'cell exceeds 500 characters')
            continue
          }
          if (typeof v === 'number' && Number.isFinite(v)) continue
          throw new SpecError(`${rPath}.${k}`, 'cell must be string, number, boolean, or null')
        }
      })
      break
    }
    case 'Chart':
      checkKeys(obj, ['id', 'type', 'spec'], path)
      validateChartValue(requireField(obj, 'spec', path), `${path}.spec`, ctx)
      break
    case 'Svg': {
      checkKeys(obj, ['id', 'type', 'content', 'title', 'height'], path)
      const content = requireStr(obj, 'content', path, MAX_SVG_BYTES)
      if (new TextEncoder().encode(content).byteLength > MAX_SVG_BYTES) {
        throw new SpecError(`${path}.content`, 'SVG exceeds 512 KiB')
      }
      if (!content.toLowerCase().includes('<svg')) throw new SpecError(`${path}.content`, 'expected <svg> root element')
      optStr(obj, 'title', path, 160)
      if (obj.height !== undefined) {
        const h = requireFinite(obj.height, `${path}.height`)
        if (h < 40 || h > 1600) throw new SpecError(`${path}.height`, 'height must be between 40 and 1600')
      }
      break
    }
    default:
      throw new SpecError(`${path}.type`, `unsupported component type "${nodeType}"`)
  }
  return obj as unknown as CompositionNode
}

export function parseChartSpec(content: string): ParseResult<ChartSpec> {
  try {
    const parsed = parseJsonSafe(content)
    const ctx: ValidationContext = { ids: new Set(), nodes: 0, charts: 0, dataPoints: 0 }
    return { ok: true, value: validateChartValue(parsed, '$', ctx) }
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) }
  }
}

function parseV2(obj: Record<string, unknown>): CompositionSpec {
  checkKeys(obj, ['schemaVersion', 'layout', 'components', 'tray', 'theme', 'variants'], '$')
  const pool = expectObject(obj.components, 'components')
  const seen = new Set<string>()
  const ctx: ValidationContext = { ids: new Set(), nodes: 0, charts: 0, dataPoints: 0 }
  function expand(value: unknown, depth: number): unknown {
    if (depth > 8) throw new SpecError('layout', 'too deep')
    const n = expectObject(value, 'layout')
    if ('ref' in n) {
      checkKeys(n, ['ref'], 'ref')
      const id = requireStr(n, 'ref', 'layout', 36)
      if (!/^[a-f0-9]{8}-[a-f0-9]{4}-7[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(id) || seen.has(id))
        throw new SpecError('layout', 'invalid or repeated component ID')
      seen.add(id)
      const c = expectObject(pool[id], id)
      checkKeys(c, ['name', 'type', 'props'], id)
      requireStr(c, 'name', id, 160)
      const props = expectObject(c.props, id)
      if ('id' in props || 'type' in props || 'children' in props)
        throw new SpecError(id, 'invalid component props')
      return { ...props, id, type: c.type }
    }
    if (!['Page', 'Section', 'Stack', 'Grid'].includes(requireStr(n, 'type', 'layout', 40)))
      throw new SpecError('layout', 'expected container')
    return { ...n, children: expectArray(n.children, 'children').map((child) => expand(child, depth + 1)) }
  }
  const root = validateNode(expand(obj.layout, 1), 'layout', 1, ctx)
  if (root.type !== 'Page') throw new SpecError('layout', 'expected Page')
  for (const ref of expectArray(obj.tray, 'tray')) validateNode(expand({ ref }, 1), 'tray', 1, ctx)
  if (seen.size !== Object.keys(pool).length) throw new SpecError('components', 'unplaced components')
  const theme: Record<string, string> = {}
  const options: Record<string, string[]> = {
    mode: ['auto', 'light', 'dark'],
    spacing: ['compact', 'relaxed'],
    font: ['sans', 'serif'],
    width: ['wide', 'narrow'],
    radius: ['round', 'square'],
  }
  if ('theme' in obj)
    for (const [k, v] of Object.entries(expectObject(obj.theme, 'theme'))) {
      if (
        typeof v !== 'string' ||
        !(k === 'accent' ? /^#[0-9a-fA-F]{6}$/.test(v) : Object.hasOwn(options, k) && options[k].includes(v))
      )
        throw new SpecError('theme', 'invalid theme property')
      theme[k] = v
    }
  const variants = new Map<string, CompositionSpec>()
  if ('variants' in obj) {
    const entries = Object.entries(expectObject(obj.variants, 'variants'))
    if (entries.length > 6) throw new SpecError('variants', 'too many variants')
    for (const [name, candidate] of entries) {
      if (!name.trim() || new TextEncoder().encode(name).length > 96)
        throw new SpecError('variants', 'invalid name')
      const row = expectObject(candidate, name)
      checkKeys(row, ['theme', 'layout', 'tray'], name)
      variants.set(
        name,
        parseV2({ schemaVersion: 2, components: pool, layout: row.layout, theme: row.theme, tray: row.tray }),
      )
    }
  }
  return { schemaVersion: 2, root, theme, variants }
}

export function parseCompositionSpec(content: string): ParseResult<CompositionSpec> {
  try {
    const parsed = parseJsonSafe(content)
    const obj = expectObject(parsed, '$')
    if (obj.schemaVersion === 2) return { ok: true, value: parseV2(obj) }
    checkKeys(obj, ['schemaVersion', 'root'], '$')
    const schemaVersion = requireNonNegInt(requireField(obj, 'schemaVersion', '$'), '$.schemaVersion')
    if (schemaVersion !== 1)
      throw new SpecError('$.schemaVersion', `unsupported schemaVersion ${schemaVersion}; expected 1`)
    const root = requireField(obj, 'root', '$')
    const rootObj = expectObject(root, '$.root')
    if (requireStr(rootObj, 'type', '$.root', 40) !== 'Page') {
      throw new SpecError('$.root.type', 'root node must have type "Page"')
    }
    const ctx: ValidationContext = { ids: new Set(), nodes: 0, charts: 0, dataPoints: 0 }
    const validatedRoot = validateNode(root, '$.root', 1, ctx) as PageNode
    return { ok: true, value: { schemaVersion: 1, root: validatedRoot } }
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) }
  }
}
