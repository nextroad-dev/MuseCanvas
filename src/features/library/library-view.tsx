import { useCallback, useEffect, useState } from 'react'
import {
  ArrowClockwiseIcon,
  CopyIcon,
  FileTextIcon,
  MagnifyingGlassIcon,
  XIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { SegmentedControl } from '@/components/ui/segmented-control'
import { Select } from '@/components/ui/select'
import { controlSquare, iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type {
  ArtifactType,
  Conversation,
  LibraryArtifactItem,
  SearchScope,
} from '@/lib/contract'
import { CopyArtifactDialog, type CopyArtifactTarget } from './copy-artifact-dialog'
import { defaultLibraryClient, type LibraryClient } from './library-client'
import {
  artifactTypeLabel,
  formatShortTimestamp,
  formatSourceOrigin,
  timeRangeStartMs,
  type TimeRangePreset,
} from './search-helpers'

type LibraryTypeFilter = 'all' | ArtifactType

export interface LibraryViewProps {
  conversations: Conversation[]
  activeConversationId: string | null
  activeProjectId: string | null
  client?: LibraryClient
  onOpenArtifact: (conversationId: string, artifactId: string, versionId: string | null) => void
  onArtifactCopied?: (targetConversationId: string, artifactId: string) => void
}

const PAGE_SIZE = 40

export function LibraryView({
  conversations,
  activeConversationId,
  activeProjectId,
  client = defaultLibraryClient,
  onOpenArtifact,
  onArtifactCopied,
}: LibraryViewProps) {
  const [scope, setScope] = useState<SearchScope>('all')
  const [typeFilter, setTypeFilter] = useState<LibraryTypeFilter>('all')
  const [timeRange, setTimeRange] = useState<TimeRangePreset>('all')
  const [queryText, setQueryText] = useState('')
  const [items, setItems] = useState<LibraryArtifactItem[]>([])
  const [hasMore, setHasMore] = useState(false)
  const [loading, setLoading] = useState(false)
  const [statusNote, setStatusNote] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [copyTarget, setCopyTarget] = useState<CopyArtifactTarget | null>(null)

  const load = useCallback(
    async (offset: number, append: boolean) => {
      if (scope === 'project' && !activeProjectId) {
        setItems([])
        setHasMore(false)
        setError('当前会话未归属任何项目，请切换至「全部」。')
        return
      }
      if (scope === 'conversation' && !activeConversationId) {
        setItems([])
        setHasMore(false)
        setError('请先打开一个会话。')
        return
      }
      setLoading(true)
      setError(null)
      try {
        const res = await client.listArtifacts({
          scope,
          projectId: scope === 'project' ? activeProjectId : null,
          conversationId: scope === 'conversation' ? activeConversationId : null,
          artifactType: typeFilter === 'all' ? null : typeFilter,
          fromMs: timeRangeStartMs(timeRange),
          toMs: null,
          query: queryText.trim() || null,
          limit: PAGE_SIZE,
          offset,
        })
        setItems((prev) => (append ? [...prev, ...res.items] : res.items))
        setHasMore(res.hasMore)
      } catch (err) {
        setError(err instanceof Error ? err.message : '加载作品库失败。')
      } finally {
        setLoading(false)
      }
    },
    [activeConversationId, activeProjectId, client, queryText, scope, timeRange, typeFilter],
  )

  useEffect(() => {
    void load(0, false)
  }, [load])

  const handleCopy = async (
    sourceArtifactId: string,
    sourceVersionId: string | null,
    targetConversationId: string,
  ) => {
    const copied = await client.copyArtifact(sourceArtifactId, sourceVersionId, targetConversationId)
    setStatusNote(`已复制「${copied.artifact.title}」`)
    onArtifactCopied?.(targetConversationId, copied.artifact.id)
    void load(0, false)
  }

  const hasFilters =
    scope !== 'all' || typeFilter !== 'all' || timeRange !== 'all' || queryText.trim().length > 0

  return (
    <section className="flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
      <header className="flex shrink-0 flex-col gap-3 border-b border-border px-5 py-4">
        <div className="flex items-center justify-between gap-2">
          <h1 className="text-subtitle text-foreground">作品库</h1>
          <button
            type="button"
            onClick={() => void load(0, false)}
            disabled={loading}
            className={buttonClass('ghost', 'sm')}
          >
            <ArrowClockwiseIcon className={cn(iconSize.sm, loading && 'motion-spin')} aria-hidden="true" />
            <span>刷新</span>
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div className="relative min-w-44 flex-1">
            <MagnifyingGlassIcon
              className={cn(
                iconSize.sm,
                'pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-muted-foreground',
              )}
              aria-hidden="true"
            />
            <input
              type="text"
              role="searchbox"
              value={queryText}
              onChange={(e) => setQueryText(e.target.value)}
              placeholder="筛选作品"
              aria-label="筛选作品"
              className={cn(inputClass, 'h-(--control-xs) pr-7 pl-8 text-xs select-text')}
            />
            {queryText && (
              <button
                type="button"
                aria-label="清空筛选词"
                onClick={() => setQueryText('')}
                className={cn(
                  'absolute top-1/2 right-0.5 inline-flex -translate-y-1/2 items-center justify-center rounded-control text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                  controlSquare.xs,
                )}
              >
                <XIcon className={iconSize.xs} aria-hidden="true" />
              </button>
            )}
          </div>
          <SegmentedControl
            aria-label="作品范围"
            value={scope}
            onChange={setScope}
            options={[
              { value: 'all', label: '全部' },
              { value: 'project', label: '当前项目' },
              { value: 'conversation', label: '当前会话' },
            ]}
          />
          <div className="min-w-28">
            <Select<LibraryTypeFilter>
              aria-label="作品类型"
              value={typeFilter}
              onChange={setTypeFilter}
              variant="compact"
              menuWidth="auto"
              options={[
                { value: 'all', label: '全部类型' },
                { value: 'markdown', label: 'Markdown' },
                { value: 'code', label: '代码' },
                { value: 'html', label: 'HTML' },
                { value: 'svg', label: 'SVG' },
                { value: 'chart', label: '图表' },
                { value: 'composition', label: '组合页面' },
              ]}
            />
          </div>
          <div className="min-w-28">
            <Select<TimeRangePreset>
              aria-label="更新时间"
              value={timeRange}
              onChange={setTimeRange}
              variant="compact"
              menuWidth="auto"
              align="end"
              options={[
                { value: 'all', label: '全部时间' },
                { value: '24h', label: '最近 24 小时' },
                { value: '7d', label: '最近 7 天' },
                { value: '30d', label: '最近 30 天' },
                { value: '90d', label: '最近 90 天' },
              ]}
            />
          </div>
        </div>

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
        {items.length === 0 ? (
          <p className="py-12 text-center text-sm text-muted-foreground">
            {loading ? '正在加载…' : hasFilters ? '没有符合条件的作品' : '暂无作品'}
          </p>
        ) : (
          <ul className="divide-y divide-border">
            {items.map((item) => (
              <li
                key={item.artifactId}
                className="flex items-center justify-between gap-3 py-2.5"
              >
                <button
                  type="button"
                  onClick={() =>
                    onOpenArtifact(item.conversationId, item.artifactId, item.currentVersionId)
                  }
                  className="group min-w-0 flex-1 rounded-control px-2 py-1 text-left motion-press hover:bg-tonal-hover"
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <FileTextIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                    <span className="truncate text-sm font-medium text-foreground select-text">
                      {item.title}
                    </span>
                    <Badge variant="neutral">{artifactTypeLabel(item.type)}</Badge>
                  </div>
                  <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                    <span>{formatSourceOrigin(item.projectName, item.conversationTitle)}</span>
                    <span>·</span>
                    <span>{formatShortTimestamp(item.updatedAt)}</span>
                  </div>
                </button>
                <div className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    onClick={() =>
                      setCopyTarget({
                        artifactId: item.artifactId,
                        versionId: item.currentVersionId,
                        versionNumber: item.versionCount,
                        title: item.title,
                        sourceConversationId: item.conversationId,
                        sourceConversationTitle: item.conversationTitle,
                        sourceProjectName: item.projectName,
                      })
                    }
                    className={buttonClass('ghost', 'sm')}
                  >
                    <CopyIcon className={iconSize.xs} aria-hidden="true" />
                    <span>复制到会话…</span>
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
        {hasMore && (
          <div className="flex justify-center py-4">
            <button
              type="button"
              disabled={loading}
              onClick={() => void load(items.length, true)}
              className={buttonClass('tonal', 'sm')}
            >
              {loading ? '加载中…' : '加载更多'}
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
