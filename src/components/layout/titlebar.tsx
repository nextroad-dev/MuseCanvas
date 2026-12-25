import { useSessionMemory } from '@/features/chat/smart-memory'
import { DetectiveIcon } from '@/components/icons/muse'
import { useCallback, useEffect, useRef, useState } from 'react'
import {
  ArchiveIcon,
  CopySimpleIcon,
  DotsThreeIcon,
  MinusIcon,
  SidebarSimpleIcon,
  SquareIcon,
  SquaresFourIcon,
  XIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { AnimatedPopoverMenu } from '@/components/ui/motion-primitives'
import { FLOATING_MENU_PANEL, MENU_OPTION_BASE } from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { isTauriDesktop } from '@/lib/desktop'

const captionButton =
  'inline-flex h-full w-10 items-center justify-center text-muted-foreground transition-colors'

/** MuseCanvas artistic ribbon M brand mark (shared with app icon & favicon). */
export function BrandMark({ className }: { className?: string }) {
  return (
    <img
      src="/favicon.png"
      alt=""
      aria-hidden="true"
      draggable={false}
      className={cn(iconSize.md, 'shrink-0 object-contain pointer-events-none select-none', className)}
    />
  )
}

/**
 * Native-proportioned Tauri window caption buttons (minimize / maximize / close).
 * Reserved exclusively for the far right of the global window titlebar.
 */
export function WindowCaptionControls({ className }: { className?: string }) {
  const [maximized, setMaximized] = useState(false)
  const inTauri = isTauriDesktop()

  useEffect(() => {
    if (!inTauri) return
    const win = getCurrentWindow()
    let active = true
    let unlisten: (() => void) | undefined
    let resizeRaf: number | null = null

    const syncMaximized = () => {
      void win.isMaximized().then((m) => {
        if (active) setMaximized((prev) => (prev === m ? prev : m))
      })
    }

    syncMaximized()

    void win
      .onResized(() => {
        if (resizeRaf !== null) return
        resizeRaf = requestAnimationFrame(() => {
          resizeRaf = null
          if (active) syncMaximized()
        })
      })
      .then((fn) => {
        if (active) unlisten = fn
        else fn()
      })

    return () => {
      active = false
      if (resizeRaf !== null) {
        cancelAnimationFrame(resizeRaf)
        resizeRaf = null
      }
      unlisten?.()
    }
  }, [inTauri])

  if (!inTauri) return null

  return (
    <div className={cn('flex h-full shrink-0 items-center', className)}>
      <button
        type="button"
        onClick={() => void getCurrentWindow().minimize()}
        aria-label="最小化"
        title="最小化"
        className={cn(captionButton, 'hover:bg-workspace-hover hover:text-foreground')}
      >
        <MinusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
      </button>
      <button
        type="button"
        onClick={() => void getCurrentWindow().toggleMaximize()}
        aria-label={maximized ? '还原窗口' : '最大化'}
        title={maximized ? '还原窗口' : '最大化'}
        className={cn(captionButton, 'hover:bg-workspace-hover hover:text-foreground')}
      >
        {maximized ? (
          <CopySimpleIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
        ) : (
          <SquareIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
        )}
      </button>
      <button
        type="button"
        onClick={() => void getCurrentWindow().close()}
        aria-label="关闭窗口"
        title="关闭窗口"
        className={cn(captionButton, 'hover:bg-danger hover:text-on-danger')}
      >
        <XIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
      </button>
    </div>
  )
}

export interface TitlebarProps {
  collapsed: boolean
  onToggleCollapse: () => void
  title: string
  showConversationMenu?: boolean
  artifactCount?: number
  panelOpen?: boolean
  hasUnreadArtifactUpdate?: boolean
  backgroundStreamingCount?: number
  onOpenWorkspace?: () => void
  conversationArchived?: boolean
  conversationStreaming?: boolean
  onToggleArchive?: () => void
  detachedMode?: boolean
  focusMode?: boolean
  ephemeralMode?: boolean
  onToggleEphemeral?: () => void
  onToggleFocus?: () => void
  onDetachConversation?: () => void
  onSummonMain?: () => void
}

/**
 * Clean 40px global window titlebar shell:
 * - Left: BrandMark + MuseCanvas + Sidebar collapse toggle
 * - Center: Current conversation/view title + lightweight conversation menu
 * - Far right: Native window controls (- □ ×) ONLY
 */
export function Titlebar({
  collapsed,
  onToggleCollapse,
  title,
  showConversationMenu = false,
  artifactCount = 0,
  panelOpen = false,
  hasUnreadArtifactUpdate = false,
  backgroundStreamingCount = 0,
  onOpenWorkspace,
  conversationArchived = false,
  conversationStreaming = false,
  onToggleArchive,
  detachedMode = false,
  focusMode = false,
  ephemeralMode = false,
  onToggleEphemeral,
  onToggleFocus,
  onDetachConversation,
  onSummonMain,
}: TitlebarProps) {
  const privacy = useSessionMemory()
  const [menuOpen, setMenuOpen] = useState(false)
  const wrapRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)

  const closeMenu = useCallback((returnFocus = false) => {
    setMenuOpen(false)
    if (returnFocus) triggerRef.current?.focus()
  }, [])

  useEffect(() => {
    if (!menuOpen) return
    const onPointerDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) closeMenu(false)
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        closeMenu(true)
      }
    }
    document.addEventListener('mousedown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      document.removeEventListener('mousedown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [menuOpen, closeMenu])

  return (
    <header
      data-tauri-drag-region
      className="flex h-(--layout-titlebar) shrink-0 items-center justify-between gap-2 bg-workspace-bg pl-3 select-none"
    >
      {/* Left: brand + sidebar toggle */}
      <div data-tauri-drag-region className="flex h-full shrink-0 items-center gap-2 pt-(--workspace-top-gap)">
        <div data-tauri-drag-region className="flex items-center gap-1.5">
          <BrandMark />
          <span className="pointer-events-none text-sm font-medium tracking-tight text-foreground">
            MuseCanvas
          </span>
        </div>
        <button
          type="button"
          onClick={onToggleCollapse}
          aria-label={collapsed ? '展开边栏' : '折叠边栏'}
          title={collapsed ? '展开边栏 (Ctrl+B)' : '折叠边栏 (Ctrl+B)'}
          className={cn(
            'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press',
            'hover:bg-workspace-hover hover:text-foreground active:bg-workspace-active',
            controlSquare.xs,
          )}
        >
          <SidebarSimpleIcon className={iconSize.sm} aria-hidden="true" />
        </button>
      </div>

      {/* Center: current session title + lightweight menu with generous drag space */}
      <div data-tauri-drag-region className="flex h-full min-w-0 flex-1 items-center justify-center gap-2 px-4 pt-(--workspace-top-gap)">
        {title && (
          <span
            data-tauri-drag-region
            className="pointer-events-none max-w-md truncate text-xs font-medium text-foreground/85"
            title={title}
          >
            {title}
          </span>
        )}
        {showConversationMenu && conversationArchived && (
          <Badge variant="warning" className="shrink-0">
            已归档
          </Badge>
        )}
        {detachedMode && (
          <Badge variant="neutral" className="shrink-0">
            独立窗口
          </Badge>
        )}
        {focusMode && (
          <Badge variant="neutral" className="shrink-0">
            专注模式
          </Badge>
        )}
        {ephemeralMode && (
          <Badge variant="warning" className="shrink-0">
            临时会话
          </Badge>
        )}
        {privacy.hidden && (
          <span className="inline-flex shrink-0 items-center" title="无痕会话，不读取或写入长期记忆">
            <DetectiveIcon aria-label="无痕会话" className={iconSize.sm} />
          </span>
        )}
        {backgroundStreamingCount > 0 && (
          <span
            role="status"
            className="inline-flex shrink-0 items-center gap-1.5 rounded-pill bg-surface/80 px-2 py-0.5 text-xs text-muted-foreground tabular-nums"
            title={`另有 ${backgroundStreamingCount} 个会话正在后台生成`}
          >
            <span className="h-1.5 w-1.5 rounded-pill bg-accent" aria-hidden="true" />
            后台生成中{backgroundStreamingCount > 1 ? ` (${backgroundStreamingCount})` : ''}
          </span>
        )}
        {showConversationMenu && onOpenWorkspace && (
          <div ref={wrapRef} className="relative flex shrink-0 items-center">
            <button
              ref={triggerRef}
              type="button"
              aria-label="会话菜单"
              title="会话菜单"
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              onClick={() => setMenuOpen((v) => !v)}
              className={cn(
                'relative inline-flex items-center justify-center rounded-control text-muted-foreground motion-press',
                'hover:bg-workspace-hover hover:text-foreground active:bg-workspace-active',
                controlSquare.xs,
              )}
            >
              <DotsThreeIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
              {hasUnreadArtifactUpdate && !panelOpen && (
                <span
                  aria-label="作品有新更新"
                  className="absolute top-1 right-1 h-1.5 w-1.5 rounded-pill bg-accent"
                />
              )}
            </button>
            <AnimatedPopoverMenu
              open={menuOpen}
              placement="bottom"
              role="menu"
              aria-label="会话菜单"
              className={cn(FLOATING_MENU_PANEL, 'absolute top-full right-0 z-dropdown mt-(--menu-offset) flex w-56 flex-col gap-0.5 p-1.5')}
            >
              <button
                type="button"
                role="menuitemcheckbox"
                aria-checked={privacy.hidden}
                title="开启后本会话不读取也不写入长期记忆"
                onClick={() => void privacy.toggle()}
                className={cn(MENU_OPTION_BASE, 'popover-menu-item justify-between rounded-popover px-2.5 py-2')}
              >
                <span className="inline-flex min-w-0 items-center gap-2">
                  <DetectiveIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                  <span className="truncate">无痕会话</span>
                </span>
                <span
                  aria-hidden="true"
                  className={cn(
                    'mini-switch-track inline-flex shrink-0 items-center rounded-pill border transition-colors',
                    privacy.hidden
                      ? 'justify-end border-primary bg-primary'
                      : 'justify-start border-border-control/70 bg-tonal',
                  )}
                >
                  <span
                    className={cn(
                      'mini-switch-thumb block rounded-pill shadow-soft',
                      privacy.hidden ? 'bg-on-primary' : 'bg-surface',
                    )}
                  />
                </span>
              </button>
              {privacy.error && <p role="alert" className="px-2.5 py-1 text-xs text-danger">无痕设置未能保存，请重试</p>}
              {onToggleEphemeral && (
                <button
                  type="button"
                  role="menuitemcheckbox"
                  aria-checked={ephemeralMode}
                  title="开启后本会话仅内存留存，关闭后零落盘"
                  onClick={() => onToggleEphemeral()}
                  className={cn(MENU_OPTION_BASE, 'popover-menu-item justify-between rounded-popover px-2.5 py-2')}
                >
                  <span className="inline-flex min-w-0 items-center gap-2">
                    <DetectiveIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                    <span className="truncate">临时会话</span>
                  </span>
                  <span
                    aria-hidden="true"
                    className={cn(
                      'mini-switch-track inline-flex shrink-0 items-center rounded-pill border transition-colors',
                      ephemeralMode
                        ? 'justify-end border-primary bg-primary'
                        : 'justify-start border-border-control/70 bg-tonal',
                    )}
                  >
                    <span
                      className={cn(
                        'mini-switch-thumb block rounded-pill shadow-soft',
                        ephemeralMode ? 'bg-on-primary' : 'bg-surface',
                      )}
                    />
                  </span>
                </button>
              )}
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  closeMenu(false)
                  onOpenWorkspace()
                }}
                className={cn(MENU_OPTION_BASE, 'popover-menu-item justify-between rounded-popover px-2.5 py-2')}
              >
                <span className="inline-flex items-center gap-2">
                  <SquaresFourIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                  <span>作品</span>
                </span>
                {artifactCount > 0 && (
                  <span className="inline-flex min-w-5 items-center justify-center rounded-control bg-tonal px-1.5 py-0.5 text-xs font-medium text-muted-foreground tabular-nums">
                    {artifactCount}
                  </span>
                )}
              </button>
              {onToggleFocus && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    closeMenu(false)
                    onToggleFocus()
                  }}
                  className={cn(MENU_OPTION_BASE, 'popover-menu-item justify-between rounded-popover px-2.5 py-2')}
                >
                  <span>{focusMode ? '退出专注模式' : '进入专注模式'}</span>
                </button>
              )}
              {onDetachConversation && !detachedMode && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    closeMenu(false)
                    onDetachConversation()
                  }}
                  className={cn(MENU_OPTION_BASE, 'popover-menu-item justify-between rounded-popover px-2.5 py-2')}
                >
                  <span>独立窗口打开</span>
                </button>
              )}
              {detachedMode && onSummonMain && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    closeMenu(false)
                    onSummonMain()
                  }}
                  className={cn(MENU_OPTION_BASE, 'popover-menu-item justify-between rounded-popover px-2.5 py-2')}
                >
                  <span>回到主窗口</span>
                </button>
              )}
              {onToggleArchive && (
                <button
                  type="button"
                  role="menuitem"
                  disabled={!conversationArchived && conversationStreaming}
                  title={
                    !conversationArchived && conversationStreaming
                      ? '正在生成回复，请先停止后再归档'
                      : conversationArchived
                        ? '恢复到活跃会话列表'
                        : '收纳到已归档视图'
                  }
                  onClick={() => {
                    closeMenu(false)
                    onToggleArchive()
                  }}
                  className={cn(
                    MENU_OPTION_BASE,
                    'popover-menu-item justify-between rounded-popover px-2.5 py-2 disabled:cursor-not-allowed disabled:opacity-50',
                  )}
                >
                  <span className="inline-flex items-center gap-2">
                    <ArchiveIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                    <span>{conversationArchived ? '取消归档' : '归档会话'}</span>
                  </span>
                </button>
              )}
            </AnimatedPopoverMenu>
          </div>
        )}
      </div>

      {/* Far right: native window controls ONLY */}
      <WindowCaptionControls />
    </header>
  )
}
