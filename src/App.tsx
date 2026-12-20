import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { AnimatePresence, MotionConfig, motion } from 'motion/react'
import { Titlebar } from '@/components/layout/titlebar'
import { ErrorBoundary } from '@/components/ui/error-boundary'
import { ResizeHandle } from '@/components/ui/resize-handle'
import { DraftPreview } from '@/features/artifact/draft-preview'
import { ArtifactPanel } from '@/features/artifact/artifact-panel'
import { ChatPane } from '@/features/chat/chat-pane'
import { LibraryView } from '@/features/library/library-view'
import { SearchView } from '@/features/library/search-view'
import { ProjectsView } from '@/features/projects/projects-view'
import { SettingsModal } from '@/features/settings/settings-modal'
import { Sidebar, type SidebarView } from '@/features/sidebar/sidebar'
import { SourcePanel } from '@/features/sources/source-panel'
import { initAppearance } from '@/lib/appearance'
import { installDesktopGuards } from '@/lib/desktop'
import { api } from '@/lib/backend'
import { SPRING_PANEL, TRANSITION_EXIT, viewFadeVariants } from '@/lib/motion'
import type {
  ActiveArtifactContext,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactEditTargetRef,
  ArtifactExportInput,
  ArtifactSummary,
  ArtifactVersion,
  SourceBindingView,
} from '@/lib/contract'
import {
  isStreaming,
  loadConversations,
  loadMessages,
  loadProviders,
  loadRuntimePreferences,
  moveConversationToProject,
  newConversation,
  refreshProjects,
  selectConversation,
  setPendingArtifactTarget,
  toggleSettings,
  toAppError,
  useStore,
} from '@/state/store'

const SPLIT_STORAGE_KEY = 'muse-split'
const ARTIFACT_UI_KEY = 'muse-artifact-ui'
const SIDEBAR_UI_KEY = 'muse-sidebar-ui'
const DEFAULT_RATIO = 0.5
const MIN_CHAT_PX = 360
const MIN_PANEL_PX = 320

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
  return value === 'chat' || value === 'search' || value === 'library' || value === 'projects'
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
  const [sidebarView, setSidebarView] = useState<SidebarView>(initialSidebarUi.view)
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(initialSidebarUi.selectedProjectId)
  const [collapsed, setCollapsed] = useState(initialSidebarUi.collapsed)
  const [expanded, setExpanded] = useState(false)
  const [isResizing, setIsResizing] = useState(false)
  const [artifactUi, setArtifactUi] = useState<ArtifactUiState>(loadArtifactUi)
  const [unreadUpdates, setUnreadUpdates] = useState<Record<string, boolean>>({})
  const [splits, setSplits] = useState<Record<string, number>>(loadSplits)
  const [artifacts, setArtifacts] = useState<ArtifactSummary[]>([])
  const [loadedFor, setLoadedFor] = useState<string | null>(null)
  const [loadingArtifacts, setLoadingArtifacts] = useState(false)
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
  const [artifactError, setArtifactError] = useState<string | null>(null)
  const mainRef = useRef<HTMLDivElement>(null)
  const loadToken = useRef(0)
  const activeIdRef = useRef(activeId)
  const artifactUiRef = useRef(artifactUi)
  const handledSeqRef = useRef(0)
  const handledResetSeqRef = useRef(0)

  useEffect(() => { activeIdRef.current = activeId }, [activeId])
  useEffect(() => { artifactUiRef.current = artifactUi }, [artifactUi])

  useEffect(() => {
    void initAppearance()
    void loadConversations()
    void loadRuntimePreferences()
    void loadProviders()
    void refreshProjects()
  }, [])

  useEffect(() => {
    return installDesktopGuards({
      onNewConversation: () => void newConversation(),
      onToggleSidebar: () => setCollapsed((v) => !v),
      onToggleSettings: toggleSettings,
    })
  }, [])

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
    const token = ++loadToken.current
    setLoadingArtifacts(true)
    setArtifactError(null)
    try {
      const list = await api.artifactList(conversationId)
      if (token !== loadToken.current || activeIdRef.current !== conversationId) return
      setArtifacts(list)
      setLoadedFor(conversationId)
      if (list.length === 0) {
        setCurrentArtifact(null)
        setDisplayedArtifact(null)
        setVersions([])
        setProposals([])
        setArtifactSources([])
        setLoadingArtifacts(false)
        return
      }
      const rememberedId = options?.preferredId ?? artifactUiRef.current.activeArtifact[conversationId]
      const selected = list.find((artifact) => artifact.id === rememberedId) ?? list[0]
      setArtifactUi((previous) => {
        const wasUnset = previous.panelOpen[conversationId] === undefined
        const nextOpen = options?.autoOpenOnFirst && wasUnset
          ? true
          : previous.panelOpen[conversationId]
        return {
          panelOpen: nextOpen === undefined
            ? previous.panelOpen
            : { ...previous.panelOpen, [conversationId]: nextOpen },
          activeArtifact: { ...previous.activeArtifact, [conversationId]: selected.id },
        }
      })
      const [latestDoc, history, nextProposals] = await Promise.all([
        api.artifactRead(selected.id),
        api.artifactHistory(selected.id),
        api.artifactProposalList(conversationId, selected.id).catch(() => [] as ArtifactEditProposal[]),
      ])
      if (token !== loadToken.current || activeIdRef.current !== conversationId) return
      setCurrentArtifact(latestDoc)
      setVersions(history)
      setProposals(nextProposals)

      let effectiveDisplayed = latestDoc
      if (options?.preferredVersionId && options.preferredVersionId !== latestDoc.versionId) {
        const versionDoc = await api.artifactRead(selected.id, options.preferredVersionId)
        if (token !== loadToken.current || activeIdRef.current !== conversationId) return
        setDisplayedArtifact(versionDoc)
        effectiveDisplayed = versionDoc
      } else if (!options?.preserveDisplayedVersion) {
        setDisplayedArtifact(latestDoc)
      }
      const versionSources = await api
        .sourcesForArtifactVersion(selected.id, effectiveDisplayed.versionId)
        .catch(() => [] as SourceBindingView[])
      if (token !== loadToken.current || activeIdRef.current !== conversationId) return
      setArtifactSources(versionSources)
      setLoadingArtifacts(false)
    } catch (error) {
      if (token !== loadToken.current || activeIdRef.current !== conversationId) return
      setArtifactError(toAppError(error).message)
      setArtifacts([])
      setLoadedFor(conversationId)
      setCurrentArtifact(null)
      setDisplayedArtifact(null)
      setVersions([])
      setLoadingArtifacts(false)
    }
  }, [])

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
    setArtifactError(null)
    if (!activeId) {
      loadToken.current += 1
      setLoadedFor(null)
      setLoadingArtifacts(false)
      return
    }
    setLoadedFor(null)
    void loadArtifacts(activeId)
  }, [activeId, loadArtifacts])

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
    setArtifactUi((previous) => ({
      ...previous,
      panelOpen: { ...previous.panelOpen, [key]: true },
    }))
    if (activeId) {
      setUnreadUpdates((prev) => ({ ...prev, [activeId]: false }))
      if (loadedFor !== activeId) {
        void loadArtifacts(activeId)
      }
    }
  }, [activeId, key, loadedFor, loadArtifacts])

  const closePanel = useCallback(() => {
    setExpanded(false)
    setArtifactUi((previous) => ({
      ...previous,
      panelOpen: { ...previous.panelOpen, [key]: false },
    }))
  }, [key])

  const selectArtifact = (id: string) => {
    if (!activeId) return
    setArtifactUi((previous) => ({
      ...previous,
      activeArtifact: { ...previous.activeArtifact, [activeId]: id },
    }))
    void loadArtifacts(activeId, { preferredId: id })
  }

  const selectVersion = async (versionId: string) => {
    if (!currentArtifact || !activeId) return
    const targetConversation = activeId
    const token = ++loadToken.current
    try {
      setArtifactError(null)
      const document = await api.artifactRead(currentArtifact.id, versionId)
      if (token === loadToken.current && activeIdRef.current === targetConversation) {
        setDisplayedArtifact(document)
        const versionSources = await api
          .sourcesForArtifactVersion(currentArtifact.id, document.versionId)
          .catch(() => [] as SourceBindingView[])
        if (token === loadToken.current && activeIdRef.current === targetConversation) {
          setArtifactSources(versionSources)
        }
      }
    } catch (error) {
      if (token === loadToken.current && activeIdRef.current === targetConversation) {
        setArtifactError(toAppError(error).message)
      }
    }
  }

  const saveArtifact = async (
    baseVersionId: string,
    content: string,
    title: string,
  ): Promise<ArtifactDocument> => {
    if (!activeId || !currentArtifact) {
      throw new Error('当前没有可保存的作品')
    }
    setArtifactError(null)
    const updated = await api.artifactUpdate(currentArtifact.id, baseVersionId, content, title, null)
    const [list, history] = await Promise.all([
      api.artifactList(activeId),
      api.artifactHistory(updated.id),
    ])
    if (activeIdRef.current === activeId) {
      setArtifacts(list)
      setCurrentArtifact(updated)
      setDisplayedArtifact(updated)
      setVersions(history)
    }
    return updated
  }

  const revertArtifact = async (targetVersionId: string) => {
    if (!activeId || !currentArtifact || targetVersionId === currentArtifact.versionId) return
    try {
      setArtifactError(null)
      const reverted = await api.artifactRevert(currentArtifact.id, currentArtifact.versionId, targetVersionId)
      await loadArtifacts(activeId, { preferredId: reverted.id })
    } catch (error) {
      setArtifactError(toAppError(error).message)
    }
  }

  const handleOpenJumpArtifact = useCallback(
    async (conversationId: string, artifactId: string, versionId: string | null) => {
      setSidebarView('chat')
      setArtifactUi((prev) => ({
        panelOpen: { ...prev.panelOpen, [conversationId]: true },
        activeArtifact: { ...prev.activeArtifact, [conversationId]: artifactId },
      }))
      if (activeIdRef.current !== conversationId) {
        activeIdRef.current = conversationId
        selectConversation(conversationId)
      }
      await loadArtifacts(conversationId, {
        preferredId: artifactId,
        preferredVersionId: versionId,
      })
    },
    [loadArtifacts],
  )

  const handleOpenJumpMessage = useCallback(async (conversationId: string, messageId: string) => {
    setSidebarView('chat')
    setHighlightMessageId(messageId)
    if (activeIdRef.current !== conversationId) {
      await selectConversation(conversationId)
    }
    await loadMessages(conversationId)
  }, [])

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
      : sidebarView === 'search'
        ? '搜索'
        : sidebarView === 'library'
          ? '作品库'
          : '项目'

  return (
    <MotionConfig reducedMotion="user">
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-workspace-bg text-foreground select-none">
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
      />
      <div className="flex min-h-0 flex-1 gap-(--workspace-pane-gap) overflow-hidden px-(--workspace-outer-gap) pt-(--workspace-top-gap) pb-(--workspace-outer-gap)">
        <Sidebar
          collapsed={collapsed}
          onToggleCollapse={() => setCollapsed((v) => !v)}
          activeView={sidebarView}
          onChangeView={setSidebarView}
          projects={projects}
          onMoveConversationToProject={(cid, pid) => moveConversationToProject(cid, pid)}
        />
        <div ref={mainRef} className="flex min-w-0 flex-1 overflow-hidden">
          <AnimatePresence mode="wait" initial={false}>
            {sidebarView === 'projects' && (
              <motion.div
                key="view-projects"
                variants={viewFadeVariants}
                initial="initial"
                animate="animate"
                exit="exit"
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel"
              >
                <ProjectsView
                  allConversations={conversations}
                  activeConversationId={activeId}
                  selectedProjectId={selectedProjectId}
                  onSelectProject={setSelectedProjectId}
                  onOpenConversation={(cid) => {
                    setSidebarView('chat')
                    void selectConversation(cid)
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
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel"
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
                className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel"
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
                            onRetryLoad={() => { if (activeId) void loadArtifacts(activeId) }}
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
    </div>
    </MotionConfig>
  )
}
