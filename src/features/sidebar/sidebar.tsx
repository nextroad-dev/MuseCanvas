import { useCallback, useEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { AnimatePresence, motion } from 'motion/react'
import {
  ArchiveBoxIcon,
  ArchiveIcon,
  ChatCircleIcon,
  ChatTextIcon,
  CheckIcon,
  CheckCircleIcon,
  ArrowCounterClockwiseIcon,
  DownloadSimpleIcon,
  FolderSimpleIcon,
  DotsThreeIcon,
  SquaresFourIcon,
  GearSixIcon,
  MagnifyingGlassIcon,
  PaletteIcon,
  PencilSimpleIcon,
  NewChatIcon,
  SlidersHorizontalIcon,
  TagIcon,
  TrashIcon,
} from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { OverlayPortalProvider } from '@/components/ui/overlay-portal'
import { Select } from '@/components/ui/select'
import {
  FLOATING_MENU_PANEL,
  MENU_OPTION_BASE,
} from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import { ThemeToggle } from '@/components/ui/theme-toggle'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import { dialogPanelVariants, menuPanelVariants } from '@/lib/motion'
import type { Conversation, ProjectSummary, SmartFilter, SystemPromptMode } from '@/lib/contract'
import {
  archiveConversation,
  configureConversation,
  deleteConversation,
  isStreaming,
  loadConversations,
  newConversation,
  openSettings,
  renameConversation,
  selectConversation,
  useStore,
} from '@/state/store'
import { resolveSidebarScrollTarget } from './sidebar-helpers'
import {
  createFavoritesRefreshGate,
  runFavoritesRefresh,
  subscribeFavoritesChanged,
} from './favorites-sync'

export type SidebarView = 'chat' | 'search' | 'library' | 'projects' | 'archived'

interface SidebarProps {
  collapsed: boolean
  onToggleCollapse: () => void
  activeView?: SidebarView
  onChangeView?: (view: SidebarView) => void
  onNewConversation?: () => void
  scrollToActiveSeq?: number
  projects?: ProjectSummary[]
  selectedProjectId?: string | null
  onMoveConversationToProject?: (conversationId: string, projectId: string | null) => Promise<void>
}

const SIDEBAR_ITEM_SELECTED =
  'bg-workspace-session-active font-medium text-foreground'

const SIDEBAR_ITEM_IDLE =
  'text-muted-foreground hover:bg-workspace-hover hover:text-foreground active:bg-workspace-active'

const rowAction = cn(
  'inline-flex items-center justify-center rounded-control text-muted-foreground',
  'hover:bg-workspace-active hover:text-foreground motion-press',
  controlSquare.xs,
)

type BatchDialogAction = 'tag' | 'move' | 'export'

export function Sidebar({
  collapsed,
  activeView = 'chat',
  onChangeView,
  onNewConversation,
  scrollToActiveSeq = 0,
  projects = [],
  selectedProjectId = null,
  onMoveConversationToProject,
}: SidebarProps) {
  const conversations = useStore((s) => s.conversations)
  const activeConversations = conversations.filter((c) => !c.archived).filter((c) => !c.deletedAt)
  const [trashedConversations, setTrashedConversations] = useState<Conversation[]>([])
  const [restoreProjectMap, setRestoreProjectMap] = useState<Record<string, string>>({})
  const [smartFilters, setSmartFilters] = useState<SmartFilter[]>([])
  const [activeSmartFilterId, setActiveSmartFilterId] = useState<string | null>(null)
  const [newFilterName, setNewFilterName] = useState('')
  const [newFilterFavoriteOnly, setNewFilterFavoriteOnly] = useState(false)
  const [favoriteConversationIds, setFavoriteConversationIds] = useState<Set<string>>(new Set())
  const [filterOpen, setFilterOpen] = useState(false)
  const [batchMode, setBatchMode] = useState(false)
  const [selectedBatchIds, setSelectedBatchIds] = useState<string[]>([])
  const [batchStatus, setBatchStatus] = useState<string | null>(null)
  const [batchDialog, setBatchDialog] = useState<BatchDialogAction | null>(null)
  const [batchBusy, setBatchBusy] = useState(false)
  const batchRequestIdRef = useRef<string>('')
  const batchToggleRef = useRef<HTMLButtonElement>(null)
  const [trashOpen, setTrashOpen] = useState(false)
  const [purgeTarget, setPurgeTarget] = useState<Conversation | null>(null)
  const activeSmartFilter = smartFilters.find((f) => f.id === activeSmartFilterId) ?? null

  useEffect(() => {
    setSelectedBatchIds((ids) => ids.length > 0 ? [] : ids)
    setBatchDialog(null)
    setBatchStatus(null)
  }, [activeSmartFilterId, selectedProjectId])

  const finishBatchMode = useCallback(() => {
    if (batchRequestIdRef.current) return
    setBatchMode(false)
    setSelectedBatchIds([])
    setBatchDialog(null)
    setBatchStatus(null)
    batchToggleRef.current?.focus()
  }, [])

  useEffect(() => {
    if (!collapsed) return
    setBatchMode(false)
    setSelectedBatchIds([])
    setBatchDialog(null)
    setBatchStatus(null)
  }, [collapsed])

  useEffect(() => {
    if (!batchMode) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return
      if (document.querySelector('[role="dialog"], [role="alertdialog"], [role="listbox"]')) return
      e.preventDefault()
      e.stopImmediatePropagation()
      finishBatchMode()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [batchMode, finishBatchMode])

  const refreshTrashList = useCallback(() => {
    void api
      .conversationListTrash()
      .then(setTrashedConversations)
      .catch(() => {})
  }, [])

  const [favoriteRefreshGate] = useState(createFavoritesRefreshGate)
  const refreshFavorites = useCallback(() => {
    void runFavoritesRefresh({
      gate: favoriteRefreshGate,
      listFavorites: () => api.messageListFavorites(selectedProjectId),
      apply: setFavoriteConversationIds,
    })
  }, [favoriteRefreshGate, selectedProjectId])

  useEffect(() => {
    void api
      .smartFilterList(selectedProjectId)
      .then((filters) => {
        setSmartFilters(filters)
        setActiveSmartFilterId((cur) => (filters.some((f) => f.id === cur) ? cur : null))
      })
      .catch(() => {})
    refreshFavorites()
    refreshTrashList()
  }, [refreshFavorites, refreshTrashList, selectedProjectId])

  // A09: favorite toggles happen in other panes/windows; refresh the favorite-only filter immediately.
  useEffect(() => {
    const unsubscribe = subscribeFavoritesChanged(() => refreshFavorites())
    const onWindowFocus = () => refreshFavorites()
    window.addEventListener('focus', onWindowFocus)
    return () => {
      unsubscribe()
      window.removeEventListener('focus', onWindowFocus)
    }
  }, [refreshFavorites])

  useEffect(() => {
    if (trashOpen) refreshTrashList()
  }, [trashOpen, refreshTrashList])

  const [newFilterProjectId, setNewFilterProjectId] = useState('')
  const [newFilterTag, setNewFilterTag] = useState('')

  const filteredConversations = activeSmartFilter
    ? activeConversations.filter((c) => {
        const ast = activeSmartFilter.filterAst as {
          projectId?: string
          tag?: string
          query?: string
          favoriteOnly?: boolean
        }
        if (ast.projectId && c.projectId !== ast.projectId) return false
        if (ast.tag && !(c.tags ?? []).includes(ast.tag)) return false
        if (ast.query && !c.title.toLowerCase().includes(ast.query.toLowerCase())) return false
        if (ast.favoriteOnly && !favoriteConversationIds.has(c.id)) return false
        return true
      })
    : activeConversations

  const handleSaveSmartFilter = useCallback(async () => {
    const name = newFilterName.trim()
    if (!name) return
    const filterProjectId = selectedProjectId ?? (newFilterProjectId || null)
    const ast: Record<string, unknown> = {
      ...(newFilterFavoriteOnly ? { favoriteOnly: true } : {}),
      ...(filterProjectId ? { projectId: filterProjectId } : {}),
      ...(newFilterTag.trim() ? { tag: newFilterTag.trim() } : {}),
    }
    const saved = await api.smartFilterSave(name, ast, filterProjectId)
    setSmartFilters((prev) => [saved, ...prev.filter((f) => f.id !== saved.id)])
    setActiveSmartFilterId(saved.id)
    setNewFilterName('')
    setNewFilterTag('')
    setNewFilterFavoriteOnly(false)
    setNewFilterProjectId('')
  }, [newFilterName, newFilterProjectId, newFilterTag, newFilterFavoriteOnly, selectedProjectId])

  const runBatchAction = useCallback(
    async (action: 'archive' | 'unarchive' | 'move' | 'tag' | 'untag' | 'export', target: string | null = null) => {
      if (selectedBatchIds.length === 0 || batchRequestIdRef.current) return null
      if (action === 'tag' && !target?.trim()) return null
      if (action === 'move' && target) {
        const crossProject = conversations.filter(
          (c) => selectedBatchIds.includes(c.id) && (c.projectId ?? '') !== target,
        )
        if (
          crossProject.length > 0 &&
          typeof window.confirm === 'function' &&
          !window.confirm(`所选会话中有 ${crossProject.length} 个属于其他项目，确认跨项目移动到目标项目？`)
        ) {
          return null
        }
      }
      setBatchStatus(null)
      setBatchBusy(true)
      if (!batchRequestIdRef.current) {
        batchRequestIdRef.current =
          typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
            ? `batch-${crypto.randomUUID()}`
            : `batch-${Date.now()}`
      }
      try {
        const res = await api.conversationBatchAction({
          ids: selectedBatchIds,
          action,
          target,
          requestId: batchRequestIdRef.current,
        })
        const okCount = res.itemResults.filter((r) => r.ok).length
        const failCount = res.itemResults.length - okCount
        const rejected = res.itemResults
          .filter((r) => !r.ok && r.error)
          .slice(0, 2)
          .map((r) => r.error)
          .join('；')
        setBatchStatus(
          `批量操作完成：成功 ${okCount} 项${failCount > 0 ? `，拒绝 ${failCount} 项${rejected ? `（${rejected}）` : ''}` : ''}${action === 'move' && target ? '，目标项目已预检' : ''}`,
        )
        setSelectedBatchIds([])
        void loadConversations()
        return res
      } catch (e) {
        setBatchStatus(
          `批量操作失败：${e instanceof Error ? e.message : typeof e === 'object' && e !== null && 'message' in e ? String((e as { message?: unknown }).message ?? '未知错误') : '未知错误'}`,
        )
        return null
      } finally {
        // Always release the idempotency key so a failed request can be retried with a fresh one.
        batchRequestIdRef.current = ''
        setBatchBusy(false)
      }
    },
    [conversations, selectedBatchIds],
  )

  const moveConversationToTrash = useCallback(async (conversationId: string) => {
    const res = await api.conversationTrash(conversationId)
    void loadConversations()
    refreshTrashList()
    return res
  }, [refreshTrashList])
  const activeId = useStore((s) => s.activeId)
  const settingsOpen = useStore((s) => s.settingsOpen)
  const loadError = useStore((s) => s.loadError)
  const loaded = useStore((s) => s.conversationsLoaded)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [deleting, setDeleting] = useState<Conversation | null>(null)
  const [menuFor, setMenuFor] = useState<{ conversation: Conversation; anchor: DOMRect } | null>(null)
  const [promptTarget, setPromptTarget] = useState<Conversation | null>(null)
  const [moveTarget, setMoveTarget] = useState<Conversation | null>(null)
  const listNavRef = useRef<HTMLElement>(null)
  const rowRefs = useRef<Map<string, HTMLLIElement>>(new Map())
  const handledScrollSeqRef = useRef(0)

  const setRowRef = useCallback((id: string, el: HTMLLIElement | null) => {
    if (el) rowRefs.current.set(id, el)
    else rowRefs.current.delete(id)
  }, [])

  const handleNewClick = useCallback(() => {
    if (onNewConversation) {
      onNewConversation()
      return
    }
    onChangeView?.('chat')
    void newConversation()
  }, [onNewConversation, onChangeView])

  const toggleBatchSelection = useCallback((conversationId: string) => {
    if (batchRequestIdRef.current) return
    setSelectedBatchIds((ids) => ids.includes(conversationId)
      ? ids.filter((id) => id !== conversationId)
      : [...ids, conversationId])
    setBatchStatus(null)
  }, [])

  useEffect(() => {
    if (!scrollToActiveSeq || scrollToActiveSeq === handledScrollSeqRef.current) return
    const target = resolveSidebarScrollTarget(activeConversations, activeId)
    if (target === 'wait') return
    const frameId = requestAnimationFrame(() => {
      handledScrollSeqRef.current = scrollToActiveSeq
      if (target === 'top') {
        if (listNavRef.current) listNavRef.current.scrollTop = 0
        return
      }
      if (activeId) {
        rowRefs.current.get(activeId)?.scrollIntoView({ block: 'nearest' })
      }
    })
    return () => cancelAnimationFrame(frameId)
  }, [scrollToActiveSeq, activeId, activeConversations, collapsed])

  const projectNames = new Map(projects.map((p) => [p.project.id, p.project.name]))
  const groupedConversations = groupConversationsByTime(filteredConversations)
  const allBatchSelected = filteredConversations.length > 0 &&
    filteredConversations.every((c) => selectedBatchIds.includes(c.id))

  return (
    <aside
      className={cn(
        'flex h-full shrink-0 flex-col overflow-hidden rounded-workspace-panel bg-workspace-sidebar transition-[width] duration-(--motion-base)',
        collapsed ? 'w-(--layout-sidebar-collapsed)' : 'w-(--layout-sidebar)',
      )}
    >
      {/* New conversation button starts directly below global titlebar */}
      <div className={cn('shrink-0 px-2 pt-2.5 pb-2', collapsed && 'flex justify-center')}>
        {collapsed ? (
          <button
            type="button"
            onClick={handleNewClick}
            aria-label="新建会话"
            title="新建会话 (Ctrl+N)"
            className={cn(buttonClass('primary', 'sm'), 'px-0', controlSquare.sm)}
          >
            <NewChatIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
          </button>
        ) : (
          <button
            type="button"
            onClick={handleNewClick}
            aria-label="新建会话"
            title="新建会话 (Ctrl+N)"
            className={cn(
              buttonClass('primary', 'sm'),
              'w-full justify-between px-3 shadow-soft',
            )}
          >
            <span className="inline-flex items-center gap-2">
              <NewChatIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
              新建会话
            </span>
            <kbd className="kbd-hint">Ctrl+N</kbd>
          </button>
        )}
      </div>

      <nav aria-label="工作区导航" className="shrink-0 px-2 pb-2.5">
        <ul className="flex flex-col gap-0.5">
          {(
            [
              { id: 'search' as const, label: '搜索', icon: MagnifyingGlassIcon },
              { id: 'library' as const, label: '作品库', icon: PaletteIcon },
              { id: 'projects' as const, label: '项目', icon: SquaresFourIcon },
              { id: 'archived' as const, label: '已归档', icon: ArchiveBoxIcon },
            ] as const
          ).map((item) => {
            const Icon = item.icon
            const selected = activeView === item.id
            return (
              <li key={item.id}>
                <button
                  type="button"
                  onClick={() => onChangeView?.(selected ? 'chat' : item.id)}
                  title={item.label}
                  aria-label={item.label}
                  aria-current={selected ? 'page' : undefined}
                  className={cn(
                    'flex h-(--control-sm) w-full items-center gap-2 rounded-workspace-session px-2.5 text-left text-sm motion-press',
                    selected ? SIDEBAR_ITEM_SELECTED : SIDEBAR_ITEM_IDLE,
                    collapsed && 'justify-center px-0',
                  )}
                >
                  <Icon className={cn(iconSize.sm, 'shrink-0')} aria-hidden="true" />
                  {!collapsed && <span className="truncate">{item.label}</span>}
                </button>
              </li>
            )
          })}
        </ul>
      </nav>

      <nav ref={listNavRef} aria-label="会话列表" className="scroll-fade-y min-h-0 flex-1 overflow-y-auto px-2 py-2.5">
        {!collapsed && (
          <div className="mb-2 flex flex-col gap-1.5 text-xs">
            <div className="flex h-(--control-sm) items-center justify-between gap-1 px-2.5">
              <span aria-live="polite" className="font-medium text-muted-foreground">
                {batchMode ? `已选 ${selectedBatchIds.length} 项` : '会话'}
              </span>
              <div className="flex shrink-0 items-center gap-0.5">
                {batchMode ? (
                  <button
                    type="button"
                    disabled={filteredConversations.length === 0 || batchBusy}
                    onClick={() => setSelectedBatchIds(allBatchSelected ? [] : filteredConversations.map((c) => c.id))}
                    className="rounded-control px-1.5 py-1 text-xs text-muted-foreground hover:bg-workspace-hover hover:text-foreground disabled:opacity-40"
                  >
                    {allBatchSelected ? '取消全选' : '全选'}
                  </button>
                ) : (
                  <button
                    type="button"
                    aria-label="智能筛选"
                    title="智能筛选"
                    aria-expanded={filterOpen}
                    onClick={() => {
                      setFilterOpen((v) => !v)
                      setTrashOpen(false)
                    }}
                    className={cn(rowAction, (filterOpen || activeSmartFilter) && 'bg-workspace-session-active text-foreground')}
                  >
                    <SlidersHorizontalIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                )}
                <button
                  ref={batchToggleRef}
                  type="button"
                  disabled={batchBusy}
                  aria-label={batchMode ? '完成批量管理' : '批量管理'}
                  title={batchMode ? '退出批量 (Esc)' : '批量管理'}
                  aria-pressed={batchMode}
                  onClick={() => {
                    if (batchMode) {
                      finishBatchMode()
                      return
                    }
                    setBatchMode(true)
                    setSelectedBatchIds([])
                    setBatchStatus(null)
                    setFilterOpen(false)
                    setTrashOpen(false)
                    setMenuFor(null)
                    setEditingId(null)
                  }}
                  className={batchMode
                    ? 'rounded-control px-1.5 py-1 text-xs font-medium text-foreground hover:bg-workspace-hover'
                    : rowAction}
                >
                  {batchMode ? '完成' : <CheckCircleIcon className={iconSize.xs} aria-hidden="true" />}
                </button>
                {!batchMode && (
                  <button
                    type="button"
                    aria-label={`回收站 (${trashedConversations.length})`}
                    title={`回收站 (${trashedConversations.length})`}
                    aria-expanded={trashOpen}
                    onClick={() => {
                      setTrashOpen((v) => !v)
                      setFilterOpen(false)
                    }}
                    className={cn(rowAction, trashOpen && 'bg-workspace-session-active text-foreground')}
                  >
                    <TrashIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                )}
              </div>
            </div>
            {filterOpen && (
              <div role="region" aria-label="智能筛选设置" className="flex flex-col gap-2 rounded-workspace-session bg-workspace-hover/60 p-2.5">
                <div className="flex items-center gap-1">
                  <input
                    type="text"
                    value={newFilterName}
                    onChange={(e) => setNewFilterName(e.target.value)}
                    placeholder="保存智能筛选…"
                    aria-label="智能筛选名称"
                    className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 text-xs text-foreground"
                  />
                  <button
                    type="button"
                    onClick={() => void handleSaveSmartFilter()}
                    className={buttonClass('tonal', 'sm')}
                  >
                    存筛选
                  </button>
                </div>
                <div className="flex flex-col gap-2">
                  <select
                    aria-label="筛选所属项目"
                    value={newFilterProjectId}
                    onChange={(e) => setNewFilterProjectId(e.target.value)}
                    className="min-w-0 flex-1 rounded-control border border-border bg-surface px-1.5 py-0.5 text-2xs text-foreground"
                  >
                    <option value="">全部项目</option>
                    {projects.map((p) => (
                      <option key={p.project.id} value={p.project.id}>
                        {p.project.name}
                      </option>
                    ))}
                  </select>
                  <input
                    type="text"
                    value={newFilterTag}
                    onChange={(e) => setNewFilterTag(e.target.value)}
                    placeholder="标签交集"
                    aria-label="智能筛选标签"
                    className="min-w-0 rounded-control border border-border bg-surface px-1.5 py-0.5 text-2xs text-foreground"
                  />
                  <label className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                    <input
                      type="checkbox"
                      checked={newFilterFavoriteOnly}
                      onChange={(e) => setNewFilterFavoriteOnly(e.target.checked)}
                    />
                    仅含收藏消息的会话
                  </label>
                </div>
              </div>
            )}
            {smartFilters.length > 0 && (
              <div className="flex flex-wrap gap-1">
                <button
                  type="button"
                  onClick={() => setActiveSmartFilterId(null)}
                  disabled={batchBusy}
                  className={buttonClass(activeSmartFilterId === null ? 'tonal' : 'ghost', 'sm')}
                >
                  全部
                </button>
                {smartFilters.map((sf) => (
                  <span key={sf.id} className="inline-flex items-center gap-0.5">
                    <button
                      type="button"
                      disabled={batchBusy}
                      onClick={() => setActiveSmartFilterId(sf.id === activeSmartFilterId ? null : sf.id)}
                      className={buttonClass(activeSmartFilterId === sf.id ? 'primary' : 'ghost', 'sm')}
                    >
                      {sf.name}
                    </button>
                    <button
                      type="button"
                      aria-label={`删除筛选 ${sf.name}`}
                      disabled={batchBusy}
                      onClick={() => {
                        void api.smartFilterDelete(sf.id).then(() => {
                          setSmartFilters((prev) => prev.filter((item) => item.id !== sf.id))
                          if (activeSmartFilterId === sf.id) setActiveSmartFilterId(null)
                        })
                      }}
                      className="rounded-sm px-1 text-xs text-muted-foreground hover:bg-tonal-hover hover:text-danger"
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
            )}
            {trashOpen && (
              <div aria-label="回收站列表" className="flex flex-col gap-1 border-t border-workspace-divider pt-1.5">
                {trashedConversations.length === 0 ? (
                  <p className="m-0 text-muted-foreground">回收站为空</p>
                ) : (
                  trashedConversations.map((tc) => {
                    const origMissing =
                      Boolean(tc.originalProjectId) &&
                      !projects.some((p) => p.project.id === tc.originalProjectId)
                    const chosenTarget = restoreProjectMap[tc.id] ?? ''
                    return (
                      <div key={tc.id} className="flex flex-col gap-1 rounded-sm bg-tonal/50 px-1.5 py-1">
                        <div className="flex items-center justify-between gap-1">
                          <span className="truncate text-foreground">{tc.title}</span>
                          <div className="flex shrink-0 items-center gap-1">
                            <button
                              type="button"
                              onClick={() =>
                                void api
                                  .conversationRestore(tc.id, origMissing ? (chosenTarget || null) : null)
                                  .then(() => {
                                    void loadConversations()
                                    refreshTrashList()
                                  })
                              }
                              className={buttonClass('ghost', 'sm')}
                            >
                              恢复
                            </button>
                            <button
                              type="button"
                              onClick={() => setPurgeTarget(tc)}
                              className={buttonClass('danger', 'sm')}
                            >
                              彻底删除
                            </button>
                          </div>
                        </div>
                        {origMissing && (
                          <select
                            aria-label="原项目已删除，选择恢复目标项目"
                            value={chosenTarget}
                            onChange={(e) =>
                              setRestoreProjectMap((prev) => ({ ...prev, [tc.id]: e.target.value }))
                            }
                            className="rounded-control border border-border bg-surface px-1.5 py-0.5 text-2xs text-foreground"
                          >
                            <option value="">恢复到无所属项目</option>
                            {projects.map((p) => (
                              <option key={p.project.id} value={p.project.id}>
                                恢复到项目：{p.project.name}
                              </option>
                            ))}
                          </select>
                        )}
                      </div>
                    )
                  })
                )}
              </div>
            )}
          </div>
        )}
        {!collapsed && loaded && filteredConversations.length === 0 && (
          <p className="px-2.5 py-2 text-xs text-muted-foreground">暂无会话</p>
        )}
        {!collapsed && loadError && (
          <p role="alert" className="px-2.5 py-2 text-xs break-words text-danger">
            {loadError.message}
          </p>
        )}
        {collapsed ? (
          <ul className="flex flex-col gap-0.5">
            {activeConversations.map((c) => (
              <ConversationRow
                key={c.id}
                conversation={c}
                projectName={c.projectId ? (projectNames.get(c.projectId) ?? null) : null}
                active={activeView === 'chat' && c.id === activeId}
                collapsed={collapsed}
                editing={editingId === c.id}
                menuOpen={menuFor?.conversation.id === c.id}
                onRowRef={setRowRef}
                onSelect={() => {
                  onChangeView?.('chat')
                  selectConversation(c.id)
                }}
                onEdit={() => setEditingId(c.id)}
                onEditDone={(title) => {
                  setEditingId(null)
                  if (title !== null && title.trim() && title.trim() !== c.title) void renameConversation(c.id, title)
                }}
                onOpenMenu={(anchor) =>
                  setMenuFor((cur) => (cur?.conversation.id === c.id ? null : { conversation: c, anchor }))
                }
              />
            ))}
          </ul>
        ) : (
          <div className="flex flex-col gap-3">
            {groupedConversations.map((group) => (
              <div key={group.label} className="flex flex-col gap-0.5">
                <div className="px-2.5 pb-0.5 text-overline text-muted-foreground/75 select-none">
                  {group.label}
                </div>
                <ul className="flex flex-col gap-0.5">
                  {group.items.map((c) => (
                    <ConversationRow
                      key={c.id}
                      conversation={c}
                      projectName={c.projectId ? (projectNames.get(c.projectId) ?? null) : null}
                      active={activeView === 'chat' && c.id === activeId}
                      collapsed={false}
                      editing={editingId === c.id}
                      menuOpen={menuFor?.conversation.id === c.id}
                      selection={batchMode ? { checked: selectedBatchIds.includes(c.id), disabled: batchBusy } : undefined}
                      onToggleSelection={toggleBatchSelection}
                      onRowRef={setRowRef}
                      onSelect={() => {
                        onChangeView?.('chat')
                        selectConversation(c.id)
                      }}
                      onEdit={() => setEditingId(c.id)}
                      onEditDone={(title) => {
                        setEditingId(null)
                        if (title !== null && title.trim() && title.trim() !== c.title) void renameConversation(c.id, title)
                      }}
                      onOpenMenu={(anchor) =>
                        setMenuFor((cur) => (cur?.conversation.id === c.id ? null : { conversation: c, anchor }))
                      }
                    />
                  ))}
                </ul>
              </div>
            ))}
          </div>
        )}
      </nav>

      {!collapsed && batchMode && (selectedBatchIds.length > 0 || batchStatus) && (
        <div className="shrink-0 border-t border-workspace-divider px-2 py-2">
          {selectedBatchIds.length > 0 && (
            <div
              role="toolbar"
              aria-label="批量操作"
              aria-busy={batchBusy}
              className="flex items-center"
              onKeyDown={(e) => {
                if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return
                const buttons = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'))
                const index = buttons.indexOf(document.activeElement as HTMLButtonElement)
                if (index < 0 || buttons.length === 0) return
                e.preventDefault()
                buttons[(index + (e.key === 'ArrowRight' ? 1 : buttons.length - 1)) % buttons.length]?.focus()
              }}
            >
              {([
                { action: 'archive', label: '批量归档', text: '归档', icon: ArchiveIcon },
                { action: 'unarchive', label: '取消归档', text: '取消归档', icon: ArrowCounterClockwiseIcon },
                { action: 'tag', label: '打标签', text: '打标签', icon: TagIcon },
                { action: 'move', label: '批量移动', text: '移动', icon: FolderSimpleIcon },
                { action: 'export', label: '批量导出', text: '导出', icon: DownloadSimpleIcon },
              ] as const).map(({ action, label, text, icon: Icon }) => (
                <button
                  key={action}
                  type="button"
                  aria-label={label}
                  title={label}
                  disabled={batchBusy}
                  onClick={() => {
                    setBatchStatus(null)
                    if (action === 'archive' || action === 'unarchive') void runBatchAction(action)
                    else setBatchDialog(action)
                  }}
                  className="flex min-w-0 flex-1 flex-col items-center gap-1 whitespace-nowrap rounded-control py-2 text-xs text-muted-foreground hover:bg-workspace-hover hover:text-foreground disabled:opacity-40 motion-press"
                >
                  <Icon className={iconSize.sm} aria-hidden="true" />
                  {text}
                </button>
              ))}
            </div>
          )}
          {batchStatus && !batchDialog && (
            <p role="status" className="m-0 break-words px-2.5 py-1 text-xs text-muted-foreground">{batchStatus}</p>
          )}
        </div>
      )}

      <div className="mx-3 shrink-0 border-t border-workspace-divider" aria-hidden="true" />
      <div className={cn('flex items-center gap-1 p-2', collapsed ? 'flex-col' : 'justify-between')}>
        <button
          type="button"
          onClick={() => openSettings()}
          aria-label="设置"
          title="设置 (Ctrl+,)"
          aria-expanded={settingsOpen}
          className={cn(
            'inline-flex h-(--control-sm) items-center gap-2 rounded-workspace-session text-sm font-medium motion-press',
            'text-muted-foreground hover:bg-workspace-hover hover:text-foreground active:bg-workspace-active',
            collapsed ? cn('justify-center', controlSquare.sm) : 'flex-1 justify-between px-2.5',
          )}
        >
          <span className="inline-flex items-center gap-2">
            <GearSixIcon className={iconSize.sm} aria-hidden="true" />
            {!collapsed && '设置'}
          </span>
          {!collapsed && <kbd className="kbd-hint">Ctrl+,</kbd>}
        </button>
        <ThemeToggle className="rounded-workspace-session hover:bg-workspace-hover active:bg-workspace-active" />
      </div>

      <ConversationActionMenu
        menuFor={menuFor}
        showMoveToProject={!!onMoveConversationToProject}
        onClose={() => setMenuFor(null)}
        onInstructions={(target) => {
          setMenuFor(null)
          setPromptTarget(target)
        }}
        onMoveProject={(target) => {
          setMenuFor(null)
          setMoveTarget(target)
        }}
        onRename={(id) => {
          setMenuFor(null)
          setEditingId(id)
        }}
        onArchive={(target) => {
          setMenuFor(null)
          void archiveConversation(target.id)
        }}
        onTrash={(target) => {
          setMenuFor(null)
          void moveConversationToTrash(target.id)
        }}
        onDelete={(target) => {
          setMenuFor(null)
          setDeleting(target)
        }}
      />

      <BatchActionDialog
        action={batchDialog}
        count={selectedBatchIds.length}
        projects={projects}
        busy={batchBusy}
        status={batchStatus}
        onClose={() => {
          if (!batchRequestIdRef.current) setBatchDialog(null)
        }}
        onSubmit={async (action, target) => {
          const result = await runBatchAction(action, target)
          if (result) setBatchDialog(null)
        }}
      />

      {onMoveConversationToProject && (
        <MoveConversationProjectDialog
          conversation={moveTarget}
          projects={projects}
          onClose={() => setMoveTarget(null)}
          onMove={async (conversationId, projectId) => {
            await onMoveConversationToProject(conversationId, projectId)
            setMoveTarget(null)
          }}
        />
      )}

      <SessionInstructionDialog
        conversation={promptTarget}
        onClose={() => setPromptTarget(null)}
      />

      <ConfirmDialog
        open={!!deleting}
        title="删除会话？"
        description={deleting ? `「${deleting.title}」及其全部消息将被永久删除，无法恢复。` : undefined}
        onCancel={() => setDeleting(null)}
        onConfirm={() => {
          if (deleting) void deleteConversation(deleting.id)
          setDeleting(null)
        }}
      />

      <ConfirmDialog
        open={!!purgeTarget}
        title="彻底清除回收站会话？"
        description={purgeTarget ? `二次确认：将永久销毁「${purgeTarget.title}」及关联记录，无法恢复。` : undefined}
        confirmLabel="确认永久清除"
        confirmVariant="danger"
        onCancel={() => setPurgeTarget(null)}
        onConfirm={() => {
          if (purgeTarget) {
            void api
              .conversationPurge({ conversationId: purgeTarget.id, purgeConfirmed: true })
              .then(() => {
                void loadConversations()
                refreshTrashList()
              })
          }
          setPurgeTarget(null)
        }}
      />
    </aside>
  )
}

function BatchActionDialog({
  action, count, projects, busy, status, onClose, onSubmit,
}: {
  action: BatchDialogAction | null
  count: number
  projects: ProjectSummary[]
  busy: boolean
  status: string | null
  onClose: () => void
  onSubmit: (action: BatchDialogAction, target: string) => Promise<void>
}) {
  const [tag, setTag] = useState('')
  const [projectId, setProjectId] = useState('')
  const [exportDir, setExportDir] = useState('')
  const [working, setWorking] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const formRef = useRef<HTMLFormElement>(null)
  const workingRef = useRef(false)
  const generationRef = useRef(0)
  const actionRef = useRef(action)
  actionRef.current = action
  const busyRef = useRef(busy)
  busyRef.current = busy
  const closeRef = useRef(onClose)
  closeRef.current = onClose
  const lastActionRef = useRef<BatchDialogAction>('tag')
  if (action) lastActionRef.current = action
  const currentAction = action ?? lastActionRef.current
  const pending = busy || working
  const title = { tag: '批量标签', move: '批量移动', export: '批量导出' }[currentAction]
  const submitLabel = { tag: '应用标签', move: '确认移动', export: '导出' }[currentAction]

  useEffect(() => {
    generationRef.current += 1
    if (!action) return
    setError(null)
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const frame = requestAnimationFrame(() => {
      formRef.current?.querySelector<HTMLElement>('input:not([readonly]), select, button')?.focus()
    })
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopImmediatePropagation()
        if (!workingRef.current && !busyRef.current) closeRef.current()
      }
      if (e.key !== 'Tab' || !formRef.current) return
      const controls = Array.from(formRef.current.querySelectorAll<HTMLElement>('input:not(:disabled), select:not(:disabled), button:not(:disabled)'))
      if (controls.length === 0) {
        e.preventDefault()
        formRef.current.focus()
        return
      }
      const first = controls[0]
      const last = controls[controls.length - 1]
      if (e.shiftKey && (document.activeElement === first || !formRef.current.contains(document.activeElement))) {
        e.preventDefault()
        last?.focus()
      } else if (!e.shiftKey && (document.activeElement === last || !formRef.current.contains(document.activeElement))) {
        e.preventDefault()
        first?.focus()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => {
      generationRef.current += 1
      cancelAnimationFrame(frame)
      window.removeEventListener('keydown', onKey, true)
      if (opener?.isConnected) opener.focus()
      else document.querySelector<HTMLButtonElement>('button[aria-label="完成批量管理"]')?.focus()
    }
  }, [action])

  const requestClose = () => {
    if (!workingRef.current && !busyRef.current) onClose()
  }

  const pickDirectory = async () => {
    if (!action || workingRef.current || busyRef.current) return
    const generation = generationRef.current
    workingRef.current = true
    setWorking(true)
    setError(null)
    try {
      const dir = await api.conversationPickExportDir()
      if (generation !== generationRef.current || actionRef.current !== action) return
      if (dir) setExportDir(dir)
    } catch (e) {
      if (generation === generationRef.current && actionRef.current === action) {
        setError(e instanceof Error ? e.message : '选择导出目录失败')
      }
    } finally {
      workingRef.current = false
      setWorking(false)
    }
  }

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!action || count === 0 || workingRef.current || busyRef.current) return
    if ((action === 'tag' && !tag.trim()) || (action === 'move' && !projectId)) return
    const generation = generationRef.current
    workingRef.current = true
    setWorking(true)
    setError(null)
    try {
      let target = action === 'tag' ? tag.trim() : action === 'move' ? projectId : exportDir
      if (action === 'export' && !target) {
        const dir = await api.conversationPickExportDir()
        if (generation !== generationRef.current || actionRef.current !== action) return
        if (!dir) return
        target = dir
        setExportDir(dir)
      }
      await onSubmit(action, target)
    } catch (e) {
      if (generation === generationRef.current && actionRef.current === action) {
        setError(e instanceof Error ? e.message : '选择导出目录失败')
      }
    } finally {
      workingRef.current = false
      setWorking(false)
    }
  }

  return (
    <AnimatedModalShell open={action !== null} onBackdropClick={requestClose}>
      <motion.form
        ref={formRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        aria-busy={pending}
        variants={dialogPanelVariants}
        onSubmit={(e) => void submit(e)}
        className="relative flex w-full max-w-dialog-narrow flex-col gap-4 rounded-panel border border-border bg-surface p-5 shadow-modal"
      >
        <div>
          <h2 className="text-subtitle">{title}</h2>
          <p className="mt-1 text-xs text-muted-foreground">将应用于所选 {count} 个会话</p>
        </div>
        {currentAction === 'tag' && (
          <Field label="标签名称" htmlFor="batch-tag-name">
            <input
              id="batch-tag-name"
              aria-label="批量标签名称"
              value={tag}
              onChange={(e) => setTag(e.target.value)}
              placeholder="输入标签名称"
              disabled={pending}
              className={inputClass}
            />
          </Field>
        )}
        {currentAction === 'move' && (
          <Field label="目标项目" htmlFor="batch-move-project">
            <select
              id="batch-move-project"
              aria-label="批量移动目标项目"
              value={projectId}
              onChange={(e) => setProjectId(e.target.value)}
              disabled={pending}
              className={inputClass}
            >
              <option value="">选择目标项目…</option>
              {projects.map((p) => <option key={p.project.id} value={p.project.id}>{p.project.name}</option>)}
            </select>
          </Field>
        )}
        {currentAction === 'export' && (
          <Field label="导出目录" htmlFor="batch-export-directory">
            <div className="flex items-center gap-2">
              <input
                id="batch-export-directory"
                aria-label="批量导出目录"
                readOnly
                value={exportDir}
                title={exportDir || undefined}
                placeholder="选择保存位置"
                className={cn(inputClass, 'min-w-0 flex-1')}
              />
              <button type="button" onClick={() => void pickDirectory()} disabled={pending} className={buttonClass('tonal', 'sm')}>
                选目录
              </button>
            </div>
          </Field>
        )}
        {(error || status) && <p role="status" className="m-0 break-words text-xs text-danger">{error || status}</p>}
        <div className="flex justify-end gap-2">
          <button type="button" onClick={requestClose} disabled={pending} className={buttonClass('tonal', 'sm')}>取消</button>
          <button
            type="submit"
            disabled={pending || count === 0 || (currentAction === 'tag' && !tag.trim()) || (currentAction === 'move' && !projectId)}
            className={buttonClass('primary', 'sm')}
          >
            {pending ? '处理中…' : submitLabel}
          </button>
        </div>
      </motion.form>
    </AnimatedModalShell>
  )
}

function groupConversationsByTime(conversations: readonly Conversation[]): Array<{
  label: string
  items: Conversation[]
}> {
  const now = new Date()
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime()
  const sevenDaysAgo = startOfToday - 7 * 24 * 60 * 60 * 1000
  const today: Conversation[] = []
  const week: Conversation[] = []
  const earlier: Conversation[] = []
  for (const c of conversations) {
    const ts = c.updatedAt || c.createdAt
    if (ts >= startOfToday) today.push(c)
    else if (ts >= sevenDaysAgo) week.push(c)
    else earlier.push(c)
  }
  const groups: Array<{ label: string; items: Conversation[] }> = []
  if (today.length > 0) groups.push({ label: '今天', items: today })
  if (week.length > 0) groups.push({ label: '过去 7 天', items: week })
  if (earlier.length > 0) groups.push({ label: '更早', items: earlier })
  return groups
}

interface RowProps {
  conversation: Conversation
  projectName: string | null
  active: boolean
  collapsed: boolean
  editing: boolean
  menuOpen: boolean
  selection?: { checked: boolean; disabled: boolean }
  onToggleSelection?: (conversationId: string) => void
  onRowRef: (id: string, el: HTMLLIElement | null) => void
  onSelect: () => void
  onEdit: () => void
  onEditDone: (title: string | null) => void
  onOpenMenu: (anchor: DOMRect) => void
}

function ConversationRow({
  conversation: c,
  projectName,
  active,
  collapsed,
  editing,
  menuOpen,
  selection,
  onToggleSelection,
  onRowRef,
  onSelect,
  onEdit,
  onEditDone,
  onOpenMenu,
}: RowProps) {
  const streaming = useStore((s) => isStreaming(s, c.id))
  const hasCustomPrompt = c.systemPromptMode !== 'inherit'
  const titleHint = [
    c.title,
    projectName ? `项目：${projectName}` : null,
    hasCustomPrompt ? '已设置会话指令' : null,
  ]
    .filter(Boolean)
    .join(' · ')

  return (
    <li
      ref={(el) => onRowRef(c.id, el)}
      data-conversation-id={c.id}
      className="group relative"
    >
      {selection ? (
        <label
          className={cn(
            'flex h-(--control-sm) cursor-pointer items-center gap-2.5 rounded-workspace-session px-2.5 text-sm transition-colors duration-(--motion-fast)',
            selection.checked ? SIDEBAR_ITEM_SELECTED : SIDEBAR_ITEM_IDLE,
            selection.disabled && 'pointer-events-none opacity-40',
          )}
        >
          <span className={cn('relative inline-flex shrink-0 items-center justify-center', iconSize.md)}>
            <input
              type="checkbox"
              aria-label={`选择会话 ${c.title}`}
              checked={selection.checked}
              disabled={selection.disabled}
              onChange={() => onToggleSelection?.(c.id)}
              className="peer m-0 h-full w-full cursor-pointer! appearance-none rounded-checkbox border border-border-control bg-transparent transition-colors duration-(--motion-fast) group-hover:border-foreground checked:border-primary checked:bg-primary checked:group-hover:border-primary-hover checked:group-hover:bg-primary-hover forced-colors:appearance-auto"
            />
            <CheckIcon
              weight="bold"
              aria-hidden="true"
              className={cn(
                iconSize.xs,
                'pointer-events-none absolute scale-75 text-on-primary opacity-0 transition-[opacity,scale] duration-(--motion-fast) peer-checked:scale-100 peer-checked:opacity-100 forced-colors:hidden',
              )}
            />
          </span>
          <span className="truncate">{c.title}</span>
        </label>
      ) : editing && !collapsed ? (
        <RenameInput initial={c.title} onDone={onEditDone} />
      ) : (
        <button
          type="button"
          onClick={onSelect}
          onDoubleClick={() => !collapsed && onEdit()}
          title={titleHint}
          aria-current={active ? 'page' : undefined}
          className={cn(
            'relative flex h-(--control-sm) w-full items-center gap-2 rounded-workspace-session px-2.5 text-left text-sm motion-press',
            active ? SIDEBAR_ITEM_SELECTED : SIDEBAR_ITEM_IDLE,
            collapsed ? 'justify-center px-0' : 'pr-8',
          )}
        >
          {collapsed ? (
            <ChatCircleIcon
              weight={streaming ? 'fill' : 'regular'}
              className={cn(iconSize.sm, 'shrink-0', streaming && 'animate-pulse')}
              aria-hidden="true"
            />
          ) : (
            <>
              {streaming && (
                <span
                  aria-label="生成中"
                  className="h-1.5 w-1.5 shrink-0 animate-pulse rounded-pill bg-accent"
                />
              )}
              <span className="truncate">{c.title}</span>
            </>
          )}
        </button>
      )}
      {!collapsed && !editing && !selection && (
        <div
          className={cn(
            'motion-hover-fade absolute inset-y-0 right-1.5 flex items-center',
            menuOpen ? 'opacity-100' : 'opacity-0 group-focus-within:opacity-100 group-hover:opacity-100',
          )}
        >
          <button
            type="button"
            aria-label={`更多操作「${c.title}」`}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            title="更多操作"
            onClick={(e) => {
              e.stopPropagation()
              onOpenMenu(e.currentTarget.getBoundingClientRect())
            }}
            className={rowAction}
          >
            <DotsThreeIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
          </button>
        </div>
      )}
    </li>
  )
}

function ConversationActionMenu({
  menuFor,
  showMoveToProject,
  onClose,
  onInstructions,
  onMoveProject,
  onRename,
  onArchive,
  onTrash,
  onDelete,
}: {
  menuFor: { conversation: Conversation; anchor: DOMRect } | null
  showMoveToProject: boolean
  onClose: () => void
  onInstructions: (conversation: Conversation) => void
  onMoveProject: (conversation: Conversation) => void
  onRename: (id: string) => void
  onArchive: (conversation: Conversation) => void
  onTrash: (conversation: Conversation) => void
  onDelete: (conversation: Conversation) => void
}) {
  const menuRef = useRef<HTMLDivElement>(null)
  const lastRef = useRef<{ conversation: Conversation; anchor: DOMRect } | null>(null)
  if (menuFor) lastRef.current = menuFor
  const current = menuFor ?? lastRef.current
  const open = menuFor !== null
  const currentStreaming = useStore((s) => (current ? isStreaming(s, current.conversation.id) : false))

  useEffect(() => {
    if (!open) return
    const first = menuRef.current?.querySelector<HTMLButtonElement>('button')
    first?.focus()
    const onPointerDown = (e: PointerEvent) => {
      if (!menuRef.current?.contains(e.target as Node)) onClose()
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onClose()
      }
    }
    window.addEventListener('pointerdown', onPointerDown, true)
    window.addEventListener('keydown', onKey, true)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown, true)
      window.removeEventListener('keydown', onKey, true)
    }
  }, [open, onClose])

  const left = current ? Math.min(window.innerWidth - 180, Math.max(8, current.anchor.left)) : 8
  const top = current ? Math.min(window.innerHeight - 140, current.anchor.bottom + 4) : 8

  return createPortal(
    <AnimatePresence>
      {open && current && (
        <motion.div
          key="conversation-action-menu"
          ref={menuRef}
          role="menu"
          aria-label={`「${current.conversation.title}」更多操作`}
          variants={menuPanelVariants('bottom')}
          initial="initial"
          animate="animate"
          exit="exit"
          style={{ position: 'fixed', top: `${top}px`, left: `${left}px`, minWidth: '160px' }}
          className={cn(FLOATING_MENU_PANEL, 'z-dropdown flex flex-col gap-0.5')}
        >
          <button
            type="button"
            role="menuitem"
            onClick={() => onInstructions(current.conversation)}
            className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
          >
            <ChatTextIcon className={iconSize.sm} aria-hidden="true" />
            <span>会话指令</span>
          </button>
          {showMoveToProject && (
            <button
              type="button"
              role="menuitem"
              onClick={() => onMoveProject(current.conversation)}
              className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
            >
              <SquaresFourIcon className={iconSize.sm} aria-hidden="true" />
              <span>移入项目…</span>
            </button>
          )}
          <button
            type="button"
            role="menuitem"
            onClick={() => onRename(current.conversation.id)}
            className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
          >
            <PencilSimpleIcon className={iconSize.sm} aria-hidden="true" />
            <span>重命名</span>
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={currentStreaming}
            title={currentStreaming ? '正在生成回复，请先停止后再归档' : '归档会话'}
            onClick={() => onArchive(current.conversation)}
            className={cn(
              MENU_OPTION_BASE,
              'hover:bg-tonal-hover disabled:cursor-not-allowed disabled:opacity-50',
            )}
          >
            <ArchiveIcon className={iconSize.sm} aria-hidden="true" />
            <span>归档</span>
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={currentStreaming}
            onClick={() => onTrash(current.conversation)}
            className={cn(
              MENU_OPTION_BASE,
              'hover:bg-tonal-hover disabled:cursor-not-allowed disabled:opacity-50',
            )}
          >
            <TrashIcon className={iconSize.sm} aria-hidden="true" />
            <span>移入回收站</span>
          </button>
          <div className="my-0.5 border-t border-border" />
          <button
            type="button"
            role="menuitem"
            onClick={() => onDelete(current.conversation)}
            className={cn(MENU_OPTION_BASE, 'text-danger hover:bg-danger-soft')}
          >
            <TrashIcon className={iconSize.sm} aria-hidden="true" />
            <span>删除</span>
          </button>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  )
}

function SessionInstructionDialog({
  conversation,
  onClose,
}: {
  conversation: Conversation | null
  onClose: () => void
}) {
  const lastConvRef = useRef<Conversation | null>(null)
  if (conversation) lastConvRef.current = conversation
  const activeConv = conversation ?? lastConvRef.current
  const open = conversation !== null

  const initialMode: SystemPromptMode = activeConv?.systemPromptMode ?? 'inherit'
  const initialText =
    initialMode === 'append' || initialMode === 'replace'
      ? (activeConv?.systemPromptOverride ?? '')
      : ''

  const [mode, setMode] = useState<SystemPromptMode>(initialMode)
  const [text, setText] = useState(initialText)
  const [saving, setSaving] = useState(false)
  const [discardOpen, setDiscardOpen] = useState(false)
  const [portalEl, setPortalEl] = useState<HTMLDivElement | null>(null)

  useEffect(() => {
    if (!conversation) return
    const nextMode = conversation.systemPromptMode
    setMode(nextMode)
    setText(
      nextMode === 'append' || nextMode === 'replace'
        ? (conversation.systemPromptOverride ?? '')
        : '',
    )
    setSaving(false)
    setDiscardOpen(false)
  }, [conversation])

  const dirty =
    mode !== initialMode || ((mode === 'append' || mode === 'replace') && text !== initialText)

  const requestClose = () => {
    if (dirty) {
      setDiscardOpen(true)
      return
    }
    onClose()
  }

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      if (document.querySelector('[role="alertdialog"]')) return
      if (document.querySelector('[role="listbox"]')) return
      e.preventDefault()
      e.stopPropagation()
      requestClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  })

  const save = async (e: React.FormEvent) => {
    e.preventDefault()
    if (saving || !activeConv) return
    setSaving(true)
    const value = mode === 'inherit' ? null : mode === 'empty' ? '' : text
    try {
      const updated = await configureConversation(activeConv.id, mode, value)
      if (updated) onClose()
    } finally {
      setSaving(false)
    }
  }

  return (
    <>
      <AnimatedModalShell open={open} onBackdropClick={requestClose}>
        {activeConv && (
          <motion.form
            role="dialog"
            aria-modal="true"
            aria-label="会话指令"
            variants={dialogPanelVariants}
            onSubmit={(e) => void save(e)}
            className="relative flex w-full max-w-dialog-narrow flex-col gap-4 rounded-panel border border-border bg-surface p-5 shadow-modal"
          >
            <OverlayPortalProvider container={portalEl}>
              <div>
                <h2 className="text-subtitle">会话指令</h2>
                <p className="mt-1 truncate text-xs text-muted-foreground">{activeConv.title}</p>
              </div>
              <Field label="指令模式" htmlFor="session-instruction-mode">
                <Select<SystemPromptMode>
                  id="session-instruction-mode"
                  value={mode}
                  options={[
                    { value: 'inherit', label: '跟随默认设置' },
                    { value: 'append', label: '补充到默认指令之后' },
                    { value: 'replace', label: '自定义指令' },
                    { value: 'empty', label: '不使用指令' },
                  ]}
                  onChange={setMode}
                  variant="field"
                />
              </Field>
              {(mode === 'append' || mode === 'replace') && (
                <Field label={mode === 'append' ? '本会话补充指令' : '本会话指令'} htmlFor="session-instruction-text">
                  <textarea
                    id="session-instruction-text"
                    value={text}
                    maxLength={64_000}
                    onChange={(e) => setText(e.target.value)}
                    rows={6}
                    placeholder="例如：请用要点列表输出，保持技术文档口吻。"
                    className={cn(inputClass, 'h-auto resize-y py-2')}
                  />
                </Field>
              )}
              <div className="flex justify-end gap-2">
                <button type="button" onClick={requestClose} className={buttonClass('tonal', 'sm')}>
                  取消
                </button>
                <button type="submit" disabled={saving || !dirty} className={buttonClass('primary', 'sm')}>
                  {saving ? '保存中…' : '保存'}
                </button>
              </div>
              <div ref={setPortalEl} />
            </OverlayPortalProvider>
          </motion.form>
        )}
      </AnimatedModalShell>
      <ConfirmDialog
        open={discardOpen}
        title="放弃未保存更改？"
        description="会话指令有尚未保存的修改，关闭后这些更改将丢失。"
        cancelLabel="继续编辑"
        confirmLabel="放弃并关闭"
        confirmVariant="danger"
        onCancel={() => setDiscardOpen(false)}
        onConfirm={() => {
          setDiscardOpen(false)
          onClose()
        }}
      />
    </>
  )
}

function MoveConversationProjectDialog({
  conversation,
  projects,
  onClose,
  onMove,
}: {
  conversation: Conversation | null
  projects: ProjectSummary[]
  onClose: () => void
  onMove: (conversationId: string, projectId: string | null) => Promise<void>
}) {
  const lastConvRef = useRef<Conversation | null>(null)
  if (conversation) lastConvRef.current = conversation
  const activeConv = conversation ?? lastConvRef.current
  const open = conversation !== null

  const [selected, setSelected] = useState<string>(activeConv?.projectId ?? '__none__')
  const [saving, setSaving] = useState(false)
  const [portalEl, setPortalEl] = useState<HTMLDivElement | null>(null)

  useEffect(() => {
    if (!conversation) return
    setSelected(conversation.projectId ?? '__none__')
    setSaving(false)
  }, [conversation])

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      if (document.querySelector('[role="listbox"]')) return
      e.preventDefault()
      e.stopPropagation()
      onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, onClose])

  return (
    <AnimatedModalShell open={open} onBackdropClick={onClose}>
      {activeConv && (
        <motion.form
          role="dialog"
          aria-modal="true"
          aria-label="移入项目"
          variants={dialogPanelVariants}
          onSubmit={(e) => {
            e.preventDefault()
            if (saving) return
            setSaving(true)
            void onMove(activeConv.id, selected === '__none__' ? null : selected).finally(() => setSaving(false))
          }}
          className="relative flex w-full max-w-dialog-narrow flex-col gap-4 rounded-panel border border-border bg-surface p-5 shadow-modal"
        >
          <OverlayPortalProvider container={portalEl}>
            <div>
              <h2 className="text-subtitle">移入项目</h2>
              <p className="mt-1 truncate text-xs text-muted-foreground">{activeConv.title}</p>
            </div>
            <Field label="目标项目" htmlFor="move-conv-project-select">
              <Select<string>
                id="move-conv-project-select"
                value={selected}
                onChange={setSelected}
                variant="field"
                options={[
                  { value: '__none__', label: '不归属项目' },
                  ...projects.map((p) => ({
                    value: p.project.id,
                    label: p.project.name,
                    description: p.project.archived ? '已归档' : undefined,
                  })),
                ]}
              />
            </Field>
            <div className="flex justify-end gap-2">
              <button type="button" onClick={onClose} className={buttonClass('tonal', 'sm')}>
                取消
              </button>
              <button type="submit" disabled={saving} className={buttonClass('primary', 'sm')}>
                {saving ? '保存中…' : '确定'}
              </button>
            </div>
            <div ref={setPortalEl} />
          </OverlayPortalProvider>
        </motion.form>
      )}
    </AnimatedModalShell>
  )
}

function RenameInput({ initial, onDone }: { initial: string; onDone: (title: string | null) => void }) {
  const [value, setValue] = useState(initial)
  const ref = useRef<HTMLInputElement>(null)
  const doneRef = useRef(false)

  useEffect(() => {
    ref.current?.focus()
    ref.current?.select()
  }, [])

  const finish = (title: string | null) => {
    if (doneRef.current) return
    doneRef.current = true
    onDone(title)
  }

  return (
    <input
      ref={ref}
      value={value}
      aria-label="会话名称"
      maxLength={100}
      onChange={(e) => setValue(e.target.value)}
      onBlur={() => finish(value)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && !e.nativeEvent.isComposing) finish(value)
        if (e.key === 'Escape') finish(null)
      }}
      className="h-(--control-md) w-full rounded-control border border-border-focus bg-surface px-2.5 text-sm text-foreground outline-none"
    />
  )
}
