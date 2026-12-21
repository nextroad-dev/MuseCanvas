import { useCallback, useEffect, useRef, useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import {
  ArchiveBoxIcon,
  ArrowLeftIcon,
  CpuIcon,
  PaletteIcon,
  PlugIcon,
  ShieldCheckIcon,
  SlidersHorizontalIcon,
  XIcon,
} from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { NavItem } from '@/components/ui/nav-item'
import { OverlayPortalProvider } from '@/components/ui/overlay-portal'
import { controlSquare, iconSize } from '@/components/ui/size'
import { initAppearance } from '@/lib/appearance'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import { dialogPanelVariants, settingsDrillVariants, TRANSITION_FAST } from '@/lib/motion'
import type { FetchOverview, McpServerInfo, SearchProviderInfo } from '@/lib/contract'
import {
  bumpCapabilitiesRevision,
  clearSettingsTarget,
  closeSettings,
  loadConversations,
  loadProviders,
  loadRuntimePreferences,
  loadStylePacks,
  refreshAvailableTools,
  refreshFetchOverview,
  refreshProjects,
  refreshSearchProviders,
  setFetchOverview,
  useStore,
} from '@/state/store'
import { AppearanceSettings } from './appearance-settings'
import { BackupSettings } from './backup-settings'
import { PrivacySettings } from './privacy'
import { TaskRoutingPanel } from './routing'
import { StorageSettingsPanel } from './storage'
import { CrossDeviceSyncPanel } from './sync'
import {
  McpConfigPage,
  McpCredentialsPage,
  McpDetailPage,
  McpListPage,
  McpNewPage,
  McpToolsPage,
} from './mcp-hierarchy'
import { MemorySettings } from './memory-settings'
import { ModelsOverview, ProvidersListPage } from './models-settings'
import {
  GlobalInstructionsPage,
  PersonalizationOverview,
} from './personalization-settings'
import { StylePreferencesPage } from './style-settings'
import { AddModelPage, NewProviderPanel, ProviderDetailPanel } from './providers-settings'
import { ToolsOverview } from './tools-settings'
import { ToolProviderNewPage, ToolProvidersOverviewPage } from './tool-providers-settings'
import { WebFetchDetailPage, WebFetchOverviewPage } from './web-fetch-settings'
import { WebSearchDetailPage, WebSearchOverviewPage } from './web-search-settings'

type TopSection = 'appearance' | 'personalization' | 'models' | 'tools' | 'privacy' | 'backup'

type SettingsRoute =
  | { top: 'appearance'; page: 'overview' }
  | { top: 'personalization'; page: 'overview' | 'style' | 'instructions' | 'memory' }
  | { top: 'models'; page: 'overview' | 'providers' }
  | { top: 'models'; page: 'provider-new'; forModel?: boolean }
  | { top: 'models'; page: 'add'; initialId?: string; fromDetail?: boolean }
  | { top: 'models'; page: 'provider-detail'; providerId: string }
  | { top: 'tools'; page: 'overview' | 'providers' | 'provider-new' | 'web-search' | 'web-fetch' | 'mcp' | 'mcp-new' }
  | { top: 'tools'; page: 'web-search-detail'; searchProviderId: string }
  | { top: 'tools'; page: 'web-fetch-detail'; fetchProviderId: string }
  | { top: 'tools'; page: 'mcp-detail' | 'mcp-config' | 'mcp-credentials' | 'mcp-tools'; serverId: string }
  | { top: 'privacy'; page: 'overview' }
  | { top: 'backup'; page: 'overview' }

interface ScrollSnapshot {
  scrollTop: number
  focusKey?: string
}

type PendingLeave =
  | { kind: 'close' }
  | { kind: 'back' }
  | { kind: 'route'; route: SettingsRoute }

const TOP_NAV: { id: TopSection; label: string; icon: typeof PaletteIcon }[] = [
  { id: 'appearance', label: '外观与阅读', icon: PaletteIcon },
  { id: 'personalization', label: '个性化', icon: SlidersHorizontalIcon },
  { id: 'models', label: '模型', icon: CpuIcon },
  { id: 'tools', label: '工具与连接', icon: PlugIcon },
  { id: 'privacy', label: '隐私与离线', icon: ShieldCheckIcon },
  { id: 'backup', label: '数据与备份', icon: ArchiveBoxIcon },
]

function overviewFor(top: TopSection): SettingsRoute {
  switch (top) {
    case 'appearance': return { top: 'appearance', page: 'overview' }
    case 'personalization': return { top: 'personalization', page: 'overview' }
    case 'models': return { top: 'models', page: 'overview' }
    case 'tools': return { top: 'tools', page: 'overview' }
    case 'privacy': return { top: 'privacy', page: 'overview' }
    case 'backup': return { top: 'backup', page: 'overview' }
  }
}

function parentRoute(route: SettingsRoute): SettingsRoute | null {
  switch (route.top) {
    case 'appearance':
    case 'privacy':
    case 'backup':
      return null
    case 'personalization':
      return route.page === 'overview' ? null : { top: 'personalization', page: 'overview' }
    case 'models':
      if (route.page === 'overview') return null
      if (route.page === 'provider-new' && route.forModel) return { top: 'models', page: 'add' }
      if (route.page === 'add' && route.fromDetail && route.initialId) {
        return { top: 'models', page: 'provider-detail', providerId: route.initialId }
      }
      if (route.page === 'providers' || route.page === 'add') {
        return { top: 'models', page: 'overview' }
      }
      return { top: 'models', page: 'providers' }
    case 'tools':
      if (route.page === 'overview') return null
      if (route.page === 'providers' || route.page === 'web-search' || route.page === 'web-fetch' || route.page === 'mcp') {
        return { top: 'tools', page: 'overview' }
      }
      if (
        route.page === 'provider-new' ||
        route.page === 'web-search-detail' ||
        route.page === 'web-fetch-detail'
      ) {
        return { top: 'tools', page: 'providers' }
      }
      if (route.page === 'mcp-new' || route.page === 'mcp-detail') {
        return { top: 'tools', page: 'mcp' }
      }
      if ('serverId' in route) {
        return { top: 'tools', page: 'mcp-detail', serverId: route.serverId }
      }
      return { top: 'tools', page: 'overview' }
  }
}

function routeKey(route: SettingsRoute): string {
  if ('providerId' in route) return `${route.top}:${route.page}:${route.providerId}`
  if ('searchProviderId' in route) return `${route.top}:${route.page}:${route.searchProviderId}`
  if ('fetchProviderId' in route) return `${route.top}:${route.page}:${route.fetchProviderId}`
  if ('serverId' in route) return `${route.top}:${route.page}:${route.serverId}`
  return `${route.top}:${route.page}`
}

function sameRoute(a: SettingsRoute, b: SettingsRoute): boolean {
  return routeKey(a) === routeKey(b)
}

function parseSettingsTarget(target: string): SettingsRoute | null {
  if (target === 'appearance') return { top: 'appearance', page: 'overview' }
  if (target === 'memory') return { top: 'personalization', page: 'memory' }
  if (target === 'personalization:style') return { top: 'personalization', page: 'style' }
  if (target === 'personalization') return { top: 'personalization', page: 'overview' }
  if (target === 'models:add') return { top: 'models', page: 'add' }
  if (target === 'models') return { top: 'models', page: 'overview' }
  if (target === 'tools') return { top: 'tools', page: 'overview' }
  if (target === 'privacy') return { top: 'privacy', page: 'overview' }
  if (target === 'backup') return { top: 'backup', page: 'overview' }
  if (target === 'tools:providers') return { top: 'tools', page: 'providers' }
  if (target === 'tools:web-search') return { top: 'tools', page: 'web-search' }
  if (target === 'tools:web-fetch') return { top: 'tools', page: 'web-fetch' }
  if (target === 'tools:mcp') return { top: 'tools', page: 'mcp' }
  if (target === 'tools:artifacts') return { top: 'tools', page: 'overview' }
  if (target.startsWith('models:provider:')) {
    const providerId = target.slice('models:provider:'.length)
    return providerId ? { top: 'models', page: 'provider-detail', providerId } : { top: 'models', page: 'providers' }
  }
  return null
}

function getFocusableElements(root: HTMLElement): HTMLElement[] {
  const selector = [
    'button:not([disabled])',
    'a[href]',
    'input:not([disabled]):not([type="hidden"])',
    'select:not([disabled])',
    'textarea:not([disabled])',
    '[tabindex]:not([tabindex="-1"])',
  ].join(',')
  return Array.from(root.querySelectorAll<HTMLElement>(selector)).filter(
    (el) => el.offsetParent !== null || el === document.activeElement,
  )
}

export function SettingsModal() {
  const open = useStore((s) => s.settingsOpen)
  const settingsTarget = useStore((s) => s.settingsTarget)
  const providers = useStore((s) => s.providers)
  const models = useStore((s) => s.models)
  const [route, setRoute] = useState<SettingsRoute>({ top: 'appearance', page: 'overview' })
  const [navDirection, setNavDirection] = useState<-1 | 0 | 1>(0)
  const [mcpServers, setMcpServers] = useState<McpServerInfo[]>([])
  const [memoryEnabled, setMemoryEnabled] = useState<boolean | null>(null)
  const searchProviders = useStore((s) => s.searchProviders)
  const fetchOverview = useStore((s) => s.fetchOverview)
  const [dirty, setDirty] = useState(false)
  const [pendingLeave, setPendingLeave] = useState<PendingLeave | null>(null)
  const [portalContainer, setPortalContainer] = useState<HTMLDivElement | null>(null)

  const dialogRef = useRef<HTMLElement>(null)
  const scrollRef = useRef<HTMLDivElement>(null)
  const openerRef = useRef<HTMLElement | null>(null)
  const scrollSnapshots = useRef<Map<string, ScrollSnapshot>>(new Map())
  const pendingRestoreKey = useRef<string | null>(null)
  const settingsTargetRef = useRef(settingsTarget)
  settingsTargetRef.current = settingsTarget

  const handleDirtyChange = useCallback((next: boolean) => {
    setDirty(next)
  }, [])

  // Load passive metadata on open (NEVER connects MCP, tests search, or fetches remote models)
  useEffect(() => {
    if (!open) return
    let active = true
    const loadMemoryStatus = () => {
      void api.smartSettings().then(
        (prefs) => { if (active) setMemoryEnabled(prefs.enabled) },
        () => { if (active) setMemoryEnabled(null) },
      )
    }
    void api.mcpServerList().then(
      (list) => { if (active) setMcpServers(list) },
      () => { if (active) setMcpServers([]) },
    )
    loadMemoryStatus()
    window.addEventListener('smart-refresh', loadMemoryStatus)
    void loadStylePacks()
    void refreshSearchProviders()
    void refreshFetchOverview()
    void refreshAvailableTools()
    return () => {
      active = false
      window.removeEventListener('smart-refresh', loadMemoryStatus)
    }
  }, [open])

  // Capture opener focus and reset state only on open/close transitions.
  useEffect(() => {
    if (!open) {
      setPendingLeave(null)
      setDirty(false)
      scrollSnapshots.current.clear()
      pendingRestoreKey.current = null
      return
    }
    openerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null
    if (!settingsTargetRef.current) {
      setRoute((cur) => overviewFor(cur.top))
    }
    const opener = openerRef.current
    return () => {
      if (opener && opener.isConnected) opener.focus()
    }
  }, [open])

  // Honor contextual deep-link target without stealing focus or resetting to overview when cleared.
  useEffect(() => {
    if (!open || !settingsTarget) return
    const parsed = parseSettingsTarget(settingsTarget)
    setRoute(parsed ?? { top: 'appearance', page: 'overview' })
    if (settingsTarget === 'tools:artifacts') {
      pendingRestoreKey.current = null
      window.requestAnimationFrame(() => {
        dialogRef.current?.querySelector<HTMLElement>('[data-focus-key="tools:artifact-toggle"]')?.focus()
      })
    }
    clearSettingsTarget()
  }, [open, settingsTarget])

  // Move focus into the dialog once the portal finishes mounting.
  useEffect(() => {
    if (!open) return
    const raf = window.requestAnimationFrame(() => {
      const dialog = dialogRef.current
      if (!dialog) return
      if (!dialog.contains(document.activeElement)) {
        const focusables = getFocusableElements(dialog)
        focusables[0]?.focus()
      }
    })
    return () => window.cancelAnimationFrame(raf)
  }, [open])

  // Restore scroll & focus once the entering parent route actually mounts (after AnimatePresence mode="wait" exit).
  const handleRoutePanelMount = useCallback((el: HTMLDivElement | null) => {
    if (!el) return
    const key = pendingRestoreKey.current
    if (!key) return
    pendingRestoreKey.current = null
    const snap = scrollSnapshots.current.get(key)
    if (!snap) return
    window.requestAnimationFrame(() => {
      if (scrollRef.current) scrollRef.current.scrollTop = snap.scrollTop
      if (snap.focusKey) {
        const target = el.querySelector<HTMLElement>(`[data-focus-key="${snap.focusKey}"]`)
        target?.focus()
      }
    })
  }, [])

  // Safely fall back to list page if referenced entity disappears
  const effectiveRoute: SettingsRoute = (() => {
    if (route.top === 'models' && route.page === 'provider-detail') {
      if (!providers.some((p) => p.id === route.providerId)) {
        return { top: 'models', page: 'providers' }
      }
    }
    if (route.top === 'tools' && route.page === 'web-search-detail') {
      if (!searchProviders.some((s) => s.id === route.searchProviderId)) {
        return { top: 'tools', page: 'providers' }
      }
    }
    if (route.top === 'tools' && route.page === 'web-fetch-detail') {
      if (!fetchOverview?.fetchProviders.some((f) => f.id === route.fetchProviderId)) {
        return { top: 'tools', page: 'providers' }
      }
    }
    if (route.top === 'tools' && 'serverId' in route) {
      if (!mcpServers.some((s) => s.config.id === route.serverId)) {
        return { top: 'tools', page: 'mcp' }
      }
    }
    return route
  })()

  const saveParentSnapshot = (currentKey: string) => {
    const active = document.activeElement
    const focusKey = active instanceof HTMLElement ? active.dataset.focusKey : undefined
    scrollSnapshots.current.set(currentKey, {
      scrollTop: scrollRef.current?.scrollTop ?? 0,
      focusKey,
    })
  }

  const pushRoute = useCallback(
    (next: SettingsRoute) => {
      if (sameRoute(effectiveRoute, next)) return
      saveParentSnapshot(routeKey(effectiveRoute))
      setNavDirection(next.top === effectiveRoute.top ? 1 : 0)
      setDirty(false)
      setRoute(next)
      if (scrollRef.current) scrollRef.current.scrollTop = 0
    },
    [effectiveRoute],
  )

  const navigateNow = useCallback(
    (next: SettingsRoute, restore: boolean) => {
      setNavDirection(restore ? -1 : 0)
      setDirty(false)
      if (restore) pendingRestoreKey.current = routeKey(next)
      setRoute(next)
      if (!restore && scrollRef.current) scrollRef.current.scrollTop = 0
    },
    [],
  )

  const requestRoute = useCallback(
    (next: SettingsRoute) => {
      if (sameRoute(effectiveRoute, next)) return
      if (dirty) {
        setPendingLeave({ kind: 'route', route: next })
        return
      }
      pushRoute(next)
    },
    [dirty, effectiveRoute, pushRoute],
  )

  const requestBack = useCallback(() => {
    const parent = parentRoute(effectiveRoute)
    if (!parent) return
    if (dirty) {
      setPendingLeave({ kind: 'back' })
      return
    }
    navigateNow(parent, true)
  }, [dirty, effectiveRoute, navigateNow])

  const requestClose = useCallback(() => {
    if (dirty) {
      setPendingLeave({ kind: 'close' })
      return
    }
    closeSettings()
  }, [dirty])

  const confirmLeave = () => {
    const action = pendingLeave
    setPendingLeave(null)
    setDirty(false)
    if (!action) return
    if (action.kind === 'close') {
      closeSettings()
      return
    }
    if (action.kind === 'back') {
      const parent = parentRoute(effectiveRoute)
      if (parent) navigateNow(parent, true)
      return
    }
    navigateNow(action.route, false)
  }

  // Layered Escape: ConfirmDialog/Select → back one level → close Settings + Focus trap
  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (document.querySelector('[role="alertdialog"], [data-nested-modal="true"]')) return
        if (pendingLeave) return
        e.preventDefault()
        if (parentRoute(effectiveRoute)) requestBack()
        else requestClose()
        return
      }
      if (e.key === 'Tab' && dialogRef.current && !document.querySelector('[role="alertdialog"], [data-nested-modal="true"]')) {
        const focusables = getFocusableElements(dialogRef.current)
        if (focusables.length === 0) return
        const first = focusables[0]
        const last = focusables[focusables.length - 1]
        const active = document.activeElement
        if (e.shiftKey) {
          if (active === first || !dialogRef.current.contains(active)) {
            e.preventDefault()
            last?.focus()
          }
        } else if (active === last || !dialogRef.current.contains(active)) {
          e.preventDefault()
          first?.focus()
        }
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, pendingLeave, effectiveRoute, requestBack, requestClose])

  const activeProvider =
    effectiveRoute.top === 'models' && effectiveRoute.page === 'provider-detail'
      ? providers.find((p) => p.id === effectiveRoute.providerId)
      : undefined
  const activeSearchProvider =
    effectiveRoute.top === 'tools' && effectiveRoute.page === 'web-search-detail'
      ? searchProviders.find((s) => s.id === effectiveRoute.searchProviderId)
      : undefined
  const activeFetchProvider =
    effectiveRoute.top === 'tools' && effectiveRoute.page === 'web-fetch-detail'
      ? fetchOverview?.fetchProviders.find((f) => f.id === effectiveRoute.fetchProviderId)
      : undefined
  const activeServer =
    effectiveRoute.top === 'tools' && 'serverId' in effectiveRoute
      ? mcpServers.find((s) => s.config.id === effectiveRoute.serverId)
      : undefined

  // Refresh passive fetch overview when entering providers/web-fetch so model/search provider edits reflect immediately.
  useEffect(() => {
    if (!open) return
    if (effectiveRoute.top === 'tools' && (effectiveRoute.page === 'providers' || effectiveRoute.page === 'web-fetch')) {
      void refreshFetchOverview()
    }
  }, [open, effectiveRoute.top, effectiveRoute.page])

  const backTarget = parentRoute(effectiveRoute)
  const headerTitle = (() => {
    switch (effectiveRoute.top) {
      case 'appearance': return '外观与阅读'
      case 'personalization':
        if (effectiveRoute.page === 'style') return '风格偏好'
        if (effectiveRoute.page === 'instructions') return '自定义指令'
        if (effectiveRoute.page === 'memory') return '长期记忆'
        return '个性化'
      case 'models':
        if (effectiveRoute.page === 'add') return '添加模型'
        if (effectiveRoute.page === 'providers') return '模型厂商'
        if (effectiveRoute.page === 'provider-new') return '添加模型厂商'
        if (effectiveRoute.page === 'provider-detail') return activeProvider?.name ?? '厂商详情'
        return '模型'
      case 'tools':
        if (effectiveRoute.page === 'providers') return '提供商配置'
        if (effectiveRoute.page === 'provider-new') return '添加提供商'
        if (effectiveRoute.page === 'web-search') return '联网检索'
        if (effectiveRoute.page === 'web-search-detail') return activeSearchProvider?.name ?? '提供商详情'
        if (effectiveRoute.page === 'web-fetch') return '网页抓取'
        if (effectiveRoute.page === 'web-fetch-detail') return activeFetchProvider?.name ?? '提供商详情'
        if (effectiveRoute.page === 'mcp') return 'MCP 服务'
        if (effectiveRoute.page === 'mcp-new') return '添加 MCP 服务'
        if (effectiveRoute.page === 'mcp-detail') return activeServer?.config.name ?? '服务详情'
        if (effectiveRoute.page === 'mcp-config') return '连接配置'
        if (effectiveRoute.page === 'mcp-credentials') return '凭据管理'
        if (effectiveRoute.page === 'mcp-tools') return '已发现工具'
        return '工具与连接'
      case 'privacy':
        return '隐私与离线'
      case 'backup':
        return '数据与备份'
    }
  })()

  const syncSearchChange = async (_updated?: SearchProviderInfo) => {
    await Promise.all([refreshSearchProviders(), refreshFetchOverview(), loadRuntimePreferences()])
  }

  const syncFetchChange = (next?: FetchOverview) => {
    if (next) {
      setFetchOverview(next)
      return
    }
    void refreshFetchOverview()
  }

  const upsertMcpServer = (updated: McpServerInfo) => {
    setMcpServers((list) =>
      list.some((item) => item.config.id === updated.config.id)
        ? list.map((item) => (item.config.id === updated.config.id ? updated : item))
        : [...list, updated],
    )
  }

  const isCenteredEmpty =
    (effectiveRoute.top === 'tools' &&
      effectiveRoute.page === 'providers' &&
      searchProviders.length === 0 &&
      (fetchOverview?.fetchProviders.length ?? 0) === 0 &&
      (fetchOverview?.modelCandidates.length ?? 0) === 0) ||
    (effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp' && mcpServers.length === 0) ||
    (effectiveRoute.top === 'tools' &&
      effectiveRoute.page === 'mcp-credentials' &&
      Boolean(
        activeServer &&
          activeServer.config.transport === 'stdio' &&
          activeServer.config.environmentVariables.length === 0,
      )) ||
    (effectiveRoute.top === 'tools' &&
      effectiveRoute.page === 'mcp-tools' &&
      Boolean(activeServer && activeServer.tools.length === 0)) ||
    (effectiveRoute.top === 'models' &&
      (effectiveRoute.page === 'providers' || effectiveRoute.page === 'add') &&
      providers.length === 0)

  return (
    <>
      <AnimatedModalShell open={open} onBackdropClick={requestClose}>
        <motion.section
          ref={dialogRef}
          role="dialog"
          aria-modal="true"
          aria-label="设置"
          variants={dialogPanelVariants}
          className="relative flex h-[min(560px,82vh)] w-[min(820px,90vw)] overflow-hidden rounded-panel border border-border bg-canvas shadow-modal"
        >
          <OverlayPortalProvider container={portalContainer}>
            {/* Fixed 5 top-level entries */}
            <nav
              aria-label="设置导航"
              className="flex w-settings-nav shrink-0 flex-col overflow-y-auto border-r border-border bg-tonal"
            >
              <div className="flex h-(--layout-header) shrink-0 items-center border-b border-border px-5">
                <span className="text-sm font-medium text-foreground">设置</span>
              </div>
              <div className="flex flex-1 flex-col gap-1 p-3">
                {TOP_NAV.map((item) => {
                  const Icon = item.icon
                  const selected = effectiveRoute.top === item.id
                  return (
                    <NavItem
                      key={item.id}
                      label={item.label}
                      icon={<Icon className={iconSize.sm} aria-hidden="true" />}
                      selected={selected}
                      size="md"
                      onClick={() => requestRoute(overviewFor(item.id))}
                    />
                  )
                })}
              </div>
            </nav>

            {/* Right single-level content stack */}
            <div className="flex min-w-0 flex-1 flex-col bg-canvas">
              <header className="flex h-(--layout-header) shrink-0 items-center justify-between gap-2 border-b border-border/70 bg-surface/60 px-6">
                <div className="flex min-w-0 items-center gap-2">
                  <AnimatePresence initial={false}>
                    {backTarget && (
                      <motion.button
                        key="settings-back"
                        type="button"
                        initial={{ opacity: 0, scale: 0.85, x: -4 }}
                        animate={{ opacity: 1, scale: 1, x: 0 }}
                        exit={{ opacity: 0, scale: 0.85, x: -4 }}
                        transition={TRANSITION_FAST}
                        onClick={requestBack}
                        aria-label="返回上一级"
                        title="返回上一级 (Esc)"
                        className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
                      >
                        <ArrowLeftIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
                      </motion.button>
                    )}
                  </AnimatePresence>
                  <h1 className="truncate text-base font-medium text-foreground">{headerTitle}</h1>
                </div>
                <button
                  type="button"
                  onClick={requestClose}
                  aria-label="关闭设置"
                  title="关闭设置"
                  className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
                >
                  <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
                </button>
              </header>

              <div ref={scrollRef} className="flex min-h-0 flex-1 flex-col overflow-x-hidden overflow-y-auto px-6 py-6">
                <AnimatePresence mode="wait" initial={false} custom={navDirection}>
                  <motion.div
                    key={routeKey(effectiveRoute)}
                    ref={handleRoutePanelMount}
                    custom={navDirection}
                    variants={settingsDrillVariants}
                    initial="initial"
                    animate="animate"
                    exit="exit"
                    className={cn('flex grow shrink-0 flex-col gap-6', isCenteredEmpty ? 'pb-0' : 'pb-8')}
                  >
                {effectiveRoute.top === 'appearance' && <AppearanceSettings />}

                {effectiveRoute.top === 'personalization' && effectiveRoute.page === 'overview' && (
                  <PersonalizationOverview
                    memoryEnabled={memoryEnabled}
                    onOpenStyle={() => pushRoute({ top: 'personalization', page: 'style' })}
                    onOpenInstructions={() => pushRoute({ top: 'personalization', page: 'instructions' })}
                    onOpenMemory={() => pushRoute({ top: 'personalization', page: 'memory' })}
                  />
                )}
                {effectiveRoute.top === 'personalization' && effectiveRoute.page === 'style' && (
                  <StylePreferencesPage />
                )}
                {effectiveRoute.top === 'personalization' && effectiveRoute.page === 'memory' && (
                  <MemorySettings api={api} onChanged={() => window.dispatchEvent(new Event('smart-refresh'))} />
                )}
                {effectiveRoute.top === 'personalization' && effectiveRoute.page === 'instructions' && (
                  <GlobalInstructionsPage onDirtyChange={handleDirtyChange} />
                )}

                {effectiveRoute.top === 'models' && effectiveRoute.page === 'overview' && (
                  <>
                    <ModelsOverview
                      onAddModel={() => pushRoute({ top: 'models', page: 'add' })}
                      onOpenProviders={() => pushRoute({ top: 'models', page: 'providers' })}
                    />
                    <TaskRoutingPanel models={Object.values(models).flat()} />
                  </>
                )}
                {effectiveRoute.top === 'models' && effectiveRoute.page === 'providers' && (
                  <ProvidersListPage
                    onAddProvider={() => pushRoute({ top: 'models', page: 'provider-new' })}
                    onSelectProvider={(providerId) =>
                      pushRoute({ top: 'models', page: 'provider-detail', providerId })
                    }
                  />
                )}
                {effectiveRoute.top === 'models' && effectiveRoute.page === 'add' && (
                  <AddModelPage
                    initialId={effectiveRoute.initialId}
                    onNew={() => pushRoute({ top: 'models', page: 'provider-new', forModel: true })}
                  />
                )}
                {effectiveRoute.top === 'models' && effectiveRoute.page === 'provider-new' && (
                  <NewProviderPanel
                    onSaved={(p) => navigateNow(effectiveRoute.forModel
                      ? { top: 'models', page: 'add', initialId: p.id }
                      : { top: 'models', page: 'provider-detail', providerId: p.id }, false)}
                    onSelectExisting={(providerId) => navigateNow(effectiveRoute.forModel
                      ? { top: 'models', page: 'add', initialId: providerId }
                      : { top: 'models', page: 'provider-detail', providerId }, false)}
                  />
                )}
                {effectiveRoute.top === 'models' && effectiveRoute.page === 'provider-detail' && activeProvider && (
                  <ProviderDetailPanel
                    provider={activeProvider}
                    onAdd={() => requestRoute({ top: 'models', page: 'add', initialId: activeProvider.id, fromDetail: true })}
                  />
                )}

                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'overview' && (
                  <ToolsOverview
                    mcpServers={mcpServers}
                    searchProviders={searchProviders}
                    fetchOverview={fetchOverview}
                    onOpenToolProviders={() => pushRoute({ top: 'tools', page: 'providers' })}
                    onOpenWebSearch={() => pushRoute({ top: 'tools', page: 'web-search' })}
                    onOpenWebFetch={() => pushRoute({ top: 'tools', page: 'web-fetch' })}
                    onOpenMcp={() => pushRoute({ top: 'tools', page: 'mcp' })}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'providers' && (
                  <ToolProvidersOverviewPage
                    searchProviders={searchProviders}
                    fetchOverview={fetchOverview}
                    onOverviewChange={syncFetchChange}
                    onOpenModelProviders={() => pushRoute({ top: 'models', page: 'providers' })}
                    onAddProvider={() => pushRoute({ top: 'tools', page: 'provider-new' })}
                    onSelectSearchProvider={(searchProviderId) =>
                      pushRoute({ top: 'tools', page: 'web-search-detail', searchProviderId })
                    }
                    onSelectFetchProvider={(fetchProviderId) =>
                      pushRoute({ top: 'tools', page: 'web-fetch-detail', fetchProviderId })
                    }
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'provider-new' && (
                  <ToolProviderNewPage
                    hasExistingSearch={searchProviders.length > 0}
                    fetchOverview={fetchOverview}
                    onDirtyChange={handleDirtyChange}
                    onSavedSearch={(created) => {
                      void syncSearchChange(created).then(() => {
                        navigateNow({ top: 'tools', page: 'web-search-detail', searchProviderId: created.id }, false)
                      })
                    }}
                    onSavedFetch={(created) => {
                      void refreshFetchOverview().then(() => {
                        navigateNow({ top: 'tools', page: 'web-fetch-detail', fetchProviderId: created.id }, false)
                      })
                    }}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'web-fetch' && (
                  <WebFetchOverviewPage
                    overview={fetchOverview}
                    onOverviewChange={syncFetchChange}
                    onOpenProviders={() => pushRoute({ top: 'tools', page: 'providers' })}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'web-fetch-detail' && activeFetchProvider && (
                  <WebFetchDetailPage
                    provider={activeFetchProvider}
                    onDirtyChange={handleDirtyChange}
                    onUpdated={() => void refreshFetchOverview()}
                    onDeleted={() => {
                      void refreshFetchOverview()
                      navigateNow({ top: 'tools', page: 'providers' }, true)
                    }}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'web-search' && (
                  <WebSearchOverviewPage
                    providers={searchProviders}
                    onOpenProviders={() => pushRoute({ top: 'tools', page: 'providers' })}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'web-search-detail' && activeSearchProvider && (
                  <WebSearchDetailPage
                    provider={activeSearchProvider}
                    fetchOverview={fetchOverview}
                    onOverviewChange={syncFetchChange}
                    onDirtyChange={handleDirtyChange}
                    onUpdated={(updated) => void syncSearchChange(updated)}
                    onDeleted={() => {
                      void syncSearchChange()
                      navigateNow({ top: 'tools', page: 'providers' }, true)
                    }}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp' && (
                  <McpListPage
                    servers={mcpServers}
                    onAdd={() => pushRoute({ top: 'tools', page: 'mcp-new' })}
                    onSelect={(serverId) => pushRoute({ top: 'tools', page: 'mcp-detail', serverId })}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp-new' && (
                  <McpNewPage
                    onDirtyChange={handleDirtyChange}
                    onSaved={(saved) => {
                      upsertMcpServer(saved)
                      navigateNow({ top: 'tools', page: 'mcp-detail', serverId: saved.config.id }, false)
                    }}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp-detail' && activeServer && (
                  <McpDetailPage
                    server={activeServer}
                    onOpenConfig={() => pushRoute({ top: 'tools', page: 'mcp-config', serverId: activeServer.config.id })}
                    onOpenCredentials={() =>
                      pushRoute({ top: 'tools', page: 'mcp-credentials', serverId: activeServer.config.id })
                    }
                    onOpenTools={() => pushRoute({ top: 'tools', page: 'mcp-tools', serverId: activeServer.config.id })}
                    onUpdated={upsertMcpServer}
                    onDeleted={(removedId) => {
                      setMcpServers((list) => list.filter((s) => s.config.id !== removedId))
                      navigateNow({ top: 'tools', page: 'mcp' }, true)
                    }}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp-config' && activeServer && (
                  <McpConfigPage
                    server={activeServer}
                    onDirtyChange={handleDirtyChange}
                    onSaved={(saved) => {
                      upsertMcpServer(saved)
                      navigateNow({ top: 'tools', page: 'mcp-detail', serverId: saved.config.id }, true)
                    }}
                  />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp-credentials' && activeServer && (
                  <McpCredentialsPage server={activeServer} onUpdated={upsertMcpServer} />
                )}
                {effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp-tools' && activeServer && (
                  <McpToolsPage server={activeServer} onUpdated={upsertMcpServer} />
                )}

                {effectiveRoute.top === 'privacy' && <PrivacySettings />}

                {effectiveRoute.top === 'backup' && (
                  <>
                    <BackupSettings
                      api={api}
                      onRestored={() => {
                        void Promise.all([
                          initAppearance(),
                          loadConversations(),
                          refreshProjects(),
                          loadRuntimePreferences(),
                          loadStylePacks(),
                          loadProviders(),
                          refreshSearchProviders(),
                          refreshFetchOverview(),
                          refreshAvailableTools(),
                          api.mcpServerList().then(setMcpServers, () => setMcpServers([])),
                        ])
                        window.dispatchEvent(new Event('smart-refresh'))
                        bumpCapabilitiesRevision()
                      }}
                    />
                    <StorageSettingsPanel />
                    <CrossDeviceSyncPanel />
                  </>
                )}
                  </motion.div>
                </AnimatePresence>
              </div>
            </div>

            <div ref={setPortalContainer} />
          </OverlayPortalProvider>
        </motion.section>
      </AnimatedModalShell>

      <ConfirmDialog
        open={pendingLeave !== null}
        title="放弃未保存更改？"
        description="当前页面有尚未保存的修改，离开后这些更改将丢失。"
        cancelLabel="继续编辑"
        confirmLabel="放弃并离开"
        confirmVariant="danger"
        onCancel={() => setPendingLeave(null)}
        onConfirm={confirmLeave}
      />
    </>
  )
}
