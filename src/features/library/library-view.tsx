import { useCallback, useEffect, useState } from 'react'
import {
  ArrowClockwiseIcon,
  CopyIcon,
  MagnifyingGlassIcon,
  PaletteIcon,
  XIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { SegmentedControl } from '@/components/ui/segmented-control'
import { Select } from '@/components/ui/select'
import { controlSquare, iconSize } from '@/components/ui/size'
import { ArtifactTypeGlyph } from '@/features/artifact/icon-map'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type {
  ArtifactType,
  Conversation,
  CustomArtifactTypeDefinition,
  LibraryArtifactItem,
  SearchScope,
} from '@/lib/contract'
import { CopyArtifactDialog, type CopyArtifactTarget } from './copy-artifact-dialog'
import { defaultLibraryClient, type LibraryClient } from './library-client'
import { TemplatesView as TemplatesPanel } from './templates'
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

const TOOLBAR_SELECT_CLASS =
  'h-(--control-toolbar) rounded-popover border-border/80 bg-surface px-3 text-xs font-medium hover:border-border-control/45 hover:bg-tonal/55 active:bg-tonal-active'

/** Normalizes user-entered custom type keys so whitespace is never registered/stored. */
export function normalizeCustomTypeKey(raw: string): string {
  return raw.trim().toLowerCase()
}

export function LibraryView({
  conversations,
  activeConversationId,
  activeProjectId,
  client = defaultLibraryClient,
  onOpenArtifact,
  onArtifactCopied,
}: LibraryViewProps) {
  const [librarySection, setLibrarySection] = useState<'artifacts' | 'templates' | 'types'>('artifacts')
  const [customTypes, setCustomTypes] = useState<CustomArtifactTypeDefinition[]>([])
  const [newTypeKey, setNewTypeKey] = useState('')
  const [newTypeLayout, setNewTypeLayout] = useState('card')
  const [newTypeFields, setNewTypeFields] = useState('title, summary, notes')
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

  useEffect(() => {
    if (librarySection !== 'types') return
    void api.customArtifactTypeList().then(setCustomTypes).catch(() => {})
  }, [librarySection])

  const handleRegisterCustomType = async () => {
    const key = normalizeCustomTypeKey(newTypeKey)
    if (!key) return
    const fields = newTypeFields
      .split(',')
      .map((s) => s.trim())
      .filter((s) => s.length > 0)
    setError(null)
    try {
      const created = await api.customArtifactTypeRegister({
        typeKey: key,
        schemaVersion: 1,
        renderer: { layout: newTypeLayout.trim(), fields },
        exportModes: ['raw'],
        active: true,
      })
      const trimmedKey = created.typeKey.trim()
      setCustomTypes((prev) => [
        ...prev.filter((t) => t.typeKey.trim() !== trimmedKey),
        { ...created, typeKey: trimmedKey },
      ])
      setNewTypeKey('')
      setStatusNote(`已注册声明式自定义作品类型「${trimmedKey}」`)
    } catch (err) {
      setError(err instanceof Error ? err.message : '注册自定义类型失败')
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
    void load(0, false)
  }

  const hasFilters =
    scope !== 'all' || typeFilter !== 'all' || timeRange !== 'all' || queryText.trim().length > 0

  return (
    <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto bg-workspace-panel">
      <div className="mx-auto flex min-h-full w-full max-w-workspace-wide flex-col px-7 py-8">
        <header className="flex shrink-0 flex-col gap-5 pb-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-3">
              <h1 className="text-section text-foreground">作品库</h1>
              <SegmentedControl<'artifacts' | 'templates' | 'types'>
                aria-label="作品库分区"
                size="toolbar"
                value={librarySection}
                onChange={setLibrarySection}
                options={[
                  { value: 'artifacts', label: '作品' },
                  { value: 'templates', label: '本地模板' },
                  { value: 'types', label: '自定义类型' },
                ]}
              />
            </div>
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

          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="relative w-full min-w-[260px] sm:w-72 md:w-80">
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
                onChange={(e) => setQueryText(e.target.value)}
                placeholder="筛选作品"
                aria-label="筛选作品"
                className="h-(--control-toolbar) w-full rounded-popover border border-border/80 bg-surface pr-8 pl-9 text-xs text-foreground placeholder:text-muted-foreground transition-colors outline-none hover:border-border-control/45 focus:border-border-focus select-text"
              />
              {queryText && (
                <button
                  type="button"
                  aria-label="清空筛选词"
                  onClick={() => setQueryText('')}
                  className={cn(
                    'absolute top-1/2 right-1 inline-flex -translate-y-1/2 items-center justify-center rounded-control text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                    controlSquare.xs,
                  )}
                >
                  <XIcon className={iconSize.xs} aria-hidden="true" />
                </button>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <SegmentedControl
                aria-label="作品范围"
                size="toolbar"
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
                  className={TOOLBAR_SELECT_CLASS}
                  options={[
                    { value: 'all', label: '全部类型' },
                    { value: 'markdown', label: 'Markdown' },
                    { value: 'code', label: '代码' },
                    { value: 'html', label: 'HTML' },
                    { value: 'svg', label: 'SVG' },
                    { value: 'chart', label: '图表' },
                    { value: 'composition', label: '组合页面' },
                    { value: 'image', label: '图片' },
                    { value: 'sheet', label: '表格' },
                    { value: 'slides', label: '演示文稿' },
                    { value: 'webapp', label: '网页产物' },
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
                  className={TOOLBAR_SELECT_CLASS}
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

        {librarySection === 'templates' ? (
          <TemplatesPanel />
        ) : librarySection === 'types' ? (
          <div className="flex flex-col gap-4 rounded-card border border-border bg-surface p-4 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <input
                type="text"
                value={newTypeKey}
                onChange={(e) => setNewTypeKey(e.target.value)}
                placeholder="输入声明式类型键，例如 storyboard_card"
                className="min-w-56 flex-1 rounded-control border border-border bg-canvas px-2.5 py-1.5 text-foreground"
              />
              <select aria-label="自定义类型声明式布局" value={newTypeLayout} onChange={(e) => setNewTypeLayout(e.target.value)} className="rounded-control border border-border bg-canvas px-2 py-1.5 text-foreground">
                <option value="card">card</option>
                <option value="list">list</option>
                <option value="table">table</option>
                <option value="grid">grid</option>
              </select>
              <input
                type="text"
                aria-label="自定义类型声明式字段"
                value={newTypeFields}
                onChange={(e) => setNewTypeFields(e.target.value)}
                placeholder="字段（英文逗号分隔）"
                className="min-w-40 rounded-control border border-border bg-canvas px-2.5 py-1.5 text-foreground"
              />
              <button
                type="button"
                onClick={() => void handleRegisterCustomType()}
                className={buttonClass('primary', 'sm')}
              >
                注册自定义类型
              </button>
            </div>
            {customTypes.length === 0 ? (
              <p className="m-0 text-muted-foreground">暂无已注册的自定义作品类型。</p>
            ) : (
              <ul className="m-0 flex list-none flex-col gap-2 p-0">
                {customTypes.map((ct) => (
                  <li key={ct.typeKey} className="flex items-center justify-between gap-2 rounded-control border border-border bg-canvas px-3 py-2">
                    <span className="font-mono text-foreground">
                      custom:{ct.typeKey.trim()} (v{ct.schemaVersion}) · {ct.active ? '已启用' : '已卸载（原数据只读保留）'}
                    </span>
                    {ct.active && (
                      <button
                        type="button"
                        onClick={() =>
                          void api.customArtifactTypeUnregister(ct.typeKey.trim()).then(() =>
                            setCustomTypes((prev) =>
                              prev.map((item) =>
                                item.typeKey.trim() === ct.typeKey.trim()
                                  ? { ...item, typeKey: item.typeKey.trim(), active: false }
                                  : item,
                              ),
                            ),
                          )
                        }
                        className={buttonClass('tonal', 'sm')}
                      >
                        卸载类型
                      </button>
                    )}
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : (
        <div className="flex min-h-0 flex-1 flex-col">
          {items.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-2.5 py-16 text-center">
              {!loading && (
                <span className="inline-flex rounded-panel bg-tonal/70 p-3.5 text-muted-foreground">
                  <PaletteIcon className={iconSize.lg} aria-hidden="true" />
                </span>
              )}
              <p className="text-sm text-muted-foreground">
                {loading ? '正在加载…' : hasFilters ? '没有符合条件的作品' : '暂无作品'}
              </p>
            </div>
          ) : (
            <ul className="flex flex-col gap-1">
              {items.map((item) => (
                <li
                  key={item.artifactId}
                  className="group relative flex items-center justify-between gap-3 rounded-card px-3.5 py-3 transition-colors hover:bg-tonal/65 focus-within:bg-tonal/65"
                >
                  <button
                    type="button"
                    onClick={() =>
                      onOpenArtifact(item.conversationId, item.artifactId, item.currentVersionId)
                    }
                    className="flex min-w-0 flex-1 items-center gap-3 text-left outline-none after:absolute after:inset-0 after:rounded-card"
                  >
                    <span className="artifact-card-badge flex shrink-0 items-center justify-center rounded-popover bg-tonal text-muted-foreground transition-colors group-hover:bg-surface group-hover:text-foreground">
                      <ArtifactTypeGlyph type={item.type} className={iconSize.sm} />
                    </span>
                    <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <span className="flex min-w-0 items-center gap-2">
                        <span className="truncate text-sm font-medium text-foreground select-text">
                          {item.title}
                        </span>
                        <Badge variant="neutral" className="shrink-0">
                          {artifactTypeLabel(item.type)}
                        </Badge>
                      </span>
                      <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                        <span className="truncate">
                          {formatSourceOrigin(item.projectName, item.conversationTitle)}
                        </span>
                        <span aria-hidden="true">·</span>
                        <span className="shrink-0 tabular-nums">
                          {formatShortTimestamp(item.updatedAt)}
                        </span>
                      </span>
                    </span>
                  </button>
                  <div className="row-hover-actions relative z-10 flex shrink-0 items-center gap-1">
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
                      className={cn(buttonClass('ghost', 'sm'), 'hover:bg-surface')}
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
            <div className="flex justify-center pt-5">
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
