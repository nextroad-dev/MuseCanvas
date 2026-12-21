import { useCallback, useEffect, useRef, useState } from 'react'
import {
  ArrowClockwiseIcon,
  ChatCircleIcon,
  CopyIcon,
  DotsThreeIcon,
  FileTextIcon,
  MagnifyingGlassIcon,
  SlidersHorizontalIcon,
  XIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { AnimatedPopoverMenu } from '@/components/ui/motion-primitives'
import {
  FLOATING_MENU_PANEL,
  MENU_OPTION_BASE,
  MENU_OPTION_IDLE,
} from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { cn } from '@/lib/cn'
import type {
  ArtifactType,
  Conversation,
  LocalSearchHit,
  SearchEntityKind,
  SearchScope,
} from '@/lib/contract'
import { CopyArtifactDialog, type CopyArtifactTarget } from './copy-artifact-dialog'
import { defaultLibraryClient, type LibraryClient } from './library-client'
import {
  artifactTypeLabel,
  formatShortTimestamp,
  formatSourceOrigin,
  highlightTextSegments,
  timeRangeStartMs,
  type TimeRangePreset,
} from './search-helpers'

type TypeFilterValue = 'all' | 'message' | 'artifact' | ArtifactType

export interface SearchViewProps {
  conversations: Conversation[]
  activeConversationId: string | null
  activeProjectId: string | null
  client?: LibraryClient
  onJumpToMessage: (conversationId: string, messageId: string) => void
  onJumpToArtifact: (conversationId: string, artifactId: string, versionId: string | null) => void
  onArtifactCopied?: (targetConversationId: string, artifactId: string) => void
}

const PAGE_SIZE = 25
const DEBOUNCE_MS = 200

const SCOPE_OPTIONS: Array<{ value: SearchScope; label: string }> = [
  { value: 'all', label: '全部' },
  { value: 'project', label: '当前项目' },
  { value: 'conversation', label: '当前会话' },
]

const KIND_OPTIONS: Array<{ value: TypeFilterValue; label: string }> = [
  { value: 'all', label: '全部' },
  { value: 'message', label: '消息' },
  { value: 'artifact', label: '作品' },
]

const ARTIFACT_FORMAT_OPTIONS: Array<{ value: ArtifactType; label: string }> = [
  { value: 'markdown', label: 'Markdown' },
  { value: 'code', label: '代码' },
  { value: 'html', label: 'HTML' },
  { value: 'svg', label: 'SVG' },
  { value: 'chart', label: '图表' },
  { value: 'composition', label: '组合页面' },
]

const TIME_OPTIONS: Array<{ value: TimeRangePreset; label: string }> = [
  { value: 'all', label: '不限' },
  { value: '24h', label: '最近 24 小时' },
  { value: '7d', label: '最近 7 天' },
  { value: '30d', label: '最近 30 天' },
  { value: '90d', label: '最近 90 天' },
]

function makeSearchId(): string {
  return `search-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`
}

function scopeLabel(scope: SearchScope): string {
  return SCOPE_OPTIONS.find((o) => o.value === scope)?.label ?? '全部'
}

function typeFilterLabel(value: TypeFilterValue): string {
  if (value === 'all') return '全部'
  if (value === 'message') return '消息'
  if (value === 'artifact') return '作品'
  return artifactTypeLabel(value)
}

function timeRangeLabel(value: TimeRangePreset): string {
  return TIME_OPTIONS.find((o) => o.value === value)?.label ?? '不限'
}

function isArtifactType(value: TypeFilterValue): value is ArtifactType {
  return value !== 'all' && value !== 'message' && value !== 'artifact'
}

function collectReadableJsonText(value: unknown, out: string[]): void {
  if (out.length >= 6 || !value || typeof value !== 'object') return
  if (Array.isArray(value)) {
    for (const item of value) collectReadableJsonText(item, out)
    return
  }
  const obj = value as Record<string, unknown>
  for (const key of ['title', 'subtitle', 'label', 'text']) {
    const v = obj[key]
    if (typeof v === 'string' && v.trim()) {
      const trimmed = v.trim()
      if (!out.includes(trimmed)) out.push(trimmed)
      if (out.length >= 6) return
    }
  }
  for (const child of Object.values(obj)) {
    if (child && typeof child === 'object') collectReadableJsonText(child, out)
    if (out.length >= 6) return
  }
}

function formatHitSnippet(hit: LocalSearchHit, query: string): string {
  const isStructured = hit.artifactType === 'composition' || hit.artifactType === 'chart'
  if (!isStructured || !hit.snippet.trimStart().startsWith('{')) return hit.snippet
  const parts: string[] = []
  try {
    collectReadableJsonText(JSON.parse(hit.snippet), parts)
  } catch {
    const re = /"(?:title|subtitle|label|text)"\s*:\s*"([^"\\]*(?:\\.[^"\\]*)*)"/g
    let m: RegExpExecArray | null
    while ((m = re.exec(hit.snippet)) !== null && parts.length < 6) {
      const val = m[1].replace(/\\"/g, '"').trim()
      if (val && !parts.includes(val)) parts.push(val)
    }
  }
  if (parts.length === 0) return hit.snippet
  const readable = parts.join(' · ')
  const q = query.trim().toLowerCase()
  if (q && hit.snippet.toLowerCase().includes(q) && !readable.toLowerCase().includes(q)) {
    return hit.snippet
  }
  return readable
}

export function SearchView({
  conversations,
  activeConversationId,
  activeProjectId,
  client = defaultLibraryClient,
  onJumpToMessage,
  onJumpToArtifact,
  onArtifactCopied,
}: SearchViewProps) {
  const [queryText, setQueryText] = useState('')
  const [executedQuery, setExecutedQuery] = useState('')
  const [scope, setScope] = useState<SearchScope>('all')
  const [typeFilter, setTypeFilter] = useState<TypeFilterValue>('all')
  const [timeRange, setTimeRange] = useState<TimeRangePreset>('all')
  const [includeHistorical, setIncludeHistorical] = useState(false)
  const [hits, setHits] = useState<LocalSearchHit[]>([])
  const [hasMore, setHasMore] = useState(false)
  const [searching, setSearching] = useState(false)
  const [hasLoadedOnce, setHasLoadedOnce] = useState(false)
  const [rebuilding, setRebuilding] = useState(false)
  const [statusNote, setStatusNote] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [copyTarget, setCopyTarget] = useState<CopyArtifactTarget | null>(null)
  const [moreMenuOpen, setMoreMenuOpen] = useState(false)
  const [filterOpen, setFilterOpen] = useState(false)

  const activeSearchIdRef = useRef<string | null>(null)
  const debounceTimerRef = useRef<number | null>(null)
  const isComposingRef = useRef(false)
  const queryTextRef = useRef(queryText)
  const moreMenuRef = useRef<HTMLDivElement | null>(null)
  const filterPopoverRef = useRef<HTMLDivElement | null>(null)

  queryTextRef.current = queryText

  const clearDebounce = useCallback(() => {
    if (debounceTimerRef.current !== null) {
      window.clearTimeout(debounceTimerRef.current)
      debounceTimerRef.current = null
    }
  }, [])

  useEffect(() => {
    return () => {
      clearDebounce()
    }
  }, [clearDebounce])

  // Outside click and Escape close for the header more menu.
  useEffect(() => {
    if (!moreMenuOpen) return
    const onPointerDown = (e: PointerEvent) => {
      if (moreMenuRef.current && !moreMenuRef.current.contains(e.target as Node)) {
        setMoreMenuOpen(false)
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setMoreMenuOpen(false)
      }
    }
    window.addEventListener('pointerdown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [moreMenuOpen])

  // Outside click and Escape close for the filter popover.
  useEffect(() => {
    if (!filterOpen) return
    const onPointerDown = (e: PointerEvent) => {
      if (filterPopoverRef.current && !filterPopoverRef.current.contains(e.target as Node)) {
        setFilterOpen(false)
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setFilterOpen(false)
      }
    }
    window.addEventListener('pointerdown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [filterOpen])

  const resolveFilterParams = useCallback((): {
    entityKind: SearchEntityKind
    artifactType: ArtifactType | null
  } => {
    if (typeFilter === 'all') return { entityKind: 'all', artifactType: null }
    if (typeFilter === 'message') return { entityKind: 'message', artifactType: null }
    if (typeFilter === 'artifact') return { entityKind: 'artifact', artifactType: null }
    return { entityKind: 'artifact', artifactType: typeFilter }
  }, [typeFilter])

  const runSearch = useCallback(
    async (offset: number, append: boolean, overrideQuery?: string) => {
      const q = overrideQuery !== undefined ? overrideQuery : queryTextRef.current
      if (scope === 'project' && !activeProjectId) {
        setHits([])
        setHasMore(false)
        setHasLoadedOnce(true)
        setError('当前会话未归属任何项目，请切换至「全部」。')
        return
      }
      if (scope === 'conversation' && !activeConversationId) {
        setHits([])
        setHasMore(false)
        setHasLoadedOnce(true)
        setError('请先打开一个会话。')
        return
      }
      const searchId = makeSearchId()
      activeSearchIdRef.current = searchId
      setSearching(true)
      setError(null)
      setStatusNote(null)
      const { entityKind, artifactType } = resolveFilterParams()
      try {
        const res = await client.search({
          query: q,
          scope,
          projectId: scope === 'project' ? activeProjectId : null,
          conversationId: scope === 'conversation' ? activeConversationId : null,
          entityKind,
          artifactType,
          includeHistoricalVersions: includeHistorical,
          fromMs: timeRangeStartMs(timeRange),
          toMs: null,
          limit: PAGE_SIZE,
          offset,
          searchId,
        })
        if (activeSearchIdRef.current !== searchId) return
        if (res.cancelled) return
        setExecutedQuery(q)
        setHits((prev) => (append ? [...prev, ...res.hits] : res.hits))
        setHasMore(res.hasMore)
        setHasLoadedOnce(true)
      } catch (err) {
        if (activeSearchIdRef.current !== searchId) return
        setError(err instanceof Error ? err.message : '搜索失败，请稍后重试。')
        setHasLoadedOnce(true)
      } finally {
        if (activeSearchIdRef.current === searchId) {
          activeSearchIdRef.current = null
          setSearching(false)
        }
      }
    },
    [
      activeConversationId,
      activeProjectId,
      client,
      includeHistorical,
      resolveFilterParams,
      scope,
      timeRange,
    ],
  )

  const effectiveScopeKey =
    scope === 'project'
      ? `project:${activeProjectId ?? ''}`
      : scope === 'conversation'
        ? `conversation:${activeConversationId ?? ''}`
        : 'all'

  // Default browse on mount and whenever filters change.
  useEffect(() => {
    clearDebounce()
    void runSearch(0, false, queryTextRef.current)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [effectiveScopeKey, typeFilter, timeRange, includeHistorical, client])

  const scheduleDebouncedSearch = useCallback(
    (nextQuery: string) => {
      clearDebounce()
      debounceTimerRef.current = window.setTimeout(() => {
        debounceTimerRef.current = null
        void runSearch(0, false, nextQuery)
      }, DEBOUNCE_MS)
    },
    [clearDebounce, runSearch],
  )

  const rebuildIndex = async () => {
    if (rebuilding) return
    setMoreMenuOpen(false)
    setRebuilding(true)
    setError(null)
    setStatusNote(null)
    try {
      await client.searchRebuild()
      await runSearch(0, false, queryTextRef.current)
      setStatusNote('已更新索引')
    } catch (err) {
      setError(err instanceof Error ? err.message : '重建索引失败。')
    } finally {
      setRebuilding(false)
    }
  }

  const handleCopy = async (
    sourceArtifactId: string,
    sourceVersionId: string | null,
    targetConversationId: string,
  ) => {
    const copied = await client.copyArtifact(sourceArtifactId, sourceVersionId, targetConversationId)
    setStatusNote(`已复制「${copied.artifact.title}」`)
    onArtifactCopied?.(targetConversationId, copied.artifact.id)
  }

  const resetFilters = () => {
    setScope('all')
    setTypeFilter('all')
    setTimeRange('all')
    setIncludeHistorical(false)
  }

  const activeFilters: Array<{ key: string; label: string; onRemove: () => void }> = []
  if (scope !== 'all') {
    activeFilters.push({
      key: 'scope',
      label: `范围：${scopeLabel(scope)}`,
      onRemove: () => setScope('all'),
    })
  }
  if (typeFilter !== 'all') {
    activeFilters.push({
      key: 'type',
      label: `类型：${typeFilterLabel(typeFilter)}`,
      onRemove: () => setTypeFilter('all'),
    })
  }
  if (timeRange !== 'all') {
    activeFilters.push({
      key: 'time',
      label: `时间：${timeRangeLabel(timeRange)}`,
      onRemove: () => setTimeRange('all'),
    })
  }
  if (includeHistorical) {
    activeFilters.push({
      key: 'historical',
      label: '含历史版本',
      onRemove: () => setIncludeHistorical(false),
    })
  }

  const hasFilters = activeFilters.length > 0
  const hasQueryOrFilters = executedQuery.trim().length > 0 || hasFilters
  const showFormatOptions = typeFilter === 'artifact' || isArtifactType(typeFilter)

  return (
    <section className="flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
      <header className="flex shrink-0 flex-col gap-3 border-b border-border px-5 py-4">
        <div className="flex items-center justify-between gap-2">
          <h1 className="text-subtitle text-foreground">搜索</h1>
          <div ref={moreMenuRef} className="relative">
            <button
              type="button"
              aria-label="更多操作"
              aria-haspopup="menu"
              aria-expanded={moreMenuOpen}
              onClick={() => setMoreMenuOpen((prev) => !prev)}
              className={cn(
                'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground',
                controlSquare.sm,
              )}
            >
              <DotsThreeIcon weight="bold" className={iconSize.md} aria-hidden="true" />
            </button>
            <AnimatedPopoverMenu
              open={moreMenuOpen}
              placement="bottom"
              role="menu"
              aria-label="搜索操作"
              className={cn(FLOATING_MENU_PANEL, 'absolute right-0 z-dropdown mt-1 w-40')}
            >
              <button
                type="button"
                role="menuitem"
                disabled={rebuilding}
                onClick={() => void rebuildIndex()}
                className={cn(
                  MENU_OPTION_BASE,
                  MENU_OPTION_IDLE,
                  'hover:bg-tonal-hover disabled:cursor-not-allowed disabled:opacity-(--opacity-disabled)',
                )}
              >
                <ArrowClockwiseIcon className={cn(iconSize.sm, rebuilding && 'motion-spin')} aria-hidden="true" />
                <span>{rebuilding ? '重建中…' : '重建索引'}</span>
              </button>
            </AnimatedPopoverMenu>
          </div>
        </div>

        <div className="flex items-center gap-2">
          <div className="relative min-w-0 flex-1">
            <MagnifyingGlassIcon
              className={cn(
                iconSize.sm,
                'pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted-foreground',
              )}
              aria-hidden="true"
            />
            <input
              type="text"
              role="searchbox"
              value={queryText}
              onCompositionStart={() => {
                isComposingRef.current = true
                clearDebounce()
              }}
              onCompositionEnd={(e) => {
                isComposingRef.current = false
                const composed = e.currentTarget.value
                setQueryText(composed)
                clearDebounce()
                void runSearch(0, false, composed)
              }}
              onChange={(e) => {
                const next = e.target.value
                setQueryText(next)
                if (!isComposingRef.current) {
                  scheduleDebouncedSearch(next)
                }
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !isComposingRef.current && !e.nativeEvent.isComposing) {
                  e.preventDefault()
                  clearDebounce()
                  void runSearch(0, false, queryText)
                }
              }}
              placeholder="搜索会话和作品"
              aria-label="搜索会话和作品"
              className={cn(inputClass, 'h-(--control-sm) pr-8 pl-9 select-text')}
            />
            {queryText && (
              <button
                type="button"
                aria-label="清空搜索词"
                onClick={() => {
                  setQueryText('')
                  clearDebounce()
                  void runSearch(0, false, '')
                }}
                className={cn(
                  'absolute top-1/2 right-1 inline-flex -translate-y-1/2 items-center justify-center rounded-control text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                  controlSquare.xs,
                )}
              >
                <XIcon className={iconSize.xs} aria-hidden="true" />
              </button>
            )}
          </div>

          <div ref={filterPopoverRef} className="relative shrink-0">
            <button
              type="button"
              aria-expanded={filterOpen}
              aria-haspopup="dialog"
              onClick={() => setFilterOpen((prev) => !prev)}
              className={buttonClass(hasFilters ? 'tonal' : 'ghost', 'sm')}
            >
              <SlidersHorizontalIcon className={iconSize.sm} aria-hidden="true" />
              <span>筛选</span>
              {hasFilters && <Badge variant="info">{activeFilters.length}</Badge>}
            </button>

            <AnimatedPopoverMenu
              open={filterOpen}
              placement="bottom"
              role="dialog"
              aria-label="筛选条件"
              className={cn(
                FLOATING_MENU_PANEL,
                'absolute right-0 z-dropdown mt-1.5 flex w-72 flex-col gap-3 p-3',
              )}
            >
                <div className="flex flex-col gap-1.5">
                  <span className="text-xs font-medium text-muted-foreground">范围</span>
                  <div className="flex flex-wrap gap-1.5">
                    {SCOPE_OPTIONS.map((opt) => (
                      <button
                        key={opt.value}
                        type="button"
                        onClick={() => setScope(opt.value)}
                        className={cn(
                          'rounded-control px-2.5 py-1 text-xs motion-press',
                          scope === opt.value
                            ? 'bg-tonal-selected font-medium text-foreground'
                            : 'bg-tonal text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                        )}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-xs font-medium text-muted-foreground">类型</span>
                  <div className="flex flex-wrap gap-1.5">
                    {KIND_OPTIONS.map((opt) => {
                      const active =
                        opt.value === 'artifact'
                          ? typeFilter === 'artifact' || isArtifactType(typeFilter)
                          : typeFilter === opt.value
                      return (
                        <button
                          key={opt.value}
                          type="button"
                          onClick={() => setTypeFilter(opt.value)}
                          className={cn(
                            'rounded-control px-2.5 py-1 text-xs motion-press',
                            active
                              ? 'bg-tonal-selected font-medium text-foreground'
                              : 'bg-tonal text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                          )}
                        >
                          {opt.label}
                        </button>
                      )
                    })}
                  </div>
                  {showFormatOptions && (
                    <div className="flex flex-wrap gap-1.5 pt-0.5">
                      {ARTIFACT_FORMAT_OPTIONS.map((opt) => (
                        <button
                          key={opt.value}
                          type="button"
                          onClick={() =>
                            setTypeFilter((prev) => (prev === opt.value ? 'artifact' : opt.value))
                          }
                          className={cn(
                            'rounded-control px-2 py-0.5 text-xs motion-press',
                            typeFilter === opt.value
                              ? 'bg-tonal-selected font-medium text-foreground'
                              : 'border border-border text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                          )}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  )}
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-xs font-medium text-muted-foreground">时间</span>
                  <div className="flex flex-wrap gap-1.5">
                    {TIME_OPTIONS.map((opt) => (
                      <button
                        key={opt.value}
                        type="button"
                        onClick={() => setTimeRange(opt.value)}
                        className={cn(
                          'rounded-control px-2.5 py-1 text-xs motion-press',
                          timeRange === opt.value
                            ? 'bg-tonal-selected font-medium text-foreground'
                            : 'bg-tonal text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                        )}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="flex items-center justify-between gap-2 border-t border-border pt-2.5">
                  <label htmlFor="search-include-historical" className="text-xs text-foreground">
                    包含历史版本
                  </label>
                  <Switch
                    id="search-include-historical"
                    checked={includeHistorical}
                    onCheckedChange={setIncludeHistorical}
                  />
                </div>

                <div className="flex justify-end border-t border-border pt-2">
                  <button
                    type="button"
                    disabled={!hasFilters}
                    onClick={resetFilters}
                    className={buttonClass('ghost', 'sm')}
                  >
                    重置筛选
                  </button>
                </div>
            </AnimatedPopoverMenu>
          </div>
        </div>

        {hasFilters && (
          <div className="flex flex-wrap items-center gap-1.5">
            {activeFilters.map((filter) => (
              <button
                key={filter.key}
                type="button"
                onClick={filter.onRemove}
                className="inline-flex items-center gap-1 rounded-control bg-tonal px-2 py-0.5 text-xs text-foreground motion-press hover:bg-tonal-hover"
              >
                <span>{filter.label}</span>
                <XIcon className={iconSize.xs} aria-hidden="true" />
              </button>
            ))}
          </div>
        )}

        {statusNote && (
          <p role="status" className="text-xs text-success">
            {statusNote}
          </p>
        )}
        {error && (
          <p role="alert" className="text-xs text-danger">
            {error}
          </p>
        )}
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-2">
        {hits.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-3 py-12 text-center">
            <p className="text-sm text-muted-foreground">
              {searching && !hasLoadedOnce
                ? '正在搜索…'
                : hasQueryOrFilters
                  ? '未找到匹配内容'
                  : '暂无内容'}
            </p>
            {hasFilters && !searching && (
              <button type="button" onClick={resetFilters} className={buttonClass('tonal', 'sm')}>
                清除筛选
              </button>
            )}
          </div>
        ) : (
          <ul className="divide-y divide-border">
            {hits.map((hit) => {
              const isArtifact = hit.entityKind === 'artifact'
              const displaySnippet = formatHitSnippet(hit, executedQuery)
              const segments = highlightTextSegments(displaySnippet, executedQuery)
              const titleSegments = highlightTextSegments(hit.title, executedQuery)
              return (
                <li key={hit.docId} className="flex items-start justify-between gap-2 py-2.5">
                  <button
                    type="button"
                    onClick={() => {
                      if (isArtifact) {
                        onJumpToArtifact(hit.conversationId, hit.entityId, hit.versionId)
                      } else {
                        onJumpToMessage(hit.conversationId, hit.entityId)
                      }
                    }}
                    className="min-w-0 flex-1 rounded-control px-2 py-1 text-left motion-press hover:bg-tonal-hover"
                  >
                    <div className="flex flex-wrap items-center gap-2">
                      {isArtifact ? (
                        <FileTextIcon
                          className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')}
                          aria-hidden="true"
                        />
                      ) : (
                        <ChatCircleIcon
                          className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')}
                          aria-hidden="true"
                        />
                      )}
                      <span className="truncate text-sm font-medium text-foreground select-text">
                        {titleSegments.map((seg, i) =>
                          seg.matched ? (
                            <mark
                              key={i}
                              className="rounded-control bg-warning-soft px-0.5 text-foreground"
                            >
                              {seg.text}
                            </mark>
                          ) : (
                            <span key={i}>{seg.text}</span>
                          ),
                        )}
                      </span>
                      <Badge variant="neutral">
                        {isArtifact && hit.artifactType ? artifactTypeLabel(hit.artifactType) : '消息'}
                      </Badge>
                    </div>
                    {hit.snippet && (
                      <p className="mt-1 line-clamp-2 text-xs text-muted-foreground select-text">
                        {segments.map((seg, i) =>
                          seg.matched ? (
                            <mark
                              key={i}
                              className="rounded-control bg-warning-soft px-0.5 text-foreground"
                            >
                              {seg.text}
                            </mark>
                          ) : (
                            <span key={i}>{seg.text}</span>
                          ),
                        )}
                      </p>
                    )}
                    <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                      <span>{formatSourceOrigin(hit.projectName, hit.conversationTitle)}</span>
                      <span>·</span>
                      <span>{formatShortTimestamp(hit.timestamp)}</span>
                    </div>
                  </button>
                  {isArtifact && (
                    <button
                      type="button"
                      onClick={() =>
                        setCopyTarget({
                          artifactId: hit.entityId,
                          versionId: hit.versionId,
                          versionNumber: hit.versionNumber,
                          title: hit.title,
                          sourceConversationId: hit.conversationId,
                          sourceConversationTitle: hit.conversationTitle,
                          sourceProjectName: hit.projectName,
                        })
                      }
                      className={buttonClass('ghost', 'sm')}
                    >
                      <CopyIcon className={iconSize.xs} aria-hidden="true" />
                      <span>复制</span>
                    </button>
                  )}
                </li>
              )
            })}
          </ul>
        )}
        {hasMore && (
          <div className="flex justify-center py-4">
            <button
              type="button"
              disabled={searching}
              onClick={() => void runSearch(hits.length, true, executedQuery)}
              className={buttonClass('tonal', 'sm')}
            >
              {searching ? '加载中…' : '加载更多'}
            </button>
          </div>
        )}
      </div>

      <CopyArtifactDialog
        target={copyTarget}
        conversations={conversations}
        defaultTargetConversationId={activeConversationId}
        onCancel={() => setCopyTarget(null)}
        onConfirm={handleCopy}
      />
    </section>
  )
}
