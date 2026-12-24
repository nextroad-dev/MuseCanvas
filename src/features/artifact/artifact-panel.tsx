import { getCurrentWindow } from '@tauri-apps/api/window'
import { isTauriDesktop } from '@/lib/desktop'
import { registerEditorLeaveGuard } from '@/lib/editor-leave-guard'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import {
  ArrowClockwiseIcon,
  ArrowCounterClockwiseIcon,
  ArrowsInSimpleIcon,
  ArrowsLeftRightIcon,
  ArrowsOutSimpleIcon,
  CaretDownIcon,
  CheckIcon,
  ClockCounterClockwiseIcon,
  CodeIcon,
  CopyIcon,
  DownloadSimpleIcon,
  FileCodeIcon,
  FileHtmlIcon,
  FilePdfIcon,
  FileSvgIcon,
  FileTextIcon,
  ImageIcon,
  RobotIcon,
  ShieldCheckIcon,
  SparkleIcon,
  StarIcon,
  UserIcon,
  WarningCircleIcon,
  XIcon,
} from '@/components/icons/muse'
import { cn } from '@/lib/cn'
import { api } from '@/lib/backend'
import { DURATION_FAST, EASE_IN, EASE_OUT, TRANSITION_FAST } from '@/lib/motion'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { ErrorBoundary } from '@/components/ui/error-boundary'
import { AnimatedPopoverMenu } from '@/components/ui/motion-primitives'
import { SegmentedControl } from '@/components/ui/segmented-control'
import { FLOATING_MENU_PANEL, MENU_OPTION_BASE, MENU_OPTION_FOCUSED } from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import type {
  ArtifactDiff,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactEditTargetRef,
  ArtifactExportInput,
  ArtifactExportMode,
  ArtifactExportPathSelection,
  ArtifactExportResult,
  ArtifactSummary,
  ArtifactVersion,
  SourceBindingView,
  VisualNodeOperation,
} from '@/lib/contract'
import { subscribeArtifactDataChanged } from './artifact-data-events'
import { requestFreshExportPreview } from './export-preview'
import { ArtifactRenderer, type ManagedPreviewState } from './artifact-renderer'
import {
  collectChatNodeIds,
  renderCompositionToPrintHtml,
  type ComponentChatTurn,
} from './composition-pdf'
import {
  defaultExtForMode,
  ExportDialog,
  suggestedExportFileName,
  type ExportSubmitPayload,
} from './export-dialog'
import {
  buildPaginatedPrintableHtml,
  collectLocalAssetRefs,
  detectHorizontalOverflow,
  measureHtmlLayoutWithDom,
  planFullPageCaptureTiles,
  renderChartToPngBase64,
  renderHtmlLongScreenshotToPngBase64,
  renderSvgToPngBase64,
} from './export-client'
import { artifactTypeLabel } from './extract-blocks'
import { ArtifactTypeGlyph } from './icon-map'
import type { PreviewRecoverySnapshot, PreviewTargetIdentity } from './preview-recovery'
import { ProposalPreviewCard } from './proposal-preview-card'
import { parseChartSpec, parseCompositionSpec } from './spec'
import { VersionCompareModal } from './version-compare-modal'
import { WebAppImportButton } from './webapp/import-button'
import { WebAppArtifactView } from './webapp/webapp-view'

const AUTOSAVE_DEBOUNCE_MS = 1500

type SaveState = 'idle' | 'dirty' | 'saving' | 'saved' | 'error'

const VIEW_MODE_OPTIONS = [
  { value: 'preview', label: '预览' },
  { value: 'code', label: '代码' },
] as const

const WEBAPP_VIEW_MODE_OPTIONS = [
  { value: 'preview', label: '预览' },
  { value: 'code', label: '文件' },
] as const

function formatTime(ts: number): string {
  const diff = Date.now() - ts
  if (diff < 60_000) return '刚刚'
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`
  if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`
  return new Date(ts).toLocaleDateString()
}

export interface PreviewRecoveryBinding {
  snapshot: PreviewRecoverySnapshot
  onRequestRetry: () => void
  onConfirmHtmlReload: () => void
  onCancelHtmlReload: () => void
  onContinueWaiting: () => void
  onEnsurePreview: () => void
  onIframeLoad: (identity: PreviewTargetIdentity) => void
  onRenderError: (message: string) => void
}

export interface ArtifactPanelProps {
  loading: boolean
  error: string | null
  artifacts: ArtifactSummary[]
  activeId: string | null
  current: ArtifactDocument | null
  displayed: ArtifactDocument | null
  versions: ArtifactVersion[]
  expanded: boolean
  onToggleExpand: () => void
  onRetryLoad: () => void
  onSelect: (id: string) => void
  onSelectVersion: (versionId: string) => void
  onSave: (
    baseVersionId: string,
    content: string,
    title: string,
  ) => Promise<ArtifactDocument>
  onRevert: (targetVersionId: string) => Promise<void>
  onClose: () => void
  style?: React.CSSProperties
  conversationId?: string
  proposals?: ArtifactEditProposal[]
  sources?: SourceBindingView[]
  onSelectTarget?: (targetRef: ArtifactEditTargetRef) => void
  onCompareVersions?: (fromVersionId: string, toVersionId: string) => Promise<ArtifactDiff>
  onReadVersionDoc?: (versionId: string) => Promise<ArtifactDocument>
  onApplyProposal?: (proposalId: string) => Promise<ArtifactDocument>
  onRejectProposal?: (proposalId: string) => Promise<ArtifactEditProposal>
  onExportArtifact?: (input: ArtifactExportInput) => Promise<ArtifactExportResult>
  onPickSavePath?: (defaultName: string, extension: string) => Promise<ArtifactExportPathSelection | null>
  onOpenSource?: (localLabel: string) => void
  /** Optional host override for refreshing the list and selecting a newly created artifact. */
  onSelectArtifact?: (doc: ArtifactDocument) => void
  agentStreaming?: boolean
  recovery?: PreviewRecoveryBinding
}

import { reorderTabIds, shouldShowNarrowPane } from './tab-order'

export function ArtifactPanel({
  loading,
  error,
  artifacts,
  activeId,
  current,
  displayed,
  versions,
  expanded,
  onToggleExpand,
  onRetryLoad,
  onSelect,
  onSelectVersion,
  onSave,
  onRevert,
  onClose,
  style,
  conversationId,
  proposals = [],
  sources = [],
  onSelectTarget,
  onCompareVersions,
  onReadVersionDoc,
  onApplyProposal,
  onRejectProposal,
  onExportArtifact,
  onPickSavePath,
  onOpenSource,
  onSelectArtifact,
  agentStreaming = false,
  recovery,
}: ArtifactPanelProps) {
  const [sourceMode, setSourceMode] = useState(false)
  const [previewClosed, setPreviewClosed] = useState(false)
  // B01: Collapsible artifact tab strip (default collapsed per spec) with pin/reorder/split persistence.
  const [tabStripExpanded, setTabStripExpanded] = useState(false)
  const [tabIds, setTabIds] = useState<string[]>([])
  const [pinnedTabs, setPinnedTabs] = useState<string[]>([])
  const [splitTabs, setSplitTabs] = useState(false)
  const [dragTabId, setDragTabId] = useState<string | null>(null)
  const [narrowViewport, setNarrowViewport] = useState(false)
  const [narrowPane, setNarrowPane] = useState<'primary' | 'secondary'>('primary')
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 1279px)')
    const sync = () => setNarrowViewport(mq.matches)
    sync()
    mq.addEventListener('change', sync)
    return () => mq.removeEventListener('change', sync)
  }, [])
  const [branchNotice, setBranchNotice] = useState<string | null>(null)
  useEffect(() => {
    if (!conversationId) return
    void api.artifactTabsGet(conversationId).then((layout) => {
      setTabIds(layout.tabIds)
      setPinnedTabs(layout.pinned)
      setSplitTabs(layout.split)
      setTabStripExpanded(Boolean(layout.expanded))
    }).catch(() => {})
  }, [conversationId])

  const effectiveTabIds = useMemo(() => {
    const existing = tabIds.length > 0 ? tabIds : artifacts.map((a) => a.id)
    const missing = artifacts.map((a) => a.id).filter((id) => !existing.includes(id))
    return [...existing, ...missing]
  }, [tabIds, artifacts])

  const secondaryTabId = useMemo(
    () => effectiveTabIds.find((id) => id !== activeId) ?? null,
    [effectiveTabIds, activeId],
  )
  const secondaryArtifact = useMemo(
    () => artifacts.find((a) => a.id === secondaryTabId) ?? null,
    [artifacts, secondaryTabId],
  )
  useEffect(() => {
    if (!splitTabs || !secondaryArtifact) setNarrowPane('primary')
  }, [splitTabs, secondaryArtifact])
  const hasSecondaryPane = splitTabs && Boolean(secondaryArtifact)
  const showPrimaryPane = shouldShowNarrowPane(narrowViewport, splitTabs, Boolean(secondaryArtifact), narrowPane, 'primary')
  const showSecondaryPane = shouldShowNarrowPane(narrowViewport, splitTabs, Boolean(secondaryArtifact), narrowPane, 'secondary')
  const [splitDoc, setSplitDoc] = useState<ArtifactDocument | null>(null)
  const [splitError, setSplitError] = useState<string | null>(null)
  const [splitReloadSeq, setSplitReloadSeq] = useState(0)
  useEffect(() => {
    if (!splitTabs || !secondaryTabId) {
      setSplitDoc(null)
      setSplitError(null)
      return
    }
    let cancelled = false
    setSplitError(null)
    void api
      .artifactRead(secondaryTabId)
      .then((doc) => {
        if (!cancelled) setSplitDoc(doc)
      })
      .catch((e) => {
        if (cancelled) return
        setSplitDoc(null)
        setSplitError(e instanceof Error ? e.message : '次栏作品加载失败')
      })
    return () => {
      cancelled = true
    }
  }, [splitTabs, secondaryTabId, artifacts, splitReloadSeq])

  // Secondary pane refreshes independently when its own artifact content changes.
  useEffect(() => {
    if (!splitTabs || !secondaryTabId) return
    return subscribeArtifactDataChanged((detail) => {
      if (detail.kind !== 'artifactUpdated') return
      if (!detail.artifactId || detail.artifactId !== secondaryTabId) return
      setSplitReloadSeq((seq) => seq + 1)
    })
  }, [splitTabs, secondaryTabId])

  // Primary pane picks up cross-pane updates (e.g. sheet binding updates a bound chart artifact).
  useEffect(() => {
    const activeArtifactId = current?.id
    if (!activeArtifactId) return
    return subscribeArtifactDataChanged((detail) => {
      if (detail.kind !== 'artifactUpdated' || detail.artifactId !== activeArtifactId) return
      if (splitTabs && secondaryTabId && detail.artifactId === secondaryTabId) return
      onRetryLoad()
    })
  }, [current?.id, splitTabs, secondaryTabId, onRetryLoad])

  /**
   * Creation flows (sheet import / image candidate commit) return a brand-new artifact.
   * Selecting its id refreshes the list and reads the new document; hosts can override.
   */
  const handleSelectArtifact = useCallback(
    (doc: ArtifactDocument) => {
      if (onSelectArtifact) {
        onSelectArtifact(doc)
        return
      }
      onSelect(doc.id)
    },
    [onSelect, onSelectArtifact],
  )

  const persistTabLayout = useCallback(
    (nextIds: string[], nextPinned: string[], nextSplit: boolean, nextExpanded: boolean) => {
      setTabIds(nextIds)
      setPinnedTabs(nextPinned)
      setSplitTabs(nextSplit)
      setTabStripExpanded(nextExpanded)
      if (!conversationId) return
      void api
        .artifactTabsSave({
          conversationId,
          tabIds: nextIds,
          pinned: nextPinned,
          split: nextSplit,
          activeId: activeId ?? null,
          expanded: nextExpanded,
        })
        .catch(() => {})
    },
    [conversationId, activeId],
  )
  const [titleMenuOpen, setTitleMenuOpen] = useState(false)
  const [historyMenuOpen, setHistoryMenuOpen] = useState(false)
  const [exportMenuOpen, setExportMenuOpen] = useState(false)
  const [exportCopied, setExportCopied] = useState(false)
  const [quickExporting, setQuickExporting] = useState(false)
  const [quickExportNotice, setQuickExportNotice] = useState<{
    kind: 'success' | 'error'
    message: string
  } | null>(null)
  const exportWrapRef = useRef<HTMLDivElement>(null)
  const exportBtnRef = useRef<HTMLButtonElement>(null)

  useEffect(() => {
    if (!exportMenuOpen) return
    const onPointerDown = (e: MouseEvent) => {
      if (exportWrapRef.current && !exportWrapRef.current.contains(e.target as Node)) {
        setExportMenuOpen(false)
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setExportMenuOpen(false)
        exportBtnRef.current?.focus()
      }
    }
    document.addEventListener('mousedown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      document.removeEventListener('mousedown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [exportMenuOpen])

  useEffect(() => {
    if (!quickExportNotice || quickExportNotice.kind !== 'success') return
    const timer = window.setTimeout(() => setQuickExportNotice(null), 5000)
    return () => window.clearTimeout(timer)
  }, [quickExportNotice])
  const [titleFocusIdx, setTitleFocusIdx] = useState(0)
  const [historyFocusIdx, setHistoryFocusIdx] = useState(0)
  const [versionLabelDraft, setVersionLabelDraft] = useState('')
  useEffect(() => {
    const activeVer = versions.find((v) => v.id === displayed?.versionId)
    setVersionLabelDraft(activeVer?.label ?? '')
  }, [displayed?.versionId, versions])

  const [draftContent, setDraftContent] = useState('')
  const [draftTitle, setDraftTitle] = useState('')
  const [baseArtifactId, setBaseArtifactId] = useState<string | null>(null)
  const [baseVersionId, setBaseVersionId] = useState<string | null>(null)
  const [baseContent, setBaseContent] = useState('')
  const [baseTitle, setBaseTitle] = useState('')
  const [saveState, setSaveState] = useState<SaveState>('idle')
  const [saveError, setSaveError] = useState<string | null>(null)
  const [staleConflict, setStaleConflict] = useState(false)
  const [revertingId, setRevertingId] = useState<string | null>(null)
  const [pendingLeaveAction, setPendingLeaveAction] = useState<(() => void) | null>(null)
  const pendingLeaveCancelRef = useRef<(() => void) | null>(null)
  const leaveAttemptRef = useRef(0)
  const [leaving, setLeaving] = useState(false)
  const [lastValidPreviewDoc, setLastValidPreviewDoc] = useState<ArtifactDocument | null>(null)

  // S1: Compare modal, export dialog & proposal actions
  const [compareOpen, setCompareOpen] = useState(false)
  const [compareFromId, setCompareFromId] = useState('')
  const [compareToId, setCompareToId] = useState('')
  const [compareDiff, setCompareDiff] = useState<ArtifactDiff | null>(null)
  const [compareFromDoc, setCompareFromDoc] = useState<ArtifactDocument | null>(null)
  const [compareToDoc, setCompareToDoc] = useState<ArtifactDocument | null>(null)
  const [compareLoading, setCompareLoading] = useState(false)
  const [compareError, setCompareError] = useState<string | null>(null)

  const [exportOpen, setExportOpen] = useState(false)
  const [exportInitialMode, setExportInitialMode] = useState<ArtifactExportMode | null>(null)
  const [exporting, setExporting] = useState(false)
  const [exportError, setExportError] = useState<string | null>(null)
  const [exportResult, setExportResult] = useState<ArtifactExportResult | null>(null)
  const [proposalBusyId, setProposalBusyId] = useState<string | null>(null)
  const [visualEditOpen, setVisualEditOpen] = useState(false)
  const [visualNodeId, setVisualNodeId] = useState('')
  const [selectedNodeIds, setSelectedNodeIds] = useState<string[]>([])
  const [visualTextPatch, setVisualTextPatch] = useState('')
  const [visualTone, setVisualTone] = useState('')
  const [visualSize, setVisualSize] = useState('')
  const [visualAssetId, setVisualAssetId] = useState('')
  const [regionNote, setRegionNote] = useState('')
  const [regionProposedFragment, setRegionProposedFragment] = useState('')
  const [regionRect, setRegionRect] = useState({ x: 0, y: 0, width: 320, height: 120 })
  const [undoVersionStack, setUndoVersionStack] = useState<string[]>([])
  const [redoVersionStack, setRedoVersionStack] = useState<string[]>([])
  const [isolatedNodes, setIsolatedNodes] = useState<Awaited<ReturnType<typeof api.artifactIsolatedInspectTree>>>([])
  const [selectedIsolatedNode, setSelectedIsolatedNode] = useState<
    Awaited<ReturnType<typeof api.artifactIsolatedInspectTree>>[number] | null
  >(null)
  const [isolatedOverlayNonce, setIsolatedOverlayNonce] = useState<string | null>(null)
  const [customArtifactTypes, setCustomArtifactTypes] = useState<
    Awaited<ReturnType<typeof api.customArtifactTypeList>>
  >([])
  const [visualStatus, setVisualStatus] = useState<string | null>(null)

  useEffect(() => {
    let cancelled = false
    void api
      .customArtifactTypeList()
      .then((list) => {
        if (!cancelled) setCustomArtifactTypes(list)
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [current?.id, current?.type, displayed?.type, secondaryArtifact?.type, splitDoc?.type])

  useEffect(() => {
    setIsolatedNodes([])
    setSelectedIsolatedNode(null)
    setIsolatedOverlayNonce(null)
  }, [current?.id, current?.versionId, conversationId])

  const activeCustomArtifactType = useMemo(() => {
    const typeName = displayed?.type ?? current?.type ?? ''
    if (!typeName.startsWith('custom:')) return null
    const key = typeName.slice('custom:'.length)
    return customArtifactTypes.find((t) => t.typeKey === key) ?? null
  }, [customArtifactTypes, current?.type, displayed?.type])

  const secondaryCustomArtifactType = useMemo(() => {
    const typeName = splitDoc?.type ?? secondaryArtifact?.type ?? ''
    if (!typeName.startsWith('custom:')) return null
    const key = typeName.slice('custom:'.length)
    return customArtifactTypes.find((t) => t.typeKey === key) ?? null
  }, [customArtifactTypes, splitDoc?.type, secondaryArtifact?.type])

  const lockedNodeIds = useMemo(() => {
    if (!current || current.type !== 'composition') return [] as string[]
    try {
      const parsed = JSON.parse(current.content) as { nodes?: unknown[]; root?: unknown }
      const out: string[] = []
      const walk = (node: unknown) => {
        if (!node || typeof node !== 'object') return
        const rec = node as Record<string, unknown>
        if (rec.locked === true && typeof rec.id === 'string') {
          out.push(rec.id)
        }
        if (Array.isArray(rec.children)) {
          for (const child of rec.children) walk(child)
        }
        if (Array.isArray(rec.nodes)) {
          for (const child of rec.nodes) walk(child)
        }
      }
      if (Array.isArray(parsed.nodes)) {
        for (const n of parsed.nodes) walk(n)
      }
      if (parsed.root) walk(parsed.root)
      return out
    } catch {
      return [] as string[]
    }
  }, [current])

  const effectiveVisualNodeIds = useMemo(() => {
    if (selectedNodeIds.length > 0) return selectedNodeIds
    return visualNodeId.trim() ? [visualNodeId.trim()] : []
  }, [selectedNodeIds, visualNodeId])

  const handleCompositionSelectionChange = useCallback((ids: string[]) => {
    setSelectedNodeIds(ids)
    if (ids.length > 0) {
      setVisualNodeId(ids[0])
    }
  }, [])

  const handleCompositionNodeOp = useCallback(
    async (op: VisualNodeOperation) => {
      if (!current || !conversationId) return
      const prevVersionId = current.versionId
      try {
        const updated = await api.artifactApplyNodeOps(conversationId, current.id, current.versionId, [op])
        setUndoVersionStack((prev) => [...prev.slice(-19), prevVersionId])
        setRedoVersionStack([])
        onRetryLoad()
        setVisualStatus(`已执行节点操作 ${op.op}（${op.nodeId}）-> v${updated.versionNumber}`)
      } catch (e) {
        setVisualStatus(e instanceof Error ? e.message : '节点操作失败')
      }
    },
    [conversationId, current, onRetryLoad],
  )

  const handleVisualUndo = useCallback(async () => {
    if (!current || undoVersionStack.length === 0) return
    const targetVersionId = undoVersionStack[undoVersionStack.length - 1]
    const currentVersionId = current.versionId
    try {
      const reverted = await api.artifactRevert(current.id, current.versionId, targetVersionId)
      setUndoVersionStack((prev) => prev.slice(0, -1))
      setRedoVersionStack((prev) => [...prev.slice(-19), currentVersionId])
      onRetryLoad()
      setVisualStatus(`已撤销至版本 v${reverted.versionNumber}`)
    } catch (e) {
      setVisualStatus(e instanceof Error ? e.message : '撤销失败')
    }
  }, [current, onRetryLoad, undoVersionStack])

  const handleVisualRedo = useCallback(async () => {
    if (!current || redoVersionStack.length === 0) return
    const targetVersionId = redoVersionStack[redoVersionStack.length - 1]
    const currentVersionId = current.versionId
    try {
      const reverted = await api.artifactRevert(current.id, current.versionId, targetVersionId)
      setRedoVersionStack((prev) => prev.slice(0, -1))
      setUndoVersionStack((prev) => [...prev.slice(-19), currentVersionId])
      onRetryLoad()
      setVisualStatus(`已重做至版本 v${reverted.versionNumber}`)
    } catch (e) {
      setVisualStatus(e instanceof Error ? e.message : '重做失败')
    }
  }, [current, onRetryLoad, redoVersionStack])

  const titleWrapRef = useRef<HTMLDivElement>(null)
  const titleBtnRef = useRef<HTMLButtonElement>(null)
  const titleItemRefs = useRef<Array<HTMLButtonElement | null>>([])
  const historyWrapRef = useRef<HTMLDivElement>(null)
  const historyBtnRef = useRef<HTMLButtonElement>(null)
  const historyItemRefs = useRef<Array<HTMLButtonElement | null>>([])

  const autosaveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const savingRef = useRef(false)
  const saveGenerationRef = useRef(0)
  const savePromiseRef = useRef<Promise<boolean> | null>(null)
  const baseVersionIdRef = useRef<string | null>(null)
  const baseContentRef = useRef('')
  const baseTitleRef = useRef('')
  const draftContentRef = useRef('')
  const draftTitleRef = useRef('')
  const activeArtifactIdRef = useRef<string | null>(null)
  const currentDocRef = useRef<ArtifactDocument | null>(null)
  const editingCurrentRef = useRef(false)

  const active = artifacts.find((a) => a.id === activeId) ?? null
  const isEmptyCanvas = !loading && !error && artifacts.length === 0
  const viewingHistorical = !!current && !!displayed && displayed.versionId !== current.versionId
  // Imported manifests are not editable source documents, including their title.
  const editingCurrent = !!current && !!displayed && displayed.versionId === current.versionId && displayed.type !== 'webapp'
  const draftDirty = editingCurrent && (draftContent !== baseContent || draftTitle.trim() !== baseTitle)

  useEffect(() => {
    baseVersionIdRef.current = baseVersionId
    baseContentRef.current = baseContent
    baseTitleRef.current = baseTitle
    draftContentRef.current = draftContent
    draftTitleRef.current = draftTitle
    activeArtifactIdRef.current = active?.id ?? null
    currentDocRef.current = current
    editingCurrentRef.current = editingCurrent
  }, [baseVersionId, baseContent, baseTitle, draftContent, draftTitle, active?.id, current, editingCurrent])

  // Sync draft state when loading a different artifact or version without clobbering dirty edits.
  useEffect(() => {
    if (!displayed) {
      setDraftContent('')
      setDraftTitle('')
      setBaseArtifactId(null)
      setBaseContent('')
      setBaseTitle('')
      setBaseVersionId(null)
      setStaleConflict(false)
      setSaveState('idle')
      setSaveError(null)
      setLastValidPreviewDoc(null)
      return
    }
    if (baseVersionId === null || displayed.id !== baseArtifactId) {
      setDraftContent(displayed.content)
      setDraftTitle(displayed.title)
      setBaseArtifactId(displayed.id)
      setBaseContent(displayed.content)
      setBaseTitle(displayed.title)
      setBaseVersionId(displayed.versionId)
      setStaleConflict(false)
      setSaveState('idle')
      setSaveError(null)
      setLastValidPreviewDoc(displayed)
      return
    }
    if (displayed.versionId !== baseVersionId) {
      const localDirty = draftContentRef.current !== baseContentRef.current || draftTitleRef.current.trim() !== baseTitleRef.current
      if (localDirty && editingCurrent && !savingRef.current) {
        setStaleConflict(true)
      } else if (!savingRef.current) {
        setDraftContent(displayed.content)
        setDraftTitle(displayed.title)
        setBaseArtifactId(displayed.id)
        setBaseContent(displayed.content)
        setBaseTitle(displayed.title)
        setBaseVersionId(displayed.versionId)
        setStaleConflict(false)
        setSaveState('idle')
        setSaveError(null)
        setLastValidPreviewDoc(displayed)
      }
    }
  }, [displayed, baseArtifactId, baseVersionId, editingCurrent])

  // Reset local editor mode when switching active artifact.
  useEffect(() => {
    setSourceMode(false)
    setPreviewClosed(false)
    setTitleMenuOpen(false)
    setHistoryMenuOpen(false)
    setExportMenuOpen(false)
    setCompareOpen(false)
    setExportOpen(false)
    setExportInitialMode(null)
    setExportError(null)
    setExportResult(null)
    setQuickExportNotice(null)
    setStaleConflict(false)
    setSaveError(null)
    setSaveState('idle')
  }, [activeId])

  const liveValidationError = useMemo(() => {
    if (!displayed || !editingCurrent || !sourceMode) return null
    if (displayed.type === 'chart') {
      const res = parseChartSpec(draftContent)
      return res.ok ? null : res.error
    }
    if (displayed.type === 'composition') {
      const res = parseCompositionSpec(draftContent)
      return res.ok ? null : res.error
    }
    return null
  }, [displayed, editingCurrent, sourceMode, draftContent])

  // Track last valid preview doc so invalid JSON edits keep preview usable.
  useEffect(() => {
    if (!displayed) return
    if (displayed.type === 'chart') {
      if (parseChartSpec(displayed.content).ok) setLastValidPreviewDoc(displayed)
    } else if (displayed.type === 'composition') {
      if (parseCompositionSpec(displayed.content).ok) setLastValidPreviewDoc(displayed)
    } else {
      setLastValidPreviewDoc(displayed)
    }
  }, [displayed])

  // Every caller shares the same runner, which resolves only after all edits made
  // during a write have been committed against the returned version.
  const flushSave = useCallback(async (forceRebase = false): Promise<boolean> => {
    if (autosaveTimerRef.current) {
      clearTimeout(autosaveTimerRef.current)
      autosaveTimerRef.current = null
    }
    if (savePromiseRef.current) return savePromiseRef.current
    if (!editingCurrentRef.current) return true
    if (staleConflict && !forceRebase) return false
    const targetArtifactId = currentDocRef.current?.id
    const saveGeneration = saveGenerationRef.current
    const run = async (): Promise<boolean> => {
      savingRef.current = true
      try {
        let rebase = forceRebase
        while (currentDocRef.current?.id === targetArtifactId && editingCurrentRef.current) {
          const nextTitle = draftTitleRef.current.trim()
          const nextContent = draftContentRef.current
          if (!nextTitle) throw new Error('标题不能为空')
          const type = currentDocRef.current?.type
          const check = type === 'chart' ? parseChartSpec(nextContent)
            : type === 'composition' ? parseCompositionSpec(nextContent) : null
          if (check && !check.ok) throw new Error(check.error)
          if (nextContent === baseContentRef.current && nextTitle === baseTitleRef.current) {
            setSaveState('saved')
            setSaveError(null)
            return true
          }
          const targetBase = rebase
            ? (currentDocRef.current?.versionId ?? baseVersionIdRef.current)
            : baseVersionIdRef.current
          if (!targetBase) return false
          setSaveState('saving')
          setSaveError(null)
          const saved = await onSave(targetBase, nextContent, nextTitle)
          if (currentDocRef.current?.id !== targetArtifactId || saved.id !== targetArtifactId) return false
          baseVersionIdRef.current = saved.versionId
          baseContentRef.current = saved.content
          baseTitleRef.current = saved.title
          setBaseVersionId(saved.versionId)
          setBaseContent(saved.content)
          setBaseTitle(saved.title)
          setStaleConflict(false)
          setLastValidPreviewDoc(saved)
          if (saveGenerationRef.current !== saveGeneration) return false
          rebase = false
        }
        return false
      } catch (err) {
        if (currentDocRef.current?.id !== targetArtifactId) return false
        const msg = err instanceof Error ? err.message : String(err)
        if (msg.includes('changed') || msg.includes('更改') || msg.includes('reload')) setStaleConflict(true)
        setSaveState('error')
        setSaveError(msg)
        return false
      } finally {
        savingRef.current = false
        savePromiseRef.current = null
      }
    }
    // Register before starting, including synchronous validation failures.
    const promise = Promise.resolve().then(run)
    savePromiseRef.current = promise
    return promise
  }, [onSave, staleConflict])

  // Debounced 1.5s autosave after edits pause.
  useEffect(() => {
    if (!editingCurrent || !sourceMode || staleConflict) return
    if (draftContent === baseContent && draftTitle.trim() === baseTitle) return
    setSaveState('dirty')
    if (liveValidationError) {
      setSaveError(liveValidationError)
      return
    }
    if (autosaveTimerRef.current) clearTimeout(autosaveTimerRef.current)
    autosaveTimerRef.current = setTimeout(() => {
      void flushSave(false)
    }, AUTOSAVE_DEBOUNCE_MS)
    return () => {
      if (autosaveTimerRef.current) {
        clearTimeout(autosaveTimerRef.current)
        autosaveTimerRef.current = null
      }
    }
  }, [draftContent, draftTitle, baseContent, baseTitle, editingCurrent, sourceMode, staleConflict, liveValidationError, flushSave])

  // Ctrl+S / Cmd+S immediate save shortcut inside the Artifact panel.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's' && sourceMode && editingCurrent) {
        e.preventDefault()
        void flushSave(false)
      } else if (e.key === 'Escape' && expanded && !titleMenuOpen && !historyMenuOpen && pendingLeaveAction === null) {
        e.preventDefault()
        onToggleExpand()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [sourceMode, editingCurrent, flushSave, expanded, titleMenuOpen, historyMenuOpen, pendingLeaveAction, onToggleExpand])

  // Close dropdown menus cleanly on outside click / Esc.
  useEffect(() => {
    if (!titleMenuOpen) return
    titleItemRefs.current[Math.max(0, artifacts.findIndex((a) => a.id === activeId))]?.focus()
    setTitleFocusIdx(Math.max(0, artifacts.findIndex((a) => a.id === activeId)))
    const onDown = (e: MouseEvent) => {
      if (titleWrapRef.current && !titleWrapRef.current.contains(e.target as Node)) setTitleMenuOpen(false)
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setTitleMenuOpen(false)
        titleBtnRef.current?.focus()
      }
    }
    document.addEventListener('mousedown', onDown)
    window.addEventListener('keydown', onKey, true)
    return () => {
      document.removeEventListener('mousedown', onDown)
      window.removeEventListener('keydown', onKey, true)
    }
  }, [titleMenuOpen, artifacts, activeId])

  useEffect(() => {
    if (!historyMenuOpen) return
    const currentIdx = Math.max(0, versions.findIndex((v) => v.id === displayed?.versionId))
    historyItemRefs.current[currentIdx]?.focus()
    setHistoryFocusIdx(currentIdx)
    const onDown = (e: MouseEvent) => {
      if (historyWrapRef.current && !historyWrapRef.current.contains(e.target as Node)) setHistoryMenuOpen(false)
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setHistoryMenuOpen(false)
        historyBtnRef.current?.focus()
      }
    }
    document.addEventListener('mousedown', onDown)
    window.addEventListener('keydown', onKey, true)
    return () => {
      document.removeEventListener('mousedown', onDown)
      window.removeEventListener('keydown', onKey, true)
    }
  }, [historyMenuOpen, versions, displayed?.versionId])

  const requestLeave = (action: () => void) => {
    if (!draftDirty) {
      action()
      return
    }
    setPendingLeaveAction(() => action)
  }

  useEffect(() => {
    if (!draftDirty && !savingRef.current) return
    const unregister = registerEditorLeaveGuard((proceed, cancel) => {
      pendingLeaveCancelRef.current?.()
      pendingLeaveCancelRef.current = cancel
      setPendingLeaveAction(() => proceed)
    })
    const beforeUnload = (event: BeforeUnloadEvent) => {
      event.preventDefault()
      event.returnValue = ''
    }
    window.addEventListener('beforeunload', beforeUnload)
    let disposed = false
    let unlisten: (() => void) | undefined
    let closeApproved = false
    if (isTauriDesktop() && (window as Window & { __TAURI_INTERNALS__?: { metadata?: { currentWindow?: unknown } } }).__TAURI_INTERNALS__?.metadata?.currentWindow) {
      const nativeWindow = getCurrentWindow()
      void nativeWindow.onCloseRequested((event) => {
        if (closeApproved) return
        event.preventDefault()
        setPendingLeaveAction(() => () => {
          closeApproved = true
          void nativeWindow.close().catch((error) => {
            closeApproved = false
            setSaveError(error instanceof Error ? error.message : String(error))
          })
        })
      }).then((stop) => { if (disposed) stop(); else unlisten = stop }).catch(() => {})
    }
    return () => {
      disposed = true
      unregister()
      unlisten?.()
      window.removeEventListener('beforeunload', beforeUnload)
    }
  }, [draftDirty, saveState])

  const revert = async (targetVersionId: string) => {
    if (!current || revertingId || targetVersionId === current.versionId) return
    setRevertingId(targetVersionId)
    try {
      await onRevert(targetVersionId)
      setSourceMode(false)
      setHistoryMenuOpen(false)
      setCompareOpen(false)
    } finally {
      setRevertingId(null)
    }
  }

  const previousVersion = useMemo(() => {
    if (!current) return null
    let best: ArtifactVersion | null = null
    for (const v of versions) {
      if (v.versionNumber < current.versionNumber && (!best || v.versionNumber > best.versionNumber)) {
        best = v
      }
    }
    return best
  }, [versions, current])

  const currentIsUserVersion = useMemo(
    () => !!current && versions.find((v) => v.id === current.versionId)?.source === 'user',
    [versions, current],
  )

  const loadComparison = useCallback(async (fromId: string, toId: string) => {
    if (!onCompareVersions || !fromId || !toId) return
    setCompareLoading(true)
    setCompareError(null)
    try {
      const diffRes = await onCompareVersions(fromId, toId)
      setCompareDiff(diffRes)
      if (onReadVersionDoc) {
        const [fDoc, tDoc] = await Promise.all([onReadVersionDoc(fromId), onReadVersionDoc(toId)])
        setCompareFromDoc(fDoc)
        setCompareToDoc(tDoc)
      } else if (displayed) {
        setCompareFromDoc({ ...displayed, versionId: diffRes.fromVersionId, versionNumber: diffRes.fromVersionNumber, title: diffRes.fromTitle, content: diffRes.fromContent })
        setCompareToDoc({ ...displayed, versionId: diffRes.toVersionId, versionNumber: diffRes.toVersionNumber, title: diffRes.toTitle, content: diffRes.toContent })
      }
    } catch (err) {
      setCompareError(err instanceof Error ? err.message : String(err))
    } finally {
      setCompareLoading(false)
    }
  }, [onCompareVersions, onReadVersionDoc, displayed])

  const openCompare = () => {
    if (!displayed || versions.length < 2) return
    const fromDefault = viewingHistorical
      ? displayed.versionId
      : (versions.find((v) => v.id !== current?.versionId)?.id ?? displayed.versionId)
    const toDefault = current?.versionId ?? displayed.versionId
    setCompareFromId(fromDefault)
    setCompareToId(toDefault)
    setCompareOpen(true)
    void loadComparison(fromDefault, toDefault)
  }

  const buildPdfHtmlForDoc = useCallback(
    async (
      doc: Pick<ArtifactDocument, 'type' | 'title' | 'content' | 'versionNumber' | 'id' | 'versionId'>,
      pageBreaks: number[],
    ): Promise<string> => {
      if (doc.type === 'composition') {
        const parsed = parseCompositionSpec(doc.content)
        if (!parsed.ok) {
          throw new Error(`组合页面配置校验失败：${parsed.error}`)
        }
        const chatNodeIds = collectChatNodeIds(parsed.value.root)
        const chatHistories: Record<string, ComponentChatTurn[]> = {}
        if (chatNodeIds.length > 0) {
          await Promise.all(
            chatNodeIds.map(async (nodeId) => {
              try {
                const rows = await api.componentHistory(doc.id, nodeId, doc.versionId)
                chatHistories[nodeId] = rows.map((row) => ({
                  question: row.question,
                  answer: row.answer,
                }))
              } catch {
                chatHistories[nodeId] = []
              }
            }),
          )
        }
        return renderCompositionToPrintHtml(parsed.value, {
          title: doc.title,
          versionNumber: doc.versionNumber,
          sources,
          chatHistories,
        })
      }
      if (doc.type === 'slides' || doc.type === 'html' || doc.type === 'markdown') {
        const built = buildPaginatedPrintableHtml(
          { type: doc.type, title: doc.title, content: doc.content },
          pageBreaks,
        )
        setVisualStatus(`已按预览分页生成 ${built.pageCount} 页 PDF 内容`)
        return built.html
      }
      throw new Error('PDF 导出仅适用于组合页面、演示文稿、Markdown 或 HTML 作品')
    },
    [sources],
  )

  const executeExportPayload = useCallback(
    async (doc: ArtifactDocument, payload: ExportSubmitPayload): Promise<ArtifactExportResult> => {
      if (!onExportArtifact) {
        throw new Error('当前环境尚未接入导出服务')
      }
      if (payload.mode === 'pdf' && !payload.previewDigest?.trim()) throw new Error('PDF 导出缺少有效的预览摘要，请先执行导出预检后再导出')
      let pngBase64: string | null = null
      let pngTilesBase64: string[] = []
      let pdfHtml: string | null = null
      if (payload.mode === 'png') {
        if (doc.type === 'svg') {
          pngBase64 = await renderSvgToPngBase64(doc.content, 2)
        } else if (doc.type === 'chart') {
          const parsed = parseChartSpec(doc.content)
          if (!parsed.ok) {
            throw new Error(`图表配置校验失败：${parsed.error}`)
          }
          pngBase64 = await renderChartToPngBase64(parsed.value, 960, 540, 2)
        } else if (doc.type === 'image') {
          try {
            const parsed = JSON.parse(doc.content) as { pngBase64?: string }
            if (!parsed.pngBase64) throw new Error('图片作品缺少 PNG 像素数据')
            pngBase64 = parsed.pngBase64
          } catch (e) {
            throw new Error(e instanceof Error ? e.message : '图片作品内容无效，无法导出 PNG')
          }
        } else if (doc.type === 'html') {
          const domMeasured = await measureHtmlLayoutWithDom(doc.content, 390, 844)
          const metrics = await api.artifactPreviewMeasure(doc.content, 390, 844, 4096)
          const effectiveHeight = Math.max(domMeasured.fullHeight, metrics.fullHeight)
          const rendered = await renderHtmlLongScreenshotToPngBase64(
            doc.content,
            { width: metrics.viewportWidth, height: metrics.viewportHeight },
            effectiveHeight,
            {
              maxSingleHeight: 4096,
              allowTiled: Boolean(payload.allowTiledLongScreenshot),
            },
          )
          if (rendered.tiledWarning) {
            setVisualStatus(rendered.tiledWarning)
          }
          pngBase64 = rendered.pngBase64
          pngTilesBase64 = rendered.pngTilesBase64
        } else {
          throw new Error('PNG 导出仅支持 SVG、图表、图片或 HTML 作品')
        }
      } else if (payload.mode === 'pdf') {
        pdfHtml = payload.pdfHtml?.trim() ? payload.pdfHtml : await buildPdfHtmlForDoc(doc, payload.pageBreaks ?? [])
      }
      return onExportArtifact({
        conversationId: conversationId ?? doc.conversationId,
        artifactId: doc.id,
        versionId: doc.versionId,
        targetPath: payload.targetPath,
        mode: payload.mode,
        allowOverwrite: payload.allowOverwrite,
        sourcesFormat: payload.sourcesFormat,
        acknowledgeRawUntrusted: payload.acknowledgeRawUntrusted,
        pngBase64,
        pngTilesBase64,
        pdfHtml,
        previewDigest: payload.previewDigest ?? null,
        previewPageBreaks: payload.pageBreaks ?? [],
        knownLocalPaths: collectLocalAssetRefs(doc.content),
      })
    },
    [buildPdfHtmlForDoc, conversationId, onExportArtifact],
  )

  const openExportDialogWithMode = useCallback((initialMode: ArtifactExportMode | null = null) => {
    setExportMenuOpen(false)
    setExportInitialMode(initialMode)
    setExportError(null)
    setExportResult(null)
    setExportOpen(true)
  }, [])

  const handleQuickExport = useCallback(
    async (mode: ArtifactExportMode) => {
      setExportMenuOpen(false)
      if (!displayed) return
      if (draftDirty || !onExportArtifact || !onPickSavePath) {
        openExportDialogWithMode(mode)
        return
      }
      const ext = defaultExtForMode(displayed.type, mode, displayed.language)
      const suggestedName = suggestedExportFileName(displayed, mode)
      const selection = await onPickSavePath(suggestedName, ext)
      if (!selection) return
      setQuickExporting(true)
      setQuickExportNotice(null)
      try {
        let pageBreaks: number[] = []
        let previewDigest: string | null = null
        let pdfHtml: string | null = null
        if (mode === 'pdf') {
          // Quick PDF export must generate the printable HTML first, obtain a fresh preview
          // digest bound to that exact HTML/breaks, and submit the same HTML for export.
          pdfHtml = await buildPdfHtmlForDoc(displayed, [])
          const preview = await requestFreshExportPreview(api, displayed, 'pdf', [], pdfHtml)
          pageBreaks = preview.pageBreaks
          previewDigest = preview.digest
        }
        const res = await executeExportPayload(displayed, {
          mode,
          targetPath: selection.path,
          allowOverwrite: selection.overwriteConfirmed,
          sourcesFormat: 'none',
          acknowledgeRawUntrusted: false,
          pageBreaks,
          previewDigest,
          pdfHtml,
        })
        setQuickExportNotice({ kind: 'success', message: `已导出至 ${res.path}` })
      } catch (err) {
        setQuickExportNotice({
          kind: 'error',
          message: err instanceof Error ? err.message : String(err),
        })
      } finally {
        setQuickExporting(false)
      }
    },
    [
      buildPdfHtmlForDoc,
      displayed,
      draftDirty,
      executeExportPayload,
      onExportArtifact,
      onPickSavePath,
      openExportDialogWithMode,
    ],
  )

  const handleCopyArtifactSource = useCallback(() => {
    if (!displayed) return
    void navigator.clipboard
      .writeText(displayed.content)
      .then(() => {
        setExportCopied(true)
        window.setTimeout(() => setExportCopied(false), 1500)
        setExportMenuOpen(false)
      })
      .catch(() => {})
  }, [displayed])

  const handleExportSubmit = async (payload: ExportSubmitPayload) => {
    if (!displayed) { setExportError('当前环境尚未接入导出服务'); return }
    setExporting(true)
    setExportError(null)
    setExportResult(null)
    try {
      const res = await executeExportPayload(displayed, payload)
      setExportResult(res)
    } catch (err) {
      setExportError(err instanceof Error ? err.message : String(err))
    } finally {
      setExporting(false)
    }
  }

  const pendingProposals = useMemo(
    () => proposals.filter((p) => p.artifactId === active?.id && (p.status === 'pending' || p.status === 'stale')),
    [proposals, active?.id],
  )

  const previewDoc = displayed
    ?? (lastValidPreviewDoc && (lastValidPreviewDoc.type === 'chart' || lastValidPreviewDoc.type === 'composition')
      ? lastValidPreviewDoc
      : null)
  const canManualRetryPreview = !!previewDoc && (previewDoc.type === 'html' || previewDoc.type === 'svg')
  const snap = recovery?.snapshot ?? null
  const isDataPhase = snap ? (snap.phase === 'list' || snap.phase === 'content') : false
  const dataLoadSlow = Boolean(isDataPhase && snap?.stage === 'slow')
  const showDataRetry = Boolean(dataLoadSlow || (isDataPhase && snap?.stage === 'loading' && !snap.retryDisabled))
  const retryDisabled = Boolean(snap?.retryDisabled)
  const previewRetryDisabled = Boolean(retryDisabled || isDataPhase)
  const previewAttemptKey = previewDoc
    ? `${conversationId ?? 'none'}:${previewDoc.id}:${
        previewDoc.type === 'image' ? 'image' : previewDoc.versionId
      }:${snap?.iframeGeneration ?? 0}`
    : null
  const errorBoundaryResetKey = snap?.errorBoundaryResetKey ?? previewAttemptKey

  // Start preview cleanly if the user toggles back from code mode after an idle save.
  useEffect(() => {
    if (!recovery || sourceMode || !displayed) return
    if (displayed.type !== 'html' && displayed.type !== 'svg') return
    if (recovery.snapshot.stage === 'idle' && recovery.snapshot.phase === 'none') {
      recovery.onEnsurePreview()
    }
  }, [recovery, sourceMode, displayed])

  const handleRequestPreviewRetry = useCallback(() => {
    if (!previewDoc || !canManualRetryPreview || !recovery) return
    if (previewDoc.type === 'svg') {
      setSourceMode(false)
    }
    recovery.onRequestRetry()
  }, [previewDoc, canManualRetryPreview, recovery])

  const managedPreview: ManagedPreviewState | undefined = recovery
    ? {
        stage: recovery.snapshot.stage,
        phase: recovery.snapshot.phase,
        statusText: recovery.snapshot.statusText,
        errorMessage: recovery.snapshot.errorMessage,
        previewSrc: recovery.snapshot.previewSrc,
        previewSrcDoc: recovery.snapshot.previewSrcDoc,
        displayedContent: recovery.snapshot.displayedContent,
        canContinueWaiting: recovery.snapshot.canContinueWaiting,
        retryDisabled: recovery.snapshot.retryDisabled,
        currentAttempt: recovery.snapshot.currentAttempt,
        displayedAttempt: recovery.snapshot.displayedAttempt,
        onContinueWaiting: recovery.onContinueWaiting,
        onIframeLoad: recovery.onIframeLoad,
        onSanitizeError: recovery.onRenderError,
      }
    : undefined

  const iconBtnClass = cn(
    'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press',
    'hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active',
    controlSquare.xs,
  )

  return (
    <section
      aria-label="作品展示页"
      style={expanded ? { width: '100%', minWidth: 0 } : style}
      className="artifact-panel-shell flex h-full min-w-0 shrink-0 flex-col bg-workspace-panel"
    >
      {/* Independent Artifact panel toolbar below global titlebar */}
      <header className="artifact-panel-header flex h-(--layout-header) shrink-0 items-center justify-between gap-2 border-b border-workspace-divider px-3 select-none">
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          {!isEmptyCanvas && active && (
            <div ref={titleWrapRef} className="relative min-w-0 max-w-full">
              <button
                ref={titleBtnRef}
                type="button"
                aria-label="切换作品"
                title="切换作品"
                aria-haspopup="menu"
                aria-expanded={titleMenuOpen}
                onClick={() => {
                  setHistoryMenuOpen(false)
                  setExportMenuOpen(false)
                  setTitleMenuOpen((v) => !v)
                }}
                className="artifact-panel-title-btn flex h-(--control-xs) max-w-full min-w-0 items-center gap-1.5 overflow-hidden rounded-control px-2 text-sm font-medium text-foreground motion-press hover:bg-tonal-hover active:bg-tonal-active"
              >
                <ArtifactTypeGlyph type={active.type} className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} />
                <span className="truncate">{displayed?.title ?? active.title}</span>
                <CaretDownIcon
                  className={cn(iconSize.xs, 'shrink-0 text-muted-foreground transition-transform', titleMenuOpen && 'rotate-180')}
                  aria-hidden="true"
                />
              </button>
              <AnimatedPopoverMenu
                open={titleMenuOpen}
                placement="bottom"
                role="menu"
                aria-label="本会话作品"
                onKeyDown={(e) => {
                  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                    e.preventDefault()
                    const next = e.key === 'ArrowDown'
                      ? (titleFocusIdx + 1) % artifacts.length
                      : (titleFocusIdx - 1 + artifacts.length) % artifacts.length
                    setTitleFocusIdx(next)
                    titleItemRefs.current[next]?.focus()
                  }
                }}
                className={cn(FLOATING_MENU_PANEL, 'absolute top-full left-0 z-dropdown mt-(--menu-offset) w-72 max-w-[calc(100vw-2rem)]')}
              >
                {artifacts.map((item, idx) => (
                  <button
                    key={item.id}
                    ref={(el) => { titleItemRefs.current[idx] = el }}
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setTitleMenuOpen(false)
                      if (item.id !== active.id) requestLeave(() => onSelect(item.id))
                    }}
                    className={cn(
                      MENU_OPTION_BASE,
                      'justify-between',
                      item.id === active.id && 'bg-tonal-selected font-medium',
                      titleFocusIdx === idx && MENU_OPTION_FOCUSED,
                    )}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <ArtifactTypeGlyph type={item.type} className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} />
                      <span className="truncate">{item.title}</span>
                    </span>
                    <span className="shrink-0 text-xs text-muted-foreground">{formatTime(item.updatedAt)}</span>
                  </button>
                ))}
              </AnimatedPopoverMenu>
            </div>
          )}
        </div>

        <div className="artifact-panel-actions flex h-full shrink-0 items-center gap-1">
          {!isEmptyCanvas && displayed && (
            <>
              {agentStreaming && (
                <span
                  role="status"
                  className="inline-flex shrink-0 items-center gap-1 rounded-pill bg-warning-soft px-2 py-0.5 text-xs text-warning"
                  title="左侧 Agent 正在构思或更新作品"
                >
                  <SparkleIcon className={cn(iconSize.xs, 'animate-pulse')} aria-hidden="true" />
                  <span>构思中…</span>
                </span>
              )}
              {editingCurrent && !draftDirty && displayed.type==='composition' && displayed.parentVersionId && (
                <button className="artifact-compact-text-btn rounded-control px-2 text-sm hover:bg-tonal-hover" disabled={!!revertingId}
                  title="撤销本轮修改并保留历史" onClick={()=>{if(displayed.parentVersionId)void revert(displayed.parentVersionId)}}>撤销</button>
              )}
              <div ref={historyWrapRef} className="relative">
                <button
                  ref={historyBtnRef}
                  type="button"
                  aria-label="版本历史"
                  title="版本历史"
                  aria-haspopup="menu"
                  aria-expanded={historyMenuOpen}
                  onClick={() => {
                    setTitleMenuOpen(false)
                    setExportMenuOpen(false)
                    setHistoryMenuOpen((v) => !v)
                  }}
                  className="artifact-compact-text-btn inline-flex h-(--control-xs) items-center gap-1 rounded-control px-2 font-mono text-xs text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active"
                >
                  <span>v{displayed.versionNumber}</span>
                  <CaretDownIcon
                    className={cn(iconSize.xs, 'transition-transform', historyMenuOpen && 'rotate-180')}
                    aria-hidden="true"
                  />
                </button>
                <AnimatedPopoverMenu
                  open={historyMenuOpen}
                  placement="bottom"
                  role="menu"
                  aria-label="历史版本"
                  onKeyDown={(e) => {
                    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                      e.preventDefault()
                      const next = e.key === 'ArrowDown'
                        ? (historyFocusIdx + 1) % versions.length
                        : (historyFocusIdx - 1 + versions.length) % versions.length
                      setHistoryFocusIdx(next)
                      historyItemRefs.current[next]?.focus()
                    }
                  }}
                  className={cn(FLOATING_MENU_PANEL, 'absolute top-full right-0 z-dropdown mt-(--menu-offset) max-h-(--menu-max-height) w-72 overflow-y-auto')}
                >
                  {versions.map((ver, idx) => {
                    const isCurrent = ver.id === current?.versionId
                    const isSelected = ver.id === displayed.versionId
                    return (
                      <button
                        key={ver.id}
                        ref={(el) => { historyItemRefs.current[idx] = el }}
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setHistoryMenuOpen(false)
                          if (ver.id !== displayed.versionId) {
                            requestLeave(() => onSelectVersion(ver.id))
                          }
                        }}
                        className={cn(
                          MENU_OPTION_BASE,
                          'flex-col items-stretch gap-0.5 py-2',
                          isSelected && 'bg-tonal-selected',
                          historyFocusIdx === idx && MENU_OPTION_FOCUSED,
                        )}
                      >
                        <div className="flex items-center justify-between gap-2 text-xs">
                          <span className="flex items-center gap-1 font-medium text-foreground">
                            {ver.source === 'agent'
                              ? <RobotIcon className={cn(iconSize.xs, 'text-muted-foreground')} aria-label="Agent" />
                              : <UserIcon className={cn(iconSize.xs, 'text-accent')} aria-label="用户手动修改" />}
                            v{ver.versionNumber}{ver.label ? ` · ${ver.label}` : ''} · {isCurrent ? '当前版本' : ver.source === 'agent' ? 'Agent' : '用户'}
                            {ver.milestone && (
                              <StarIcon className={cn(iconSize.xs, 'text-warning')} aria-label="里程碑版本" />
                            )}
                          </span>
                          <span className="flex items-center gap-1 text-muted-foreground tabular-nums">
                            {conversationId && displayed && (
                              <>
                                <span
                                  role="button"
                                  tabIndex={0}
                                  aria-label="从此版本派生分支"
                                  title="从此版本派生新方案分支"
                                  onClick={(ev) => {
                                    ev.stopPropagation()
                                    if (!conversationId) return
                                    void api
                                      .artifactRead(displayed.id, ver.id)
                                      .then((sourceDoc) =>
                                        api.artifactBranch(
                                          conversationId,
                                          displayed.id,
                                          ver.id,
                                          sourceDoc.content,
                                          `v${ver.versionNumber}-分支`,
                                        ),
                                      )
                                      .then((b) => {
                                        setBranchNotice(`已从 v${ver.versionNumber} 派生分支 v${b.versionNumber}`)
                                        onRetryLoad()
                                      })
                                      .catch((e) =>
                                        setBranchNotice(e instanceof Error ? e.message : '派生分支失败'),
                                      )
                                  }}
                                  onKeyDown={(ev) => {
                                    if (ev.key === 'Enter' || ev.key === ' ') {
                                      ev.preventDefault()
                                      ev.stopPropagation()
                                      if (!conversationId) return
                                      void api
                                        .artifactRead(displayed.id, ver.id)
                                        .then((sourceDoc) =>
                                          api.artifactBranch(
                                            conversationId,
                                            displayed.id,
                                            ver.id,
                                            sourceDoc.content,
                                            `v${ver.versionNumber}-分支`,
                                          ),
                                        )
                                        .then((b) => {
                                          setBranchNotice(`已从 v${ver.versionNumber} 派生分支 v${b.versionNumber}`)
                                          onRetryLoad()
                                        })
                                        .catch((e) =>
                                          setBranchNotice(e instanceof Error ? e.message : '派生分支失败'),
                                        )
                                    }
                                  }}
                                  className="inline-flex items-center rounded-sm px-1 text-muted-foreground hover:bg-tonal-hover hover:text-foreground"
                                >
                                  分支
                                </span>
                                <span
                                  role="button"
                                  tabIndex={0}
                                  aria-label={ver.milestone ? '取消里程碑标星' : '标记为里程碑'}
                                  onClick={(ev) => {
                                    ev.stopPropagation()
                                    void api
                                      .artifactSetVersionMeta(
                                        conversationId,
                                        displayed.id,
                                        ver.id,
                                        null,
                                        false,
                                        !ver.milestone,
                                      )
                                      .then(() => onRetryLoad())
                                      .catch((e) =>
                                        setBranchNotice(e instanceof Error ? e.message : '里程碑更新失败'),
                                      )
                                  }}
                                  onKeyDown={(ev) => {
                                    if (ev.key === 'Enter' || ev.key === ' ') {
                                      ev.preventDefault()
                                      ev.stopPropagation()
                                      void api
                                        .artifactSetVersionMeta(
                                          conversationId,
                                          displayed.id,
                                          ver.id,
                                          null,
                                          false,
                                          !ver.milestone,
                                        )
                                        .then(() => onRetryLoad())
                                        .catch((e) =>
                                          setBranchNotice(e instanceof Error ? e.message : '里程碑更新失败'),
                                        )
                                    }
                                  }}
                                  className="inline-flex items-center rounded-sm p-0.5 hover:bg-tonal-hover"
                                >
                                  <StarIcon
                                    className={cn(iconSize.xs, ver.milestone ? 'text-warning' : 'text-muted-foreground')}
                                    aria-hidden="true"
                                  />
                                </span>
                              </>
                            )}
                            {new Date(ver.createdAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}
                            {isSelected && <CheckIcon className={iconSize.xs} aria-hidden="true" />}
                          </span>
                        </div>
                        {(ver.changeSummary || ver.title) && (
                          <div className="truncate text-xs text-muted-foreground">
                            {ver.changeSummary ?? ver.title}
                          </div>
                        )}
                      </button>
                    )
                  })}
                  {currentIsUserVersion && (
                    <p className="px-3 py-2 text-xs text-muted-foreground">
                      当前为你手动保存的 v{current?.versionNumber}，Agent 续改将基于此版本。
                    </p>
                  )}
                  {conversationId && displayed && (
                    <div className="flex items-center gap-1.5 border-t border-border px-3 py-2">
                      <input
                        type="text"
                        value={versionLabelDraft}
                        onChange={(e) => setVersionLabelDraft(e.target.value)}
                        placeholder={`为 v${displayed.versionNumber} 命名版本…`}
                        aria-label="版本命名"
                        className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 text-xs text-foreground"
                      />
                      <button
                        type="button"
                        disabled={!versionLabelDraft.trim()}
                        onClick={() => {
                          if (!conversationId) return
                          void api
                            .artifactSetVersionMeta(
                              conversationId,
                              displayed.id,
                              displayed.versionId,
                              versionLabelDraft.trim(),
                              false,
                              null,
                            )
                            .then(() => {
                              setBranchNotice(`已命名 v${displayed.versionNumber}`)
                              onRetryLoad()
                            })
                            .catch((e) =>
                              setBranchNotice(e instanceof Error ? e.message : '版本命名失败'),
                            )
                        }}
                        className={buttonClass('tonal', 'sm')}
                      >
                        保存命名
                      </button>
                      {versions.find((v) => v.id === displayed.versionId)?.label && (
                        <button
                          type="button"
                          onClick={() => {
                            if (!conversationId) return
                            void api
                              .artifactSetVersionMeta(
                                conversationId,
                                displayed.id,
                                displayed.versionId,
                                null,
                                true,
                                null,
                              )
                              .then(() => onRetryLoad())
                              .catch((e) =>
                                setBranchNotice(e instanceof Error ? e.message : '清除命名失败'),
                              )
                          }}
                          className={buttonClass('ghost', 'sm')}
                        >
                          清除
                        </button>
                      )}
                    </div>
                  )}
                </AnimatedPopoverMenu>
              </div>

              <SegmentedControl
                aria-label="视图模式"
                size="sm"
                value={sourceMode ? 'code' : 'preview'}
                onChange={(next) => setSourceMode(next === 'code')}
                options={displayed.type === 'webapp' ? WEBAPP_VIEW_MODE_OPTIONS : VIEW_MODE_OPTIONS}
              />

              {canManualRetryPreview && recovery && (
                <button
                  type="button"
                  disabled={previewRetryDisabled}
                  onClick={handleRequestPreviewRetry}
                  aria-label="重新预览"
                  title={
                    isDataPhase
                      ? (snap?.stage === 'error' ? '请先重试读取目标版本' : '正在加载')
                      : retryDisabled
                        ? '正在加载'
                        : '重新预览当前版本'
                  }
                  className={cn(iconBtnClass, previewRetryDisabled && 'cursor-not-allowed opacity-(--opacity-disabled)')}
                >
                  <ArrowClockwiseIcon className={cn(iconSize.sm, retryDisabled && !isDataPhase && 'motion-safe:animate-spin')} aria-hidden="true" />
                </button>
              )}

              {displayed.type !== 'webapp' && versions.length >= 2 && onCompareVersions && (
                <button
                  type="button"
                  onClick={openCompare}
                  aria-label="版本对比"
                  title="版本对比"
                  className={iconBtnClass}
                >
                  <ArrowsLeftRightIcon className={iconSize.sm} aria-hidden="true" />
                </button>
              )}

              {displayed.type !== 'webapp' && onExportArtifact && (
                <div ref={exportWrapRef} className="relative">
                  <button
                    ref={exportBtnRef}
                    type="button"
                    disabled={quickExporting}
                    onClick={() => {
                      setTitleMenuOpen(false)
                      setHistoryMenuOpen(false)
                      setExportMenuOpen((v) => !v)
                    }}
                    aria-label="导出作品"
                    title={quickExporting ? '正在导出…' : '导出作品'}
                    aria-haspopup="menu"
                    aria-expanded={exportMenuOpen}
                    className={cn(iconBtnClass, exportMenuOpen && 'bg-tonal-selected text-foreground')}
                  >
                    <DownloadSimpleIcon className={iconSize.sm} aria-hidden="true" />
                  </button>
                  <AnimatedPopoverMenu
                    open={exportMenuOpen}
                    placement="bottom"
                    role="menu"
                    aria-label="导出选项"
                    className={cn(FLOATING_MENU_PANEL, 'absolute top-full right-0 z-dropdown mt-(--menu-offset) w-52')}
                  >
                    {displayed.type === 'composition' && (
                      <button
                        type="button"
                        role="menuitem"
                        disabled={quickExporting}
                        onClick={() => void handleQuickExport('pdf')}
                        className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                      >
                        <FilePdfIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                        <span>{quickExporting ? '正在生成 PDF…' : '导出为 PDF (.pdf)'}</span>
                      </button>
                    )}

                    {displayed.type === 'markdown' && (
                      <>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={quickExporting}
                          onClick={() => void handleQuickExport('raw')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <FileTextIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          <span>导出 Markdown (.md)</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={handleCopyArtifactSource}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          {exportCopied ? (
                            <CheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
                          ) : (
                            <CopyIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          )}
                          <span>{exportCopied ? '已复制源码' : '复制 Markdown 源码'}</span>
                        </button>
                      </>
                    )}

                    {displayed.type === 'code' && (
                      <>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={quickExporting}
                          onClick={() => void handleQuickExport('raw')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <FileCodeIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          <span>
                            导出源码 (.{defaultExtForMode(displayed.type, 'raw', displayed.language)})
                          </span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={handleCopyArtifactSource}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          {exportCopied ? (
                            <CheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
                          ) : (
                            <CopyIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          )}
                          <span>{exportCopied ? '已复制代码' : '复制代码'}</span>
                        </button>
                      </>
                    )}

                    {displayed.type === 'html' && (
                      <>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={quickExporting}
                          onClick={() => void handleQuickExport('safeStatic')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <ShieldCheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
                          <span>导出安全静态 HTML</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={() => openExportDialogWithMode('raw')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <FileHtmlIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          <span>导出原始 HTML（需确认）</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={handleCopyArtifactSource}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          {exportCopied ? (
                            <CheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
                          ) : (
                            <CopyIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          )}
                          <span>{exportCopied ? '已复制代码' : '复制 HTML 代码'}</span>
                        </button>
                      </>
                    )}

                    {displayed.type === 'svg' && (
                      <>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={quickExporting}
                          onClick={() => void handleQuickExport('safeStatic')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <ShieldCheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
                          <span>导出安全静态 SVG</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={quickExporting}
                          onClick={() => void handleQuickExport('png')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <ImageIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          <span>{quickExporting ? '正在生成 PNG…' : '导出高清 PNG (2x)'}</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={() => openExportDialogWithMode('raw')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <FileSvgIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          <span>导出原始 SVG（需确认）</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={handleCopyArtifactSource}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          {exportCopied ? (
                            <CheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
                          ) : (
                            <CopyIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          )}
                          <span>{exportCopied ? '已复制代码' : '复制 SVG 代码'}</span>
                        </button>
                      </>
                    )}

                    {displayed.type === 'chart' && (
                      <>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={quickExporting}
                          onClick={() => void handleQuickExport('png')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <ImageIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          <span>{quickExporting ? '正在生成 PNG…' : '导出高清 PNG (2x)'}</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          disabled={quickExporting}
                          onClick={() => void handleQuickExport('raw')}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          <FileCodeIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          <span>导出图表 JSON (.json)</span>
                        </button>
                        <button
                          type="button"
                          role="menuitem"
                          onClick={handleCopyArtifactSource}
                          className={cn(MENU_OPTION_BASE, 'hover:bg-tonal-hover')}
                        >
                          {exportCopied ? (
                            <CheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
                          ) : (
                            <CopyIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                          )}
                          <span>{exportCopied ? '已复制 JSON' : '复制图表 JSON'}</span>
                        </button>
                      </>
                    )}

                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => openExportDialogWithMode(null)}
                      className={cn(MENU_OPTION_BASE, 'mt-0.5 border-t border-border/70 pt-2 text-muted-foreground hover:bg-tonal-hover hover:text-foreground')}
                    >
                      <DownloadSimpleIcon className={cn(iconSize.sm, 'shrink-0')} aria-hidden="true" />
                      <span>更多导出选项…</span>
                    </button>
                  </AnimatedPopoverMenu>
                </div>
              )}

              <button
                type="button"
                onClick={() => persistTabLayout(effectiveTabIds, pinnedTabs, splitTabs, !tabStripExpanded)}
                aria-label={tabStripExpanded ? '收起画布标签栏' : '展开画布标签栏'}
                aria-expanded={tabStripExpanded}
                title={tabStripExpanded ? '收起画布标签栏' : '展开画布标签栏'}
                className={cn(
                  'artifact-compact-text-btn inline-flex h-(--control-xs) items-center gap-1 rounded-control px-2 text-xs motion-press hover:bg-tonal-hover',
                  tabStripExpanded ? 'bg-tonal-selected text-foreground' : 'text-muted-foreground',
                )}
              >
                <span>标签({effectiveTabIds.length})</span>
              </button>

              <button
                type="button"
                onClick={onToggleExpand}
                aria-label={expanded ? '退出全屏展开' : '全屏展开面板'}
                title={expanded ? '退出全屏展开' : '全屏展开面板'}
                className={iconBtnClass}
              >
                {expanded ? (
                  <ArrowsInSimpleIcon className={iconSize.sm} aria-hidden="true" />
                ) : (
                  <ArrowsOutSimpleIcon className={iconSize.sm} aria-hidden="true" />
                )}
              </button>
            </>
          )}

          {conversationId && (
            <WebAppImportButton
              conversationId={conversationId}
              onImported={(doc) => requestLeave(() => handleSelectArtifact(doc))}
              compact
              className={iconBtnClass}
            />
          )}

          <button
            type="button"
            onClick={() => requestLeave(() => { setPreviewClosed(true); onClose() })}
            aria-label="关闭画布"
            title="关闭画布"
            className={iconBtnClass}
          >
            <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
          </button>
        </div>
      </header>

      {/* B01: Collapsible Canvas Tab Strip (default collapsed per spec) */}
      {tabStripExpanded && !isEmptyCanvas && (
        <div
          role="tablist"
          aria-label="画布标签栏"
          className="flex shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-workspace-divider bg-tonal/40 px-3 py-1.5 text-xs"
        >
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1">
            {effectiveTabIds.map((tid, idx) => {
              const item = artifacts.find((a) => a.id === tid)
              const isPinned = pinnedTabs.includes(tid)
              const isActive = tid === activeId
              return (
                <div
                  key={tid}
                  role="tab"
                  aria-selected={isActive}
                  draggable
                  onDragStart={(e) => { e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', tid); setDragTabId(tid) }}
                  onDragOver={(e) => { if (dragTabId) e.preventDefault() }}
                  onDrop={(e) => { e.preventDefault(); const source = e.dataTransfer.getData('text/plain') || dragTabId || ''; if (source && source !== tid) { persistTabLayout(reorderTabIds(effectiveTabIds, source, tid), pinnedTabs, splitTabs, true) } setDragTabId(null) }}
                  onDragEnd={() => setDragTabId(null)}
                  className={cn(
                    'inline-flex items-center gap-1 rounded-control border px-2 py-1',
                    isActive
                      ? 'border-accent bg-surface font-medium text-foreground'
                      : 'border-border bg-tonal/60 text-muted-foreground hover:text-foreground',
                  )}
                >
                  <button
                    type="button"
                    onClick={() => {
                      if (item && item.id !== activeId) requestLeave(() => onSelect(item.id))
                    }}
                    className="max-w-32 truncate text-left"
                  >
                    {isPinned ? '★ ' : ''}
                    {item ? item.title : `已缺失(${tid.slice(0, 6)})`}
                  </button>
                  <button
                    type="button"
                    aria-label={isPinned ? '取消固定标签' : '固定标签'}
                    title={isPinned ? '取消固定' : '固定标签'}
                    onClick={() => {
                      const nextPinned = isPinned
                        ? pinnedTabs.filter((id) => id !== tid)
                        : [...pinnedTabs, tid]
                      persistTabLayout(effectiveTabIds, nextPinned, splitTabs, true)
                    }}
                    className="rounded-sm px-0.5 text-muted-foreground hover:text-foreground"
                  >
                    {isPinned ? '解固' : '固定'}
                  </button>
                  {idx > 0 && (
                    <button
                      type="button"
                      aria-label="左移标签"
                      onClick={() => {
                        const next = [...effectiveTabIds]
                        ;[next[idx - 1], next[idx]] = [next[idx], next[idx - 1]]
                        persistTabLayout(next, pinnedTabs, splitTabs, true)
                      }}
                      className="rounded-sm px-0.5 text-muted-foreground hover:text-foreground"
                    >
                      ←
                    </button>
                  )}
                  {!item && (
                    <button
                      type="button"
                      aria-label="关闭缺失标签"
                      onClick={() => {
                        const next = effectiveTabIds.filter((id) => id !== tid)
                        persistTabLayout(next, pinnedTabs.filter((id) => id !== tid), splitTabs, true)
                      }}
                      className="rounded-sm px-0.5 text-danger hover:bg-danger-soft"
                    >
                      ×
                    </button>
                  )}
                </div>
              )
            })}
          </div>
          <button
            type="button"
            onClick={() => persistTabLayout(effectiveTabIds, pinnedTabs, !splitTabs, true)}
            className={buttonClass(splitTabs ? 'primary' : 'ghost', 'sm')}
          >
            {splitTabs ? '退出并排' : '并排对比'}
          </button>
        </div>
      )}

      {splitTabs && effectiveTabIds.length >= 2 && (
        <div
          aria-label="并排画布次栏"
          className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-tonal/40 px-3 py-1.5 text-2xs text-foreground"
        >
          {(() => {
            const secondaryId = effectiveTabIds.find((id) => id !== activeId) ?? effectiveTabIds[0]
            const secondary = artifacts.find((a) => a.id === secondaryId)
            return secondary ? (
              <>
                <span className="truncate font-medium">
                  并排作品：{secondary.title} ({artifactTypeLabel(secondary.type)})
                </span>
                <button
                  type="button"
                  onClick={() => onSelect(secondary.id)}
                  className={buttonClass('ghost', 'sm')}
                >
                  切换至主视图
                </button>
              </>
            ) : (
              <span className="text-muted-foreground">次栏作品已删除，可点击标签关闭</span>
            )
          })()}
        </div>
      )}

      {branchNotice && (
        <div role="status" className="flex items-center justify-between gap-2 border-b border-border bg-tonal px-3 py-1 text-xs text-foreground">
          <span>{branchNotice}</span>
          <button type="button" onClick={() => setBranchNotice(null)} className="text-muted-foreground hover:text-foreground">
            关闭
          </button>
        </div>
      )}

      {/* Truly blank canvas when confirmed empty */}
      {isEmptyCanvas ? (
        <div className="min-h-0 flex-1 bg-workspace-panel" />
      ) : loading && !displayed ? (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 bg-workspace-panel p-6 text-center" aria-busy="true">
          <p role="status" className="text-sm text-muted-foreground">
            {dataLoadSlow ? '仍在等待' : '正在加载'}
          </p>
          {showDataRetry && (
            <>
              <p className="text-xs text-muted-foreground">源码暂不可用</p>
              <div className="flex flex-wrap items-center justify-center gap-2">
                {dataLoadSlow && recovery && (
                  <button type="button" onClick={recovery.onContinueWaiting} className={buttonClass('ghost', 'sm')}>
                    继续等待
                  </button>
                )}
                <button
                  type="button"
                  disabled={retryDisabled}
                  onClick={onRetryLoad}
                  className={buttonClass('tonal', 'sm')}
                >
                  重试加载
                </button>
              </div>
            </>
          )}
        </div>
      ) : error && !displayed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 bg-workspace-panel p-6 text-center">
          <p role="alert" className="text-sm text-danger">{error}</p>
          <p className="text-xs text-muted-foreground">源码暂不可用</p>
          <button
            type="button"
            disabled={retryDisabled}
            onClick={onRetryLoad}
            className={buttonClass('tonal', 'sm')}
          >
            重试加载
          </button>
        </div>
      ) : (
        <>
          {/* Historical read-only banner */}
          <AnimatePresence initial={false}>
            {viewingHistorical && current && displayed && (
              <motion.div
                key="historical-banner"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto', transition: TRANSITION_FAST }}
                exit={{ opacity: 0, height: 0, transition: { duration: DURATION_FAST, ease: EASE_IN } }}
                role="status"
                className="overflow-hidden border-b border-border bg-tonal"
              >
                <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 px-4 py-2 text-xs text-foreground">
                  <span className="inline-flex items-center gap-1.5">
                    <ClockCounterClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                    正在查看 v{displayed.versionNumber}
                  </span>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => onSelectVersion(current.versionId)}
                      className={buttonClass('ghost', 'sm')}
                    >
                      返回最新（v{current.versionNumber}）
                    </button>
                    <button
                      type="button"
                      disabled={revertingId !== null}
                      onClick={() => void revert(displayed.versionId)}
                      className={buttonClass('primary', 'sm')}
                    >
                      <ArrowCounterClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                      {revertingId === displayed.versionId ? '恢复中…' : '恢复此版'}
                    </button>
                  </div>
                </div>
              </motion.div>
            )}
          </AnimatePresence>

          {/* New version notification while editing or viewing history */}
          <AnimatePresence initial={false}>
            {staleConflict && current && (
              <motion.div
                key="stale-conflict-banner"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto', transition: TRANSITION_FAST }}
                exit={{ opacity: 0, height: 0, transition: { duration: DURATION_FAST, ease: EASE_IN } }}
                role="alert"
                className="overflow-hidden border-b border-warning-border bg-warning-soft"
              >
                <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 px-4 py-2 text-xs text-warning">
                  <span className="inline-flex items-center gap-1.5">
                    <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
                    已有新版本 v{current.versionNumber}，你的草稿已保留。
                  </span>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => {
                        setDraftContent(current.content)
                        setDraftTitle(current.title)
                        setBaseContent(current.content)
                        setBaseTitle(current.title)
                        setBaseVersionId(current.versionId)
                        setStaleConflict(false)
                        setSaveError(null)
                        setSaveState('idle')
                        onSelectVersion(current.versionId)
                      }}
                      className={buttonClass('tonal', 'sm')}
                    >
                      载入最新
                    </button>
                    <button
                      type="button"
                      onClick={() => void flushSave(true)}
                      className={buttonClass('primary', 'sm')}
                    >
                      保存草稿
                    </button>
                  </div>
                </div>
              </motion.div>
            )}
          </AnimatePresence>

          {loading && displayed && (
            <div role="status" className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-tonal/80 px-4 py-1.5 text-xs text-muted-foreground">
              <span className="inline-flex items-center gap-2">
                <span className="size-(--status-dot) rounded-pill bg-accent motion-safe:animate-pulse" aria-hidden="true" />
                <span>{dataLoadSlow ? '仍在等待' : '正在加载'}</span>
              </span>
              {showDataRetry && (
                <div className="flex shrink-0 items-center gap-1.5">
                  {dataLoadSlow && recovery && (
                    <button type="button" onClick={recovery.onContinueWaiting} className={buttonClass('ghost', 'sm', 'h-6 px-2 text-xs')}>
                      继续等待
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={retryDisabled}
                    onClick={onRetryLoad}
                    className={buttonClass('tonal', 'sm', 'h-6 shrink-0 px-2 text-xs')}
                  >
                    重试加载
                  </button>
                </div>
              )}
            </div>
          )}

          {error && displayed && (
            <div role="alert" className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-danger-soft px-4 py-1.5 text-xs text-danger">
              <span className="min-w-0 flex-1 break-words">{error}</span>
              <button
                type="button"
                disabled={retryDisabled}
                onClick={onRetryLoad}
                className={buttonClass('tonal', 'sm', 'h-6 shrink-0 px-2 text-xs')}
              >
                重试加载
              </button>
            </div>
          )}

          {quickExportNotice && (
            <div
              role={quickExportNotice.kind === 'error' ? 'alert' : 'status'}
              className={cn(
                'flex items-center justify-between gap-2 border-b px-4 py-1.5 text-xs',
                quickExportNotice.kind === 'error'
                  ? 'border-border bg-danger-soft text-danger'
                  : 'border-success-border bg-success-soft text-success',
              )}
            >
              <span className="min-w-0 flex-1 truncate font-mono">{quickExportNotice.message}</span>
              <button
                type="button"
                aria-label="关闭导出提示"
                onClick={() => setQuickExportNotice(null)}
                className="shrink-0 rounded-sm p-0.5 hover:bg-tonal-hover"
              >
                <XIcon className={iconSize.xs} aria-hidden="true" />
              </button>
            </div>
          )}

          {/* Collapsible C01-C04 Visual Editing & Region Annotation Studio */}
          {editingCurrent && current && conversationId && (
            <div className="border-b border-border bg-tonal/40 px-4 py-1.5 text-xs">
              <div className="flex items-center justify-between gap-2">
                <button
                  type="button"
                  onClick={() => setVisualEditOpen((v) => !v)}
                  className="font-medium text-muted-foreground hover:text-foreground"
                >
                  {visualEditOpen ? '收起可视化编辑与批注' : '可视化编辑与区域批注'}
                </button>
                {visualStatus && <span className="truncate text-muted-foreground">{visualStatus}</span>}
              </div>
              {visualEditOpen && (
                <div className="mt-2 flex flex-col gap-2">
                  {current.type === 'composition' && (
                    <div className="flex flex-col gap-1.5">
                      {effectiveVisualNodeIds.length > 0 && (
                        <div className="flex flex-wrap items-center gap-1 text-xs">
                          <span className="text-muted-foreground">已选节点：</span>
                          {effectiveVisualNodeIds.map((nid) => (
                            <span
                              key={nid}
                              className="rounded-chip bg-accent-soft px-1.5 py-0.5 font-mono text-accent-strong"
                            >
                              {nid}{lockedNodeIds.includes(nid) ? ' · 已锁定' : ''}
                            </span>
                          ))}
                        </div>
                      )}
                      <div className="flex flex-wrap items-center gap-1.5">
                        <input
                          type="text"
                          value={visualNodeId}
                          onChange={(e) => setVisualNodeId(e.target.value)}
                          placeholder="节点 ID（可点选/框选画布）"
                          className="w-36 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                        />
                        <input
                          type="text"
                          value={visualTextPatch}
                          onChange={(e) => setVisualTextPatch(e.target.value)}
                          placeholder="修改文案"
                          className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                        />
                        <select
                          aria-label="节点色调"
                          value={visualTone}
                          onChange={(e) => setVisualTone(e.target.value)}
                          className="rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                        >
                          <option value="">默认色调</option>
                          <option value="accent">强调 (accent)</option>
                          <option value="muted">次要 (muted)</option>
                          <option value="success">成功 (success)</option>
                          <option value="warning">警告 (warning)</option>
                          <option value="danger">警示 (danger)</option>
                        </select>
                        <select
                          aria-label="节点尺寸"
                          value={visualSize}
                          onChange={(e) => setVisualSize(e.target.value)}
                          className="rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                        >
                          <option value="">默认尺寸</option>
                          <option value="sm">紧凑 (sm)</option>
                          <option value="base">标准 (base)</option>
                          <option value="lg">放大 (lg)</option>
                        </select>
                        <input
                          type="text"
                          value={visualAssetId}
                          onChange={(e) => setVisualAssetId(e.target.value)}
                          placeholder="替换图片 assetId（可选）"
                          className="w-36 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                        />
                        <button
                          type="button"
                          disabled={
                            effectiveVisualNodeIds.length === 0 ||
                            effectiveVisualNodeIds.some((id) => lockedNodeIds.includes(id))
                          }
                          onClick={() => {
                            const stylePatch: Record<string, unknown> = {}
                            if (visualTone) stylePatch.tone = visualTone
                            if (visualSize) stylePatch.size = visualSize
                            const prevVersionId = current.versionId
                            void api
                              .artifactApplyVisualPatch(
                                conversationId,
                                current.id,
                                current.versionId,
                                {
                                  nodeIds: effectiveVisualNodeIds,
                                  text: visualTextPatch.trim() ? visualTextPatch : null,
                                  stylePatch,
                                  assetId: visualAssetId.trim() ? visualAssetId.trim() : null,
                                },
                              )
                              .then((updated) => {
                                setUndoVersionStack((prev) => [...prev.slice(-19), prevVersionId])
                                setRedoVersionStack([])
                                onRetryLoad()
                                setVisualStatus(
                                  `已应用 ${effectiveVisualNodeIds.join(', ')} 样式/文案/图片补丁 -> v${updated.versionNumber}`,
                                )
                              })
                              .catch((e) => setVisualStatus(e instanceof Error ? e.message : '补丁失败'))
                          }}
                          className={buttonClass('tonal', 'sm')}
                        >
                          应用属性补丁
                        </button>
                      </div>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <button
                          type="button"
                          disabled={effectiveVisualNodeIds.length === 0}
                          onClick={() => {
                            const targetId = effectiveVisualNodeIds[0]
                            void handleCompositionNodeOp({
                              op: 'duplicate',
                              nodeId: targetId,
                              parentId: null,
                              index: null,
                              rect: null,
                              locked: null,
                            })
                          }}
                          className={buttonClass('ghost', 'sm')}
                        >
                          复制节点
                        </button>
                        <button
                          type="button"
                          disabled={effectiveVisualNodeIds.length === 0}
                          onClick={() => {
                            const targetId = effectiveVisualNodeIds[0]
                            const isLocked = lockedNodeIds.includes(targetId)
                            void handleCompositionNodeOp({
                              op: 'lock',
                              nodeId: targetId,
                              parentId: null,
                              index: null,
                              rect: null,
                              locked: !isLocked,
                            })
                          }}
                          className={buttonClass('ghost', 'sm')}
                        >
                          {effectiveVisualNodeIds[0] && lockedNodeIds.includes(effectiveVisualNodeIds[0]) ? '解锁节点' : '锁定节点'}
                        </button>
                        <button
                          type="button"
                          disabled={effectiveVisualNodeIds.length === 0 || lockedNodeIds.includes(effectiveVisualNodeIds[0])}
                          onClick={() => {
                            const targetId = effectiveVisualNodeIds[0]
                            void handleCompositionNodeOp({
                              op: 'resize',
                              nodeId: targetId,
                              parentId: null,
                              index: null,
                              rect: { x: 0, y: 0, width: 520, height: 180 },
                              locked: null,
                            })
                          }}
                          className={buttonClass('ghost', 'sm')}
                        >
                          调整尺寸
                        </button>
                        <button
                          type="button"
                          disabled={effectiveVisualNodeIds.length === 0 || lockedNodeIds.includes(effectiveVisualNodeIds[0])}
                          onClick={() => {
                            const targetId = effectiveVisualNodeIds[0]
                            void handleCompositionNodeOp({
                              op: 'delete',
                              nodeId: targetId,
                              parentId: null,
                              index: null,
                              rect: null,
                              locked: null,
                            })
                          }}
                          className={buttonClass('ghost', 'sm')}
                        >
                          删除节点
                        </button>
                        <button
                          type="button"
                          disabled={undoVersionStack.length === 0}
                          onClick={() => void handleVisualUndo()}
                          className={buttonClass('ghost', 'sm')}
                        >
                          撤销 ({undoVersionStack.length})
                        </button>
                        <button
                          type="button"
                          disabled={redoVersionStack.length === 0}
                          onClick={() => void handleVisualRedo()}
                          className={buttonClass('ghost', 'sm')}
                        >
                          重做 ({redoVersionStack.length})
                        </button>
                      </div>
                    </div>
                  )}
                  {(current.type === 'html' || current.type === 'svg') && (
                    <div className="flex flex-wrap items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => {
                          void api
                            .artifactIsolatedInspectTree(conversationId, current.id, current.versionId)
                            .then((nodes) => {
                              setIsolatedNodes(nodes)
                              setSelectedIsolatedNode(null)
                              void api
                                .artifactIsolatedIssueNonce()
                                .then((nonce) => setIsolatedOverlayNonce(nonce))
                                .catch(() => setIsolatedOverlayNonce(null))
                              setVisualStatus(`解析到 ${nodes.length} 个隔离源码节点`)
                            })
                            .catch((e) => setVisualStatus(e instanceof Error ? e.message : '解析失败'))
                        }}
                        className={buttonClass('tonal', 'sm')}
                      >
                        解析隔离节点树
                      </button>
                      {current.type === 'html' && (
                        <button
                          type="button"
                          onClick={() => {
                            void (async () => {
                              const localMeasured = await measureHtmlLayoutWithDom(current.content, 390, 844)
                              const localOverflows = detectHorizontalOverflow(390, localMeasured.elements)
                              try {
                                const m = await api.artifactPreviewMeasure(current.content, 390, 844, 4096)
                                const plan = planFullPageCaptureTiles(
                                  { width: 390, height: 844 },
                                  Math.max(localMeasured.fullHeight, m.fullHeight),
                                  4096,
                                )
                                const overflowSummary =
                                  localOverflows.length > 0
                                    ? localOverflows
                                        .map((ov) => `${ov.selector} 超出 +${ov.overflowPx}px`)
                                        .join('；')
                                    : m.overflowRects.length > 0
                                      ? m.overflowRects
                                          .map((ov) => `${ov.selector} 超出 +${ov.overflowPx}px`)
                                          .join('；')
                                      : '无横向溢出'
                                setVisualStatus(
                                  `长图检测：总高 ${plan.totalHeight}px（${plan.requiresTiling ? `需分 ${plan.tiles.length} 片` : '单图完整'}）· ${overflowSummary}`,
                                )
                              } catch (e) {
                                setVisualStatus(e instanceof Error ? e.message : '溢出检测失败')
                              }
                            })()
                          }}
                          className={buttonClass('tonal', 'sm')}
                        >
                          检测溢出与长图
                        </button>
                      )}
                      {isolatedNodes.slice(0, 3).map((node) => (
                        <button
                          key={node.nodeFingerprint}
                          type="button"
                          disabled={node.dynamicReadonly}
                          onClick={() => {
                            setSelectedIsolatedNode(node)
                            void api
                              .artifactIsolatedIssueNonce()
                              .then((nonce) => {
                                setIsolatedOverlayNonce(nonce)
                                return api.artifactIsolatedApplyEdits({
                                  conversationId,
                                  artifactId: current.id,
                                  baseVersionId: current.versionId,
                                  sourceRange: node.sourceRange,
                                  nodeFingerprint: node.nodeFingerprint,
                                  nonce,
                                  operations: [{ op: 'setText', text: visualTextPatch || node.tag }],
                                })
                              })
                              .then((updated) => {
                                onRetryLoad()
                                setVisualStatus(`已安全更新隔离节点 ${node.tag}（v${updated.versionNumber}）`)
                              })
                              .catch((e) => setVisualStatus(e instanceof Error ? e.message : '隔离编辑失败'))
                          }}
                          className={buttonClass('ghost', 'sm')}
                        >
                          编辑 &lt;{node.tag}&gt;{node.dynamicReadonly ? ' (只读)' : ''}
                        </button>
                      ))}
                    </div>
                  )}
                  <div className="flex flex-wrap items-center gap-1.5">
                    <input
                      type="number"
                      aria-label="批注区域 X"
                      value={regionRect.x}
                      onChange={(e) => setRegionRect((r) => ({ ...r, x: Number(e.target.value) || 0 }))}
                      className="w-16 rounded-control border border-border bg-surface px-1.5 py-1 text-foreground"
                    />
                    <input
                      type="number"
                      aria-label="批注区域 Y"
                      value={regionRect.y}
                      onChange={(e) => setRegionRect((r) => ({ ...r, y: Number(e.target.value) || 0 }))}
                      className="w-16 rounded-control border border-border bg-surface px-1.5 py-1 text-foreground"
                    />
                    <input
                      type="number"
                      aria-label="批注区域宽"
                      value={regionRect.width}
                      onChange={(e) => setRegionRect((r) => ({ ...r, width: Math.max(16, Number(e.target.value) || 16) }))}
                      className="w-16 rounded-control border border-border bg-surface px-1.5 py-1 text-foreground"
                    />
                    <input
                      type="number"
                      aria-label="批注区域高"
                      value={regionRect.height}
                      onChange={(e) => setRegionRect((r) => ({ ...r, height: Math.max(16, Number(e.target.value) || 16) }))}
                      className="w-16 rounded-control border border-border bg-surface px-1.5 py-1 text-foreground"
                    />
                    <input
                      type="text"
                      value={regionNote}
                      onChange={(e) => setRegionNote(e.target.value)}
                      placeholder="输入区域批注生成批量修改提案…"
                      className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                    />
                    <input
                      type="text"
                      value={regionProposedFragment}
                      onChange={(e) => setRegionProposedFragment(e.target.value)}
                      placeholder="建议替换片段（可选）"
                      className="w-40 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                    />
                    <button
                      type="button"
                      disabled={!regionNote.trim()}
                      onClick={() => {
                        void api
                          .artifactRegionAnnotationsBatch(conversationId, current.id, current.versionId, [
                            {
                              region: regionRect,
                              note: regionNote.trim(),
                              proposedFragment: regionProposedFragment.trim() || null,
                            },
                          ])
                          .then((created) => {
                            setRegionNote('')
                            setRegionProposedFragment('')
                            onRetryLoad()
                            setVisualStatus(`已生成 ${created.length} 条批注提案`)
                          })
                          .catch((e) => setVisualStatus(e instanceof Error ? e.message : '创建批注提案失败'))
                      }}
                      className={buttonClass('primary', 'sm')}
                    >
                      提交区域批注
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {/* Pending targeted edit proposals (require explicit single approval);
              multiple consecutive proposals are stacked so each can be approved or rejected. */}
          <AnimatePresence initial={false}>
            {editingCurrent && current && pendingProposals.length > 0 && onApplyProposal && onRejectProposal && (
              <div className="flex flex-col gap-2 px-4 pt-3">
                {pendingProposals.map((proposal) => (
                  <motion.div
                    key={proposal.id}
                    initial={{ opacity: 0, height: 0 }}
                    animate={{ opacity: 1, height: 'auto', transition: TRANSITION_FAST }}
                    exit={{ opacity: 0, height: 0, transition: { duration: DURATION_FAST, ease: EASE_IN } }}
                    className="overflow-hidden"
                  >
                    <ProposalPreviewCard
                      proposal={proposal}
                      currentDoc={current}
                      busy={proposalBusyId !== null}
                      batchProposals={pendingProposals}
                      onResolveBatch={
                        conversationId
                          ? async (decisions) => {
                              setProposalBusyId(proposal.id)
                              try {
                                const batchResult = await api.artifactProposalResolveBatch({
                                  conversationId,
                                  artifactId: current.id,
                                  baseVersionId: current.versionId,
                                  proposalIds: decisions.map((d) => d.proposalId),
                                  decisions,
                                })
                                setVisualStatus(
                                  `已完成批量提案逐项取舍（接受 ${batchResult.acceptedIds.length} / 拒绝 ${batchResult.rejectedIds.length} / 保留 ${batchResult.keptIds.length}）`,
                                )
                                onRetryLoad()
                              } catch (e) {
                                setVisualStatus(e instanceof Error ? e.message : '批量提案提交失败')
                              } finally {
                                setProposalBusyId(null)
                              }
                            }
                          : undefined
                      }
                      onApprove={async (id) => {
                        setProposalBusyId(id)
                        try {
                          await onApplyProposal(id)
                        } finally {
                          setProposalBusyId(null)
                        }
                      }}
                      onReject={async (id) => {
                        setProposalBusyId(id)
                        try {
                          await onRejectProposal(id)
                        } finally {
                          setProposalBusyId(null)
                        }
                      }}
                    />
                  </motion.div>
                ))}
              </div>
            )}
          </AnimatePresence>

          {/* Body: either unified ArtifactRenderer preview OR editable source/title view */}
          {narrowViewport && hasSecondaryPane && (
          <div role="group" aria-label="Narrow single-pane switch" className="flex shrink-0 items-center gap-1 border-b border-border bg-tonal/40 px-3 py-1 text-2xs">
            <button type="button" aria-pressed={narrowPane === 'primary'} onClick={() => setNarrowPane('primary')} className={buttonClass(narrowPane === 'primary' ? 'primary' : 'ghost', 'sm')}>
              Main window
            </button>
            <button type="button" aria-pressed={narrowPane === 'secondary'} onClick={() => setNarrowPane('secondary')} className={buttonClass(narrowPane === 'secondary' ? 'primary' : 'ghost', 'sm')}>
              Secondary window
            </button>
          </div>
        )}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col xl:flex-row">
          <div className={cn('min-h-0 flex-1 overflow-hidden bg-surface select-text min-w-0', !showPrimaryPane && 'hidden')}>
            {displayed?.type === 'webapp' ? (
              <WebAppArtifactView
                artifact={displayed}
                filesMode={sourceMode}
                onViewFiles={() => setSourceMode(true)}
                onSelectArtifact={handleSelectArtifact}
                readOnly={!current || current.id !== displayed.id || viewingHistorical}
                previewActive={!previewClosed && !loading && showPrimaryPane && activeId === displayed.id
                  && (recovery?.snapshot.panelOpen ?? true)
                  && (!recovery?.snapshot.selectedVersionId || recovery.snapshot.selectedVersionId === displayed.versionId)}
              />
            ) : (
            <AnimatePresence mode="wait" initial={false}>
              {!sourceMode && previewDoc ? (
                <motion.div
                  key="artifact-preview"
                  initial={{ opacity: 0 }}
                  animate={{ opacity: 1, transition: { duration: DURATION_FAST, ease: EASE_OUT } }}
                  exit={{ opacity: 0, transition: { duration: DURATION_FAST, ease: EASE_IN } }}
                  className="h-full w-full"
                >
                  <ErrorBoundary
                    variant="panel"
                    title="该作品渲染失败"
                    resetKey={errorBoundaryResetKey}
                    onRetry={canManualRetryPreview && recovery ? handleRequestPreviewRetry : undefined}
                    retryDisabled={canManualRetryPreview && recovery ? previewRetryDisabled : false}
                    retryLabel={canManualRetryPreview && recovery ? '重新预览' : undefined}
                    onError={recovery ? (err) => recovery.onRenderError(err.message) : undefined}
                    fallbackActions={
                      <>
                        <button
                          type="button"
                          onClick={() => setSourceMode(true)}
                          className={buttonClass('tonal', 'sm')}
                        >
                          <CodeIcon className={iconSize.sm} aria-hidden="true" />
                          查看源码
                        </button>
                        {previousVersion && (
                          <button
                            type="button"
                            disabled={revertingId !== null}
                            onClick={() => void revert(previousVersion.id)}
                            className={buttonClass('tonal', 'sm')}
                          >
                            <ArrowCounterClockwiseIcon className={iconSize.sm} aria-hidden="true" />
                            回退到 v{previousVersion.versionNumber}
                          </button>
                        )}
                      </>
                    }
                  >
                    <ArtifactRenderer
                      key={previewAttemptKey ?? undefined}
                      artifact={previewDoc}
                      customArtifactType={activeCustomArtifactType}
                      previewAttemptKey={previewAttemptKey ?? undefined}
                      live={editingCurrent && !draftDirty && !staleConflict && saveState !== 'saving'}
                      onSelectTarget={editingCurrent ? onSelectTarget : undefined}
                      sources={sources}
                      onOpenSource={onOpenSource}
                      onRetryPreview={canManualRetryPreview && recovery && !previewRetryDisabled ? handleRequestPreviewRetry : undefined}
                      onViewSource={() => setSourceMode(true)}
                      managedPreview={managedPreview}
                      selectedIsolatedNode={selectedIsolatedNode}
                      overlayNonce={isolatedOverlayNonce}
                      isolatedNodes={isolatedNodes}
                      onSelectIsolatedNode={(selection) => {
                        setSelectedIsolatedNode(selection)
                        setVisualStatus(`已选择隔离节点 ${selection.tag}`)
                      }}
                      selectedNodeIds={selectedNodeIds}
                      lockedNodeIds={lockedNodeIds}
                      onSelectionChange={editingCurrent ? handleCompositionSelectionChange : undefined}
                      onNodeOp={editingCurrent ? (op) => void handleCompositionNodeOp(op) : undefined}
                      onDocumentUpdated={(doc) => {
                        if (doc.id === current?.id) onRetryLoad()
                      }}
                      onSelectArtifact={handleSelectArtifact}
                    />
                  </ErrorBoundary>
                </motion.div>
              ) : sourceMode && displayed ? (
                <motion.div
                  key="artifact-source"
                  initial={{ opacity: 0 }}
                  animate={{ opacity: 1, transition: { duration: DURATION_FAST, ease: EASE_OUT } }}
                  exit={{ opacity: 0, transition: { duration: DURATION_FAST, ease: EASE_IN } }}
                  className="flex h-full flex-col gap-2.5 p-4"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <span className="shrink-0 text-xs text-muted-foreground">{artifactTypeLabel(displayed.type)}</span>
                      <input
                        aria-label="作品标题"
                        readOnly={!editingCurrent}
                        value={draftTitle}
                        onChange={(e) => setDraftTitle(e.target.value)}
                        maxLength={256}
                        className={cn(inputClass, 'h-(--control-xs) min-w-0 flex-1 text-sm read-only:opacity-75')}
                      />
                    </div>
                    <div className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
                      <span>
                        {saveState === 'saving'
                          ? '保存中…'
                          : saveState === 'saved'
                            ? '已保存'
                            : saveState === 'error'
                              ? '保存失败'
                              : saveState === 'dirty'
                                ? '未保存'
                                : editingCurrent
                                  ? `v${displayed.versionNumber}`
                                  : '只读'}
                      </span>
                      {editingCurrent && (
                        <button
                          type="button"
                          disabled={!draftDirty || staleConflict || saveState === 'saving' || !!liveValidationError}
                          onClick={() => void flushSave(false)}
                          className={buttonClass('primary', 'sm')}
                        >
                          立即保存
                        </button>
                      )}
                    </div>
                  </div>

                  {(saveError || liveValidationError) && (
                    <p role="alert" className="rounded-control bg-danger-soft px-3 py-1.5 text-xs text-danger">
                      {liveValidationError ?? saveError}
                    </p>
                  )}

                  <textarea
                    aria-label="作品源码"
                    readOnly={!editingCurrent}
                    value={draftContent}
                    onChange={(e) => setDraftContent(e.target.value)}
                    spellCheck={false}
                    className="min-h-0 flex-1 resize-none rounded-control border border-border-control bg-canvas p-3 font-mono text-xs leading-relaxed text-foreground outline-none focus:border-border-focus read-only:opacity-80"
                  />
                </motion.div>
              ) : null}
            </AnimatePresence>
            )}
          </div>
          {splitTabs && secondaryArtifact && (
            <aside
              aria-label="并排次栏作品"
              className={cn('flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden border-t border-workspace-divider bg-surface xl:border-t-0 xl:border-l', !showSecondaryPane && 'hidden')}
            >
              <div className="flex h-(--control-xs) shrink-0 items-center justify-between gap-2 border-b border-border px-3 text-xs">
                <span className="truncate font-medium text-foreground">
                  {secondaryArtifact.title}
                </span>
                <span className="shrink-0 text-muted-foreground">
                  {artifactTypeLabel(secondaryArtifact.type)} · 并排对比
                </span>
              </div>
              <div className="min-h-0 flex-1 overflow-hidden">
                {splitError ? (
                  <p role="alert" className="p-4 text-xs text-danger">
                    {splitError}
                  </p>
                ) : splitDoc ? (
                  <ArtifactRenderer
                    key={`split:${splitDoc.id}:${splitDoc.versionId}`}
                    artifact={splitDoc}
                    previewActive={!previewClosed && showSecondaryPane && splitDoc.id === secondaryArtifact.id
                      && splitDoc.versionId === secondaryArtifact.currentVersionId && (recovery?.snapshot.panelOpen ?? true)}
                    customArtifactType={secondaryCustomArtifactType}
                    onDocumentUpdated={(doc) => {
                      if (doc.id !== splitDoc.id) return
                      if (doc.versionId !== splitDoc.versionId) {
                        setSplitDoc(doc)
                      } else {
                        // Chart recompute signals reload with the current version; refetch secondary independently.
                        setSplitReloadSeq((seq) => seq + 1)
                      }
                    }}
                    onSelectArtifact={handleSelectArtifact}
                  />
                ) : (
                  <div className="flex h-full items-center justify-center text-xs text-muted-foreground" aria-busy="true">
                    正在加载次栏作品…
                  </div>
                )}
              </div>
            </aside>
          )}
          </div>
        </>
      )}

      <ConfirmDialog
        open={Boolean(recovery?.snapshot.confirmReload.open)}
        title="重新预览当前版本？"
        description={recovery?.snapshot.confirmReload.message ?? '页面内的输入和交互可能重置'}
        confirmLabel="重新预览"
        confirmVariant="primary"
        onConfirm={() => {
          setSourceMode(false)
          recovery?.onConfirmHtmlReload()
        }}
        onCancel={() => recovery?.onCancelHtmlReload()}
      />

      <ConfirmDialog
        open={pendingLeaveAction !== null}
        title="保存未完成的修改？"
        description="当前作品源码或标题存在尚未保存的更改。"
        confirmLabel="保存并离开"
        confirmVariant="primary"
        secondaryLabel="丢弃更改"
        confirmDisabled={leaving}
        onConfirm={() => {
          const act = pendingLeaveAction
          const attempt = ++leaveAttemptRef.current
          setLeaving(true)
          void flushSave(false).then((ok) => {
            if (attempt !== leaveAttemptRef.current) return
            setLeaving(false)
            if (ok && act) {
              pendingLeaveCancelRef.current = null
              setPendingLeaveAction(null)
              act()
            }
          })
        }}
        onSecondary={() => {
          const attempt = ++leaveAttemptRef.current
          saveGenerationRef.current += 1
          setLeaving(true)
          pendingLeaveCancelRef.current = null
          if (autosaveTimerRef.current) clearTimeout(autosaveTimerRef.current)
          const act = pendingLeaveAction
          // An accepted write cannot be undone locally. Wait for it, discard
          // only the remaining draft, and never queue a compensating old write.
          void Promise.resolve(savePromiseRef.current).then(() => {
            if (attempt !== leaveAttemptRef.current) return
            draftContentRef.current = baseContentRef.current
            draftTitleRef.current = baseTitleRef.current
            setDraftContent(baseContentRef.current)
            setDraftTitle(baseTitleRef.current)
            setSaveState('idle')
            setSaveError(null)
            setLeaving(false)
            setPendingLeaveAction(null)
            act?.()
          })
        }}
        onCancel={() => {
          leaveAttemptRef.current += 1
          setLeaving(false)
          pendingLeaveCancelRef.current?.()
          pendingLeaveCancelRef.current = null
          setPendingLeaveAction(null)
        }}
      />

      {displayed && current && (
        <VersionCompareModal
          open={compareOpen}
          artifactTitle={displayed.title}
          versions={versions}
          fromVersionId={compareFromId}
          toVersionId={compareToId}
          fromDoc={compareFromDoc}
          toDoc={compareToDoc}
          diff={compareDiff}
          loading={compareLoading}
          error={compareError}
          currentVersionId={current.versionId}
          reverting={revertingId !== null}
          onChangeFromVersion={(id) => {
            setCompareFromId(id)
            void loadComparison(id, compareToId)
          }}
          onChangeToVersion={(id) => {
            setCompareToId(id)
            void loadComparison(compareFromId, id)
          }}
          onRestoreVersion={revert}
          onClose={() => setCompareOpen(false)}
        />
      )}

      <ExportDialog
        open={exportOpen}
        artifact={displayed}
        initialMode={exportInitialMode}
        draftDirty={draftDirty}
        exporting={exporting}
        error={exportError}
        lastResult={exportResult}
        onSaveDraftFirst={() => flushSave(false)}
        onPickSavePath={onPickSavePath}
        onSubmit={handleExportSubmit}
        buildPdfHtml={buildPdfHtmlForDoc}
        onClose={() => {
          setExportOpen(false)
          setExportInitialMode(null)
        }}
      />
    </section>
  )
}
