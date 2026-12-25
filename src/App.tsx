import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { AnimatePresence, MotionConfig, motion } from 'motion/react'
import { Titlebar } from '@/components/layout/titlebar'
import { ErrorBoundary } from '@/components/ui/error-boundary'
import { ResizeHandle } from '@/components/ui/resize-handle'
import { DraftPreview } from '@/features/artifact/draft-preview'
import { ArtifactPanel, type PreviewRecoveryBinding } from '@/features/artifact/artifact-panel'
import {
  createBrowserPreviewClock,
  createPreviewRecoveryController,
  type PreviewRecoveryController,
  type PreviewRecoverySnapshot,
  type PreviewTargetIdentity,
} from '@/features/artifact/preview-recovery'
import { sanitizeArtifact } from '@/features/artifact/sanitize'
import { ArchivedView } from '@/features/archive/archived-view'
import { ChatPane } from '@/features/chat/chat-pane'
import { CommandPalette, formatKeyEventChord, type CommandPaletteAction } from '@/features/commands/command-palette'
import { LibraryView } from '@/features/library/library-view'
import { SearchView } from '@/features/library/search-view'
import { ProjectsView } from '@/features/projects/projects-view'
import { SettingsModal } from '@/features/settings/settings-modal'
import { Sidebar, type SidebarView } from '@/features/sidebar/sidebar'
import { SourcePanel } from '@/features/sources/source-panel'
import { initAppearance } from '@/lib/appearance'
import { requestEditorLeave } from '@/lib/editor-leave-guard'
import { installDesktopGuards, isTauriDesktop, normalizeShortcutChord } from '@/lib/desktop'
import { api } from '@/lib/backend'
import { escapeLayerTransition } from '@/lib/escape-layers'
import { SPRING_PANEL, TRANSITION_EXIT, viewFadeVariants } from '@/lib/motion'
import type {
  ActiveArtifactContext,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactEditTargetRef,
  ArtifactExportInput,
  ArtifactSummary,
  ArtifactVersion,
  ShortcutBinding,
  SourceBindingView,
} from '@/lib/contract'
import {
  archiveConversation,
  deleteConversation,
  isStreaming,
  jumpToMessage,
  loadConversations,
  loadProviders,
  loadRuntimePreferences,
  moveConversationToProject,
  newConversation,
  refreshProjects,
  selectConversation,
  setPendingArtifactTarget,
  toggleSettings,
  toAppError,
  unarchiveConversation,
  useStore,
} from '@/state/store'

const SPLIT_STORAGE_KEY = 'muse-split'
const ARTIFACT_UI_KEY = 'muse-artifact-ui'
const SIDEBAR_UI_KEY = 'muse-sidebar-ui'
const WINDOW_SYNC_KEY = 'muse-window-artifact-sync'
const DEFAULT_RATIO = 0.5
const MIN_CHAT_PX = 360
const MIN_PANEL_PX = 320
const DEFAULT_COMMAND_CHORDS: Record<string, string> = {
  'command.palette': 'Mod+K',
  'chat.new': 'Mod+N',
  'sidebar.toggle': 'Mod+B',
  'view.focus': 'Mod+Shift+F',
  'view.fullscreen': 'F11',
  'window.detachConversation': 'Mod+Shift+D',
  'window.reclaimBounds': 'Mod+Shift+R',
  'window.summonMain': 'Ctrl+Alt+M',
  'settings.open': 'Mod+,',
}

function readDetachedConversationId(): string | null {
  try {
    const params = new URLSearchParams(window.location.search)
    const id = params.get('detachedConversationId')?.trim()
    return id ? id : null
  } catch {
    return null
  }
}

interface ArtifactUiState {
  panelOpen: Record<string, boolean>
  activeArtifact: Record<string, string>
}

interface SidebarUiState {
  collapsed: boolean
  view: SidebarView
  selectedProjectId: string | null
}

function isSidebarView(value: unknown): value is SidebarView {
  return value === 'chat' || value === 'search' || value === 'library' || value === 'projects' || value === 'archived'
}

function loadSidebarUi(): SidebarUiState {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(SIDEBAR_UI_KEY) ?? '{}')
    if (typeof value === 'object' && value !== null) {
      const collapsed = 'collapsed' in value && typeof value.collapsed === 'boolean' ? value.collapsed : false
      const view = 'view' in value && isSidebarView(value.view) ? value.view : 'chat'
      const selectedProjectId =
        'selectedProjectId' in value && typeof value.selectedProjectId === 'string' ? value.selectedProjectId : null
      return { collapsed, view, selectedProjectId }
    }
  } catch {
    // Fall back to the default sidebar state.
  }
  return { collapsed: false, view: 'chat', selectedProjectId: null }
}

function loadSplits(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem(SPLIT_STORAGE_KEY) ?? '{}')
  } catch {
    return {}
  }
}

function isBooleanRecord(value: unknown): value is Record<string, boolean> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    && Object.values(value).every((entry) => typeof entry === 'boolean')
}

function isStringRecord(value: unknown): value is Record<string, string> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    && Object.values(value).every((entry) => typeof entry === 'string')
}

function loadArtifactUi(): ArtifactUiState {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(ARTIFACT_UI_KEY) ?? '{}')
    if (typeof value === 'object' && value !== null && 'panelOpen' in value && 'activeArtifact' in value) {
      if (isBooleanRecord(value.panelOpen) && isStringRecord(value.activeArtifact)) {
        return { panelOpen: value.panelOpen, activeArtifact: value.activeArtifact }
      }
    }
  } catch {
    // Use default per-conversation UI state.
  }
  return { panelOpen: {}, activeArtifact: {} }
}

export function App() {
  const activeId = useStore((s) => s.activeId)
  const conversations = useStore((s) => s.conversations)
  const projects = useStore((s) => s.projects)
  const draft=useStore(s=>s.artifactDrafts[activeId ?? ''])
  const lastArtifactEvent = useStore((s) => s.lastArtifactEvent)
  const lastTimelineReset = useStore((s) => s.lastTimelineReset)
  const [initialSidebarUi] = useState<SidebarUiState>(loadSidebarUi)
  const [sidebarView, setSidebarViewNow] = useState<SidebarView>(initialSidebarUi.view)
  const setSidebarView = useCallback((view: SidebarView) => {
    void requestEditorLeave(() => setSidebarViewNow(view))
  }, [])
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(initialSidebarUi.selectedProjectId)
  const [collapsed, setCollapsed] = useState(initialSidebarUi.collapsed)
  const [expanded, setExpanded] = useState(false)
  const [detachedConversationId] = useState<string | null>(readDetachedConversationId)
  const isDetachedWindow = detachedConversationId !== null
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false)
  const [focusMode, setFocusMode] = useState(false)
  const [ephemeralActive, setEphemeralActive] = useState(false)
  const [ephemeralToggleSeq, setEphemeralToggleSeq] = useState(0)
  const [viewMode, setViewMode] = useState<'normal' | 'focus' | 'fullscreen'>('normal')
  const [windowConflict, setWindowConflict] = useState<{
    conversationId: string
    artifactId: string
    message: string
  } | null>(null)

  const syncNativeFullscreen = useCallback((wantFullscreen: boolean) => {
    if (isTauriDesktop()) {
      void getCurrentWindow().setFullscreen(wantFullscreen).catch(() => {})
      return
    }
    if (wantFullscreen) {
      void document.documentElement.requestFullscreen?.().catch(() => {})
    } else if (document.fullscreenElement) {
      void document.exitFullscreen?.().catch(() => {})
    }
  }, [])

  useEffect(() => {
    syncNativeFullscreen(viewMode === 'fullscreen')
  }, [viewMode, syncNativeFullscreen])

  const reclaimCurrentWindowBounds = useCallback(() => {
    const winId = isDetachedWindow && detachedConversationId ? `detached-${detachedConversationId}` : 'main'
    const bounds = {
      x: Math.round(window.screenX || 0),
      y: Math.round(window.screenY || 0),
      width: Math.round(window.outerWidth || 1280),
      height: Math.round(window.outerHeight || 820),
    }
    void api.windowReclaimBounds(winId, bounds).catch(() => {})
  }, [detachedConversationId, isDetachedWindow])

  // Auto-reclaim off-screen window coordinates (e.g. after monitor hot-unplug)
  useEffect(() => {
    const checkOffscreen = () => {
      const availW = window.screen?.availWidth || 1920
      const availH = window.screen?.availHeight || 1080
      const sx = window.screenX ?? 0
      const sy = window.screenY ?? 0
      const ow = window.outerWidth || 1280
      const oh = window.outerHeight || 820
      if (sx + ow < 120 || sx > availW - 120 || sy + oh < 80 || sy > availH - 80) {
        reclaimCurrentWindowBounds()
      }
    }
    checkOffscreen()
    window.addEventListener('resize', checkOffscreen)
    return () => window.removeEventListener('resize', checkOffscreen)
  }, [reclaimCurrentWindowBounds])

  // Detect concurrent edits from another window (detached <-> main) via localStorage sync event
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key !== WINDOW_SYNC_KEY || !e.newValue) return
      try {
        const payload = JSON.parse(e.newValue) as {
          conversationId?: string
          artifactId?: string
          versionId?: string
        }
        if (
          payload.conversationId &&
          payload.conversationId === activeIdRef.current &&
          payload.artifactId &&
          currentArtifactRef.current?.id === payload.artifactId &&
          payload.versionId &&
          currentArtifactRef.current?.versionId !== payload.versionId
        ) {
          setWindowConflict({
            conversationId: payload.conversationId,
            artifactId: payload.artifactId,
            message: '检测到另一窗口已更新当前作品，为避免覆盖请先重新加载最新版本。',
          })
        }
      } catch {
        // ignore malformed cross-window sync payload
      }
    }
    window.addEventListener('storage', onStorage)
    return () => window.removeEventListener('storage', onStorage)
  }, [])

  const [shortcutBindings, setShortcutBindings] = useState<ShortcutBinding[]>([])
  const shortcutBindingsRef = useRef<ShortcutBinding[]>([])
  const commandHandlersRef = useRef<Record<string, () => void>>({})
  shortcutBindingsRef.current = shortcutBindings

  useEffect(() => {
    void api.shortcutBindingsGet().then(setShortcutBindings).catch(() => {})
    const onUpdated = (ev: Event) => {
      const detail = (ev as CustomEvent<ShortcutBinding[]>).detail
      if (Array.isArray(detail)) setShortcutBindings(detail)
    }
    window.addEventListener('muse:shortcuts-updated', onUpdated)
    return () => window.removeEventListener('muse:shortcuts-updated', onUpdated)
  }, [])

  useEffect(() => {
    const effectiveChord = (commandId: string) => {
      const saved = shortcutBindings.find((b) => b.commandId === commandId)
      return normalizeShortcutChord(saved?.chord ?? DEFAULT_COMMAND_CHORDS[commandId] ?? '')
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return
      const chord = formatKeyEventChord(e)
      const normalizedChord = chord ? normalizeShortcutChord(chord) : null
      if (normalizedChord && normalizedChord === (effectiveChord('command.palette') || 'mod+k')) {
        e.preventDefault()
        setCommandPaletteOpen((v) => !v)
        return
      }
      if (normalizedChord) {
        const matched = Object.keys(DEFAULT_COMMAND_CHORDS).find(
          (id) => id !== 'command.palette' && effectiveChord(id) === normalizedChord,
        )
        if (matched) {
          // chat.new / sidebar.toggle / settings.open are dispatched by installDesktopGuards
          // with the same persisted binding table to avoid duplicate invocation.
          if (matched === 'chat.new' || matched === 'sidebar.toggle' || matched === 'settings.open') {
            return
          }
          e.preventDefault()
          commandHandlersRef.current[matched]?.()
          return
        }
      }
      if (e.key === 'Escape' && !commandPaletteOpen) {
        // A12: Esc exits exactly one layer. An expanded artifact panel owns its
        // own Esc handler (and calls preventDefault); skip App modes while expanded.
        const transition = escapeLayerTransition({
          defaultPrevented: e.defaultPrevented,
          dialogOpen: Boolean(document.querySelector('[role="dialog"], [role="alertdialog"]')),
          artifactPanelExpanded: expanded && sidebarView === 'chat',
          viewMode,
          focusMode,
        })
        if (transition.handledByApp) {
          e.preventDefault()
          setViewMode(transition.nextViewMode)
          setFocusMode(transition.nextFocusMode)
        }
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [commandPaletteOpen, expanded, focusMode, shortcutBindings, sidebarView, viewMode])
  const [isResizing, setIsResizing] = useState(false)
  const [artifactUi, setArtifactUi] = useState<ArtifactUiState>(loadArtifactUi)
  const [unreadUpdates, setUnreadUpdates] = useState<Record<string, boolean>>({})
  const [splits, setSplits] = useState<Record<string, number>>(loadSplits)
  const [artifacts, setArtifacts] = useState<ArtifactSummary[]>([])
  const [loadedFor, setLoadedFor] = useState<string | null>(null)
  const [currentArtifact, setCurrentArtifact] = useState<ArtifactDocument | null>(null)
  const [displayedArtifact, setDisplayedArtifact] = useState<ArtifactDocument | null>(null)
  const [versions, setVersions] = useState<ArtifactVersion[]>([])
  const [proposals, setProposals] = useState<ArtifactEditProposal[]>([])
  const [artifactSources, setArtifactSources] = useState<SourceBindingView[]>([])
  const [sourcePanelState, setSourcePanelState] = useState<{
    open: boolean
    sources: SourceBindingView[]
    selectedLabel: string | null
  }>({ open: false, sources: [], selectedLabel: null })
  const [highlightMessageId, setHighlightMessageId] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [recoverySnap, setRecoverySnap] = useState<PreviewRecoverySnapshot | null>(null)
  const [sidebarScrollSeq, setSidebarScrollSeq] = useState(0)
  const [composerFocusRequestSeq, setComposerFocusRequestSeq] = useState(0)
  const mainRef = useRef<HTMLDivElement>(null)
  const newChatNavOpRef = useRef(0)
  const focusRafRef = useRef<number | null>(null)
  const controllerRef = useRef<PreviewRecoveryController | null>(null)
  const listsByResultRef = useRef<WeakMap<object, ArtifactSummary[]>>(new WeakMap())
  const docsByResultRef = useRef<WeakMap<object, ArtifactDocument>>(new WeakMap())
  const pendingJumpRef = useRef<{ conversationId: string; preferredId: string; preferredVersionId: string | null } | null>(null)
  const metaTokenRef = useRef(0)
  const saveTokenRef = useRef(0)
  const versionsRef = useRef<ArtifactVersion[]>([])
  const pendingAutoOpenRef = useRef(false)
  const currentArtifactRef = useRef<ArtifactDocument | null>(null)
  const displayedArtifactRef = useRef<ArtifactDocument | null>(null)
  const activeIdRef = useRef(activeId)
  const artifactUiRef = useRef(artifactUi)
  const handledSeqRef = useRef(0)
  const handledResetSeqRef = useRef(0)

  useEffect(() => { activeIdRef.current = activeId }, [activeId])
  useEffect(() => { artifactUiRef.current = artifactUi }, [artifactUi])
  useEffect(() => { versionsRef.current = versions }, [versions])
  useEffect(() => { currentArtifactRef.current = currentArtifact }, [currentArtifact])
  useEffect(() => { displayedArtifactRef.current = displayedArtifact }, [displayedArtifact])

  const getController = useCallback((): PreviewRecoveryController => {
    if (controllerRef.current) return controllerRef.current
    const controller = createPreviewRecoveryController({
      clock: createBrowserPreviewClock(),
      isDesktop: isTauriDesktop(),
      listArtifacts: async (conversationId) => {
        const list = await api.artifactList(conversationId)
        listsByResultRef.current.set(list, list)
        return list
      },
      readArtifact: async (artifactId, versionId) => {
        const doc = await api.artifactRead(artifactId, versionId ?? null)
        docsByResultRef.current.set(doc, doc)
        return doc
      },
      registerHtml: (html) => api.artifactPreviewRegister(html),
      releaseHtml: (id) => {
        void api.artifactPreviewRelease(id).catch(() => {})
      },
      sanitizeSvg: (content) => {
        const res = sanitizeArtifact(content, 'svg')
        return res.safe
          ? { safe: true, srcDoc: res.srcDoc }
          : { safe: false, srcDoc: '', reason: '无法预览此 SVG，已切换为源码显示。' }
      },
      formatVersionLabel: (versionId) => {
        const found = versionsRef.current.find((v) => v.id === versionId)
        return found ? `v${found.versionNumber}` : versionId
      },
      onChange: (snap) => {
        setRecoverySnap(snap)
      },
      onListAccepted: (conversationId, list, selectedId) => {
        if (activeIdRef.current !== conversationId) return
        const fullList = listsByResultRef.current.get(list) ?? []
        setArtifacts(fullList)
        setLoadedFor(conversationId)
        if (list.length === 0 || !selectedId) {
          setCurrentArtifact(null)
          setDisplayedArtifact(null)
          setVersions([])
          setProposals([])
          setArtifactSources([])
          return
        }
        const autoOpen = pendingAutoOpenRef.current
        pendingAutoOpenRef.current = false
        setArtifactUi((previous) => {
          const wasUnset = previous.panelOpen[conversationId] === undefined
          const nextOpen = autoOpen && wasUnset ? true : previous.panelOpen[conversationId]
          return {
            panelOpen: nextOpen === undefined
              ? previous.panelOpen
              : { ...previous.panelOpen, [conversationId]: nextOpen },
            activeArtifact: { ...previous.activeArtifact, [conversationId]: selectedId },
          }
        })
      },
      onLatestAccepted: (doc) => {
        if (activeIdRef.current !== doc.conversationId) return
        const fullDoc = docsByResultRef.current.get(doc)
        if (!fullDoc) return
        setCurrentArtifact(fullDoc)
      },
      onDocAccepted: (doc, isLatest) => {
        if (activeIdRef.current !== doc.conversationId) return
        const fullDoc = docsByResultRef.current.get(doc)
        if (!fullDoc) return
        if (isLatest) {
          setCurrentArtifact(fullDoc)
        }
        setDisplayedArtifact(fullDoc)
        const token = ++metaTokenRef.current
        const targetConv = doc.conversationId
        const targetArtId = doc.id
        const targetVersionId = doc.versionId
        void Promise.all([
          api.artifactHistory(targetArtId).catch(() => null),
          api.artifactProposalList(targetConv, targetArtId).catch(() => null),
          api.sourcesForArtifactVersion(targetArtId, targetVersionId).catch(() => [] as SourceBindingView[]),
        ]).then(([nextHistory, nextProposals, nextSources]) => {
          if (token !== metaTokenRef.current || activeIdRef.current !== targetConv) return
          if (nextHistory) setVersions(nextHistory)
          if (nextProposals) setProposals(nextProposals)
          setArtifactSources(nextSources)
        })
      },
    })
    controllerRef.current = controller
    return controller
  }, [])

  useEffect(() => {
    const controller = getController()
    setRecoverySnap(controller.getSnapshot())
    return () => {
      metaTokenRef.current += 1
      controller.dispose()
      if (controllerRef.current === controller) {
        controllerRef.current = null
      }
    }
  }, [getController])

  useEffect(() => {
    void initAppearance()
    void loadConversations().then(() => {
      if (detachedConversationId) {
        setSidebarView('chat')
        void selectConversation(detachedConversationId)
      }
    })
    void loadRuntimePreferences()
    void loadProviders()
    void refreshProjects()
  }, [detachedConversationId])

  const scheduleComposerFocus = useCallback((expectedOp: number) => {
    if (focusRafRef.current !== null) {
      cancelAnimationFrame(focusRafRef.current)
      focusRafRef.current = null
    }
    // Wait two frames so passive cleanup effects (such as SettingsModal's opener.focus()) settle first.
    focusRafRef.current = requestAnimationFrame(() => {
      focusRafRef.current = requestAnimationFrame(() => {
        focusRafRef.current = null
        if (newChatNavOpRef.current === expectedOp) {
          setComposerFocusRequestSeq((n) => n + 1)
        }
      })
    })
  }, [])

  useEffect(() => {
    return () => {
      if (focusRafRef.current !== null) {
        cancelAnimationFrame(focusRafRef.current)
        focusRafRef.current = null
      }
    }
  }, [])

  const handleNewConversation = useCallback(async () => requestEditorLeave(async () => {
    const op = ++newChatNavOpRef.current
    setSidebarView('chat')
    setExpanded(false)
    await newConversation()
    if (op !== newChatNavOpRef.current) return
    setSidebarScrollSeq((n) => n + 1)
    scheduleComposerFocus(op)
  }), [scheduleComposerFocus])

  useEffect(() => {
    return installDesktopGuards({
      onNewConversation: () => void handleNewConversation(),
      onToggleSidebar: () => setCollapsed((v) => !v),
      onToggleSettings: toggleSettings,
      getBindings: () => shortcutBindingsRef.current,
    })
  }, [handleNewConversation, toggleSettings])

  useEffect(() => {
    if (isResizing) return
    localStorage.setItem(SPLIT_STORAGE_KEY, JSON.stringify(splits))
  }, [splits, isResizing])

  useEffect(() => {
    localStorage.setItem(ARTIFACT_UI_KEY, JSON.stringify(artifactUi))
  }, [artifactUi])

  useEffect(() => {
    localStorage.setItem(SIDEBAR_UI_KEY, JSON.stringify({ collapsed, view: sidebarView, selectedProjectId }))
  }, [collapsed, sidebarView, selectedProjectId])

  const loadArtifacts = useCallback(async (
    conversationId: string,
    options?: {
      preferredId?: string
      preferredVersionId?: string | null
      autoOpenOnFirst?: boolean
      preserveDisplayedVersion?: boolean
    },
  ) => {
    const controller = getController()
    metaTokenRef.current += 1
    setActionError(null)
    pendingAutoOpenRef.current = Boolean(options?.autoOpenOnFirst)
    const rememberedId = options?.preferredId ?? artifactUiRef.current.activeArtifact[conversationId]
    const panelOpenState = artifactUiRef.current.panelOpen[conversationId]
    const shouldOpenPreview =
      panelOpenState === true || (Boolean(options?.autoOpenOnFirst) && panelOpenState === undefined)
    await controller.openConversation(conversationId, {
      preferredId: rememberedId,
      preferredVersionId: options?.preferredVersionId ?? null,
      skipPreview: !shouldOpenPreview,
      preserveDisplayedVersion: options?.preserveDisplayedVersion,
    })
  }, [getController])

  // Clear previous conversation's artifact immediately on switch to avoid stale flash.
  useEffect(() => {
    setExpanded(false)
    setArtifacts([])
    setCurrentArtifact(null)
    setDisplayedArtifact(null)
    setVersions([])
    setProposals([])
    setArtifactSources([])
    setSourcePanelState({ open: false, sources: [], selectedLabel: null })
    setActionError(null)
    metaTokenRef.current += 1
    if (!activeId) {
      getController().closePanel()
      setLoadedFor(null)
      return
    }
    setLoadedFor(null)
    const pendingJump = pendingJumpRef.current
    if (pendingJump && pendingJump.conversationId === activeId) {
      pendingJumpRef.current = null
      void loadArtifacts(activeId, {
        preferredId: pendingJump.preferredId,
        preferredVersionId: pendingJump.preferredVersionId,
      })
      return
    }
    void loadArtifacts(activeId)
  }, [activeId, loadArtifacts, getController])

  // Scoped mutation events:
  // - Never hijack foreground when triggered by a background conversation.
  // - Auto-open on the FIRST artifact created in the active conversation; thereafter respect manual close and light the menu dot.
  useEffect(() => {
    if (!lastArtifactEvent || lastArtifactEvent.seq === handledSeqRef.current) return
    handledSeqRef.current = lastArtifactEvent.seq
    const targetConv = lastArtifactEvent.conversationId
    if (!activeId || targetConv !== activeId) {
      setUnreadUpdates((prev) => ({ ...prev, [targetConv]: true }))
      return
    }

    const panelIsOpen = artifactUiRef.current.panelOpen[activeId] === true
    const hasExisting = artifacts.length > 0

    if (lastArtifactEvent.operation === 'create') {
      if (!hasExisting) {
        setArtifactUi((previous) => ({
          panelOpen: { ...previous.panelOpen, [activeId]: true },
          activeArtifact: { ...previous.activeArtifact, [activeId]: lastArtifactEvent.artifactId },
        }))
        setUnreadUpdates((prev) => ({ ...prev, [activeId]: false }))
      } else if (!panelIsOpen) {
        setUnreadUpdates((prev) => ({ ...prev, [activeId]: true }))
      }
      void loadArtifacts(activeId, {
        preferredId: panelIsOpen || !hasExisting ? lastArtifactEvent.artifactId : undefined,
        autoOpenOnFirst: !hasExisting,
      })
      return
    }

    if (!panelIsOpen) {
      setUnreadUpdates((prev) => ({ ...prev, [activeId]: true }))
    }
    const currentSelectedId = artifactUiRef.current.activeArtifact[activeId]
    if (currentSelectedId === lastArtifactEvent.artifactId || !currentSelectedId) {
      void loadArtifacts(activeId, {
        preferredId: lastArtifactEvent.artifactId,
        preserveDisplayedVersion: false,
      })
    } else {
      void api.artifactList(activeId).then((list) => {
        if (activeIdRef.current === activeId) setArtifacts(list)
      }).catch(() => {})
    }
  }, [activeId, lastArtifactEvent, artifacts.length, loadArtifacts])

  // Quietly sync pending artifact edit proposals after a chat rollback or edit-resend
  // without changing panel visibility or lighting unread badges.
  useEffect(() => {
    if (!lastTimelineReset || lastTimelineReset.seq === handledResetSeqRef.current) return
    handledResetSeqRef.current = lastTimelineReset.seq
    if (!activeId || lastTimelineReset.conversationId !== activeId || !currentArtifact) return
    const targetConv = activeId
    const targetArtifactId = currentArtifact.id
    void api.artifactProposalList(targetConv, targetArtifactId).then((nextProposals) => {
      if (activeIdRef.current === targetConv) setProposals(nextProposals)
    }).catch(() => {})
  }, [activeId, lastTimelineReset, currentArtifact])

  const key = activeId ?? 'none'
  const showPanel = activeId
    ? artifactUi.panelOpen[key] === true
    : artifactUi.panelOpen.none === true
  const ratio = splits[key] ?? DEFAULT_RATIO

  const openWorkspace = useCallback(() => {
    const alreadyOpen = artifactUiRef.current.panelOpen[key] === true
    if (alreadyOpen) {
      if (activeId) {
        setUnreadUpdates((prev) => ({ ...prev, [activeId]: false }))
      }
      return
    }
    setArtifactUi((previous) => ({
      ...previous,
      panelOpen: { ...previous.panelOpen, [key]: true },
    }))
    if (activeId) {
      setUnreadUpdates((prev) => ({ ...prev, [activeId]: false }))
      const controller = getController()
      const snap = controller.getSnapshot()
      if (snap.conversationId === activeId && controller.reopenPanel()) {
        return
      }
      if (loadedFor !== activeId || !currentArtifactRef.current || !displayedArtifactRef.current) {
        void loadArtifacts(activeId)
      }
    }
  }, [activeId, key, loadedFor, loadArtifacts, getController])

  const closePanel = useCallback(() => {
    metaTokenRef.current += 1
    setActionError(null)
    setExpanded(false)
    getController().closePanel()
    setArtifactUi((previous) => ({
      ...previous,
      panelOpen: { ...previous.panelOpen, [key]: false },
    }))
  }, [key, getController])

  const selectArtifact = (id: string) => {
    if (!activeId) return
    metaTokenRef.current += 1
    setActionError(null)
    setCurrentArtifact(null)
    setDisplayedArtifact(null)
    setVersions([])
    setProposals([])
    setArtifactSources([])
    setArtifactUi((previous) => ({
      ...previous,
      activeArtifact: { ...previous.activeArtifact, [activeId]: id },
    }))
    void getController().selectArtifact(id)
  }

  const selectVersion = async (versionId: string) => {
    if (!currentArtifact || !activeId) return
    metaTokenRef.current += 1
    setActionError(null)
    await getController().selectVersion(versionId)
  }

  const saveArtifact = async (
    baseVersionId: string,
    content: string,
    title: string,
  ): Promise<ArtifactDocument> => {
    if (!activeId || !currentArtifact) {
      throw new Error('当前没有可保存的作品')
    }
    const targetConversationId = activeId
    const targetArtifactId = currentArtifact.id
    let navigationToken = metaTokenRef.current
    const saveToken = ++saveTokenRef.current
    const stillCurrent = () => activeIdRef.current === targetConversationId
      && currentArtifactRef.current?.id === targetArtifactId
      && metaTokenRef.current === navigationToken && saveTokenRef.current === saveToken
    setActionError(null)
    let updated: ArtifactDocument
    try {
      updated = await api.artifactUpdate(targetArtifactId, baseVersionId, content, title, null)
    } catch (err) {
      const appErr = toAppError(err)
      if (stillCurrent() && appErr.kind === 'invalid' && /版本|冲突|过期|conflict|stale/i.test(appErr.message)) {
        setWindowConflict({
          conversationId: targetConversationId,
          artifactId: targetArtifactId,
          message: '保存发生并发冲突：' + appErr.message + '。请重新加载最新版本避免覆盖。',
        })
      }
      throw err
    }
    try {
      localStorage.setItem(WINDOW_SYNC_KEY, JSON.stringify({
        conversationId: targetConversationId, artifactId: updated.id, versionId: updated.versionId, ts: Date.now(),
      }))
    } catch { /* A committed save remains successful when local notification storage is full. */ }
    docsByResultRef.current.set(updated, updated)
    if (stillCurrent()) {
      setWindowConflict(null)
      setCurrentArtifact(updated)
      setDisplayedArtifact(updated)
      getController().syncDocument(updated, { isLatest: true, startPreview: false })
      navigationToken = metaTokenRef.current
    }
    // The write has committed. Metadata refresh is recoverable and must never
    // turn that successful write into an error or cause a duplicate retry.
    void Promise.allSettled([
      api.artifactList(targetConversationId), api.artifactHistory(updated.id),
    ]).then(([list, history]) => {
      if (!stillCurrent()) return
      if (list.status === 'fulfilled') setArtifacts(list.value)
      if (history.status === 'fulfilled') setVersions(history.value)
      if (list.status === 'rejected' || history.status === 'rejected') {
        setActionError('作品已保存，版本列表刷新失败；可重新加载列表。')
      }
    })
    return updated
  }

  const revertArtifact = async (targetVersionId: string) => {
    if (!activeId || !currentArtifact || targetVersionId === currentArtifact.versionId) return
    try {
      setActionError(null)
      const reverted = await api.artifactRevert(currentArtifact.id, currentArtifact.versionId, targetVersionId)
      await loadArtifacts(activeId, { preferredId: reverted.id })
    } catch (error) {
      setActionError(toAppError(error).message)
    }
  }

  const handleOpenJumpArtifact = useCallback(
    async (conversationId: string, artifactId: string, versionId: string | null) => requestEditorLeave(async () => {
      setSidebarView('chat')
      setArtifactUi((prev) => ({
        panelOpen: { ...prev.panelOpen, [conversationId]: true },
        activeArtifact: { ...prev.activeArtifact, [conversationId]: artifactId },
      }))
      if (activeIdRef.current !== conversationId) {
        pendingJumpRef.current = {
          conversationId,
          preferredId: artifactId,
          preferredVersionId: versionId,
        }
        activeIdRef.current = conversationId
        await selectConversation(conversationId)
        return
      }
      await loadArtifacts(conversationId, {
        preferredId: artifactId,
        preferredVersionId: versionId,
      })
    }),
    [loadArtifacts],
  )

  const handleOpenJumpMessage = useCallback(async (conversationId: string, messageId: string) => requestEditorLeave(async () => {
    setSidebarView('chat')
    if (activeIdRef.current !== conversationId) {
      selectConversation(conversationId, { skipMessages: true })
    }
    const result = await jumpToMessage(conversationId, messageId)
    if (result.found) {
      setHighlightMessageId(messageId)
    } else {
      setHighlightMessageId(null)
    }
  }), [])

  const handleSelectArtifactTarget = useCallback((targetRef: ArtifactEditTargetRef) => {
    setPendingArtifactTarget(targetRef)
    setSidebarView('chat')
    setExpanded(false)
  }, [])

  const handleCompareVersions = useCallback(
    async (fromVersionId: string, toVersionId: string) => {
      if (!activeId || !currentArtifact) throw new Error('当前没有可比较的作品')
      return api.artifactDiff(activeId, currentArtifact.id, fromVersionId, toVersionId)
    },
    [activeId, currentArtifact],
  )

  const handleReadVersionDoc = useCallback(
    async (versionId: string) => {
      if (!currentArtifact) throw new Error('当前没有可读取的作品')
      return api.artifactRead(currentArtifact.id, versionId)
    },
    [currentArtifact],
  )

  const handleApplyProposal = useCallback(
    async (proposalId: string) => {
      if (!activeId) throw new Error('当前没有活动会话')
      const updated = await api.artifactProposalApply(activeId, proposalId)
      await loadArtifacts(activeId, { preferredId: updated.id })
      return updated
    },
    [activeId, loadArtifacts],
  )

  const handleRejectProposal = useCallback(
    async (proposalId: string) => {
      if (!activeId) throw new Error('当前没有活动会话')
      const rejected = await api.artifactProposalReject(activeId, proposalId)
      setProposals((prev) => prev.map((p) => (p.id === rejected.id ? rejected : p)))
      return rejected
    },
    [activeId],
  )

  const handleExportArtifact = useCallback(async (input: ArtifactExportInput) => {
    if (input.mode === 'pdf') return api.artifactExportPdf(input)
    if (input.mode === 'png') return api.artifactExportPng(input)
    if (input.mode === 'zip') {
      const manifest = await api.artifactExportZip(
        input.conversationId,
        input.artifactId,
        input.targetPath,
        input.versionId ?? null,
        input.allowOverwrite ?? false,
        null,
      )
      return {
        path: manifest.writtenPath,
        bytesWritten: manifest.entries.reduce((acc, e) => acc + e.bytes, 0),
        sha256: manifest.sha256,
        mode: 'zip' as const,
        sidecarPath: null,
        warnings: manifest.blocked.map((u) => `已拦截外链：${u}`),
      }
    }
    if (input.mode === 'pptx') {
      return api.artifactExportPptx(
        input.conversationId,
        input.artifactId,
        input.targetPath,
        { pageSize: '16:9', shapes: [], notesMode: 'speaker', fontMap: {} },
        input.versionId ?? null,
        input.allowOverwrite ?? false,
      )
    }
    return api.artifactExport(input)
  }, [])

  const handleOpenExternalSafeUrl = useCallback((safeUrl: string) => {
    void api.openExternalUrl(safeUrl).catch(() => {})
  }, [])

  const activeConversation = conversations.find((c) => c.id === activeId) ?? null
  const activeProjectId = activeConversation?.projectId ?? selectedProjectId

  const onResize = useCallback(
    (x: number, width: number) => {
      if (width <= 0) return
      const maxChat = Math.max(MIN_CHAT_PX, width - MIN_PANEL_PX)
      const clamped = Math.min(Math.max(x, MIN_CHAT_PX), maxChat)
      setSplits((previous) => ({ ...previous, [key]: (width - clamped) / width }))
    },
    [key],
  )

  const displayedVersionId = displayedArtifact?.versionId ?? currentArtifact?.versionId ?? null
  const activeArtifactContext = useMemo<ActiveArtifactContext | null>(
    () =>
      activeId && currentArtifact
        ? {
            artifactId: currentArtifact.id,
            displayedVersionId,
          }
        : null,
    [activeId, currentArtifact, displayedVersionId],
  )

  const handleClearHighlightMessage = useCallback(() => {
    setHighlightMessageId(null)
  }, [])

  const handleOpenSources = useCallback(
    (sources: SourceBindingView[], selectedLabel?: string | null) => {
      setSourcePanelState({ open: true, sources, selectedLabel: selectedLabel ?? null })
    },
    [],
  )

  const handleOpenArtifactSource = useCallback(
    (label: string) => {
      setSourcePanelState({ open: true, sources: artifactSources, selectedLabel: label })
    },
    [artifactSources],
  )

  const activeStreaming = useStore((s) => (activeId ? isStreaming(s, activeId) : false))
  const backgroundStreamingCount = useStore((s) => {
    const convIds = new Set<string>()
    for (const entry of Object.values(s.inflight)) {
      if (entry.conversationId !== activeId) convIds.add(entry.conversationId)
    }
    return convIds.size
  })
  const titlebarText =
    sidebarView === 'chat'
      ? (activeConversation?.title ?? '新会话')
      : ''

  const loadingArtifacts = Boolean(
    recoverySnap &&
    (recoverySnap.stage === 'loading' || recoverySnap.stage === 'slow') &&
    (recoverySnap.phase === 'list' || recoverySnap.phase === 'content'),
  )
  const artifactError = actionError ?? (
    recoverySnap &&
    recoverySnap.stage === 'error' &&
    (recoverySnap.phase === 'list' || recoverySnap.phase === 'content')
      ? recoverySnap.errorMessage
      : null
  )

  const recoveryBinding = useMemo<PreviewRecoveryBinding | undefined>(() => {
    if (!recoverySnap) return undefined
    return {
      snapshot: recoverySnap,
      onRequestRetry: () => getController().requestRetry(),
      onConfirmHtmlReload: () => getController().confirmHtmlReload(),
      onCancelHtmlReload: () => getController().cancelHtmlReload(),
      onContinueWaiting: () => getController().continueWaiting(),
      onEnsurePreview: () => {
        if (displayedArtifactRef.current) {
          getController().reopenPanel()
        }
      },
      onIframeLoad: (identity: PreviewTargetIdentity) => getController().notifyIframeLoad(identity),
      onRenderError: (message: string) => getController().notifyRenderError(message),
    }
  }, [recoverySnap, getController])

  commandHandlersRef.current = {
    'view.focus': () =>
      setFocusMode((prev) => {
        const next = !prev
        setViewMode(next ? 'focus' : 'normal')
        return next
      }),
    'view.fullscreen': () =>
      setViewMode((cur) => (cur === 'fullscreen' ? (focusMode ? 'focus' : 'normal') : 'fullscreen')),
    'window.detachConversation': () => {
      if (!activeId) return
      void api
        .windowDetachConversation(activeId, 'detached', {
          x: Math.round((window.screenX || 40) + 40),
          y: Math.round((window.screenY || 40) + 40),
          width: 1080,
          height: 760,
        })
        .catch((err) => setActionError(toAppError(err).message))
    },
    'window.reclaimBounds': () => reclaimCurrentWindowBounds(),
    'window.summonMain': () => void api.windowSummonMain().catch(() => {}),
  }

  return (
    <MotionConfig reducedMotion="user">
    <div
      data-view-mode={viewMode}
      data-focus-mode={focusMode ? 'true' : 'false'}
      data-detached-window={isDetachedWindow ? 'true' : 'false'}
      className="flex h-screen w-screen flex-col overflow-hidden bg-workspace-bg text-foreground select-none"
    >
      <Titlebar
        collapsed={collapsed}
        onToggleCollapse={() => setCollapsed((v) => !v)}
        title={titlebarText}
        showConversationMenu={sidebarView === 'chat'}
        artifactCount={loadedFor === activeId ? artifacts.length : 0}
        panelOpen={showPanel}
        hasUnreadArtifactUpdate={activeId ? Boolean(unreadUpdates[activeId]) : false}
        backgroundStreamingCount={backgroundStreamingCount}
        onOpenWorkspace={openWorkspace}
        conversationArchived={Boolean(activeConversation?.archived)}
        conversationStreaming={activeStreaming}
        detachedMode={isDetachedWindow}
        focusMode={focusMode}
        ephemeralMode={sidebarView === 'chat' && ephemeralActive}
        onToggleEphemeral={() => setEphemeralToggleSeq((n) => n + 1)}
        onToggleFocus={() => {
          setFocusMode((prev) => {
            const next = !prev
            setViewMode((cur) => (cur === 'fullscreen' ? 'fullscreen' : next ? 'focus' : 'normal'))
            return next
          })
        }}
        onDetachConversation={
          activeConversation && !isDetachedWindow
            ? () => {
                void api
                  .windowDetachConversation(activeConversation.id, 'detached', {
                    x: Math.round((window.screenX || 40) + 40),
                    y: Math.round((window.screenY || 40) + 40),
                    width: 1080,
                    height: 760,
                  })
                  .catch((err) => setActionError(toAppError(err).message))
              }
            : undefined
        }
        onSummonMain={
          isDetachedWindow
            ? () => {
                void api.windowSummonMain().catch(() => {})
              }
            : undefined
        }
        onToggleArchive={
          activeConversation
            ? () => {
                if (activeConversation.archived) {
                  void unarchiveConversation(activeConversation.id)
                } else {
                  void archiveConversation(activeConversation.id)
                }
              }
            : undefined
        }
      />
      {windowConflict && (
        <div
          role="alert"
          className="mx-(--workspace-outer-gap) mt-1 flex items-center justify-between gap-3 rounded-control border border-warning-border bg-warning-soft px-3 py-1.5 text-xs text-warning"
        >
          <span>{windowConflict.message}</span>
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => {
                const target = windowConflict
                setWindowConflict(null)
                void loadArtifacts(target.conversationId, { preferredId: target.artifactId })
              }}
              className="rounded-control border border-warning-border bg-surface px-2 py-0.5 font-medium text-foreground hover:bg-tonal"
            >
              重新加载最新
            </button>
            <button
              type="button"
              onClick={() => setWindowConflict(null)}
              className="rounded-control px-1.5 py-0.5 text-muted-foreground hover:text-foreground"
            >
              忽略
            </button>
          </div>
        </div>
      )}
      <div className="flex min-h-0 flex-1 gap-(--workspace-pane-gap) overflow-hidden px-(--workspace-outer-gap) pt-(--workspace-top-gap) pb-(--workspace-outer-gap)">
        {!focusMode && !isDetachedWindow && (
          <Sidebar
            collapsed={collapsed}
            activeView={sidebarView}
            onChangeView={setSidebarView}
            onNewConversation={() => void handleNewConversation()}
            scrollToActiveSeq={sidebarScrollSeq}
            projects={projects}
            selectedProjectId={selectedProjectId}
            onMoveConversationToProject={(cid, pid) => moveConversationToProject(cid, pid)}
          />
        )}
        <div ref={mainRef} className="flex min-w-0 flex-1 overflow-hidden">
          <AnimatePresence mode="wait" initial={false}>
            {sidebarView === 'projects' && (
              <motion.div
                key="view-projects"
                variants={viewFadeVariants}
                initial="initial"
                animate="animate"
                exit="exit"
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel"
              >
                <ProjectsView
                  allConversations={conversations}
                  activeConversationId={activeId}
                  selectedProjectId={selectedProjectId}
                  onSelectProject={setSelectedProjectId}
                  onOpenConversation={(cid) => {
                    const op = ++newChatNavOpRef.current
                    setSidebarView('chat')
                    setExpanded(false)
                    selectConversation(cid)
                    setSidebarScrollSeq((n) => n + 1)
                    scheduleComposerFocus(op)
                  }}
                  onOpenArtifact={(cid, aid, vid) => void handleOpenJumpArtifact(cid, aid, vid)}
                  onProjectsChanged={() => {
                    void refreshProjects()
                    void loadConversations()
                  }}
                />
              </motion.div>
            )}
            {sidebarView === 'search' && (
              <motion.div
                key="view-search"
                variants={viewFadeVariants}
                initial="initial"
                animate="animate"
                exit="exit"
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel"
              >
                <SearchView
                  conversations={conversations}
                  activeConversationId={activeId}
                  activeProjectId={activeProjectId}
                  onJumpToMessage={(cid, mid) => void handleOpenJumpMessage(cid, mid)}
                  onJumpToArtifact={(cid, aid, vid) => void handleOpenJumpArtifact(cid, aid, vid)}
                  onArtifactCopied={(targetCid, aid) => void handleOpenJumpArtifact(targetCid, aid, null)}
                />
              </motion.div>
            )}
            {sidebarView === 'library' && (
              <motion.div
                key="view-library"
                variants={viewFadeVariants}
                initial="initial"
                animate="animate"
                exit="exit"
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel"
              >
                <LibraryView
                  conversations={conversations}
                  activeConversationId={activeId}
                  activeProjectId={activeProjectId}
                  onOpenArtifact={(cid, aid, vid) => void handleOpenJumpArtifact(cid, aid, vid)}
                  onArtifactCopied={(targetCid, aid) => void handleOpenJumpArtifact(targetCid, aid, null)}
                />
              </motion.div>
            )}
            {sidebarView === 'archived' && (
              <motion.div
                key="view-archived"
                variants={viewFadeVariants}
                initial="initial"
                animate="animate"
                exit="exit"
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel"
              >
                <ArchivedView
                  conversations={conversations}
                  projects={projects}
                  onOpenConversation={(cid) => {
                    const op = ++newChatNavOpRef.current
                    setSidebarView('chat')
                    setExpanded(false)
                    selectConversation(cid)
                    scheduleComposerFocus(op)
                  }}
                  onUnarchive={async (cid) => {
                    await unarchiveConversation(cid)
                  }}
                  onDelete={async (cid) => {
                    await deleteConversation(cid)
                  }}
                />
              </motion.div>
            )}
            {sidebarView === 'chat' && (
              <motion.div
                key="view-chat"
                variants={viewFadeVariants}
                initial="initial"
                animate="animate"
                exit="exit"
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden"
              >
                <div
                  className={
                    showPanel && expanded
                      ? 'hidden'
                      : 'flex h-full min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel'
                  }
                  aria-hidden={showPanel && expanded ? true : undefined}
                >
                  <ErrorBoundary
                    variant="panel"
                    title="对话区域渲染出现异常"
                    resetKey={activeId}
                    className="bg-workspace-panel"
                  >
                    <ChatPane
                      artifactCount={loadedFor === activeId ? artifacts.length : 0}
                      panelOpen={showPanel}
                      hasUnreadArtifactUpdate={activeId ? Boolean(unreadUpdates[activeId]) : false}
                      activeArtifactContext={activeArtifactContext}
                      onOpenWorkspace={openWorkspace}
                      highlightMessageId={highlightMessageId}
                      onClearHighlightMessage={handleClearHighlightMessage}
                      onOpenSources={handleOpenSources}
                      focusRequestSeq={composerFocusRequestSeq}
                      ephemeralToggleSeq={ephemeralToggleSeq}
                      onEphemeralModeChange={setEphemeralActive}
                    />
                  </ErrorBoundary>
                </div>
                <AnimatePresence initial={false}>
                  {(showPanel || draft) && (
                    <motion.div
                      key={`artifact-slot-${key}`}
                      initial={{ opacity: 0, x: 24 }}
                      animate={{
                        opacity: 1,
                        x: 0,
                        transition: isResizing ? { duration: 0 } : SPRING_PANEL,
                      }}
                      exit={{ opacity: 0, x: 20, transition: TRANSITION_EXIT }}
                      style={
                        expanded
                          ? { width: '100%', minWidth: 0 }
                          : {
                              width: `${ratio * 100}%`,
                              minWidth: MIN_PANEL_PX,
                              maxWidth: `calc(100% - ${MIN_CHAT_PX}px)`,
                            }
                      }
                      className="relative flex h-full min-w-0 shrink-0"
                    >
                      {!expanded && (
                        <ResizeHandle
                          containerRef={mainRef}
                          onResize={onResize}
                          onDraggingChange={setIsResizing}
                          valueNow={Math.round(ratio * 100)}
                        />
                      )}
                      <div className="relative flex h-full min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel">
                        {draft && (
                          <ErrorBoundary
                            variant="panel"
                            title="作品草稿预览出现异常"
                            resetKey={`${draft.requestId}:${draft.artifactId}:${draft.seq}`}
                            className="absolute inset-0 z-10 bg-workspace-panel"
                          >
                            <DraftPreview draft={draft} />
                          </ErrorBoundary>
                        )}
                        <ErrorBoundary
                          variant="panel"
                          title="作品展示区域出现异常"
                          resetKey={`${key}:${displayedArtifact?.versionId ?? 'empty'}`}
                          className="bg-workspace-panel"
                        >
                          <ArtifactPanel
                            key={key}
                            loading={loadingArtifacts}
                            error={artifactError}
                            artifacts={loadedFor === activeId ? artifacts : []}
                            activeId={artifactUi.activeArtifact[key] ?? artifacts[0]?.id ?? null}
                            current={currentArtifact}
                            displayed={displayedArtifact}
                            versions={versions}
                            expanded={expanded}
                            onToggleExpand={() => setExpanded((v) => !v)}
                            onRetryLoad={() => {
                              setActionError(null)
                              void getController().retryDataLoad()
                            }}
                            onSelect={selectArtifact}
                            onSelectVersion={(versionId) => void selectVersion(versionId)}
                            onSave={saveArtifact}
                            onRevert={revertArtifact}
                            onClose={closePanel}
                            style={{ width: '100%', minWidth: 0 }}
                            conversationId={activeId ?? undefined}
                            proposals={proposals}
                            sources={artifactSources}
                            onSelectTarget={handleSelectArtifactTarget}
                            onCompareVersions={handleCompareVersions}
                            onReadVersionDoc={handleReadVersionDoc}
                            onApplyProposal={handleApplyProposal}
                            onRejectProposal={handleRejectProposal}
                            onExportArtifact={handleExportArtifact}
                            onPickSavePath={async (defaultName, extension) => {
                              try {
                                return await api.artifactPickExportPath(defaultName, extension)
                              } catch {
                                return null
                              }
                            }}
                            onOpenSource={handleOpenArtifactSource}
                            agentStreaming={activeStreaming}
                            recovery={recoveryBinding}
                          />
                        </ErrorBoundary>
                      </div>
                    </motion.div>
                  )}
                </AnimatePresence>
              </motion.div>
            )}
          </AnimatePresence>
          <AnimatePresence>
            {sourcePanelState.open && (
              <SourcePanel
                key="source-panel"
                sources={sourcePanelState.sources}
                selectedLabel={sourcePanelState.selectedLabel}
                onSelectLabel={(label) => setSourcePanelState((prev) => ({ ...prev, selectedLabel: label }))}
                onOpenUrl={handleOpenExternalSafeUrl}
                onClose={() => setSourcePanelState({ open: false, sources: [], selectedLabel: null })}
                className="ml-(--workspace-pane-gap) w-80 shrink-0 overflow-hidden rounded-workspace-panel border-l-0 bg-workspace-panel"
              />
            )}
          </AnimatePresence>
        </div>
      </div>
      <SettingsModal />
      <CommandPalette
        open={commandPaletteOpen}
        artifacts={artifacts}
        actions={[
          {
            id: 'chat.new',
            label: '新建会话',
            category: '会话',
            defaultChord: DEFAULT_COMMAND_CHORDS['chat.new'],
            onRun: () => void handleNewConversation(),
          },
          {
            id: 'sidebar.toggle',
            label: '切换侧栏显示',
            category: '视图',
            defaultChord: DEFAULT_COMMAND_CHORDS['sidebar.toggle'],
            onRun: () => setCollapsed((v) => !v),
          },
          {
            id: 'view.focus',
            label: focusMode ? '退出专注模式' : '进入专注模式',
            category: '视图',
            defaultChord: DEFAULT_COMMAND_CHORDS['view.focus'],
            onRun: () => {
              setFocusMode((prev) => {
                const next = !prev
                setViewMode(next ? 'focus' : 'normal')
                return next
              })
            },
          },
          {
            id: 'view.fullscreen',
            label: viewMode === 'fullscreen' ? '退出全屏' : '进入全屏',
            category: '视图',
            defaultChord: DEFAULT_COMMAND_CHORDS['view.fullscreen'],
            onRun: () => setViewMode((cur) => (cur === 'fullscreen' ? (focusMode ? 'focus' : 'normal') : 'fullscreen')),
          },
          {
            id: 'window.detachConversation',
            label: '在独立窗口打开当前会话',
            category: '窗口',
            defaultChord: DEFAULT_COMMAND_CHORDS['window.detachConversation'],
            onRun: () => {
              if (!activeId) return
              void api
                .windowDetachConversation(activeId, 'detached', {
                  x: Math.round((window.screenX || 40) + 40),
                  y: Math.round((window.screenY || 40) + 40),
                  width: 1080,
                  height: 760,
                })
                .catch((err) => setActionError(toAppError(err).message))
            },
          },
          {
            id: 'window.reclaimBounds',
            label: '找回窗口可见位置（多屏复位）',
            category: '窗口',
            defaultChord: DEFAULT_COMMAND_CHORDS['window.reclaimBounds'],
            onRun: () => reclaimCurrentWindowBounds(),
          },
          {
            id: 'window.summonMain',
            label: '唤起并聚焦主窗口',
            category: '窗口',
            defaultChord: DEFAULT_COMMAND_CHORDS['window.summonMain'],
            onRun: () => void api.windowSummonMain().catch(() => {}),
          },
          {
            id: 'settings.open',
            label: '打开设置',
            category: '应用',
            defaultChord: DEFAULT_COMMAND_CHORDS['settings.open'],
            onRun: () => toggleSettings(),
          },
        ] satisfies CommandPaletteAction[]}
        onOpenArtifact={(artId) => selectArtifact(artId)}
        onClose={() => setCommandPaletteOpen(false)}
      />
    </div>
    </MotionConfig>
  )
}
