import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowClockwiseIcon,
  ChatCircleIcon,
  CopyIcon,
  DotsThreeIcon,
  MagnifyingGlassIcon,
  SlidersHorizontalIcon,
  XIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { AnimatedPopoverMenu } from '@/components/ui/motion-primitives'
import {
  FLOATING_MENU_PANEL,
  MENU_OPTION_BASE,
  MENU_OPTION_IDLE,
} from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { ArtifactTypeGlyph } from '@/features/artifact/icon-map'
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
  extractReadableSnippet,
  formatShortTimestamp,
  formatSourceOrigin,
  groupSearchHits,
  highlightTextSegments,
  timeRangeStartMs,
  type HighlightSegment,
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
  { value: 'webapp', label: '网页产物' },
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

function HighlightedText({ segments }: { segments: readonly HighlightSegment[] }) {
  return (
    <>
      {segments.map((seg, i) =>
        seg.matched ? (
          <mark key={i} className="rounded-control bg-warning-soft px-0.5 text-foreground">
            {seg.text}
          </mark>
        ) : (
          <span key={i}>{seg.text}</span>
        ),
      )}
    </>
  )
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

  const groupedEntries = useMemo(() => groupSearchHits(hits), [hits])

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
    <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto bg-workspace-panel">
      <div className="mx-auto flex min-h-full w-full max-w-workspace-search flex-col px-7 py-8">
        <header className="flex shrink-0 flex-col gap-5 pb-5">
          <div className="flex items-center justify-between gap-2">
            <h1 className="text-section text-foreground">搜索</h1>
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
                  <ArrowClockwiseIcon
                    className={cn(iconSize.sm, rebuilding && 'motion-spin')}
                    aria-hidden="true"
                  />
                  <span>{rebuilding ? '重建中…' : '重建索引'}</span>
                </button>
              </AnimatedPopoverMenu>
            </div>
          </div>

          <div className="flex items-center gap-2.5">
            <div className="relative min-w-0 flex-1">
              <MagnifyingGlassIcon
                className={cn(
                  iconSize.md,
                  'pointer-events-none absolute top-1/2 left-3.5 -translate-y-1/2 text-muted-foreground',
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
                className="h-(--control-search) w-full rounded-card border border-border/80 bg-surface pr-10 pl-10 text-sm text-foreground shadow-soft placeholder:text-muted-foreground transition-[border-color,box-shadow] outline-none hover:border-border-control/45 focus:border-border-focus focus:shadow-floating select-text"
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
                    'absolute top-1/2 right-2 inline-flex -translate-y-1/2 items-center justify-center rounded-control text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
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
                className={cn(
                  'inline-flex h-(--control-search) shrink-0 items-center justify-center gap-1.5 rounded-card border px-3.5 text-sm font-medium shadow-soft motion-press',
                  hasFilters
                    ? 'border-border-control/50 bg-tonal-selected text-foreground hover:bg-tonal-hover'
                    : 'border-border/80 bg-surface text-foreground hover:border-border-control/45 hover:bg-tonal/55',
                )}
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

        <div className="flex min-h-0 flex-1 flex-col">
          {groupedEntries.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 py-16 text-center">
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
            <ul className="flex flex-col gap-1.5">
              {groupedEntries.map((entry) => {
                if (entry.kind === 'artifact') {
                  const { hit } = entry
                  const displaySnippet = extractReadableSnippet(hit.snippet, hit.artifactType)
                  const titleSegments = highlightTextSegments(hit.title, executedQuery)
                  const snippetSegments = displaySnippet
                    ? highlightTextSegments(displaySnippet, executedQuery)
                    : []

                  return (
                    <li
                      key={entry.key}
                      className="group relative flex items-start justify-between gap-3 rounded-card px-3.5 py-3 transition-colors hover:bg-tonal/65 focus-within:bg-tonal/65"
                    >
                      <button
                        type="button"
                        onClick={() =>
                          onJumpToArtifact(hit.conversationId, hit.entityId, hit.versionId)
                        }
                        className="flex min-w-0 flex-1 items-start gap-3 text-left outline-none after:absolute after:inset-0 after:rounded-card"
                      >
                        <span className="artifact-card-badge mt-0.5 flex shrink-0 items-center justify-center rounded-popover bg-tonal text-muted-foreground transition-colors group-hover:bg-surface group-hover:text-foreground">
                          <ArtifactTypeGlyph type={hit.artifactType} className={iconSize.sm} />
                        </span>
                        <span className="flex min-w-0 flex-1 flex-col gap-1">
                          <span className="flex min-w-0 items-center gap-2">
                            <span className="truncate text-sm font-medium text-foreground select-text">
                              <HighlightedText segments={titleSegments} />
                            </span>
                            <Badge variant="neutral" className="shrink-0">
                              {hit.artifactType ? artifactTypeLabel(hit.artifactType) : '作品'}
                            </Badge>
                          </span>
                          {displaySnippet && (
                            <span className="line-clamp-2 text-xs text-muted-foreground select-text">
                              <HighlightedText segments={snippetSegments} />
                            </span>
                          )}
                          <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                            <span className="truncate">
                              {formatSourceOrigin(
                                hit.projectName,
                                hit.conversationTitle,
                                hit.versionNumber,
                              )}
                            </span>
                            <span aria-hidden="true">·</span>
                            <span className="shrink-0 tabular-nums">
                              {formatShortTimestamp(hit.timestamp)}
                            </span>
                          </span>
                        </span>
                      </button>

                      <div className="row-hover-actions relative z-10 flex shrink-0 items-center pt-0.5">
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
                          className={cn(buttonClass('ghost', 'sm'), 'hover:bg-surface')}
                        >
                          <CopyIcon className={iconSize.xs} aria-hidden="true" />
                          <span>复制</span>
                        </button>
                      </div>
                    </li>
                  )
                }

                // Message group — single hit renders as a compact row; 2+ hits render as a grouped conversation card.
                if (entry.messages.length === 1) {
                  const hit = entry.messages[0]
                  const displaySnippet = extractReadableSnippet(hit.snippet, null)
                  const titleSegments = highlightTextSegments(
                    entry.conversationTitle,
                    executedQuery,
                  )
                  const snippetSegments = displaySnippet
                    ? highlightTextSegments(displaySnippet, executedQuery)
                    : []

                  return (
                    <li
                      key={entry.key}
                      className="group relative flex items-start gap-3 rounded-card px-3.5 py-3 transition-colors hover:bg-tonal/65 focus-within:bg-tonal/65"
                    >
                      <button
                        type="button"
                        onClick={() => onJumpToMessage(hit.conversationId, hit.entityId)}
                        className="flex min-w-0 flex-1 items-start gap-3 text-left outline-none after:absolute after:inset-0 after:rounded-card"
                      >
                        <span className="artifact-card-badge mt-0.5 flex shrink-0 items-center justify-center rounded-popover bg-tonal text-muted-foreground transition-colors group-hover:bg-surface group-hover:text-foreground">
                          <ChatCircleIcon className={iconSize.sm} aria-hidden="true" />
                        </span>
                        <span className="flex min-w-0 flex-1 flex-col gap-1">
                          <span className="flex min-w-0 items-center gap-2">
                            <span className="truncate text-sm font-medium text-foreground select-text">
                              <HighlightedText segments={titleSegments} />
                            </span>
                            <Badge variant="neutral" className="shrink-0">
                              消息
                            </Badge>
                          </span>
                          {displaySnippet && (
                            <span className="line-clamp-2 text-sm text-foreground/85 select-text">
                              <HighlightedText segments={snippetSegments} />
                            </span>
                          )}
                          <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                            <span className="truncate">{entry.projectName ?? '独立会话'}</span>
                            <span aria-hidden="true">·</span>
                            <span className="shrink-0 tabular-nums">
                              {formatShortTimestamp(hit.timestamp)}
                            </span>
                          </span>
                        </span>
                      </button>
                    </li>
                  )
                }

                const groupTitleSegments = highlightTextSegments(
                  entry.conversationTitle,
                  executedQuery,
                )

                return (
                  <li
                    key={entry.key}
                    className="rounded-panel border border-border/70 bg-surface/85 p-3.5 shadow-soft"
                  >
                    <div className="flex items-center gap-3">
                      <span className="artifact-card-badge flex shrink-0 items-center justify-center rounded-popover bg-tonal text-muted-foreground">
                        <ChatCircleIcon className={iconSize.sm} aria-hidden="true" />
                      </span>
                      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <div className="flex min-w-0 items-center gap-2">
                          <span className="truncate text-sm font-medium text-foreground select-text">
                            <HighlightedText segments={groupTitleSegments} />
                          </span>
                          <Badge variant="neutral" className="shrink-0">
                            消息
                          </Badge>
                          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                            {entry.messages.length} 条命中
                          </span>
                        </div>
                        <span className="truncate text-xs text-muted-foreground">
                          {entry.projectName ?? '独立会话'}
                        </span>
                      </div>
                    </div>

                    <ul className="mt-2.5 ml-12 flex flex-col gap-0.5 border-l border-border/70 pl-3">
                      {entry.messages.map((msg) => {
                        const msgSnippet = extractReadableSnippet(msg.snippet, null)
                        const msgSegments = msgSnippet
                          ? highlightTextSegments(msgSnippet, executedQuery)
                          : []
                        return (
                          <li key={msg.docId}>
                            <button
                              type="button"
                              onClick={() => onJumpToMessage(msg.conversationId, msg.entityId)}
                              className="flex w-full items-baseline justify-between gap-3 rounded-popover px-2.5 py-2 text-left transition-colors hover:bg-tonal/70 focus-visible:bg-tonal/70"
                            >
                              <span className="line-clamp-2 min-w-0 flex-1 text-sm text-foreground select-text">
                                {msgSnippet ? (
                                  <HighlightedText segments={msgSegments} />
                                ) : (
                                  '查看命中消息'
                                )}
                              </span>
                              <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                                {formatShortTimestamp(msg.timestamp)}
                              </span>
                            </button>
                          </li>
                        )
                      })}
                    </ul>
                  </li>
                )
              })}
            </ul>
          )}

          {hasMore && (
            <div className="flex justify-center pt-5">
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
