import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import {
  ArchiveIcon,
  ArrowClockwiseIcon,
  ArrowDownIcon,
  ArrowUUpLeftIcon,
  ArrowUpIcon,
  BookOpenIcon,
  BrainIcon,
  CanvasIcon,
  CaretRightIcon,
  ChatTextIcon,
  CheckIcon,
  CircleNotchIcon,
  ColumnsIcon,
  CopyIcon,
  DetectiveIcon,
  FileTextIcon,
  GaugeIcon,
  GearSixIcon,
  GitBranchIcon,
  GlobeIcon,
  LinkSimpleIcon,
  ListBulletsIcon,
  MagnifyingGlassIcon,
  MonitorIcon,
  PaperclipIcon,
  PencilSimpleIcon,
  PlugIcon,
  PlusIcon,
  ShieldCheckIcon,
  ShieldSlashIcon,
  SquaresFourIcon,
  StarIcon,
  StopIcon,
  TelescopeIcon,
  TerminalWindowIcon,
  ToolboxIcon,
  WarningCircleIcon,
  WrenchIcon,
  XIcon,
} from '@/components/icons/muse'
import { ArtifactTypeGlyph } from '@/features/artifact/icon-map'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { ErrorBoundary } from '@/components/ui/error-boundary'
import { AnimatedDisclosure, AnimatedModalShell, AnimatedPopoverMenu } from '@/components/ui/motion-primitives'
import { prefersReducedMotion } from '@/components/ui/overlay-portal'
import { SegmentedControl } from '@/components/ui/segmented-control'
import { Select } from '@/components/ui/select'
import { FLOATING_MENU_PANEL, MENU_OPTION_BASE } from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import {
  dialogPanelVariants,
  messageEnterVariants,
  pillChipVariants,
  TRANSITION_BASE,
  TRANSITION_FAST,
} from '@/lib/motion'
import type {
  ActiveArtifactContext,
  AppError,
  ArtifactEditTargetRef,
  AssetSendPreview,
  AssetSliceSelector,
  AttachedSearchSource,
  ErrorKind,
  EvidenceClaimCheck,
  Message,
  ModelCapabilities,
  ParallelCompareRun,
  ReasoningSummaryMode,
  RedactedRequestPreview,
  ScreenCaptureStageResult,
  SearchProviderInfo,
  SendPreviewSliceInput,
  SourceBindingView,
  SourceRefreshPreview,
  ThinkingOption,
  ToolApprovalPolicy,
  ToolAvailability,
  WebSearchResult,
} from '@/lib/contract'
import {
  ACCEPTED_INPUT_EXTENSIONS,
  AttachmentDropzone,
  AttachmentPreviewModal,
  StagedAttachmentStrip,
  validateAttachmentBatch,
  type StagedAttachment,
  type TargetModelSummary,
} from '@/features/attachments'
import { ResearchProgressWidget } from '@/features/sources/research-progress-widget'
import { EvidencePanel } from '@/features/sources/evidence'
import { ContextControlPanel } from './context'
import { ParallelComparePanel } from './compare'
import { TaskEditor } from './task-editor'
import {
  buildScreenCaptureRegion,
  createEmptyCaptureOverlayState,
  drawCaptureOverlays,
  pushCaptureRedaction,
  pushCaptureStroke,
  resolveCaptureBackdropColor,
  resolveCaptureStrokeColor,
  undoLastCaptureOverlay,
  type CaptureOverlayState,
} from './capture-helpers'
import {
  approveTool,
  availableModels,
  cancel,
  cancelConversationTask,
  configureConversation,
  confirmMemoryProposal,
  dismissConversationTask,
  dismissMessageLoadError,
  dismissSourceLoadError,
  editAndResendUserMessage,
  effectiveModelId,
  EMPTY_DRAFT,
  getStableMessageKey,
  loadConversationTasks,
  loadLatestMessages,
  loadMessages,
  loadNewerMessages,
  loadOlderMessages,
  NEW_DRAFT_KEY,
  openSettings,
  rejectMemoryProposal,
  resumeConversationTask,
  retry,
  retryLoadMessageSources,
  rollbackUserMessage,
  selectActiveLiveId,
  selectActiveLiveTps,
  selectModel,
  send,
  setConversationWebSearchEnabled,
  setMessageSources,
  setPendingArtifactTarget,
  setResearchProgress,
  setToolApprovalPolicy,
  toAppError,
  unarchiveConversation,
  updateDraftSources,
  updateDraftTempSearchProvider,
  updateDraftText,
  updateDraftWebSearchEnabled,
  useStore,
  type PendingToolApproval,
} from '@/state/store'
import {
  activeInstructionScopes,
  canSubmitEditedUserMessage,
  computeUserMessageTruncationImpact,
  isInterruptedAssistantMessage,
  needsRollbackConfirm,
  scopedPendingTarget,
  type UserMessageTruncationImpact,
} from './chat-state'
import {
  distanceFromBottom,
  hasScrollableDescendantInDirection,
  resolveQuantizedStep,
  resolveScrollEvent,
  resolveWheelIntent,
  shouldAbortAnimationBeforeWrite,
} from './auto-scroll'
import { MarkdownView } from './markdown'
import {
  friendlyToolLabel,
  hasVisibleMessageContent,
  isActiveArtifactDraft,
  isActiveToolCall,
  isArtifactToolName,
  isProminentToolCall,
  resolveMessageBlocks,
  safeString,
  safeToolCalls,
  shouldRenderToolCallBlock,
  toolActiveDetail,
  toolActiveHeading,
  toolStatusLabel,
  toolSummaryText,
} from './message-blocks'
import { ModelPicker } from './model-picker'
import { MemoryPill, refreshMemory } from './smart-memory'
import { MemoryProposalCard } from './memory-proposal-card'
import { PythonResultCard } from './python-result-card'
import { TaskProgressCard } from './task-progress-card'
import {
  easeScrollTop,
  estimateTokensIncremental,
  resolveBlockReasoningTokens,
  useAnimatedNumber,
  type TokenEstimateCache,
} from './thinking-metrics'
import {
  AnimatedGlobeIcon,
  AnimatedThinkingBulb,
  resolveThinkingIntensity,
  type ThinkingIntensity,
} from './animated-icons'

const EMPTY: Message[] = []
const EMPTY_STAGED_ASSETS: StagedAttachment[] = []
const EMPTY_APPROVALS: PendingToolApproval[] = []
const EMPTY_SOURCES: SourceBindingView[] = []
const EMPTY_PROPOSALS: import('@/lib/contract').MemoryProposal[] = []
const EMPTY_TASKS: import('@/lib/contract').ConversationTask[] = []

const ERROR_LABEL: Record<ErrorKind, string> = {
  auth: '认证失败',
  network: '网络错误',
  rateLimit: '请求过于频繁',
  provider: '模型服务出错',
  invalid: '请求无效',
  notFound: '未找到',
  internal: '内部错误',
}

export function errorText(e: AppError) {
  const msg = safeString(e?.message)
  return `${ERROR_LABEL[e?.kind] ?? '错误'}：${msg || '发生未知错误'}`
}

const primarySquare = cn(
  'composer-send-btn inline-flex shrink-0 items-center justify-center rounded-popover motion-press disabled:cursor-not-allowed',
  controlSquare.sm,
)

type PendingTimelineConfirm =
  | {
      kind: 'rollback'
      conversationId: string
      messageId: string
      impact: UserMessageTruncationImpact
      willReplaceDraft: boolean
    }
  | {
      kind: 'editResend'
      conversationId: string
      messageId: string
      content: string
      impact: UserMessageTruncationImpact
    }

export interface ChatPaneProps {
  artifactCount?: number
  panelOpen?: boolean
  hasUnreadArtifactUpdate?: boolean
  activeArtifactContext?: ActiveArtifactContext | null
  onOpenWorkspace?: () => void
  highlightMessageId?: string | null
  onClearHighlightMessage?: () => void
  onOpenSources?: (sources: SourceBindingView[], selectedLabel?: string | null) => void
  focusRequestSeq?: number
  ephemeralToggleSeq?: number
  onEphemeralModeChange?: (enabled: boolean) => void
}

export function ChatPane({
  activeArtifactContext = null,
  onOpenWorkspace,
  highlightMessageId = null,
  onClearHighlightMessage,
  onOpenSources,
  focusRequestSeq = 0,
  ephemeralToggleSeq = 0,
  onEphemeralModeChange,
}: ChatPaneProps = {}) {
  const activeId = useStore((s) => s.activeId)
  const [ephemeralMode, setEphemeralMode] = useState(false)
  const [ephemeralSessionId, setEphemeralSessionId] = useState<string | null>(null)
  const [ephemeralMessages, setEphemeralMessages] = useState<Message[]>([])
  const [ephemeralStreaming, setEphemeralStreaming] = useState(false)
  const [ephemeralRequestId, setEphemeralRequestId] = useState<string | null>(null)
  // Sentinel stored when ephemeral mode starts without an active conversation. Using a
  // non-empty string keeps the "switch conversation auto-closes ephemeral" effect armed.
  const EPHEMERAL_NO_CONVERSATION = '__ephemeral_no_conversation__'
  const ephemeralHomeRef = useRef<string | null>(null)
  const ephemeralSessionIdRef = useRef<string | null>(null)
  const ephemeralRequestIdRef = useRef<string | null>(null)
  const ephemeralModeRef = useRef(false)
  const ephemeralGenRef = useRef(0)
  const ephemeralDraftKeyRef = useRef('')
  const branchRequestIdRef = useRef<string | null>(null)
  ephemeralSessionIdRef.current = ephemeralSessionId
  ephemeralRequestIdRef.current = ephemeralRequestId
  ephemeralModeRef.current = ephemeralMode
  const ephemeralDraftKey = `__ephemeral__:${ephemeralSessionId ?? 'pending'}`
  ephemeralDraftKeyRef.current = ephemeralDraftKey
  const draftKey = ephemeralMode ? ephemeralDraftKey : (activeId ?? NEW_DRAFT_KEY)
  const draft = useStore((s) => s.drafts[draftKey] ?? EMPTY_DRAFT)
  const pendingArtifactTarget = useStore((s) => s.pendingArtifactTarget)
  const scopedTarget = scopedPendingTarget(pendingArtifactTarget, activeId)
  const messageSources = useStore((s) => s.messageSources)
  const researchProgress = useStore((s) => (s.activeId ? s.researchProgress[s.activeId] ?? null : null))
  const messageLoadError = useStore((s) => (s.activeId ? s.messageLoadErrors[s.activeId] ?? null : null))
  const sourceLoadError = useStore((s) => (s.activeId ? s.sourceLoadErrors[s.activeId] ?? null : null))
  const pendingProposals = useStore((s) =>
    s.activeId ? s.pendingMemoryProposals[s.activeId] ?? EMPTY_PROPOSALS : EMPTY_PROPOSALS,
  )
  const activeTask = useStore((s) => {
    const tasks = s.activeId ? s.conversationTasks[s.activeId] ?? EMPTY_TASKS : EMPTY_TASKS
    return tasks.find((t) => t.status === 'running' || t.status === 'pending' || t.status === 'interrupted') ?? tasks[0] ?? null
  })
  const [stagedAssetsByDraft, setStagedAssetsByDraft] = useState<Record<string, StagedAttachment[]>>({})
  const stagedAssets = stagedAssetsByDraft[draftKey] ?? EMPTY_STAGED_ASSETS
  const setStagedAssets = useCallback(
    (updater: (prev: StagedAttachment[]) => StagedAttachment[]) => {
      setStagedAssetsByDraft((prev) => ({
        ...prev,
        [draftKey]: updater(prev[draftKey] ?? EMPTY_STAGED_ASSETS),
      }))
    },
    [draftKey],
  )
  const [previewLocalId, setPreviewLocalId] = useState<string | null>(null)
  const [sendPreview, setSendPreview] = useState<AssetSendPreview | null>(null)
  const [loadingPreview, setLoadingPreview] = useState(false)
  const [attachmentNotice, setAttachmentNotice] = useState<string | null>(null)
  const messages = useStore((s) => (s.activeId ? s.messages[s.activeId] : undefined)) ?? EMPTY
  const pagination = useStore((s) => (s.activeId ? s.messagePagination[s.activeId] ?? null : null))
  const hasOlder = Boolean(pagination?.hasOlder)
  const hasNewer = Boolean(pagination?.hasNewer)
  const loadingOlder = Boolean(pagination?.loadingOlder)
  const loadingNewer = Boolean(pagination?.loadingNewer)
  const liveId = useStore(selectActiveLiveId)
  const liveTps = useStore(selectActiveLiveTps)
  const pendingToolApprovals = useStore((s) => s.pendingToolApprovals)
  const providers = useStore((s) => s.providers)
  const models = useStore((s) => s.models)
  const preferences = useStore((s) => s.preferences)
  const searchProviders = useStore((s) => s.searchProviders)
  const activeConversation = useStore((s) => s.conversations.find((c) => c.id === s.activeId) ?? null)
  const projects = useStore((s) => s.projects)
  const toolApprovalPolicy = useStore((s) => s.toolApprovalPolicy)
  // Ephemeral sessions never read or write the active conversation's DB-backed settings.
  const webSearchEnabled: boolean = ephemeralMode
    ? draft.webSearchEnabled
    : (activeConversation?.webSearchEnabled ?? draft.webSearchEnabled)
  const providersLoaded = useStore((s) => s.providersLoaded)
  const settingsOpen = useStore((s) => s.settingsOpen)
  const capabilitiesRevision = useStore((s) => s.capabilitiesRevision)

  const [capabilities, setCapabilities] = useState<ModelCapabilities | null>(null)
  const [toolAvailability, setToolAvailability] = useState<ToolAvailability | null>(null)
  const [thinkingOptionId, setThinkingOptionId] = useState<string | null>(null)
  const [thinkingFallbackNotice, setThinkingFallbackNotice] = useState(false)
  const [toolMenuOpen, setToolMenuOpen] = useState(false)
  const [insertMenuOpen, setInsertMenuOpen] = useState(false)
  const [workspaceSheet, setWorkspaceSheet] = useState<null | 'mentions' | 'compare' | 'evidence'>(null)
  const [contextModalTab, setContextModalTab] = useState<null | 'context' | 'redacted'>(null)
  const [captureModalOpen, setCaptureModalOpen] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const [searchSetupNotice, setSearchSetupNotice] = useState<string | null>(null)
  // Guards the brief window before the store's inflight entry exists (e.g. while a brand
  // new conversation is being created), so a double Enter/click cannot send twice.
  const submittingRef = useRef(false)
  const executingRef = useRef(false)
  const [executing, setExecuting] = useState(false)
  const [submitting, setSubmitting] = useState(false)
  const [editingMessageId, setEditingMessageId] = useState<string | null>(null)
  const [editingDraft, setEditingDraft] = useState('')
  const [editingError, setEditingError] = useState<string | null>(null)
  const [editingSubmitting, setEditingSubmitting] = useState(false)
  const [rollingBackId, setRollingBackId] = useState<string | null>(null)
  const [pendingConfirm, setPendingConfirm] = useState<PendingTimelineConfirm | null>(null)
  const [composerFocusSeq, setComposerFocusSeq] = useState(0)

  const groups = useMemo(() => availableModels({ providers, models }), [providers, models])
  const allModels = useMemo(() => Object.values(models).flat(), [models])
  const modelNameById = useMemo(() => {
    const map = new Map<string, string>()
    for (const m of allModels) map.set(m.id, m.name)
    return map
  }, [allModels])
  const modelId = useStore(effectiveModelId)
  const streaming = Boolean(liveId)
  const liveInflight = useMemo(
    () => (liveId ? { liveTps } : undefined),
    [liveId, liveTps],
  )
  const approvalsByMessageId = useMemo(() => {
    const map = new Map<string, PendingToolApproval[]>()
    for (const approval of pendingToolApprovals) {
      const existing = map.get(approval.assistantMessageId)
      if (existing) existing.push(approval)
      else map.set(approval.assistantMessageId, [approval])
    }
    return map
  }, [pendingToolApprovals])
  const composerTps = useMemo(() => {
    if (liveInflight?.liveTps != null) {
      return { value: liveInflight.liveTps, estimated: true }
    }
    return null
  }, [liveInflight?.liveTps])
  const noModels = providersLoaded && groups.length === 0
  const selectedThinkingOption = capabilities?.thinkingOptions.find((option) => option.id === thinkingOptionId)
  const thinkingIntensity = useMemo(
    () => resolveThinkingIntensity(capabilities?.thinkingOptions ?? [], selectedThinkingOption?.id ?? null),
    [capabilities?.thinkingOptions, selectedThinkingOption?.id],
  )
  const liveMessage = useMemo(
    () => (liveId ? messages.find((m) => m.id === liveId) ?? null : null),
    [liveId, messages],
  )
  const isActivelyThinking = useMemo(() => {
    if (!liveMessage) return false
    const blocks = resolveMessageBlocks(liveMessage)
    const last = blocks[blocks.length - 1]
    return Boolean(last && last.type === 'thinking' && safeString(last.text).trim().length > 0)
  }, [liveMessage])
  const isActivelySearching = useMemo(() => {
    if (researchProgress?.stage === 'searching') return true
    if (!liveMessage) return false
    return safeToolCalls(liveMessage.toolCalls).some(
      (call) =>
        (call.status === 'preparing' || call.status === 'running') &&
        call.toolName.toLowerCase().includes('search'),
    )
  }, [researchProgress?.stage, liveMessage])

  // PC-003 pre-flight: the backend rejects sending when user instructions are in effect but
  // the selected model's system-instruction capability is not `supported`. The gate is
  // intentional and stays in force (instructions are never merged into the user message);
  // this banner explains which layers are active and offers a one-click recovery.
  const activeProject = activeConversation?.projectId
    ? projects.find((item) => item.project.id === activeConversation.projectId) ?? null
    : null
  const [taskEditorOpen, setTaskEditorOpen] = useState(false)
  const [compareRun, setCompareRun] = useState<ParallelCompareRun | null>(null)
  const [compareSelectedModels, setCompareSelectedModels] = useState<string[]>([])
  const [compareBudget, setCompareBudget] = useState(8000)
  const [evidenceChecks, setEvidenceChecks] = useState<EvidenceClaimCheck[]>([])
  const [refreshPreview, setRefreshPreview] = useState<SourceRefreshPreview | null>(null)
  const [stagedCapture, setStagedCapture] = useState<ScreenCaptureStageResult | null>(null)
  const [captureNotice, setCaptureNotice] = useState<string | null>(null)
  const [mentionQuery, setMentionQuery] = useState('')
  const [mentionResults, setMentionResults] = useState<Awaited<ReturnType<typeof api.mentionSearchCandidates>>>([])
  const [redactedPreview, setRedactedPreview] = useState<Record<string, unknown> | null>(null)
  const [redactedPreviewMeta, setRedactedPreviewMeta] = useState<RedactedRequestPreview | null>(null)
  const redactedPreviewRequestSeqRef = useRef(0)
  const [branchModelId, setBranchModelId] = useState<string>('')
  const [branchRequestId, setBranchRequestId] = useState<string | null>(null)
  const [favoriteMessageIds, setFavoriteMessageIds] = useState<Record<string, boolean>>({})
  const [workspaceToolNotice, setWorkspaceToolNotice] = useState<string | null>(null)
  const availableModelList = useMemo(() => groups.flatMap((g) => g.models), [groups])

  const [captureMonitorId, setCaptureMonitorId] = useState<'primary' | 'secondary'>('primary')
  const [captureRegionInput, setCaptureRegionInput] = useState({ x: 0, y: 0, width: 800, height: 480 })
  const [captureToolMode, setCaptureToolMode] = useState<'redact' | 'draw'>('redact')
  const [captureOverlay, setCaptureOverlay] = useState<CaptureOverlayState>(() => createEmptyCaptureOverlayState())
  const captureCanvasRef = useRef<HTMLCanvasElement | null>(null)
  const captureDragRef = useRef<{
    active: boolean
    startX: number
    startY: number
    points: Array<[number, number]>
  }>({ active: false, startX: 0, startY: 0, points: [] })

  const handleStartScreenCapture = useCallback(
    async () => {
      setCaptureNotice(null)
      if (ephemeralMode) {
        setCaptureNotice('临时会话不支持截屏暂存或提交附件（不会写入本地磁盘）')
        return null
      }
      try {
        const region = buildScreenCaptureRegion({
          displayId: captureMonitorId,
          x: captureRegionInput.x,
          y: captureRegionInput.y,
          width: captureRegionInput.width,
          height: captureRegionInput.height,
        })
        const staged = await api.captureScreenRegion({
          region,
          includeCursor: false,
        })
        setCaptureOverlay(createEmptyCaptureOverlayState())
        setStagedCapture(staged)
        return staged
      } catch (e) {
        setCaptureNotice(e instanceof Error ? e.message : '区域截屏失败')
        return null
      }
    },
    [captureMonitorId, captureRegionInput, ephemeralMode],
  )

  useEffect(() => {
    const canvas = captureCanvasRef.current
    if (!canvas || !stagedCapture) return
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    const drawAll = (img?: HTMLImageElement) => {
      ctx.clearRect(0, 0, canvas.width, canvas.height)
      if (img) {
        ctx.drawImage(img, 0, 0, canvas.width, canvas.height)
      } else {
        ctx.fillStyle = resolveCaptureBackdropColor()
        ctx.fillRect(0, 0, canvas.width, canvas.height)
      }
      drawCaptureOverlays(ctx, captureOverlay)
    }
    if (stagedCapture.previewBase64) {
      const img = new Image()
      img.onload = () => drawAll(img)
      img.onerror = () => drawAll()
      img.src = `data:image/png;base64,${stagedCapture.previewBase64}`
    } else {
      drawAll()
    }
  }, [stagedCapture, captureOverlay])
  const handleBranchRetryWithModel = useCallback(
    async (parentMessageId: string, nextModelId: string) => {
      if (ephemeralMode) {
        setWorkspaceToolNotice('临时会话不支持分支重答（不会写入本地数据库）')
        return null
      }
      if (!activeId) return null
      const requestId =
        typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? crypto.randomUUID()
          : `branch-${Date.now()}-${Math.random().toString(36).slice(2)}`
      branchRequestIdRef.current = requestId
      setBranchRequestId(requestId)
      try {
        const res = await api.chatBranchRetry(activeId, parentMessageId, nextModelId, null, requestId)
        await loadMessages(activeId)
        setWorkspaceToolNotice(`已基于消息创建分支变体（模型：${nextModelId}），未改动全局手选模型`)
        return res
      } catch (e) {
        await loadMessages(activeId)
        setWorkspaceToolNotice(e instanceof Error ? e.message : '分支重答失败')
        return null
      } finally {
        if (branchRequestIdRef.current === requestId) branchRequestIdRef.current = null
        setBranchRequestId((current) => (current === requestId ? null : current))
      }
    },
    [activeId, ephemeralMode],
  )
  const handleSearchMentions = useCallback(
    async (query: string) => {
      if (!activeId) return []
      const items = await api.mentionSearchCandidates(activeId, query)
      setMentionResults(items)
      return items
    },
    [activeId],
  )
  const teardownEphemeralSession = useCallback(
    async (notice?: string) => {
      // Invalidate every in-flight ephemeral callback/result before awaiting backend teardown.
      const teardownGen = ++ephemeralGenRef.current
      const req = ephemeralRequestIdRef.current
      if (req) await api.chatCancel(req).catch(() => {})
      const sid = ephemeralSessionIdRef.current
      if (sid) await api.ephemeralSessionClose(sid).catch(() => {})
      // A newer ephemeral session was created while teardown was awaiting: leave its state intact.
      if (ephemeralGenRef.current !== teardownGen) return
      const clearKey = ephemeralDraftKeyRef.current || `__ephemeral__:${sid ?? 'pending'}`
      updateDraftText(clearKey, '')
      updateDraftSources(clearKey, [])
      updateDraftTempSearchProvider(clearKey, null)
      updateDraftWebSearchEnabled(clearKey, false)
      setStagedAssetsByDraft((prev) => {
        let changed = false
        const next: Record<string, StagedAttachment[]> = {}
        for (const [draftKeyName, items] of Object.entries(prev)) {
          if (draftKeyName.startsWith('__ephemeral__:')) {
            changed = true
            continue
          }
          next[draftKeyName] = items
        }
        return changed ? next : prev
      })
      ephemeralHomeRef.current = null
      setEphemeralSessionId(null)
      setEphemeralMessages([])
      setEphemeralStreaming(false)
      setEphemeralRequestId(null)
      setEphemeralMode(false)
      setRedactedPreview(null)
      setRedactedPreviewMeta(null)
      setThinkingOptionId(null)
      setThinkingFallbackNotice(false)
      setPreviewLocalId(null)
      setSendPreview(null)
      setAttachmentNotice(null)
      if (notice) setWorkspaceToolNotice(notice)
    },
    [],
  )

  const handleToggleEphemeralMode = useCallback(
    async (enabled: boolean) => {
      if (enabled) {
        const gen = ++ephemeralGenRef.current
        try {
          const created = await api.ephemeralSessionCreate(null)
          if (ephemeralGenRef.current !== gen) {
            void api.ephemeralSessionClose(created.id).catch(() => {})
            return
          }
          ephemeralHomeRef.current = activeId ?? EPHEMERAL_NO_CONVERSATION
          setEphemeralSessionId(created.id)
          setEphemeralMessages([])
          setEphemeralStreaming(false)
          setEphemeralRequestId(null)
          setEphemeralMode(true)
          setWorkspaceToolNotice(`已开启临时会话 (${created.id.slice(0, 8)})，消息仅保存在内存，关闭后零落盘`)
        } catch (e) {
          if (ephemeralGenRef.current === gen) {
            setWorkspaceToolNotice(e instanceof Error ? e.message : '开启临时会话失败')
          }
        }
      } else {
        await teardownEphemeralSession('已关闭并清空临时会话内存')
      }
    },
    [activeId, teardownEphemeralSession],
  )

  const lastEphemeralSeqRef = useRef(ephemeralToggleSeq)
  useEffect(() => {
    onEphemeralModeChange?.(ephemeralMode)
  }, [ephemeralMode, onEphemeralModeChange])

  useEffect(() => {
    if (ephemeralToggleSeq === lastEphemeralSeqRef.current) return
    lastEphemeralSeqRef.current = ephemeralToggleSeq
    void handleToggleEphemeralMode(!ephemeralModeRef.current)
  }, [ephemeralToggleSeq, handleToggleEphemeralMode])

  useEffect(() => {
    if (!workspaceSheet || contextModalTab !== null || captureModalOpen) return
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setWorkspaceSheet(null)
      }
    }
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [workspaceSheet, contextModalTab, captureModalOpen])

  useEffect(() => {
    if (!ephemeralMode) return
    const home = ephemeralHomeRef.current
    if (home === null) return
    const currentHome = activeId ?? EPHEMERAL_NO_CONVERSATION
    if (currentHome === home) return
    // Switching away from the home conversation (including from the no-conversation state)
    // cancels in-flight ephemeral requests, closes the session and clears ephemeral state.
    void teardownEphemeralSession('切换会话已自动关闭临时会话并取消在途请求')
  }, [activeId, ephemeralMode, teardownEphemeralSession])

  useEffect(
    () => () => {
      // Unmount / view switch: cancel in-flight ephemeral & branch requests, close the ephemeral
      // session and wipe its in-memory draft so nothing survives.
      ephemeralGenRef.current += 1
      const req = ephemeralRequestIdRef.current
      if (req) void api.chatCancel(req).catch(() => {})
      const branchReq = branchRequestIdRef.current
      if (branchReq) void api.chatCancel(branchReq).catch(() => {})
      const sid = ephemeralSessionIdRef.current
      if (sid) void api.ephemeralSessionClose(sid).catch(() => {})
      if (ephemeralModeRef.current || sid) {
        const key = `__ephemeral__:${sid ?? 'pending'}`
        updateDraftText(key, '')
        updateDraftSources(key, [])
        updateDraftTempSearchProvider(key, null)
        updateDraftWebSearchEnabled(key, false)
      }
      // Ignore any in-flight redacted preview response after unmount.
      redactedPreviewRequestSeqRef.current += 1
    },
    [],
  )
  const handleToggleMessageFavorite = useCallback(async (messageId: string, nextFav: boolean) => {
    if (ephemeralMode) {
      setWorkspaceToolNotice('临时会话不支持消息收藏（不会写入本地数据库）')
      return
    }
    await api.messageSetFavorite(messageId, nextFav)
    setFavoriteMessageIds((prev) => ({ ...prev, [messageId]: nextFav }))
    setWorkspaceToolNotice(nextFav ? '已收藏该消息' : '已取消消息收藏')
  }, [ephemeralMode])

  const handleSelectMessageVariant = useCallback(
    async (parentMessageId: string, variantId: string) => {
      if (ephemeralMode) {
        setWorkspaceToolNotice('临时会话不支持切换分支（不会写入本地数据库）')
        return
      }
      if (!activeId) return
      await api.messageSelectVariant(activeId, parentMessageId, variantId)
      await loadMessages(activeId)
      setWorkspaceToolNotice(
        variantId === '__original__'
          ? '已切换回原回复分支'
          : `已切换至对话分支变体 ${variantId.slice(0, 8)}`,
      )
    },
    [activeId, ephemeralMode],
  )

  const handleVerifyAndInsertMention = useCallback(
    async (cand: Awaited<ReturnType<typeof api.mentionSearchCandidates>>[number]) => {
      if (ephemeralMode) {
        setWorkspaceToolNotice('临时会话不支持 @ 引用（不会读取或写入当前会话绑定）')
        return
      }
      if (!activeId) return
      const verified = await api.mentionResolveAndVerify(activeId, [cand])
      const checked = verified[0]
      if (!checked || !checked.valid) {
        setWorkspaceToolNotice(`引用校验拦截：${checked?.error ?? '无权限或已过期'}`)
        return
      }
      const versionSuffix = checked.versionId ? `@${checked.versionId}` : ''
      updateDraftText(draftKey, `${draft.text} @[${checked.label}](${checked.kind}:${checked.id}${versionSuffix}) `)
      setWorkspaceToolNotice(`已校验并插入 @ 引用：${checked.label}`)
    },
    [activeId, draft.text, draftKey, ephemeralMode],
  )

  const handleInspectRedactedPreview = useCallback(
    async (draftContent: string, ephemeral = ephemeralMode) => {
      const targetConvId = ephemeral ? ephemeralSessionId : activeId
      if (!targetConvId || !modelId) return null
      const requestSeq = ++redactedPreviewRequestSeqRef.current
      setRedactedPreview(null)
      setRedactedPreviewMeta(null)
      try {
        const selectedSlices: SendPreviewSliceInput[] = stagedAssets
          .filter(
            (item): item is StagedAttachment & {
              asset: NonNullable<StagedAttachment['asset']>
              selectedSlice: AssetSliceSelector
            } =>
              item.status === 'ready' &&
              item.selectedForSend &&
              item.selectedSlice !== null &&
              item.asset !== null,
          )
          .map((item) => ({ assetId: item.asset.id, slice: item.selectedSlice }))
        const preview = await api.chatPreviewRedactedRequest(
          targetConvId,
          modelId,
          draftContent,
          ephemeral,
          ephemeral ? [] : selectedSlices,
          ephemeral ? [] : draft.sources,
          ephemeral ? null : scopedTarget,
          ephemeral ? null : activeArtifactContext,
          ephemeral ? null : draft.tempSearchProviderId,
          ephemeral ? null : webSearchEnabled,
          ephemeral ? null : toolApprovalPolicy,
        )
        if (redactedPreviewRequestSeqRef.current !== requestSeq) return null
        setRedactedPreview(preview.redactedPreview)
        setRedactedPreviewMeta(preview)
        const notice = preview.blockedReason
          ? `上下文预算已阻断发送：${preview.blockedReason}`
          : preview.trimmed
            ? '上下文已按预算裁剪后生成请求预览'
            : null
        setWorkspaceToolNotice(notice)
        return preview.redactedPreview
      } catch (e) {
        if (redactedPreviewRequestSeqRef.current === requestSeq) {
          const message =
            e instanceof Error
              ? e.message
              : e && typeof e === 'object' && 'message' in e
                ? String((e as { message?: unknown }).message ?? '脱敏预览失败')
                : '脱敏预览失败'
          setWorkspaceToolNotice(message)
        }
        return null
      }
    },
    [
      activeId,
      ephemeralSessionId,
      modelId,
      ephemeralMode,
      stagedAssets,
      draft.sources,
      draft.tempSearchProviderId,
      scopedTarget,
      activeArtifactContext,
      webSearchEnabled,
      toolApprovalPolicy,
    ],
  )
  const handleStartParallelCompare = useCallback(async () => {
    if (ephemeralMode) {
      setWorkspaceToolNotice('临时会话不支持并行比较（不会写入本地数据库）')
      return
    }
    if (!activeId) return
    const chosen = compareSelectedModels.length >= 2
      ? compareSelectedModels
      : availableModelList.slice(0, 2).map((m) => m.id)
    if (chosen.length < 2) {
      setWorkspaceToolNotice('并行比较至少需要 2 个可用模型')
      return
    }
    try {
      const projectId = activeConversation?.projectId ?? null
      const run = await api.compareRunStart(
        activeId,
        chosen,
        compareBudget,
        null,
        null,
        projectId,
      )
      setCompareRun(run)
      setWorkspaceToolNotice(null)
    } catch (err) {
      setWorkspaceToolNotice(toAppError(err).message)
    }
  }, [activeId, activeConversation?.projectId, compareSelectedModels, compareBudget, availableModelList, ephemeralMode])

  // Restore the latest persisted/background compare run when switching conversations so
  // results produced after the initial `compare_run_start` response are recoverable.
  useEffect(() => {
    setCompareRun(null)
    if (!activeId) return
    let cancelled = false
    void api
      .compareRunList(activeId, activeConversation?.projectId ?? null)
      .then((runs) => {
        if (cancelled) return
        const latest = runs[0] ?? null
        setCompareRun(latest && latest.conversationId === activeId ? latest : null)
      })
      .catch(() => {
        if (!cancelled) setCompareRun(null)
      })
    return () => {
      cancelled = true
    }
  }, [activeId, activeConversation?.projectId])
  const handleRunEvidenceVerify = useCallback(async () => {
    if (!activeId) return
    const latestAssistant = [...messages].reverse().find((m) => m.role === 'assistant')
    const claimText = latestAssistant?.content.slice(0, 120) || '当前回答主张'
    let snapshotIds: string[] = []
    if (latestAssistant) {
      try {
        const views = await api.sourcesForMessage(latestAssistant.id)
        snapshotIds = Array.from(
          new Set(
            views
              .map((v) => v.snapshot.id)
              .filter((id): id is string => typeof id === 'string' && id.length > 0),
          ),
        ).slice(0, 8)
      } catch {
        snapshotIds = []
      }
      if (snapshotIds.length === 0) {
        snapshotIds = (latestAssistant.sources ?? [])
          .map((s) => s.id)
          .filter((id): id is string => typeof id === 'string' && id.length > 0)
          .slice(0, 8)
      }
    }
    const checks = await api.evidenceVerifyClaims(activeId, [
      { claimId: `claim-${Date.now()}`, claimText, snapshotIds },
    ])
    setEvidenceChecks(checks)
    if (snapshotIds.length === 0) {
      setWorkspaceToolNotice('当前回答没有可核查的来源快照，已标记为未核实')
    }
  }, [activeId, messages])
  const instructionScopes =
    activeConversation && capabilities?.systemInstruction && capabilities.systemInstruction !== 'supported'
      ? activeInstructionScopes({
          mode: activeConversation.systemPromptMode,
          override: activeConversation.systemPromptOverride,
          globalInstructions: preferences.globalInstructions,
          projectName: activeProject?.project.name ?? null,
          projectHasInstructions: activeProject?.project.currentInstructionRevisionId != null,
        })
      : []
  const instructionBlocked = instructionScopes.length > 0

  const defaultSearchProvider = searchProviders.find((sp) => sp.id === preferences.defaultSearchProviderId) ?? null
  const activeSearchProvider = useMemo(() => {
    if (draft.tempSearchProviderId) {
      return searchProviders.find((sp) => sp.id === draft.tempSearchProviderId) ?? null
    }
    return defaultSearchProvider
  }, [draft.tempSearchProviderId, searchProviders, defaultSearchProvider])

  useEffect(() => {
    if (!modelId) {
      setCapabilities(null)
      return
    }
    let current = true
    setCapabilities(null)
    void api.modelCapabilities(modelId).then(
      (result) => {
        if (current) setCapabilities(result)
      },
      () => {
        if (current) setCapabilities(null)
      },
    )
    return () => {
      current = false
    }
  }, [modelId, settingsOpen, capabilitiesRevision])

  useEffect(() => {
    if (!modelId || settingsOpen) return
    let current = true
    void api.chatToolAvailability(
      modelId,
      draft.tempSearchProviderId,
      activeId,
      webSearchEnabled,
      toolApprovalPolicy,
    ).then(
      (result) => { if (current) setToolAvailability(result) },
      () => { if (current) setToolAvailability(null) },
    )
    return () => { current = false }
  }, [modelId, preferences, settingsOpen, draft.tempSearchProviderId, activeId, webSearchEnabled, toolApprovalPolicy, capabilitiesRevision])

  useEffect(() => {
    setThinkingFallbackNotice(false)
    if (!activeId || !modelId) {
      setThinkingOptionId(null)
      return
    }
    if (ephemeralMode) {
      setThinkingOptionId(null)
      return
    }
    try {
      setThinkingOptionId(localStorage.getItem(`muse-thinking:${activeId}:${modelId}`))
    } catch {
      setThinkingOptionId(null)
    }
  }, [activeId, modelId, ephemeralMode])

  // If a previously saved thinking level is no longer valid after capability refresh, fall back to default and notify.
  useEffect(() => {
    if (!capabilities || !thinkingOptionId) return
    if (!capabilities.thinkingOptions.some((o) => o.id === thinkingOptionId)) {
      setThinkingOptionId(null)
      if (activeId && modelId) {
        try {
          localStorage.removeItem(`muse-thinking:${activeId}:${modelId}`)
        } catch {
          // Non-fatal preference cleanup failure.
        }
      }
      setThinkingFallbackNotice(true)
    }
  }, [capabilities, thinkingOptionId, activeId, modelId])

  // Dismiss transient popovers, preview, and inline-edit state when switching conversations.
  useEffect(() => {
    setToolMenuOpen(false)
    setInsertMenuOpen(false)
    setWorkspaceSheet(null)
    setContextModalTab(null)
    setCaptureModalOpen(false)
    setSendError(null)
    setSearchSetupNotice(null)
    setPreviewLocalId(null)
    setSendPreview(null)
    setAttachmentNotice(null)
    setEditingMessageId(null)
    setEditingDraft('')
    setEditingError(null)
    setEditingSubmitting(false)
    setRollingBackId(null)
    setPendingConfirm(null)
  }, [activeId])

  // Exit idle inline editing or confirmation modals if streaming starts in this conversation.
  useEffect(() => {
    if (!streaming || editingSubmitting) return
    setEditingMessageId(null)
    setEditingDraft('')
    setEditingError(null)
    setPendingConfirm(null)
  }, [streaming, editingSubmitting])

  const handleChangeToolPolicy = useCallback((next: ToolApprovalPolicy) => {
    setToolApprovalPolicy(next)
  }, [])

  const handleToggleWebSearch = useCallback(() => {
    setSearchSetupNotice(null)
    const next = !webSearchEnabled
    if (next && (!activeSearchProvider || !activeSearchProvider.hasKey)) {
      setSearchSetupNotice(
        !activeSearchProvider
          ? '尚未选择默认联网搜索服务商，配置后即可生效。'
          : `「${activeSearchProvider.name}」缺少 API Key，配置密钥后即可生效。`,
      )
    }
    if (ephemeralMode || !activeId) {
      // B07: never mutate the active conversation row in ephemeral mode; keep the toggle in
      // the in-memory draft only.
      updateDraftWebSearchEnabled(draftKey, next)
    } else {
      void setConversationWebSearchEnabled(activeId, next)
    }
  }, [activeId, activeSearchProvider, draftKey, ephemeralMode, webSearchEnabled])

  const updateThinkingOption = (id: string | null) => {
    setThinkingFallbackNotice(false)
    setThinkingOptionId(id)
    if (!activeId || !modelId || ephemeralMode) return
    const key = `muse-thinking:${activeId}:${modelId}`
    try {
      if (id) localStorage.setItem(key, id)
      else localStorage.removeItem(key)
    } catch {
      // Non-fatal preference storage failure.
    }
  }

  // ---- auto-scroll: follow the stream unless the user has scrolled up
  const OUTER_BOTTOM_THRESHOLD = 48
  const scrollRef = useRef<HTMLDivElement>(null)
  const messageListRef = useRef<HTMLOListElement>(null)
  const stickRef = useRef(true)
  const highlightMessageIdRef = useRef(highlightMessageId)
  highlightMessageIdRef.current = highlightMessageId
  const outerScrollFrameRef = useRef<number | null>(null)
  const outerResizeRafRef = useRef<number | null>(null)
  const outerWasHiddenRef = useRef(false)
  const outerLastScrollTopRef = useRef(0)
  const outerLastScrollHeightRef = useRef(0)
  const outerProgrammaticScrollTopRef = useRef<number | null>(null)
  const prependAnchorRef = useRef<{
    conversationId: string
    messageId: string | null
    offsetTop: number
    prevScrollHeight: number
    prevScrollTop: number
    prevFirstMessageId: string | null
  } | null>(null)
  const [showScrollToBottom, setShowScrollToBottom] = useState(false)

  const cancelOuterScrollAnim = useCallback(() => {
    if (outerScrollFrameRef.current !== null) {
      cancelAnimationFrame(outerScrollFrameRef.current)
      outerScrollFrameRef.current = null
    }
  }, [])

  const handleLoadOlder = useCallback(() => {
    if (!activeId || !hasOlder || loadingOlder) return
    const el = scrollRef.current
    if (el && el.clientHeight > 0) {
      const viewportTop = el.getBoundingClientRect().top
      const nodes = el.querySelectorAll<HTMLElement>('[data-message-id]')
      let anchorId: string | null = null
      let offsetTop = 0
      for (const node of nodes) {
        const rect = node.getBoundingClientRect()
        if (rect.bottom > viewportTop + 1) {
          anchorId = node.getAttribute('data-message-id')
          offsetTop = rect.top - viewportTop
          break
        }
      }
      prependAnchorRef.current = {
        conversationId: activeId,
        messageId: anchorId,
        offsetTop,
        prevScrollHeight: el.scrollHeight,
        prevScrollTop: el.scrollTop,
        prevFirstMessageId: messagesRef.current[0]?.id ?? null,
      }
      stickRef.current = false
      cancelOuterScrollAnim()
      outerProgrammaticScrollTopRef.current = null
    }
    void loadOlderMessages(activeId)
  }, [activeId, hasOlder, loadingOlder, cancelOuterScrollAnim])

  const handleLoadNewer = useCallback(() => {
    if (!activeId || !hasNewer || loadingNewer) return
    void loadNewerMessages(activeId)
  }, [activeId, hasNewer, loadingNewer])

  const pinOuterToBottom = useCallback((el: HTMLDivElement) => {
    if (el.clientHeight === 0) return
    const prevTop = el.scrollTop
    const goal = Math.max(0, el.scrollHeight - el.clientHeight)
    el.scrollTop = goal
    const applied = el.scrollTop
    outerLastScrollTopRef.current = applied
    outerLastScrollHeightRef.current = el.scrollHeight
    if (Math.abs(applied - prevTop) > 0.01) {
      outerProgrammaticScrollTopRef.current = applied
    }
    setShowScrollToBottom(false)
  }, [])

  const armOuterSmoothToBottom = useCallback(() => {
    const el = scrollRef.current
    if (!el || el.clientHeight === 0) return
    if (prefersReducedMotion()) {
      cancelOuterScrollAnim()
      pinOuterToBottom(el)
      return
    }
    if (outerScrollFrameRef.current !== null) return
    const step = () => {
      const node = scrollRef.current
      if (!node || node.clientHeight === 0 || !stickRef.current || highlightMessageIdRef.current) {
        outerScrollFrameRef.current = null
        return
      }
      const metrics = {
        scrollTop: node.scrollTop,
        scrollHeight: node.scrollHeight,
        clientHeight: node.clientHeight,
      }
      if (shouldAbortAnimationBeforeWrite(node.scrollTop, outerLastScrollTopRef.current, metrics)) {
        stickRef.current = false
        outerProgrammaticScrollTopRef.current = null
        outerLastScrollTopRef.current = node.scrollTop
        outerLastScrollHeightRef.current = node.scrollHeight
        outerScrollFrameRef.current = null
        const dist = distanceFromBottom(metrics)
        setShowScrollToBottom(
          dist >= OUTER_BOTTOM_THRESHOLD && node.scrollHeight > node.clientHeight + OUTER_BOTTOM_THRESHOLD,
        )
        return
      }
      const goal = Math.max(0, node.scrollHeight - node.clientHeight)
      if (node.scrollTop >= goal - 0.5) {
        outerLastScrollTopRef.current = node.scrollTop
        outerLastScrollHeightRef.current = node.scrollHeight
        outerScrollFrameRef.current = null
        return
      }
      const prevTop = node.scrollTop
      const next = easeScrollTop(node.scrollTop, goal)
      node.scrollTop = next
      let applied = node.scrollTop
      const quantized = resolveQuantizedStep(prevTop, next, applied, goal)
      if (quantized.fallbackTarget !== null) {
        node.scrollTop = quantized.fallbackTarget
        applied = node.scrollTop
      }
      outerLastScrollTopRef.current = applied
      outerLastScrollHeightRef.current = node.scrollHeight
      if (Math.abs(applied - prevTop) > 0.01) {
        outerProgrammaticScrollTopRef.current = applied
      }
      const stuckAtClamp = quantized.fallbackTarget !== null && applied <= prevTop + 0.01
      if (quantized.reachedEnd || stuckAtClamp || applied >= goal - 0.5) {
        outerScrollFrameRef.current = null
        return
      }
      outerScrollFrameRef.current = requestAnimationFrame(step)
    }
    outerScrollFrameRef.current = requestAnimationFrame(step)
  }, [cancelOuterScrollAnim, pinOuterToBottom])

  const onScroll = useCallback(() => {
    const el = scrollRef.current
    if (!el || el.clientHeight === 0) return
    const metrics = {
      scrollTop: el.scrollTop,
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
    }
    const resolution = resolveScrollEvent(
      {
        stick: stickRef.current,
        lastScrollTop: outerLastScrollTopRef.current,
        lastScrollHeight: outerLastScrollHeightRef.current,
        programmaticScrollTop: outerProgrammaticScrollTopRef.current,
        animActive: outerScrollFrameRef.current !== null,
      },
      metrics,
      OUTER_BOTTOM_THRESHOLD,
    )
    outerLastScrollTopRef.current = metrics.scrollTop
    outerLastScrollHeightRef.current = metrics.scrollHeight
    outerProgrammaticScrollTopRef.current = resolution.programmaticScrollTop
    stickRef.current = resolution.stick
    if (resolution.cancelAnimation) {
      cancelOuterScrollAnim()
    }
    const dist = distanceFromBottom(metrics)
    setShowScrollToBottom(
      hasNewer ||
        (!resolution.stick &&
          dist >= OUTER_BOTTOM_THRESHOLD &&
          metrics.scrollHeight > metrics.clientHeight + OUTER_BOTTOM_THRESHOLD),
    )
    if (
      activeId &&
      hasOlder &&
      !loadingOlder &&
      !highlightMessageIdRef.current &&
      metrics.scrollTop <= 120 &&
      metrics.scrollHeight > metrics.clientHeight + OUTER_BOTTOM_THRESHOLD
    ) {
      handleLoadOlder()
    } else if (
      activeId &&
      hasNewer &&
      !loadingNewer &&
      !highlightMessageIdRef.current &&
      dist <= 120
    ) {
      handleLoadNewer()
    }
  }, [activeId, hasOlder, loadingOlder, hasNewer, loadingNewer, cancelOuterScrollAnim, handleLoadOlder, handleLoadNewer])

  const onWheel = useCallback(
    (e: React.WheelEvent<HTMLDivElement>) => {
      const el = scrollRef.current
      if (!el || el.clientHeight === 0) return
      if (hasScrollableDescendantInDirection(e.target, el, e.deltaY)) return
      const metrics = {
        scrollTop: el.scrollTop,
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
      }
      const intent = resolveWheelIntent(e.deltaY, metrics, OUTER_BOTTOM_THRESHOLD)
      if (intent === 'detach') {
        stickRef.current = false
        outerProgrammaticScrollTopRef.current = null
        cancelOuterScrollAnim()
        const dist = distanceFromBottom(metrics)
        if (
          dist >= OUTER_BOTTOM_THRESHOLD &&
          metrics.scrollHeight > metrics.clientHeight + OUTER_BOTTOM_THRESHOLD
        ) {
          setShowScrollToBottom(true)
        }
      } else if (intent === 'attach') {
        stickRef.current = true
        setShowScrollToBottom(false)
      }
    },
    [cancelOuterScrollAnim],
  )

  const scrollToBottom = useCallback(() => {
    if (activeId && hasNewer) {
      stickRef.current = true
      setShowScrollToBottom(false)
      void loadLatestMessages(activeId)
      return
    }
    const el = scrollRef.current
    if (!el || el.clientHeight === 0) return
    stickRef.current = true
    setShowScrollToBottom(false)
    outerLastScrollTopRef.current = el.scrollTop
    outerLastScrollHeightRef.current = el.scrollHeight
    armOuterSmoothToBottom()
  }, [activeId, hasNewer, armOuterSmoothToBottom])

  useLayoutEffect(() => {
    cancelOuterScrollAnim()
    outerProgrammaticScrollTopRef.current = null
    outerWasHiddenRef.current = false
    prependAnchorRef.current = null
    stickRef.current = !highlightMessageId && !hasNewer
    if (!highlightMessageId && !hasNewer) setShowScrollToBottom(false)
    const el = scrollRef.current
    if (el && el.clientHeight > 0) {
      outerLastScrollTopRef.current = el.scrollTop
      outerLastScrollHeightRef.current = el.scrollHeight
    } else {
      outerLastScrollTopRef.current = 0
      outerLastScrollHeightRef.current = 0
    }
  }, [activeId, highlightMessageId, hasNewer, cancelOuterScrollAnim])

  useLayoutEffect(() => {
    const el = scrollRef.current
    if (!el) return
    const anchor = prependAnchorRef.current
    if (
      anchor &&
      anchor.conversationId === activeId &&
      messages.length > 0 &&
      messages[0]?.id !== anchor.prevFirstMessageId
    ) {
      prependAnchorRef.current = null
      if (el.clientHeight > 0) {
        let adjusted = false
        if (anchor.messageId) {
          const node = el.querySelector<HTMLElement>(`[data-message-id="${anchor.messageId}"]`)
          if (node) {
            const delta =
              node.getBoundingClientRect().top - el.getBoundingClientRect().top - anchor.offsetTop
            el.scrollTop = Math.max(0, el.scrollTop + delta)
            adjusted = true
          }
        }
        if (!adjusted) {
          el.scrollTop = Math.max(0, anchor.prevScrollTop + (el.scrollHeight - anchor.prevScrollHeight))
        }
        const applied = el.scrollTop
        outerLastScrollTopRef.current = applied
        outerLastScrollHeightRef.current = el.scrollHeight
        outerProgrammaticScrollTopRef.current = applied
        stickRef.current = false
      }
      return
    }
    if (highlightMessageId) return
    if (hasNewer) {
      setShowScrollToBottom(true)
      return
    }
    if (el.clientHeight === 0) {
      outerWasHiddenRef.current = true
      return
    }
    if (stickRef.current) {
      if (outerScrollFrameRef.current === null) {
        pinOuterToBottom(el)
      } else {
        setShowScrollToBottom(false)
      }
    } else if (
      distanceFromBottom({
        scrollTop: el.scrollTop,
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
      }) >= OUTER_BOTTOM_THRESHOLD
    ) {
      setShowScrollToBottom(true)
    }
  }, [messages, activeId, highlightMessageId, hasNewer, pinOuterToBottom])

  const hasMessages = messages.length > 0
  useEffect(() => {
    if (typeof ResizeObserver === 'undefined') return
    const viewport = scrollRef.current
    if (!viewport) return
    const list = messageListRef.current
    const observer = new ResizeObserver(() => {
      const el = scrollRef.current
      if (!el) return
      if (el.clientHeight === 0) {
        outerWasHiddenRef.current = true
        if (outerResizeRafRef.current !== null) {
          cancelAnimationFrame(outerResizeRafRef.current)
          outerResizeRafRef.current = null
        }
        cancelOuterScrollAnim()
        return
      }
      if (outerWasHiddenRef.current) {
        outerWasHiddenRef.current = false
        if (outerResizeRafRef.current !== null) {
          cancelAnimationFrame(outerResizeRafRef.current)
          outerResizeRafRef.current = null
        }
        if (highlightMessageIdRef.current) return
        if (stickRef.current) {
          pinOuterToBottom(el)
        } else {
          const maxScrollTop = Math.max(0, el.scrollHeight - el.clientHeight)
          const targetTop = Math.min(outerLastScrollTopRef.current, maxScrollTop)
          el.scrollTop = targetTop
          const applied = el.scrollTop
          outerLastScrollTopRef.current = applied
          outerLastScrollHeightRef.current = el.scrollHeight
          outerProgrammaticScrollTopRef.current = applied
          const dist = distanceFromBottom({
            scrollTop: applied,
            scrollHeight: el.scrollHeight,
            clientHeight: el.clientHeight,
          })
          setShowScrollToBottom(
            dist >= OUTER_BOTTOM_THRESHOLD && el.scrollHeight > el.clientHeight + OUTER_BOTTOM_THRESHOLD,
          )
        }
        return
      }
      if (outerResizeRafRef.current !== null) return
      outerResizeRafRef.current = requestAnimationFrame(() => {
        outerResizeRafRef.current = null
        if (highlightMessageIdRef.current) return
        const node = scrollRef.current
        if (!node || node.clientHeight === 0) return
        if (stickRef.current) {
          if (outerScrollFrameRef.current === null) {
            pinOuterToBottom(node)
          }
        } else {
          const dist = distanceFromBottom({
            scrollTop: node.scrollTop,
            scrollHeight: node.scrollHeight,
            clientHeight: node.clientHeight,
          })
          setShowScrollToBottom(
            dist >= OUTER_BOTTOM_THRESHOLD && node.scrollHeight > node.clientHeight + OUTER_BOTTOM_THRESHOLD,
          )
        }
      })
    })
    observer.observe(viewport)
    if (list) observer.observe(list)
    return () => {
      observer.disconnect()
      if (outerResizeRafRef.current !== null) {
        cancelAnimationFrame(outerResizeRafRef.current)
        outerResizeRafRef.current = null
      }
    }
  }, [hasMessages, pinOuterToBottom, cancelOuterScrollAnim])

  useEffect(() => cancelOuterScrollAnim, [cancelOuterScrollAnim])

  useEffect(() => {
    if (!highlightMessageId) return
    let clearTimer: number | null = null
    const raf = window.requestAnimationFrame(() => {
      const node = scrollRef.current?.querySelector<HTMLElement>(`[data-message-id="${highlightMessageId}"]`)
      if (node) {
        cancelOuterScrollAnim()
        outerProgrammaticScrollTopRef.current = null
        stickRef.current = false
        node.scrollIntoView({ behavior: 'smooth', block: 'center' })
        clearTimer = window.setTimeout(() => onClearHighlightMessage?.(), 2400)
      }
    })
    return () => {
      window.cancelAnimationFrame(raf)
      if (clearTimer !== null) window.clearTimeout(clearTimer)
    }
  }, [highlightMessageId, messages, onClearHighlightMessage, cancelOuterScrollAnim])

  const handleFilesSelected = useCallback(async (files: File[]) => {
    if (files.length === 0) return
    if (ephemeralMode) {
      // B07: importing attachment bytes writes assets to disk, so ephemeral sessions reject it
      // before touching the attachment pipeline/storage.
      setAttachmentNotice('临时会话不支持导入附件（附件不会写入本地磁盘）')
      return
    }
    setAttachmentNotice(null)
    try {
      const encoded = await Promise.all(
        files.map(async (file) => {
          const buffer = await file.arrayBuffer()
          const bytes = new Uint8Array(buffer)
          let binary = ''
          for (let i = 0; i < bytes.length; i += 0x8000) {
            binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
          }
          return {
            originalName: file.name,
            base64Data: btoa(binary),
            confirmed: true,
          }
        }),
      )
      const result = await api.attachmentImportBytes(encoded, null)
      if (result.assets.length > 0) {
        const mapped: StagedAttachment[] = result.assets.map((asset) => ({
          localId: asset.id,
          asset,
          fileName: asset.originalName,
          sizeBytes: asset.sizeBytes,
          kindHint: asset.kind,
          status: asset.parseStatus === 'unsupported' ? 'unsupported' : asset.parseStatus === 'failed' ? 'error' : 'ready',
          error: asset.parseError,
          preview: null,
          warnings: [],
          selectedSlice: null,
          selectedForSend: asset.kind === 'image',
        }))
        setStagedAssets((prev) => {
          const existing = new Set(prev.map((a) => a.localId))
          return [...prev, ...mapped.filter((a) => !existing.has(a.localId))]
        })
        for (const item of mapped) {
          if (item.kindHint === 'image' && item.status === 'ready') {
            void api.attachmentPreview(item.asset!.id).then(
              (preview) => {
                setStagedAssets((prev) =>
                  prev.map((a) => (a.localId === item.localId ? { ...a, preview } : a)),
                )
              },
              () => {
                // Thumbnail preview is best-effort; original bytes are still sent.
              },
            )
          }
        }
      }
      if (result.rejected.length > 0) {
        setAttachmentNotice(result.rejected.map((r) => `${r.name}：${r.reason}`).join('；'))
      }
    } catch (error) {
      setAttachmentNotice(toAppError(error).message)
    }
  }, [ephemeralMode, setStagedAssets])

  const targetModelSummary = useMemo<TargetModelSummary | null>(() => {
    if (!modelId) return null
    const model = allModels.find((m) => m.id === modelId)
    if (!model) return null
    const provider = providers.find((p) => p.id === model.providerId)
    return {
      modelId: model.id,
      displayName: model.name,
      visionState: capabilities?.vision ?? 'unknown',
      authMode: provider?.authMode ?? 'api-key',
    }
  }, [allModels, capabilities?.vision, modelId, providers])

  const openAttachmentPreview = useCallback(async (localId: string) => {
    setPreviewLocalId(localId)
    setSendPreview(null)
    const item = stagedAssets.find((a) => a.localId === localId)
    if (!item?.asset || item.preview) return
    try {
      const preview = await api.attachmentPreview(item.asset.id)
      setStagedAssets((prev) =>
        prev.map((entry) => (entry.localId === localId ? { ...entry, preview, warnings: preview.warnings } : entry)),
      )
    } catch (error) {
      setAttachmentNotice(toAppError(error).message)
    }
  }, [stagedAssets])

  const requestSendPreview = useCallback(async (localId: string, slice: AssetSliceSelector) => {
    const item = stagedAssets.find((a) => a.localId === localId)
    const model = allModels.find((m) => m.id === modelId)
    const provider = model ? providers.find((p) => p.id === model.providerId) : undefined
    if (!item?.asset || !model || !provider) return
    setLoadingPreview(true)
    try {
      const preview = await api.attachmentBuildSendPreview(
        {
          protocol: provider.protocol,
          authMode: provider.authMode,
          presetId: provider.presetId,
          baseUrl: provider.baseUrl,
          remoteModelId: model.remoteId,
          capabilityVision: capabilities?.vision ?? 'unknown',
        },
        [{ assetId: item.asset.id, slice }],
        null,
      )
      setSendPreview(preview)
    } catch (error) {
      setAttachmentNotice(toAppError(error).message)
    } finally {
      setLoadingPreview(false)
    }
  }, [allModels, capabilities?.vision, modelId, providers, stagedAssets])

  const handleStartResearch = useCallback(async () => {
    setToolMenuOpen(false)
    if (ephemeralMode) {
      setSendError('临时会话不支持创建专题研究（不会写入本地数据库）')
      return
    }
    if (!activeId) {
      setSendError('请先打开或创建一个会话后再发起专题研究。')
      return
    }
    const goal = draft.text.trim()
    if (!goal) {
      setSendError('请先在输入框填写研究主题或问题，再点击「专题研究」。')
      return
    }
    setSendError(null)
    try {
      const run = await api.researchRunCreate(
        activeId,
        goal,
        null,
        null,
        activeSearchProvider?.id ?? null,
        2,
        null,
      )
      setResearchProgress(activeId, {
        runId: run.id,
        batchId: null,
        stage: run.stage,
        budgetUsed: run.budgetUsed,
        budgetLimit: run.budgetLimit,
        reconfirmRequired: run.reconfirmRequired,
        message: run.goal,
      })
    } catch (error) {
      setSendError(toAppError(error).message)
    }
  }, [activeId, activeSearchProvider?.id, draft.text, ephemeralMode])

  const refreshResearchCard = useCallback(
    async (runId: string) => {
      if (!activeId) return
      try {
        const detail = await api.researchRunGet(runId)
        setResearchProgress(activeId, {
          runId: detail.run.id,
          batchId: null,
          stage: detail.run.stage,
          budgetUsed: detail.run.budgetUsed,
          budgetLimit: detail.run.budgetLimit,
          reconfirmRequired: detail.run.reconfirmRequired,
          message: detail.run.goal,
        })
      } catch {
        // Keep the last rendered card if the refresh fails.
      }
    },
    [activeId],
  )

  const executeResearch = useCallback(
    async (runId: string) => {
      if (executingRef.current) return
      if (ephemeralMode) {
        setSendError('临时会话不支持执行专题研究（不会写入本地数据库）')
        return
      }
      if (!activeId) return
      if (!modelId) {
        setSendError('请先选择可用模型后再发起专题研究。')
        return
      }
      executingRef.current = true
      setExecuting(true)
      setSendError(null)
      try {
        await api.researchRunExecute(runId, modelId, selectedThinkingOption?.setting ?? null, (event) => {
          if (event.type === 'researchProgress') {
            setResearchProgress(activeId, {
              runId: event.runId,
              batchId: event.batchId,
              stage: event.stage,
              budgetUsed: event.budgetUsed,
              budgetLimit: event.budgetLimit,
              reconfirmRequired: event.reconfirmRequired,
              message: event.message,
            })
          } else if (event.type === 'sourcesUpdated') {
            setMessageSources(event.messageId, event.sources)
          }
        })
        await loadMessages(activeId)
        const detail = await api.researchRunGet(runId)
        await refreshResearchCard(runId)
        if (draft.text.trim() && draft.text.trim() === detail.run.goal) {
          updateDraftText(draftKey, '')
        }
      } catch (error) {
        setSendError(toAppError(error).message)
        await refreshResearchCard(runId)
      } finally {
        executingRef.current = false
        setExecuting(false)
      }
    },
    [activeId, modelId, selectedThinkingOption, draft.text, draftKey, updateDraftText, refreshResearchCard, ephemeralMode],
  )

  const onSend = useCallback(async () => {
    const text = draft.text.trim()
    const hasAttachment = stagedAssets.some((item) => item.status === 'ready' && item.selectedForSend && item.selectedSlice !== null && item.asset !== null)
    if ((!text && !hasAttachment) || !modelId || streaming || ephemeralStreaming || submittingRef.current) return
    // B07: Ephemeral sessions MUST route exclusively through ephemeralSessionId in memory (zero DB/localStorage writes)
    if (ephemeralMode && ephemeralSessionId) {
      if (
        stagedAssets.some(
          (item) =>
            item.status === 'ready' &&
            item.selectedForSend &&
            item.selectedSlice !== null &&
            item.asset !== null,
        ) ||
        draft.sources.length > 0 ||
        scopedTarget !== null
      ) {
        setSendError('临时会话不支持附件、来源引用或编辑目标，请移除后再发送')
        return
      }
      submittingRef.current = true
      setSubmitting(true)
      setSendError(null)
      setEphemeralStreaming(true)
      const sendGen = ephemeralGenRef.current
      const sendSessionId = ephemeralSessionId
      const isCurrentEphemeralSend = () =>
        ephemeralGenRef.current === sendGen &&
        ephemeralModeRef.current &&
        ephemeralSessionIdRef.current === sendSessionId
      const now = Date.now()
      const userTmpId = `eph-u-${now}`
      const asstTmpId = `eph-a-${now}`
      const userMsg: Message = {
        id: userTmpId,
        conversationId: ephemeralSessionId,
        role: 'user',
        content: text,
        reasoningContent: null,
        status: 'done',
        modelId: null,
        usage: null,
        error: null,
        toolCalls: [],
        blocks: [],
        sources: [],
        attachments: [],
        createdAt: now,
      }
      const asstMsg: Message = {
        id: asstTmpId,
        conversationId: ephemeralSessionId,
        role: 'assistant',
        content: '',
        reasoningContent: null,
        status: 'streaming',
        modelId,
        usage: null,
        error: null,
        toolCalls: [],
        blocks: [],
        sources: [],
        attachments: [],
        createdAt: now + 1,
      }
      setEphemeralMessages((prev) => [...prev, userMsg, asstMsg])
      updateDraftText(draftKey, '')
      try {
        const res = await api.chatSend(
          ephemeralSessionId,
          modelId,
          text,
          selectedThinkingOption?.setting ?? null,
          (ev) => {
            if (!isCurrentEphemeralSend()) return
            if (ev.type === 'delta') {
              setEphemeralMessages((prev) =>
                prev.map((m) => (m.id === asstTmpId ? { ...m, content: m.content + ev.text } : m)),
              )
            } else if (ev.type === 'reasoningDelta') {
              setEphemeralMessages((prev) =>
                prev.map((m) =>
                  m.id === asstTmpId
                    ? { ...m, reasoningContent: (m.reasoningContent ?? '') + ev.text }
                    : m,
                ),
              )
            } else if (ev.type === 'usage') {
              setEphemeralMessages((prev) =>
                prev.map((m) =>
                  m.id === asstTmpId
                    ? {
                        ...m,
                        usage: {
                          inputTokens: ev.inputTokens,
                          outputTokens: ev.outputTokens,
                          reasoningTokens: ev.reasoningTokens ?? null,
                          durationMs: ev.durationMs ?? null,
                          tps: ev.tps ?? null,
                        },
                      }
                    : m,
                ),
              )
            } else if (ev.type === 'error') {
              setEphemeralMessages((prev) =>
                prev.map((m) =>
                  m.id === asstTmpId ? { ...m, status: 'error', error: ev.error } : m,
                ),
              )
              setEphemeralStreaming(false)
              setEphemeralRequestId(null)
            } else if (ev.type === 'done') {
              setEphemeralMessages((prev) =>
                prev.map((m) =>
                  m.id === asstTmpId && m.status === 'streaming' ? { ...m, status: 'done' } : m,
                ),
              )
              setEphemeralStreaming(false)
              setEphemeralRequestId(null)
            }
          },
          null,
          [],
          null,
          [],
          toolApprovalPolicy,
          webSearchEnabled,
          null,
        )
        if (!isCurrentEphemeralSend()) return
        setEphemeralRequestId(res.requestId)
      } catch (err) {
        if (!isCurrentEphemeralSend()) return
        const appErr = toAppError(err)
        setSendError(appErr.message)
        setEphemeralMessages((prev) =>
          prev.map((m) => (m.id === asstTmpId ? { ...m, status: 'error', error: appErr } : m)),
        )
        setEphemeralStreaming(false)
        setEphemeralRequestId(null)
      } finally {
        submittingRef.current = false
        setSubmitting(false)
      }
      return
    }
    submittingRef.current = true
    setSubmitting(true)
    setSendError(null)
    cancelOuterScrollAnim()
    outerProgrammaticScrollTopRef.current = null
    stickRef.current = true
    const snapshot = {
      key: draftKey,
      textRev: draft.textRev,
      sourcesRev: draft.sourcesRev,
      tempRev: draft.tempRev,
    }
    const selectedSlices: SendPreviewSliceInput[] = stagedAssets
      .filter((item): item is StagedAttachment & { asset: NonNullable<StagedAttachment['asset']>; selectedSlice: AssetSliceSelector } =>
        item.status === 'ready' && item.selectedForSend && item.selectedSlice !== null && item.asset !== null,
      )
      .map((item) => ({ assetId: item.asset.id, slice: item.selectedSlice }))
    const sentIds = new Set(selectedSlices.map((s) => s.assetId))
    const sendTarget = scopedTarget
    let ok = false
    try {
      ok = await send(
        draft.text,
        selectedThinkingOption?.setting ?? null,
        activeArtifactContext,
        draft.sources,
        draft.tempSearchProviderId,
        snapshot,
        selectedSlices,
        toolApprovalPolicy,
        webSearchEnabled,
        sendTarget,
      )
    } finally {
      submittingRef.current = false
      setSubmitting(false)
    }
    if (!ok) {
      setSendError('消息未能提交，草稿、已选来源与附件已保留。')
      return
    }
    if (sendTarget) setPendingArtifactTarget(null)
    if (sentIds.size > 0) {
      setStagedAssetsByDraft((prev) => {
        const current = prev[snapshot.key]
        if (!current) return prev
        return {
          ...prev,
          [snapshot.key]: current.filter((item) => !item.asset || !sentIds.has(item.asset.id)),
        }
      })
    }
  }, [draft, draftKey, modelId, streaming, ephemeralStreaming, ephemeralMode, ephemeralSessionId, selectedThinkingOption, activeArtifactContext, stagedAssets, toolApprovalPolicy, webSearchEnabled, scopedTarget])

  const handleRetryMessage = useCallback(
    (conversationId: string, messageId: string) => {
      cancelOuterScrollAnim()
      outerProgrammaticScrollTopRef.current = null
      stickRef.current = true
      setShowScrollToBottom(false)
      void retry(
        conversationId,
        messageId,
        selectedThinkingOption?.setting ?? null,
        activeArtifactContext,
        draft.tempSearchProviderId,
        toolApprovalPolicy,
        webSearchEnabled,
      )
    },
    [cancelOuterScrollAnim, selectedThinkingOption, activeArtifactContext, draft.tempSearchProviderId, toolApprovalPolicy, webSearchEnabled],
  )

  const timelineBusy = streaming || executing || submitting || editingSubmitting || rollingBackId !== null
  // Keep latest list/draft/edit values in refs so per-row callbacks stay referentially stable for React.memo(MessageItem).
  const messagesRef = useRef(messages)
  messagesRef.current = messages
  const draftRef = useRef(draft)
  draftRef.current = draft
  const stagedAssetsRef = useRef(stagedAssets)
  stagedAssetsRef.current = stagedAssets
  const editingDraftRef = useRef(editingDraft)
  editingDraftRef.current = editingDraft

  const performRollback = useCallback(
    async (conversationId: string, messageId: string) => {
      setRollingBackId(messageId)
      setSendError(null)
      try {
        const result = await rollbackUserMessage(conversationId, messageId)
        refreshMemory()
        const targetDraftKey = conversationId
        updateDraftText(targetDraftKey, result.restoredContent)
        updateDraftSources(targetDraftKey, result.restoredSources)
        const restoredStaged: StagedAttachment[] = result.restoredAttachments.map((item) => ({
          localId: item.asset.id,
          asset: item.asset,
          fileName: item.asset.originalName,
          sizeBytes: item.asset.sizeBytes,
          kindHint: item.asset.kind,
          status:
            item.asset.parseStatus === 'unsupported'
              ? 'unsupported'
              : item.asset.parseStatus === 'failed'
                ? 'error'
                : 'ready',
          error: item.asset.parseError,
          preview: null,
          warnings: [],
          selectedSlice: item.slice,
          selectedForSend: item.selectedForSend,
        }))
        setStagedAssetsByDraft((prev) => ({
          ...prev,
          [targetDraftKey]: restoredStaged,
        }))
        for (const item of restoredStaged) {
          if (item.kindHint === 'image' && item.status === 'ready' && item.asset) {
            const assetId = item.asset.id
            void api.attachmentPreview(assetId).then(
              (preview) => {
                setStagedAssetsByDraft((prev) => {
                  const list = prev[targetDraftKey]
                  if (!list) return prev
                  return {
                    ...prev,
                    [targetDraftKey]: list.map((a) => (a.localId === item.localId ? { ...a, preview } : a)),
                  }
                })
              },
              () => {
                // Thumbnail preview is best-effort.
              },
            )
          }
        }
        if (result.restoredEditTarget) {
          setPendingArtifactTarget(result.restoredEditTarget)
        } else if (scopedTarget) {
          setPendingArtifactTarget(null)
        }
        if (editingMessageId && result.removedMessageIds.includes(editingMessageId)) {
          setEditingMessageId(null)
          setEditingDraft('')
          setEditingError(null)
        }
        setComposerFocusSeq((n) => n + 1)
      } catch (err) {
        setSendError(toAppError(err).message)
      } finally {
        setRollingBackId(null)
      }
    },
    [editingMessageId, scopedTarget],
  )

  const handleRequestRollback = useCallback(
    (message: Message) => {
      if (!activeId || timelineBusy) return
      const impact = computeUserMessageTruncationImpact(messagesRef.current, message.id)
      const currentDraft = draftRef.current
      const willReplaceDraft =
        currentDraft.text.trim().length > 0 ||
        currentDraft.sources.length > 0 ||
        stagedAssetsRef.current.length > 0
      if (needsRollbackConfirm(impact, willReplaceDraft) || hasNewer) {
        setPendingConfirm({
          kind: 'rollback',
          conversationId: activeId,
          messageId: message.id,
          impact,
          willReplaceDraft,
        })
      } else {
        void performRollback(activeId, message.id)
      }
    },
    [activeId, timelineBusy, hasNewer, performRollback],
  )

  const handleStartEditMessage = useCallback(
    (message: Message) => {
      if (timelineBusy) return
      setEditingMessageId(message.id)
      setEditingDraft(safeString(message.content))
      setEditingError(null)
    },
    [timelineBusy],
  )

  const handleCancelEditMessage = useCallback(() => {
    if (editingSubmitting) return
    setEditingMessageId(null)
    setEditingDraft('')
    setEditingError(null)
  }, [editingSubmitting])

  const performEditResend = useCallback(
    async (conversationId: string, messageId: string, content: string) => {
      setEditingSubmitting(true)
      setEditingError(null)
      setSendError(null)
      cancelOuterScrollAnim()
      outerProgrammaticScrollTopRef.current = null
      stickRef.current = true
      setShowScrollToBottom(false)
      try {
        await editAndResendUserMessage(
          conversationId,
          messageId,
          content,
          selectedThinkingOption?.setting ?? null,
          activeArtifactContext,
          draft.tempSearchProviderId,
          toolApprovalPolicy,
          webSearchEnabled,
        )
        refreshMemory()
        setEditingMessageId(null)
        setEditingDraft('')
        setEditingError(null)
      } catch (err) {
        setEditingError(toAppError(err).message)
      } finally {
        setEditingSubmitting(false)
      }
    },
    [
      cancelOuterScrollAnim,
      selectedThinkingOption,
      activeArtifactContext,
      draft.tempSearchProviderId,
      toolApprovalPolicy,
      webSearchEnabled,
    ],
  )

  const handleRequestSubmitEdit = useCallback(
    (message: Message) => {
      if (!activeId || streaming || executing || editingSubmitting || rollingBackId !== null) return
      const currentEditingDraft = editingDraftRef.current
      const impact = computeUserMessageTruncationImpact(messagesRef.current, message.id)
      if (impact.needsEditConfirm || hasNewer) {
        setPendingConfirm({
          kind: 'editResend',
          conversationId: activeId,
          messageId: message.id,
          content: currentEditingDraft,
          impact,
        })
      } else {
        void performEditResend(activeId, message.id, currentEditingDraft)
      }
    },
    [
      activeId,
      streaming,
      executing,
      editingSubmitting,
      rollingBackId,
      modelId,
      hasNewer,
      performEditResend,
    ],
  )

  const handleConfirmTimelineAction = useCallback(() => {
    const current = pendingConfirm
    if (!current) return
    setPendingConfirm(null)
    if (current.kind === 'rollback') {
      void performRollback(current.conversationId, current.messageId)
    } else {
      void performEditResend(current.conversationId, current.messageId, current.content)
    }
  }, [pendingConfirm, performRollback, performEditResend])

  const editingImpact = useMemo(
    () => (editingMessageId ? computeUserMessageTruncationImpact(messages, editingMessageId, hasNewer) : null),
    [editingMessageId, messages, hasNewer],
  )

  return (
    <AttachmentDropzone
      disabled={!modelId || streaming || ephemeralMode}
      onFilesAccepted={(files, rejected, batchError) => {
        if (batchError) {
          setAttachmentNotice(batchError)
        } else if (rejected.length > 0) {
          setAttachmentNotice(rejected.map((r) => `${r.name}：${r.reason}`).join('；'))
        }
        if (files.length > 0) void handleFilesSelected(files)
      }}
      className="flex h-full min-w-0 flex-1 flex-col bg-workspace-panel"
    >
      <section aria-label="对话" className="flex h-full min-w-0 flex-1 flex-col bg-workspace-panel">
      {activeTask && activeId && (
        <div className="mx-auto flex w-full max-w-reading shrink-0 flex-col gap-2 px-6 pt-3 pb-1">
          <div className="flex items-center justify-end">
            <button
              type="button"
              onClick={() => setTaskEditorOpen((v) => !v)}
              className={buttonClass(taskEditorOpen ? 'tonal' : 'ghost', 'sm')}
            >
              {taskEditorOpen ? '收起步骤控制' : '任务步骤控制'}
            </button>
          </div>
          {taskEditorOpen ? (
            <TaskEditor
              task={activeTask}
              onUpdated={() => {
                void loadConversationTasks(activeId)
                setWorkspaceToolNotice('已更新任务步骤状态并同步运行上下文')
              }}
              onResumeExecute={async (taskId) => {
                try {
                  await resumeConversationTask(activeId, taskId)
                  await loadConversationTasks(activeId)
                } catch (err) {
                  setSendError(toAppError(err).message)
                }
              }}
              onOpenArtifactVersion={(versionId) => {
                setWorkspaceToolNotice(`已定位保存的中间产物版本 ${versionId.slice(0, 8)}`)
                onOpenWorkspace?.()
              }}
            />
          ) : (
            <TaskProgressCard
              key={activeTask.id}
              task={activeTask}
              defaultExpanded={false}
              onCancel={(taskId) => {
                void cancelConversationTask(activeId, taskId).catch((err) =>
                  setSendError(toAppError(err).message),
                )
              }}
              onResume={(taskId) => {
                void resumeConversationTask(activeId, taskId).catch((err) =>
                  setSendError(toAppError(err).message),
                )
              }}
              onDismiss={(taskId) => {
                void dismissConversationTask(activeId, taskId).catch((err) =>
                  setSendError(toAppError(err).message),
                )
              }}
            />
          )}
        </div>
      )}
      {ephemeralMode && ephemeralSessionId && (
        <div
          data-testid="ephemeral-session-banner"
          className="mx-auto flex w-full max-w-reading flex-col gap-2 px-6 pb-2"
        >
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-card border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-foreground">
            <span>
              临时会话进行中（{ephemeralSessionId.slice(0, 12)}）· 仅内存留存，不写入本地数据库 / 搜索 / 记忆 / 备份
            </span>
            <div className="flex items-center gap-1.5">
              {ephemeralStreaming && ephemeralRequestId && (
                <button
                  type="button"
                  onClick={() => void api.chatCancel(ephemeralRequestId).catch(() => {})}
                  className={buttonClass('danger', 'sm')}
                >
                  停止生成
                </button>
              )}
              <button
                type="button"
                onClick={() => void handleToggleEphemeralMode(false)}
                className={buttonClass('tonal', 'sm')}
              >
                关闭并清空临时会话
              </button>
            </div>
          </div>
          {ephemeralMessages.length > 0 && (
            <div className="flex max-h-60 flex-col gap-1.5 overflow-y-auto rounded-card border border-border bg-surface p-3 text-xs">
              {ephemeralMessages.map((em) => (
                <div key={em.id} className="flex flex-col gap-0.5 rounded-sm bg-tonal/40 px-2.5 py-1.5">
                  <span className="font-medium text-muted-foreground">
                    {em.role === 'user' ? '你（临时）' : `助手（临时 · ${em.status}）`}
                  </span>
                  <div className="whitespace-pre-wrap text-foreground">
                    {em.content || (em.error ? em.error.message : '生成中…')}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
      <div className="relative flex min-h-0 flex-1 flex-col">
        <div ref={scrollRef} onScroll={onScroll} onWheel={onWheel} className="scroll-fade-top min-h-0 flex-1 overflow-y-auto">
          {noModels && messages.length === 0 ? (
            <NoModelState />
          ) : messages.length === 0 ? (
            <motion.div
              variants={messageEnterVariants}
              initial="initial"
              animate="animate"
              className="flex h-full flex-col items-center justify-center px-6 pb-12 text-center"
            >
              <h2 className="text-section">有什么可以帮你？</h2>
              <p className="mt-3 max-w-reading text-sm text-muted-foreground">试着创建第一件作品，生成后可在画布中预览、修改并导出。</p>
              <button type="button" onClick={() => updateDraftText(draftKey, '请帮我制作一份一周学习计划，生成可编辑的 Markdown 作品。')} className={cn(buttonClass('tonal', 'sm'), 'mt-4')}>
                制作一周学习计划
              </button>
            </motion.div>
          ) : (
            <ol ref={messageListRef} className="mx-auto flex max-w-reading flex-col gap-(--space-message-gap) px-6 py-5 select-text">
              {hasOlder && (
                <li className="flex justify-center py-1">
                  <button
                    type="button"
                    disabled={loadingOlder}
                    onClick={handleLoadOlder}
                    className={buttonClass('ghost', 'sm')}
                  >
                    {loadingOlder ? '正在加载更早消息…' : '加载更早消息'}
                  </button>
                </li>
              )}
              <AnimatePresence initial={false}>
                {messages.map((m, i) => {
                  const isRowEditing = m.role === 'user' && editingMessageId === m.id
                  const rowModelName = m.modelId ? (modelNameById.get(m.modelId) ?? m.modelId) : null
                  const rowFav = favoriteMessageIds[m.id] ?? Boolean(m.favorite)
                  const variantParentId = m.parentMessageId ?? m.id
                  const rowVariants =
                    m.role === 'assistant' && m.parentMessageId
                      ? messages.filter(
                          (item) => item.variantId && item.parentMessageId === m.parentMessageId,
                        )
                      : []
                  return (
                    <MessageItem
                      key={getStableMessageKey(m.id)}
                      message={m}
                      modelName={rowModelName}
                      live={m.id === liveId}
                      reasoningSummaryMode={preferences.reasoningSummaryMode}
                      thinkingIntensity={thinkingIntensity}
                      approvals={approvalsByMessageId.get(m.id) ?? EMPTY_APPROVALS}
                      boundSources={messageSources[m.id] ?? EMPTY_SOURCES}
                      highlighted={highlightMessageId === m.id}
                      canRetry={!streaming && !!modelId && !hasNewer && i === messages.length - 1}
                      userActionsDisabled={timelineBusy}
                      userActionsDisabledHint={
                        streaming
                          ? '请先停止当前生成'
                          : executing
                            ? '专题研究进行中，请稍候或先停止'
                            : '正在处理中…'
                      }
                      isEditing={isRowEditing}
                      editingDraft={isRowEditing ? editingDraft : ''}
                      editingError={isRowEditing ? editingError : null}
                      editingSubmitting={isRowEditing && editingSubmitting}
                      editingAfterCount={isRowEditing ? (editingImpact?.afterCount ?? 0) : 0}
                      canSubmitEdit={
                        isRowEditing &&
                        Boolean(modelId) &&
                        !editingSubmitting &&
                        canSubmitEditedUserMessage(editingDraft, m)
                      }
                      isRollingBack={rollingBackId === m.id}
                      onStartEdit={handleStartEditMessage}
                      onChangeEditDraft={setEditingDraft}
                      onCancelEdit={handleCancelEditMessage}
                      onSubmitEdit={handleRequestSubmitEdit}
                      onRollback={handleRequestRollback}
                      onOpenWorkspace={onOpenWorkspace}
                      onOpenSources={onOpenSources}
                      onRetry={handleRetryMessage}
                      isFavorite={rowFav}
                      onToggleFavorite={(msg, nextFav) => void handleToggleMessageFavorite(msg.id, nextFav)}
                      onOpenEvidence={
                        m.role === 'assistant'
                          ? () => setWorkspaceSheet((cur) => (cur === 'evidence' ? null : 'evidence'))
                          : undefined
                      }
                      branchModels={availableModelList}
                      branchModelId={branchModelId || modelId || ''}
                      onBranchModelChange={setBranchModelId}
                      branchBusy={branchRequestId !== null}
                      onBranchRetry={
                        m.role === 'assistant'
                          ? (targetId, nextModel) => {
                              const fallbackTarget =
                                messages[i - 1]?.role === 'user' ? messages[i - 1].id : targetId
                              void handleBranchRetryWithModel(
                                m.parentMessageId ? variantParentId : fallbackTarget,
                                nextModel,
                              )
                            }
                          : undefined
                      }
                      onCancelBranch={
                        branchRequestId
                          ? () => {
                              void api.chatCancel(branchRequestId).catch(() => {})
                            }
                          : undefined
                      }
                      variantSiblings={rowVariants}
                      onSelectVariant={(parentId, variantId) =>
                        void handleSelectMessageVariant(parentId, variantId)
                      }
                    />
                  )
                })}
              </AnimatePresence>
              {hasNewer && (
                <li className="flex items-center justify-center gap-2 py-1">
                  <button
                    type="button"
                    disabled={loadingNewer}
                    onClick={handleLoadNewer}
                    className={buttonClass('ghost', 'sm')}
                  >
                    {loadingNewer ? '正在加载更新消息…' : '加载更新消息'}
                  </button>
                  <button
                    type="button"
                    onClick={scrollToBottom}
                    className={buttonClass('tonal', 'sm')}
                  >
                    回到最新消息
                  </button>
                </li>
              )}
            </ol>
          )}
        </div>
        <AnimatePresence>
          {(showScrollToBottom || hasNewer) && messages.length > 0 && (
            <motion.button
              type="button"
              key="scroll-to-bottom"
              initial={{ opacity: 0, y: 6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: 6 }}
              transition={TRANSITION_FAST}
              onClick={scrollToBottom}
              aria-label={hasNewer ? '回到最新消息' : '滚动到底部'}
              title={hasNewer ? '回到最新消息' : '回到底部'}
              className="absolute bottom-3 left-1/2 z-sticky inline-flex -translate-x-1/2 items-center gap-1 rounded-pill border border-border bg-surface px-3 py-1 text-xs text-foreground shadow-soft transition-colors motion-press hover:bg-tonal-hover"
            >
              <ArrowDownIcon className={iconSize.xs} aria-hidden="true" />
              {hasNewer ? '回到最新消息' : '回到底部'}
            </motion.button>
          )}
        </AnimatePresence>
      </div>

      {thinkingFallbackNotice && (
        <div role="status" className="mx-auto flex w-full max-w-reading items-center justify-between gap-2 px-6 pb-1 text-xs text-muted-foreground">
          <span>上次选择的思考档位当前不可用，已切回默认。</span>
          <button
            type="button"
            onClick={() => setThinkingFallbackNotice(false)}
            className="underline hover:text-foreground"
          >
            关闭
          </button>
        </div>
      )}

      <AnimatePresence initial={false}>
        {researchProgress && (
          <motion.div
            key="research-progress"
            variants={messageEnterVariants}
            initial="initial"
            animate="animate"
            exit="exit"
            className="mx-auto w-full max-w-reading px-6 pb-2"
          >
            <ResearchProgressWidget
              run={{
                id: researchProgress.runId,
                conversationId: activeId ?? '',
                requestId: null,
                goal: researchProgress.message,
                subquestions: [],
                expectedOutput: null,
                mode: 'research',
                allowedProviderId: null,
                allowedProviderName: null,
                allowedProviderKind: null,
                allowedProviderRevision: null,
                stage: researchProgress.stage,
                budgetLimit: researchProgress.budgetLimit,
                budgetUsed: researchProgress.budgetUsed,
                turnCap: 2,
                currentTurn: 1,
                reconfirmRequired: researchProgress.reconfirmRequired,
                errorKind: null,
                errorMessage: null,
                createdAt: 0,
                updatedAt: 0,
              }}
              running={executing}
              onConfirm={(runId) => {
                void api.researchRunConfirm(runId, null).then(
                  (run) => {
                    if (activeId) {
                      setResearchProgress(activeId, { runId: run.id, batchId: null, stage: run.stage, budgetUsed: run.budgetUsed, budgetLimit: run.budgetLimit, reconfirmRequired: run.reconfirmRequired, message: run.goal })
                    }
                    if (run.stage === 'searching') void executeResearch(runId)
                  },
                  (error) => setSendError(toAppError(error).message),
                )
              }}
              onResumeConfirm={(runId) => {
                void api.researchRunResumeConfirm(runId, null, null).then(
                  (run) => {
                    if (activeId) {
                      setResearchProgress(activeId, { runId: run.id, batchId: null, stage: run.stage, budgetUsed: run.budgetUsed, budgetLimit: run.budgetLimit, reconfirmRequired: run.reconfirmRequired, message: run.goal })
                    }
                    if (run.stage === 'searching') void executeResearch(runId)
                  },
                  (error) => setSendError(toAppError(error).message),
                )
              }}
              onRaiseBudget={(runId, nextLimit) => {
                void api.researchRunUpdateBudget(runId, nextLimit).then(
                  (run) => activeId && setResearchProgress(activeId, { runId: run.id, batchId: null, stage: run.stage, budgetUsed: run.budgetUsed, budgetLimit: run.budgetLimit, reconfirmRequired: run.reconfirmRequired, message: run.goal }),
                  (error) => setSendError(toAppError(error).message),
                )
              }}
              onCancel={(runId) => {
                void api.researchRunCancel(runId).then(
                  (run) => activeId && setResearchProgress(activeId, { runId: run.id, batchId: null, stage: run.stage, budgetUsed: run.budgetUsed, budgetLimit: run.budgetLimit, reconfirmRequired: run.reconfirmRequired, message: run.goal }),
                  (error) => setSendError(toAppError(error).message),
                )
              }}
              onReject={(runId) => {
                void api.researchRunReject(runId).then(
                  (run) => activeId && setResearchProgress(activeId, { runId: run.id, batchId: null, stage: run.stage, budgetUsed: run.budgetUsed, budgetLimit: run.budgetLimit, reconfirmRequired: run.reconfirmRequired, message: run.goal }),
                  (error) => setSendError(toAppError(error).message),
                )
              }}
            />
          </motion.div>
        )}
      </AnimatePresence>

      {pendingProposals.length > 0 && activeId && (
        <div className="mx-auto flex w-full max-w-reading flex-col gap-2 px-6 pb-2">
          {pendingProposals.map((proposal) => (
            <MemoryProposalCard
              key={proposal.id}
              proposal={proposal}
              onConfirm={async (proposalId, editedContent, editedCategory) => {
                try {
                  await confirmMemoryProposal(activeId, proposalId, editedContent, editedCategory)
                } catch (err) {
                  setSendError(toAppError(err).message)
                }
              }}
              onReject={async (proposalId) => {
                try {
                  await rejectMemoryProposal(activeId, proposalId)
                } catch (err) {
                  setSendError(toAppError(err).message)
                }
              }}
            />
          ))}
        </div>
      )}

      {attachmentNotice && (
        <div role="alert" className="mx-auto flex w-full max-w-reading items-center justify-between gap-2 px-6 pb-1 text-xs text-warning">
          <span className="truncate">{attachmentNotice}</span>
          <button type="button" onClick={() => setAttachmentNotice(null)} className="shrink-0 underline">知道了</button>
        </div>
      )}

      {searchSetupNotice && (
        <div role="status" className="mx-auto flex w-full max-w-reading items-center justify-between gap-2 px-6 pb-1 text-xs text-warning">
          <span className="truncate">{searchSetupNotice}</span>
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => {
                setSearchSetupNotice(null)
                openSettings('tools:web-search')
              }}
              className="underline hover:text-foreground"
            >
              前往配置
            </button>
            <button type="button" onClick={() => setSearchSetupNotice(null)} className="underline">
              知道了
            </button>
          </div>
        </div>
      )}

      {instructionBlocked && (
        <div
          role="alert"
          className="mx-auto flex w-full max-w-reading flex-wrap items-center justify-between gap-2 px-6 pb-1 text-xs text-warning"
        >
          <span className="min-w-0 flex-1">
            当前模型未验证系统指令能力，无法发送生效中的{instructionScopes.join('、')}。可清空本会话指令后继续使用该模型，或换用已验证支持系统指令的模型。
          </span>
          <span className="flex shrink-0 items-center gap-3">
            {activeId && (
              <button
                type="button"
                onClick={() => {
                  void configureConversation(activeId, 'empty', null)
                }}
                className="underline hover:text-foreground"
              >
                清空本会话指令
              </button>
            )}
            <button
              type="button"
              onClick={() => openSettings('models')}
              className="underline hover:text-foreground"
            >
              打开模型设置
            </button>
          </span>
        </div>
      )}

      {messageLoadError && activeId && (
        <div role="alert" className="mx-auto flex w-full max-w-reading items-center justify-between gap-2 px-6 pb-1 text-xs text-danger">
          <span className="min-w-0 flex-1 truncate">加载历史消息或附件失败：{messageLoadError.message}</span>
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => void loadMessages(activeId)}
              className="underline hover:text-foreground"
            >
              重试
            </button>
            <button
              type="button"
              onClick={() => dismissMessageLoadError(activeId)}
              className="underline"
            >
              关闭
            </button>
          </div>
        </div>
      )}

      {sourceLoadError && activeId && (
        <div role="alert" className="mx-auto flex w-full max-w-reading items-center justify-between gap-2 px-6 pb-1 text-xs text-warning">
          <span className="min-w-0 flex-1 truncate">部分引用来源加载失败：{sourceLoadError.error.message}</span>
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => void retryLoadMessageSources(activeId)}
              className="underline hover:text-foreground"
            >
              重试加载来源
            </button>
            <button
              type="button"
              onClick={() => dismissSourceLoadError(activeId)}
              className="underline"
            >
              关闭
            </button>
          </div>
        </div>
      )}

      {activeConversation?.archived && (
        <div
          role="status"
          className="mx-auto flex w-full max-w-reading items-center justify-between gap-2 px-6 pb-1 text-xs text-muted-foreground"
        >
          <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
            <ArchiveIcon className={cn(iconSize.xs, 'shrink-0')} aria-hidden="true" />
            <span className="truncate">当前为已归档会话，直接发送消息将自动取消归档。</span>
          </span>
          <button
            type="button"
            onClick={() => void unarchiveConversation(activeConversation.id)}
            className="shrink-0 underline hover:text-foreground"
          >
            取消归档
          </button>
        </div>
      )}

      {sendError && (
        <div role="alert" className="mx-auto flex w-full max-w-reading items-center justify-between gap-2 px-6 pb-1 text-xs text-danger">
          <span>{sendError}</span>
          <button type="button" onClick={() => setSendError(null)} className="underline">知道了</button>
        </div>
      )}

      {workspaceToolNotice && contextModalTab === null && (
        <div
          role="status"
          className="mx-auto mb-1 flex w-full max-w-reading items-center justify-between gap-2 px-6 text-xs text-muted-foreground"
        >
          <span className="min-w-0 flex-1 truncate rounded-control bg-tonal px-3 py-1.5 text-foreground">
            {workspaceToolNotice}
          </span>
          <button
            type="button"
            onClick={() => setWorkspaceToolNotice(null)}
            className="shrink-0 underline hover:text-foreground"
          >
            关闭
          </button>
        </div>
      )}

      {workspaceSheet && (
        <div
          aria-label="创作工作区浮层"
          className="mx-auto mb-1.5 flex w-full max-w-reading shrink-0 flex-col gap-2 px-6"
        >
          {workspaceSheet === 'compare' && (
            <div className="flex flex-col gap-2 rounded-card border border-border bg-surface p-3 text-xs shadow-floating">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-medium text-foreground">多模型并行比较</span>
                <div className="flex items-center gap-2">
                  <label className="text-muted-foreground">
                    预算 Tokens
                    <input
                      type="number"
                      min={1000}
                      step={500}
                      value={compareBudget}
                      onChange={(e) => setCompareBudget(Number(e.target.value) || 4000)}
                      className="ml-1.5 w-24 rounded-control border border-border bg-tonal/50 px-2 py-0.5 text-foreground"
                    />
                  </label>
                  <button
                    type="button"
                    onClick={() => void handleStartParallelCompare()}
                    className={buttonClass('primary', 'sm')}
                  >
                    发起并行比较
                  </button>
                  <button
                    type="button"
                    aria-label="关闭浮层"
                    onClick={() => setWorkspaceSheet(null)}
                    className={buttonClass('ghost', 'sm')}
                  >
                    <XIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                </div>
              </div>
              {availableModelList.length > 0 && (
                <div className="flex flex-wrap gap-1">
                  {availableModelList.slice(0, 6).map((m) => {
                    const picked = compareSelectedModels.includes(m.id)
                    return (
                      <button
                        key={m.id}
                        type="button"
                        onClick={() =>
                          setCompareSelectedModels((prev) =>
                            picked ? prev.filter((id) => id !== m.id) : [...prev, m.id],
                          )
                        }
                        className={buttonClass(picked ? 'primary' : 'ghost', 'sm')}
                      >
                        {m.name}
                      </button>
                    )
                  })}
                </div>
              )}
              {compareRun && (
                <ParallelComparePanel
                  run={compareRun}
                  projectId={activeConversation?.projectId ?? null}
                  onUpdate={setCompareRun}
                />
              )}
            </div>
          )}
          {workspaceSheet === 'evidence' && (
            <div className="flex flex-col gap-2 rounded-card border border-border bg-surface p-3 text-xs shadow-floating">
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium text-foreground">来源证据与核查</span>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => void handleRunEvidenceVerify()}
                    className={buttonClass('tonal', 'sm')}
                  >
                    核查当前回答依据
                  </button>
                  <button
                    type="button"
                    aria-label="关闭浮层"
                    onClick={() => setWorkspaceSheet(null)}
                    className={buttonClass('ghost', 'sm')}
                  >
                    <XIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                </div>
              </div>
              <EvidencePanel
                checks={evidenceChecks}
                scope={{
                  conversationId: activeId,
                  projectId: activeConversation?.projectId ?? null,
                }}
                refreshPreview={refreshPreview}
                onRefreshUpdated={setRefreshPreview}
                onJumpToSnapshot={(snapshotId, start, end) => {
                  const latestAssistant = [...messages].reverse().find((m) => m.role === 'assistant')
                  if (latestAssistant) {
                    void api
                      .sourcesForMessage(latestAssistant.id)
                      .then((views) => {
                        const hit = views.filter((v) => v.snapshot.id === snapshotId)
                        if (hit.length > 0) onOpenSources?.(hit, hit[0].localLabel)
                      })
                      .catch(() => {})
                    setWorkspaceToolNotice(
                      `已定位来源快照 ${snapshotId.slice(0, 8)}${
                        start != null ? `（字符 ${start}-${end ?? start}）` : ''
                      }`,
                    )
                  }
                }}
              />
            </div>
          )}
          {workspaceSheet === 'mentions' && (
            <div className="flex flex-col gap-2 rounded-card border border-border bg-surface p-3 text-xs shadow-floating">
              <div className="flex items-center gap-2">
                <input
                  type="text"
                  value={mentionQuery}
                  onChange={(e) => setMentionQuery(e.target.value)}
                  placeholder="输入关键词检索作品/文件/会话/项目/消息/来源/记忆…"
                  className="min-w-0 flex-1 rounded-control border border-border bg-tonal/50 px-2.5 py-1 text-foreground"
                />
                <button
                  type="button"
                  onClick={() => void handleSearchMentions(mentionQuery)}
                  className={buttonClass('primary', 'sm')}
                >
                  检索 @ 引用
                </button>
                <button
                  type="button"
                  aria-label="关闭浮层"
                  onClick={() => setWorkspaceSheet(null)}
                  className={buttonClass('ghost', 'sm')}
                >
                  <XIcon className={iconSize.xs} aria-hidden="true" />
                </button>
              </div>
              {mentionResults.length > 0 && (
                <ul className="m-0 flex list-none flex-col gap-1 p-0">
                  {mentionResults.map((cand) => {
                    const label = cand.label ?? cand.id
                    const blocked = cand.valid === false
                    return (
                      <li key={`${cand.kind}-${cand.id}`} className="flex items-center justify-between gap-2 rounded-sm bg-tonal/50 px-2 py-1">
                        <span className="truncate text-foreground">
                          [{cand.kind}] {label} ({cand.id.slice(0, 8)})
                        </span>
                        <button
                          type="button"
                          disabled={blocked}
                          onClick={() => void handleVerifyAndInsertMention(cand)}
                          className={buttonClass('tonal', 'sm')}
                        >
                          {blocked ? (cand.error ?? '不可用') : '校验并插入'}
                        </button>
                      </li>
                    )
                  })}
                </ul>
              )}
            </div>
          )}
        </div>
      )}

      <Composer
        draft={draft.text}
        onDraftChange={(text) => {
          const addedAt = !ephemeralMode && text.length === draft.text.length + 1 && text.endsWith('@')
          updateDraftText(draftKey, text)
          if (addedAt) setWorkspaceSheet('mentions')
        }}
        disabled={!modelId}
        streaming={streaming}
        sending={submitting}
        attachedSources={draft.sources}
        onRemoveSource={(sourceId) =>
          updateDraftSources(draftKey, draft.sources.filter((s) => s.id !== sourceId))
        }
        pendingTarget={scopedTarget}
        onRemovePendingTarget={() => setPendingArtifactTarget(null)}
        stagedAssets={stagedAssets}
        onPreviewStagedAsset={(localId) => void openAttachmentPreview(localId)}
        onToggleStagedAssetSend={(localId, nextSend) => {
          const item = stagedAssets.find((a) => a.localId === localId)
          if (nextSend && (!item || item.selectedSlice === null)) {
            void openAttachmentPreview(localId)
            return
          }
          setStagedAssets((prev) =>
            prev.map((a) => (a.localId === localId ? { ...a, selectedForSend: nextSend } : a)),
          )
        }}
        onRemoveStagedAsset={(localId) => setStagedAssets((prev) => prev.filter((a) => a.localId !== localId))}
        tempSearchProvider={draft.tempSearchProviderId ? activeSearchProvider : null}
        onResetTempSearchProvider={() => updateDraftTempSearchProvider(draftKey, null)}
        onSend={() => void onSend()}
        onStop={() => {
          if (liveId) void cancel(liveId)
        }}
        tpsMetric={streaming ? composerTps : null}
        picker={groups.length > 0 ? (
          <div className="flex min-w-0 flex-1 items-center gap-1">
            <ComposerInsertMenu
              open={insertMenuOpen}
              onOpenChange={setInsertMenuOpen}
              fileDisabled={!modelId || streaming || ephemeralMode}
              onFilesSelected={(files) => void handleFilesSelected(files)}
              onFilesRejected={(rejected, batchError) => {
                if (batchError) setAttachmentNotice(batchError)
                else if (rejected.length > 0) setAttachmentNotice(rejected.map((r) => `${r.name}：${r.reason}`).join('；'))
              }}
              onOpenCapture={() => setCaptureModalOpen(true)}
              onOpenMentions={() => setWorkspaceSheet((cur) => (cur === 'mentions' ? null : 'mentions'))}
            />
            <ComposerToolMenu
              open={toolMenuOpen}
              onOpenChange={setToolMenuOpen}
              toolAvailability={toolAvailability}
              onStartResearch={() => void handleStartResearch()}
              onOpenCompare={() => setWorkspaceSheet((cur) => (cur === 'compare' ? null : 'compare'))}
              onOpenEvidence={() => setWorkspaceSheet((cur) => (cur === 'evidence' ? null : 'evidence'))}
            />
            <div className="composer-model-slot">
              <ModelPicker groups={groups} value={modelId} onChange={selectModel} />
            </div>
            <WebSearchToggleButton
              enabled={webSearchEnabled}
              disabled={streaming}
              policyDenied={toolApprovalPolicy === 'deny'}
              searching={isActivelySearching}
              provider={activeSearchProvider}
              onToggle={handleToggleWebSearch}
            />
            <ThinkingPicker
              options={capabilities?.thinkingOptions ?? []}
              value={selectedThinkingOption?.id ?? null}
              intensity={thinkingIntensity}
              active={isActivelyThinking}
              disabled={streaming}
              onChange={updateThinkingOption}
            />
            <ToolPermissionPicker
              value={toolApprovalPolicy}
              disabled={streaming}
              onChange={handleChangeToolPolicy}
            />
          </div>
        ) : messages.length > 0 ? (
          <button type="button" className={buttonClass('ghost', 'sm')} onClick={() => openSettings('models:add')}>
            添加模型
          </button>
        ) : <span />}
        rightExtra={
          <button
            type="button"
            onClick={() => setContextModalTab(ephemeralMode ? 'redacted' : 'context')}
            aria-label={ephemeralMode ? '上下文与临时脱敏预览' : '上下文与脱敏预览'}
            title={ephemeralMode ? '临时会话进行中 · 查看上下文与脱敏预览' : '上下文管理与脱敏预览'}
            className={cn(
              'composer-compact-pill inline-flex h-(--control-composer) shrink-0 items-center gap-1 rounded-popover px-2 text-xs whitespace-nowrap transition-colors motion-press',
              ephemeralMode
                ? 'bg-warning-soft/80 text-warning hover:bg-warning-soft'
                : 'composer-ghost-control text-muted-foreground hover:text-foreground',
            )}
          >
            {ephemeralMode ? (
              <DetectiveIcon className={cn(iconSize.xs, 'shrink-0')} aria-hidden="true" />
            ) : (
              <GaugeIcon className={cn(iconSize.xs, 'shrink-0')} aria-hidden="true" />
            )}
            <span className="select-trigger-label">{ephemeralMode ? '临时·脱敏' : '上下文'}</span>
          </button>
        }
        focusKey={`${activeId ?? ''}:${composerFocusSeq}:${focusRequestSeq}`}
      />

      <AnimatedModalShell
        open={contextModalTab !== null}
        onBackdropClick={() => setContextModalTab(null)}
      >
        <motion.div
          role="dialog"
          aria-modal="true"
          aria-label="上下文与脱敏预览"
          variants={dialogPanelVariants}
          className="relative flex max-h-[82vh] w-full max-w-2xl flex-col overflow-hidden rounded-panel border border-border bg-surface shadow-modal"
          onKeyDown={(e) => {
            if (e.key === 'Escape') {
              e.preventDefault()
              e.stopPropagation()
              setContextModalTab(null)
            }
          }}
        >
          <div className="flex items-center justify-between gap-3 border-b border-border px-5 py-3.5">
            <SegmentedControl<'context' | 'redacted'>
              aria-label="上下文与脱敏预览页签"
              value={contextModalTab ?? 'context'}
              onChange={(next) => setContextModalTab(next)}
              options={[
                { value: 'context', label: '上下文管理' },
                { value: 'redacted', label: '脱敏请求预览' },
              ]}
            />
            <button
              type="button"
              aria-label="关闭上下文与脱敏预览"
              onClick={() => setContextModalTab(null)}
              className={cn(buttonClass('ghost', 'sm'), controlSquare.xs, 'px-0')}
            >
              <XIcon className={iconSize.sm} aria-hidden="true" />
            </button>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto p-5 text-xs">
            {contextModalTab === 'context' ? (
              activeId ? (
                <ContextControlPanel conversationId={activeId} messages={messages} embedded />
              ) : (
                <p className="m-0 text-muted-foreground">发送首条消息后即可管理会话上下文与压缩摘要。</p>
              )
            ) : (
              <div className="flex flex-col gap-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <label className="inline-flex items-center gap-1.5 text-foreground">
                    <input
                      type="checkbox"
                      checked={ephemeralMode}
                      onChange={(e) => void handleToggleEphemeralMode(e.target.checked)}
                    />
                    临时会话模式（关闭后零落盘）
                  </label>
                  <button
                    type="button"
                    onClick={() => void handleInspectRedactedPreview(draft.text || '预览当前请求', ephemeralMode)}
                    className={buttonClass('primary', 'sm')}
                  >
                    查看脱敏请求载荷
                  </button>
                </div>
                {workspaceToolNotice && (
                  <div role="status" className="rounded-control bg-tonal px-2.5 py-1.5 text-foreground">
                    {workspaceToolNotice}
                  </div>
                )}
                {redactedPreviewMeta?.blockedReason && (
                  <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
                    上下文预算阻断：{redactedPreviewMeta.blockedReason}
                  </div>
                )}
                {redactedPreviewMeta?.trimmed && !redactedPreviewMeta.blockedReason && (
                  <div role="status" className="rounded-control bg-tonal/60 px-2.5 py-1.5 text-muted-foreground">
                    上下文已按预算裁剪{typeof redactedPreviewMeta.budgetTokens === 'number' ? `（预算 ${redactedPreviewMeta.budgetTokens} tokens）` : ''}。
                  </div>
                )}
                {redactedPreview && (
                  <pre className="m-0 max-h-72 overflow-auto rounded-sm border border-border bg-tonal/40 p-2.5 font-mono text-xs text-foreground">
                    {JSON.stringify(redactedPreview, null, 2)}
                  </pre>
                )}
              </div>
            )}
          </div>
        </motion.div>
      </AnimatedModalShell>

      <AnimatedModalShell
        open={captureModalOpen}
        onBackdropClick={() => setCaptureModalOpen(false)}
      >
        <motion.div
          role="dialog"
          aria-modal="true"
          aria-label="屏幕截图标注与打码"
          variants={dialogPanelVariants}
          className="relative flex max-h-[85vh] w-full max-w-2xl flex-col overflow-hidden rounded-panel border border-border bg-surface shadow-modal"
          onKeyDown={(e) => {
            if (e.key === 'Escape') {
              e.preventDefault()
              e.stopPropagation()
              setCaptureModalOpen(false)
            }
          }}
        >
          <div className="flex items-center justify-between gap-2 border-b border-border px-5 py-3.5">
            <span className="text-sm font-medium text-foreground">主动双屏区域截图标注与打码</span>
            <button
              type="button"
              aria-label="关闭截图标注"
              onClick={() => setCaptureModalOpen(false)}
              className={cn(buttonClass('ghost', 'sm'), controlSquare.xs, 'px-0')}
            >
              <XIcon className={iconSize.sm} aria-hidden="true" />
            </button>
          </div>
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5 text-xs">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-1.5 text-muted-foreground">
                <label className="flex items-center gap-1">
                  X
                  <input
                    type="number"
                    aria-label="截屏区域 X"
                    value={captureRegionInput.x}
                    onChange={(e) => setCaptureRegionInput((p) => ({ ...p, x: Number(e.target.value) || 0 }))}
                    className="w-16 rounded-control border border-border bg-tonal px-1.5 py-0.5 text-foreground"
                  />
                </label>
                <label className="flex items-center gap-1">
                  Y
                  <input
                    type="number"
                    aria-label="截屏区域 Y"
                    value={captureRegionInput.y}
                    onChange={(e) => setCaptureRegionInput((p) => ({ ...p, y: Number(e.target.value) || 0 }))}
                    className="w-16 rounded-control border border-border bg-tonal px-1.5 py-0.5 text-foreground"
                  />
                </label>
                <label className="flex items-center gap-1">
                  宽
                  <input
                    type="number"
                    min={16}
                    aria-label="截屏区域宽度"
                    value={captureRegionInput.width}
                    onChange={(e) => setCaptureRegionInput((p) => ({ ...p, width: Math.max(16, Number(e.target.value) || 16) }))}
                    className="w-16 rounded-control border border-border bg-tonal px-1.5 py-0.5 text-foreground"
                  />
                </label>
                <label className="flex items-center gap-1">
                  高
                  <input
                    type="number"
                    min={16}
                    aria-label="截屏区域高度"
                    value={captureRegionInput.height}
                    onChange={(e) => setCaptureRegionInput((p) => ({ ...p, height: Math.max(16, Number(e.target.value) || 16) }))}
                    className="w-16 rounded-control border border-border bg-tonal px-1.5 py-0.5 text-foreground"
                  />
                </label>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                <select
                  aria-label="截屏显示器"
                  value={captureMonitorId}
                  onChange={(e) => {
                    const next = e.target.value === 'secondary' ? 'secondary' : 'primary'
                    setCaptureMonitorId(next)
                    setCaptureRegionInput((prev) => ({ ...prev, x: next === 'secondary' ? 1920 : 0 }))
                  }}
                  className="rounded-control border border-border bg-tonal px-2 py-1 text-foreground"
                >
                  <option value="primary">主显示器</option>
                  <option value="secondary">副显示器（扩展屏）</option>
                </select>
                <button
                  type="button"
                  onClick={() => void handleStartScreenCapture()}
                  className={buttonClass('primary', 'sm')}
                >
                  捕获选定区域
                </button>
              </div>
            </div>
            {captureNotice && <p className="m-0 text-muted-foreground">{captureNotice}</p>}
            {stagedCapture && (
              <div className="flex flex-col gap-2 rounded-control border border-border bg-tonal/40 p-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2 text-muted-foreground">
                  <span>
                    暂存截图：{stagedCapture.width}×{stagedCapture.height} · 标注 {captureOverlay.strokes.length} 笔 · 打码 {captureOverlay.redactions.length} 处
                  </span>
                  <div className="flex flex-wrap gap-1.5">
                    <button
                      type="button"
                      onClick={() => setCaptureToolMode('redact')}
                      className={buttonClass(captureToolMode === 'redact' ? 'primary' : 'tonal', 'sm')}
                    >
                      矩形打码
                    </button>
                    <button
                      type="button"
                      onClick={() => setCaptureToolMode('draw')}
                      className={buttonClass(captureToolMode === 'draw' ? 'primary' : 'tonal', 'sm')}
                    >
                      画笔标注
                    </button>
                    <button
                      type="button"
                      disabled={captureOverlay.history.length === 0}
                      onClick={() => setCaptureOverlay((prev) => undoLastCaptureOverlay(prev))}
                      className={buttonClass('ghost', 'sm')}
                    >
                      撤销
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        if (ephemeralMode) {
                          setCaptureNotice('临时会话不支持提交截图附件（不会写入本地磁盘）')
                          return
                        }
                        const flattenedPngBase64 =
                          captureCanvasRef.current?.toDataURL('image/png').split(',')[1] ?? null
                        void api
                          .captureCommitAnnotated(
                            {
                              tempId: stagedCapture.tempId,
                              strokes: captureOverlay.strokes,
                              redactions: captureOverlay.redactions,
                            },
                            flattenedPngBase64,
                          )
                          .then((res) => {
                            const attachedItem: StagedAttachment = {
                              localId: res.attachmentId,
                              asset: {
                                id: res.attachmentId,
                                sha256: res.sha256,
                                originalName: `capture-${res.width}x${res.height}.png`,
                                kind: 'image',
                                mime: 'image/png',
                                sizeBytes: Math.max(1, res.width * res.height),
                                parseStatus: 'parsed',
                                parseError: null,
                                meta: { width: res.width, height: res.height },
                                refCount: 1,
                                confirmed: true,
                                createdAt: Date.now(),
                                updatedAt: Date.now(),
                              },
                              fileName: `capture-${res.width}x${res.height}.png`,
                              sizeBytes: Math.max(1, res.width * res.height),
                              kindHint: 'image',
                              status: 'ready',
                              error: null,
                              preview: null,
                              warnings: [],
                              selectedSlice: null,
                              selectedForSend: true,
                            }
                            setStagedAssets((prev) => {
                              const remaining: StagedAttachment[] = []
                              for (const item of prev) if (item.localId !== res.attachmentId) remaining.push(item)
                              return [...remaining, attachedItem]
                            })
                            setStagedCapture(null)
                            setCaptureOverlay(createEmptyCaptureOverlayState())
                            setCaptureModalOpen(false)
                            setWorkspaceToolNotice(`已打码扁平化并附加到发送队列（仅发送合成图，附件 ${res.attachmentId.slice(0, 8)}）`)
                          })
                          .catch((e) => setCaptureNotice(e instanceof Error ? e.message : '提交截图标注失败'))
                      }}
                      className={buttonClass('primary', 'sm')}
                    >
                      确认打码并附加
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        void api.captureCancelTemp(stagedCapture.tempId).then(() => {
                          setStagedCapture(null)
                          setCaptureOverlay(createEmptyCaptureOverlayState())
                          setCaptureNotice('已取消并彻底清理临时截图')
                        })
                      }
                      className={buttonClass('tonal', 'sm')}
                    >
                      取消并清理
                    </button>
                  </div>
                </div>
                <canvas
                  ref={captureCanvasRef}
                  width={Math.min(560, Math.max(240, stagedCapture.width))}
                  height={Math.min(320, Math.max(140, stagedCapture.height))}
                  aria-label="截图标注与打码画布"
                  onMouseDown={(e) => {
                    const rect = e.currentTarget.getBoundingClientRect()
                    const x = Math.round(((e.clientX - rect.left) / Math.max(1, rect.width)) * e.currentTarget.width)
                    const y = Math.round(((e.clientY - rect.top) / Math.max(1, rect.height)) * e.currentTarget.height)
                    captureDragRef.current = { active: true, startX: x, startY: y, points: [[x, y]] }
                  }}
                  onMouseMove={(e) => {
                    if (!captureDragRef.current.active || captureToolMode !== 'draw') return
                    const rect = e.currentTarget.getBoundingClientRect()
                    const x = Math.round(((e.clientX - rect.left) / Math.max(1, rect.width)) * e.currentTarget.width)
                    const y = Math.round(((e.clientY - rect.top) / Math.max(1, rect.height)) * e.currentTarget.height)
                    captureDragRef.current.points.push([x, y])
                  }}
                  onMouseUp={(e) => {
                    if (!captureDragRef.current.active) return
                    const rect = e.currentTarget.getBoundingClientRect()
                    const endX = Math.round(((e.clientX - rect.left) / Math.max(1, rect.width)) * e.currentTarget.width)
                    const endY = Math.round(((e.clientY - rect.top) / Math.max(1, rect.height)) * e.currentTarget.height)
                    const { startX, startY, points } = captureDragRef.current
                    captureDragRef.current = { active: false, startX: 0, startY: 0, points: [] }
                    if (captureToolMode === 'redact') {
                      setCaptureOverlay((prev) =>
                        pushCaptureRedaction(prev, {
                          x: startX,
                          y: startY,
                          width: endX - startX,
                          height: endY - startY,
                        }),
                      )
                    } else {
                      setCaptureOverlay((prev) =>
                        pushCaptureStroke(prev, {
                          points: [...points, [endX, endY]],
                          color: resolveCaptureStrokeColor(),
                          width: 3,
                        }),
                      )
                    }
                  }}
                  className="w-full max-w-[560px] cursor-crosshair rounded-control border border-border bg-surface"
                />
              </div>
            )}
          </div>
        </motion.div>
      </AnimatedModalShell>

      <AttachmentPreviewModal
        open={previewLocalId !== null}
        item={stagedAssets.find((a) => a.localId === previewLocalId) ?? null}
        targetModel={targetModelSummary}
        sendPreview={sendPreview}
        loadingPreview={loadingPreview}
        onClose={() => {
          setPreviewLocalId(null)
          setSendPreview(null)
        }}
        onRequestSendPreview={(localId, slice) => void requestSendPreview(localId, slice)}
        onApplySelection={(localId, slice, sendFlag) => {
          setStagedAssets((prev) =>
            prev.map((a) => (a.localId === localId ? { ...a, selectedSlice: slice, selectedForSend: sendFlag } : a)),
          )
          setPreviewLocalId(null)
          setSendPreview(null)
        }}
      />
      <ConfirmDialog
        open={pendingConfirm !== null}
        title={pendingConfirm?.kind === 'rollback' ? '回退到此消息前？' : '编辑并重新发送此消息？'}
        description={
          pendingConfirm?.kind === 'rollback'
            ? pendingConfirm.impact.afterCount > 0
              ? `将移除本条消息及之后的 ${pendingConfirm.impact.afterCount} 条记录，并把本条消息内容放回下方输入框（不会自动发送）。`
              : '将把本条消息内容放回下方输入框（不会自动发送）。'
            : pendingConfirm
              ? `将更新本条消息内容，清除其后的 ${pendingConfirm.impact.afterCount} 条对话记录，并立即重新生成回复。`
              : undefined
        }
        confirmLabel={pendingConfirm?.kind === 'rollback' ? '确认回退' : '确认重新发送'}
        confirmVariant={pendingConfirm?.kind === 'rollback' ? 'danger' : 'primary'}
        onConfirm={handleConfirmTimelineAction}
        onCancel={() => setPendingConfirm(null)}
      >
        {pendingConfirm && (pendingConfirm.impact.committedArtifactWriteCount > 0 || (pendingConfirm.kind === 'rollback' && pendingConfirm.willReplaceDraft)) && (
          <div className="flex flex-col gap-1.5 rounded-control bg-tonal px-3 py-2 text-xs text-muted-foreground">
            {pendingConfirm.impact.committedArtifactWriteCount > 0 && (
              <p>
                右侧工作区中已生成的作品
                {pendingConfirm.impact.committedArtifactTitles.length > 0
                  ? `（${pendingConfirm.impact.committedArtifactTitles
                      .slice(0, 3)
                      .map((title) => `《${title}》`)
                      .join('、')}${pendingConfirm.impact.committedArtifactTitles.length > 3 ? '等' : ''}）`
                  : ''}
                与历史版本会保留，不会被删除。
              </p>
            )}
            {pendingConfirm.kind === 'rollback' && pendingConfirm.willReplaceDraft && (
              <p>当前输入框中未发送的草稿内容将被替换。</p>
            )}
          </div>
        )}
      </ConfirmDialog>
      </section>
    </AttachmentDropzone>
  )
}

export function ComposerInsertMenu({
  open,
  onOpenChange,
  fileDisabled,
  onFilesSelected,
  onFilesRejected,
  onOpenCapture,
  onOpenMentions,
}: {
  open: boolean
  onOpenChange: (next: boolean) => void
  fileDisabled: boolean
  onFilesSelected: (files: File[]) => void
  onFilesRejected?: (rejected: Array<{ name: string; reason: string }>, batchError: string | null) => void
  onOpenCapture: () => void
  onOpenMentions: () => void
}) {
  const wrapRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const inputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    if (!open) return
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node
      if (wrapRef.current && !wrapRef.current.contains(target)) {
        onOpenChange(false)
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onOpenChange(false)
        triggerRef.current?.focus()
      }
    }
    document.addEventListener('mousedown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      document.removeEventListener('mousedown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [open, onOpenChange])

  return (
    <div ref={wrapRef} className="relative -ml-1.5 shrink-0">
      <input
        ref={inputRef}
        type="file"
        multiple
        accept={ACCEPTED_INPUT_EXTENSIONS}
        className="hidden"
        aria-hidden="true"
        tabIndex={-1}
        onChange={(e) => {
          const list = e.currentTarget.files ? Array.from(e.currentTarget.files) : []
          e.currentTarget.value = ''
          if (list.length === 0) return
          const validation = validateAttachmentBatch(
            list.map((f) => ({ name: f.name, size: f.size, type: f.type })),
          )
          if (validation.batchError) {
            onFilesRejected?.(validation.rejected, validation.batchError)
            return
          }
          if (validation.rejected.length > 0) {
            onFilesRejected?.(validation.rejected, null)
          }
          const acceptedKeys = new Set(validation.accepted.map((a) => `${a.name}:${a.size}`))
          const acceptedFiles = list.filter((f) => acceptedKeys.has(`${f.name}:${f.size}`))
          if (acceptedFiles.length > 0) {
            onFilesSelected(acceptedFiles)
          }
        }}
      />
      <button
        ref={triggerRef}
        type="button"
        aria-label="插入文件、截图或引用"
        title="插入文件、截图或引用"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => onOpenChange(!open)}
        className={cn(
          'composer-ghost-control inline-flex shrink-0 items-center justify-center rounded-popover text-muted-foreground motion-press',
          'hover:text-foreground active:bg-tonal-active',
          open && 'bg-tonal-selected text-foreground',
          controlSquare.composer,
        )}
      >
        <PlusIcon className={iconSize.sm} aria-hidden="true" />
      </button>

      <AnimatedPopoverMenu
        open={open}
        placement="top"
        role="menu"
        aria-label="插入内容"
        className={cn(
          FLOATING_MENU_PANEL,
          'absolute bottom-full left-0 z-dropdown mb-(--menu-offset) flex w-56 flex-col gap-1 p-1.5',
        )}
      >
        <button
          type="button"
          role="menuitem"
          disabled={fileDisabled}
          onClick={() => {
            onOpenChange(false)
            inputRef.current?.click()
          }}
          className={cn(
            MENU_OPTION_BASE,
            'justify-start gap-2 rounded-control px-2.5 py-1.5 text-sm hover:bg-tonal-hover disabled:cursor-not-allowed disabled:opacity-40',
          )}
        >
          <PaperclipIcon className={iconSize.sm} aria-hidden="true" />
          添加附件
        </button>
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onOpenChange(false)
            onOpenCapture()
          }}
          className={cn(MENU_OPTION_BASE, 'justify-start gap-2 rounded-control px-2.5 py-1.5 text-sm hover:bg-tonal-hover')}
        >
          <MonitorIcon className={iconSize.sm} aria-hidden="true" />
          屏幕截图标注
        </button>
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onOpenChange(false)
            onOpenMentions()
          }}
          className={cn(MENU_OPTION_BASE, 'justify-start gap-2 rounded-control px-2.5 py-1.5 text-sm hover:bg-tonal-hover')}
        >
          <LinkSimpleIcon className={iconSize.sm} aria-hidden="true" />
          @ 引用上下文
        </button>
      </AnimatedPopoverMenu>
    </div>
  )
}

export function ComposerToolMenu({
  open,
  onOpenChange,
  toolAvailability,
  onStartResearch,
  onOpenCompare,
  onOpenEvidence,
}: {
  open: boolean
  onOpenChange: (next: boolean) => void
  toolAvailability: ToolAvailability | null
  onStartResearch: () => void
  onOpenCompare?: () => void
  onOpenEvidence?: () => void
}) {
  const wrapRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)

  useEffect(() => {
    if (!open) return
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node
      if (wrapRef.current && !wrapRef.current.contains(target)) {
        if (target instanceof Element && target.closest('[role="listbox"]')) return
        onOpenChange(false)
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onOpenChange(false)
        triggerRef.current?.focus()
      }
    }
    document.addEventListener('mousedown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      document.removeEventListener('mousedown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [open, onOpenChange])

  const firstBlocker = toolAvailability && !toolAvailability.available ? toolAvailability.blockers[0] ?? null : null

  return (
    <div ref={wrapRef} className="relative shrink-0">
      <button
        ref={triggerRef}
        type="button"
        aria-label="创作工具与专题研究"
        title="创作工具与专题研究"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => onOpenChange(!open)}
        className={cn(
          'composer-ghost-control inline-flex shrink-0 items-center justify-center rounded-popover text-muted-foreground motion-press',
          'hover:text-foreground active:bg-tonal-active',
          open && 'bg-tonal-selected text-foreground',
          controlSquare.composer,
        )}
      >
        <ToolboxIcon className={iconSize.sm} aria-hidden="true" />
      </button>

      <AnimatedPopoverMenu
        open={open}
        placement="top"
        role="dialog"
        aria-label="更多创作工具"
        className={cn(
          FLOATING_MENU_PANEL,
          'absolute bottom-full left-0 z-dropdown mb-(--menu-offset) flex w-64 flex-col gap-2 p-2',
        )}
      >
        <button
          type="button"
          onClick={onStartResearch}
          className={cn(MENU_OPTION_BASE, 'justify-start gap-2 rounded-control px-2 py-1.5 text-sm hover:bg-tonal-hover')}
        >
          <TelescopeIcon className={iconSize.sm} aria-hidden="true" />
          专题研究
        </button>
        {onOpenCompare && (
          <button
            type="button"
            onClick={() => {
              onOpenChange(false)
              onOpenCompare()
            }}
            className={cn(MENU_OPTION_BASE, 'justify-start gap-2 rounded-control px-2 py-1.5 text-sm hover:bg-tonal-hover')}
          >
            <ColumnsIcon className={iconSize.sm} aria-hidden="true" />
            多模型并行比较
          </button>
        )}
        {onOpenEvidence && (
          <button
            type="button"
            onClick={() => {
              onOpenChange(false)
              onOpenEvidence()
            }}
            className={cn(MENU_OPTION_BASE, 'justify-start gap-2 rounded-control px-2 py-1.5 text-sm hover:bg-tonal-hover')}
          >
            <ShieldCheckIcon className={iconSize.sm} aria-hidden="true" />
            证据核查
          </button>
        )}

        {firstBlocker && (
          <div className="flex flex-col gap-1 border-t border-border px-1 pt-2 text-xs text-muted-foreground">
            <span>{firstBlocker.message}</span>
            {firstBlocker.settingsTarget && (
              <button
                type="button"
                onClick={() => {
                  onOpenChange(false)
                  openSettings(firstBlocker.settingsTarget ?? 'tools')
                }}
                className="self-start underline hover:text-foreground"
              >
                前往设置
              </button>
            )}
          </div>
        )}
      </AnimatedPopoverMenu>
    </div>
  )
}

export function WebSearchToggleButton({
  enabled,
  disabled,
  policyDenied,
  searching = false,
  provider,
  onToggle,
}: {
  enabled: boolean
  disabled: boolean
  policyDenied: boolean
  searching?: boolean
  provider: SearchProviderInfo | null
  onToggle: () => void
}) {
  const [spinCount, setSpinCount] = useState(0)
  const configured = Boolean(provider?.hasKey)
  const isActive = enabled && !policyDenied && configured
  const isUnconfigured = enabled && !policyDenied && !configured
  const label = !enabled
    ? '联网搜索已关闭（点击开启）'
    : policyDenied
      ? '联网搜索已开启（当前权限策略为拒绝工具，发送时不会调用）'
      : configured
        ? `联网搜索已开启（${provider?.name} · 点击关闭）`
        : '联网搜索已开启（尚未配置搜索服务商或密钥 · 点击关闭）'

  const handleClick = () => {
    setSpinCount((n) => n + 1)
    onToggle()
  }

  return (
    <button
      type="button"
      disabled={disabled}
      aria-pressed={enabled}
      aria-label={label}
      title={label}
      onClick={handleClick}
      className={cn(
        'inline-flex shrink-0 items-center justify-center rounded-popover border transition-colors motion-press disabled:cursor-not-allowed disabled:opacity-40',
        controlSquare.composer,
        isActive
          ? 'composer-websearch-active'
          : isUnconfigured
            ? 'border-transparent bg-warning-soft text-warning hover:bg-warning-soft/80'
            : enabled && policyDenied
              ? 'border-transparent bg-tonal-selected text-muted-foreground opacity-75 hover:bg-tonal-hover hover:opacity-100'
              : 'composer-ghost-control border-transparent text-muted-foreground opacity-75 hover:text-foreground hover:opacity-100',
      )}
    >
      <AnimatedGlobeIcon
        spinCount={spinCount}
        active={isActive}
        searching={searching}
        size="sm"
      />
    </button>
  )
}

const TOOL_POLICY_OPTIONS: ReadonlyArray<{
  value: ToolApprovalPolicy
  label: string
  triggerLabel: string
  description: string
}> = [
  {
    value: 'ask',
    label: '每次询问（默认）',
    triggerLabel: '询问',
    description: '调用任何工具前弹出确认卡片',
  },
  {
    value: 'allow',
    label: '自动允许',
    triggerLabel: '自动允许',
    description: '自动执行所有已启用工具（含内置与已连接 MCP）',
  },
  {
    value: 'deny',
    label: '拒绝工具',
    triggerLabel: '拒绝',
    description: '禁止模型主动调用工具，仅生成文本（不影响手动操作）',
  },
]

export function ToolPermissionPicker({
  value,
  disabled,
  onChange,
}: {
  value: ToolApprovalPolicy
  disabled: boolean
  onChange: (policy: ToolApprovalPolicy) => void
}) {
  const isDeny = value === 'deny'
  const icon = isDeny
    ? <ShieldSlashIcon className={cn(iconSize.xs, 'shrink-0 text-warning')} aria-hidden="true" />
    : <ShieldCheckIcon className={cn(iconSize.xs, 'shrink-0 text-muted-foreground')} aria-hidden="true" />

  return (
    <span className="inline-flex shrink-0" title="工具授权策略（本次打开期间全局保持，重启后恢复询问）">
      <Select
        aria-label="工具授权策略"
        value={value}
        disabled={disabled}
        options={TOOL_POLICY_OPTIONS}
        onChange={(next) => onChange(next as ToolApprovalPolicy)}
        variant="ghost"
        placement="top"
        menuWidth="auto"
        triggerIcon={
          <AnimatePresence mode="wait" initial={false}>
            <motion.span
              key={value}
              initial={{ scale: 0.82, opacity: 0 }}
              animate={{ scale: 1, opacity: 1 }}
              exit={{ scale: 0.82, opacity: 0 }}
              transition={TRANSITION_FAST}
              className="inline-flex shrink-0 items-center justify-center"
            >
              {icon}
            </motion.span>
          </AnimatePresence>
        }
        className={cn(
          'composer-compact-pill h-(--control-composer) max-w-32 shrink-0 rounded-popover px-2 whitespace-nowrap',
          isDeny
            ? 'bg-warning-soft/80 text-warning hover:bg-warning-soft'
            : 'composer-ghost-control text-muted-foreground hover:text-foreground',
        )}
      />
    </span>
  )
}

export function NoModelState() {
  return (
    <motion.div
      variants={messageEnterVariants}
      initial="initial"
      animate="animate"
      className="flex h-full flex-col items-center justify-center gap-4 px-6 pb-12 text-center"
    >
      <h2 className="text-subtitle">还没有可用模型</h2>
      <button type="button" onClick={() => openSettings('models:add')} className={buttonClass('primary', 'md')}>
        <GearSixIcon className={iconSize.sm} aria-hidden="true" />
        添加模型
      </button>
    </motion.div>
  )
}

export interface MessageItemProps {
  message: Message
  modelName: string | null
  live: boolean
  reasoningSummaryMode: ReasoningSummaryMode
  thinkingIntensity: ThinkingIntensity
  approvals: import('@/state/store').PendingToolApproval[]
  boundSources: SourceBindingView[]
  highlighted: boolean
  canRetry: boolean
  userActionsDisabled: boolean
  userActionsDisabledHint: string
  isEditing: boolean
  editingDraft: string
  editingError: string | null
  editingSubmitting: boolean
  editingAfterCount: number
  canSubmitEdit: boolean
  isRollingBack: boolean
  onStartEdit: (message: Message) => void
  onChangeEditDraft: (next: string) => void
  onCancelEdit: () => void
  onSubmitEdit: (message: Message) => void
  onRollback: (message: Message) => void
  onOpenWorkspace?: () => void
  onOpenSources?: (sources: SourceBindingView[], selectedLabel?: string | null) => void
  onRetry: (conversationId: string, messageId: string) => void
  isFavorite?: boolean
  onToggleFavorite?: (message: Message, nextFav: boolean) => void
  onOpenEvidence?: () => void
  branchModels?: Array<{ id: string; name: string }>
  branchModelId?: string
  onBranchModelChange?: (id: string) => void
  branchBusy?: boolean
  onBranchRetry?: (targetMessageId: string, modelId: string) => void
  onCancelBranch?: () => void
  variantSiblings?: Message[]
  onSelectVariant?: (parentMessageId: string, variantId: string) => void
}

export const MessageItem = memo(function MessageItem(props: MessageItemProps) {
  const { message: m } = props
  return (
    <ErrorBoundary
      as="li"
      variant="inline"
      title="这条消息渲染出现异常"
      resetKey={`${m.id}:${m.status}:${safeString(m.content).length}:${m.blocks?.length ?? 0}:${m.toolCalls?.length ?? 0}`}
    >
      {m.role === 'user' ? (
        <UserMessageItem
          message={m}
          highlighted={props.highlighted}
          actionsDisabled={props.userActionsDisabled}
          actionsDisabledHint={props.userActionsDisabledHint}
          isEditing={props.isEditing}
          editingDraft={props.editingDraft}
          editingError={props.editingError}
          editingSubmitting={props.editingSubmitting}
          editingAfterCount={props.editingAfterCount}
          canSubmitEdit={props.canSubmitEdit}
          isRollingBack={props.isRollingBack}
          onStartEdit={props.onStartEdit}
          onChangeEditDraft={props.onChangeEditDraft}
          onCancelEdit={props.onCancelEdit}
          onSubmitEdit={props.onSubmitEdit}
          onRollback={props.onRollback}
          isFavorite={props.isFavorite}
          onToggleFavorite={props.onToggleFavorite}
        />
      ) : (
        <AssistantMessageItem {...props} />
      )}
    </ErrorBoundary>
  )
})

export function UserMessageItem({
  message: m,
  highlighted,
  actionsDisabled,
  actionsDisabledHint,
  isEditing,
  editingDraft,
  editingError,
  editingSubmitting,
  editingAfterCount,
  canSubmitEdit,
  isRollingBack,
  onStartEdit,
  onChangeEditDraft,
  onCancelEdit,
  onSubmitEdit,
  onRollback,
  isFavorite = false,
  onToggleFavorite,
}: {
  message: Message
  highlighted: boolean
  actionsDisabled: boolean
  actionsDisabledHint: string
  isEditing: boolean
  editingDraft: string
  editingError: string | null
  editingSubmitting: boolean
  editingAfterCount: number
  canSubmitEdit: boolean
  isRollingBack: boolean
  onStartEdit: (message: Message) => void
  onChangeEditDraft: (next: string) => void
  onCancelEdit: () => void
  onSubmitEdit: (message: Message) => void
  onRollback: (message: Message) => void
  isFavorite?: boolean
  onToggleFavorite?: (message: Message, nextFav: boolean) => void
}) {
  const [sourcesOpen, setSourcesOpen] = useState(false)
  const editTextareaRef = useRef<HTMLTextAreaElement>(null)
  const sources = Array.isArray(m.sources) ? m.sources : []

  useLayoutEffect(() => {
    if (!isEditing) return
    const el = editTextareaRef.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 256)}px`
  }, [isEditing, editingDraft])

  useEffect(() => {
    if (!isEditing) return
    const el = editTextareaRef.current
    if (!el) return
    el.focus()
    const end = el.value.length
    el.setSelectionRange(end, end)
  }, [isEditing])

  return (
    <motion.li
      data-message-id={m.id}
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={TRANSITION_BASE}
      className={cn(
        'group flex flex-col items-end gap-1.5 rounded-card transition-colors',
        highlighted && '-mx-2 bg-tonal-selected/70 px-2 py-1.5',
      )}
    >
      {isEditing ? (
        <div className="flex w-full max-w-[92%] flex-col gap-2 rounded-card border border-border-control bg-surface p-3 shadow-soft">
          <textarea
            ref={editTextareaRef}
            value={editingDraft}
            disabled={editingSubmitting}
            onChange={(e) => onChangeEditDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.preventDefault()
                e.stopPropagation()
                onCancelEdit()
                return
              }
              if (
                e.key === 'Enter' &&
                (e.ctrlKey || e.metaKey) &&
                !e.nativeEvent.isComposing &&
                e.nativeEvent.keyCode !== 229
              ) {
                e.preventDefault()
                if (canSubmitEdit) onSubmitEdit(m)
              }
            }}
            rows={2}
            aria-label="编辑用户消息"
            placeholder="编辑消息内容…"
            className="max-h-64 min-h-16 w-full resize-none bg-transparent text-base text-foreground placeholder:text-muted-foreground focus:outline-none disabled:cursor-not-allowed"
          />
          {editingError && (
            <p role="alert" className="text-xs text-danger">
              {editingError}
            </p>
          )}
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-2">
            <span className="text-xs text-muted-foreground">
              {editingAfterCount === 1
                ? '重新发送将覆盖紧随的 1 条回复（已生成的作品会保留）'
                : editingAfterCount > 1
                  ? `重新发送将清除其后的 ${editingAfterCount} 条记录（已生成的作品会保留）`
                  : 'Ctrl/Cmd + Enter 发送 · Esc 取消'}
            </span>
            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={editingSubmitting}
                onClick={onCancelEdit}
                className={buttonClass('ghost', 'sm')}
              >
                取消
              </button>
              <button
                type="button"
                disabled={!canSubmitEdit}
                onClick={() => onSubmitEdit(m)}
                className={buttonClass('primary', 'sm')}
              >
                {editingSubmitting ? '发送中…' : '重新发送'}
              </button>
            </div>
          </div>
        </div>
      ) : (
        <div className="max-w-[85%] rounded-card border border-user-bubble-border bg-user-bubble px-4 py-2 text-base whitespace-pre-wrap">
          {safeString(m.content)}
        </div>
      )}
      {Array.isArray(m.attachments) && m.attachments.length > 0 && (
        <div className="flex max-w-[85%] flex-wrap justify-end gap-1.5">
          {m.attachments.map((att) => (
            <span
              key={att.assetId}
              className="inline-flex items-center gap-1 rounded-pill border border-border bg-surface px-2.5 py-0.5 text-xs text-muted-foreground"
            >
              {att.localLabel ? `[${att.localLabel}] ` : ''}
              {att.originalName}
            </span>
          ))}
        </div>
      )}
      {sources.length > 0 && (
        <div className="flex max-w-[85%] flex-col items-end gap-1">
          <button
            type="button"
            aria-expanded={sourcesOpen}
            onClick={() => setSourcesOpen((v) => !v)}
            className="inline-flex items-center gap-1 rounded-control px-2 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-tonal-hover hover:text-foreground"
          >
            <LinkSimpleIcon className={iconSize.xs} aria-hidden="true" />
            已附带 {sources.length} 条检索来源
            <CaretRightIcon
              className={cn(iconSize.xs, 'transition-transform', sourcesOpen && 'rotate-90')}
              aria-hidden="true"
            />
          </button>
          <AnimatedDisclosure open={sourcesOpen} className="w-full">
            <ul className="flex w-full flex-col gap-1.5 rounded-control border border-border bg-surface p-2.5 text-xs">
              {sources.map((s) => (
                <li key={`${s.id}:${s.url}`} className="border-b border-border pb-1.5 last:border-b-0 last:pb-0">
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate font-medium text-foreground">[{s.id}] {s.title}</span>
                    <span className="shrink-0 text-muted-foreground">{s.providerName}</span>
                  </div>
                  <a href={s.url} target="_blank" rel="noreferrer" className="block truncate text-primary underline underline-offset-2">
                    {s.url}
                  </a>
                  <p className="mt-0.5 text-muted-foreground">{s.snippet}</p>
                </li>
              ))}
            </ul>
          </AnimatedDisclosure>
        </div>
      )}
      {!isEditing && (
        <div
          className={cn(
            'flex items-center justify-end gap-3 text-xs text-muted-foreground transition-opacity',
            isRollingBack
              ? 'opacity-100'
              : 'group-hover:opacity-100 group-focus-within:opacity-100 [@media(hover:hover)]:opacity-0',
          )}
        >
          <button
            type="button"
            disabled={actionsDisabled}
            onClick={() => onStartEdit(m)}
            aria-label="编辑并重新发送"
            title={actionsDisabled ? actionsDisabledHint : '编辑并重新发送'}
            className="inline-flex items-center gap-1 rounded-control px-1 py-0.5 transition-colors hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
          >
            <PencilSimpleIcon className={iconSize.xs} aria-hidden="true" />
            编辑
          </button>
          <button
            type="button"
            disabled={actionsDisabled}
            onClick={() => onRollback(m)}
            aria-label="回退到此消息前"
            title={actionsDisabled ? actionsDisabledHint : '回退到此消息前并放回输入框'}
            className="inline-flex items-center gap-1 rounded-control px-1 py-0.5 transition-colors hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
          >
            <ArrowUUpLeftIcon className={iconSize.xs} aria-hidden="true" />
            {isRollingBack ? '回退中…' : '回退'}
          </button>
          {onToggleFavorite && (
            <button
              type="button"
              onClick={() => onToggleFavorite(m, !isFavorite)}
              aria-label={isFavorite ? '取消收藏' : '收藏'}
              title={isFavorite ? '取消收藏' : '收藏'}
              className={cn(
                'inline-flex items-center gap-1 rounded-control px-1 py-0.5 transition-colors hover:text-foreground',
                isFavorite && 'text-warning',
              )}
            >
              <StarIcon
                weight={isFavorite ? 'fill' : undefined}
                className={iconSize.xs}
                aria-hidden="true"
              />
              {isFavorite ? '已收藏' : '收藏'}
            </button>
          )}
        </div>
      )}
    </motion.li>
  )
}

export function AssistantMessageItem({
  message: m,
  modelName,
  live,
  reasoningSummaryMode,
  thinkingIntensity,
  approvals,
  boundSources,
  highlighted,
  canRetry,
  onOpenWorkspace,
  onOpenSources,
  onRetry,
  isFavorite = false,
  onToggleFavorite,
  onOpenEvidence,
  branchModels = [],
  branchModelId = '',
  onBranchModelChange,
  branchBusy = false,
  onBranchRetry,
  onCancelBranch,
  variantSiblings = [],
  onSelectVariant,
}: MessageItemProps) {
  const [detailsOpen, setDetailsOpen] = useState(false)
  const [branchMenuOpen, setBranchMenuOpen] = useState(false)

  const toolCalls = useMemo(() => safeToolCalls(m.toolCalls), [m.toolCalls])
  const blocks = useMemo(() => resolveMessageBlocks(m), [m])
  const thinkingBlockCount = useMemo(
    () => blocks.filter((b) => b.type === 'thinking' && safeString(b.text).trim().length > 0).length,
    [blocks],
  )
  const toolCallById = useMemo(
    () => new Map(toolCalls.map((call) => [call.callId, call])),
    [toolCalls],
  )
  const approvalByCallId = useMemo(
    () => new Map(approvals.map((item) => [item.event.callId, item])),
    [approvals],
  )
  const approvalCallIds = useMemo(
    () => new Set(approvals.map((item) => item.event.callId)),
    [approvals],
  )
  const hasVisibleBlock = useMemo(
    () => hasVisibleMessageContent(blocks, toolCallById, toolCalls, approvalCallIds),
    [blocks, toolCallById, toolCalls, approvalCallIds],
  )
  const interrupted = isInterruptedAssistantMessage(m, live)
  const waiting = live && !hasVisibleBlock
  const hasActiveTool = useMemo(
    () => toolCalls.some((call) => isActiveToolCall(call, isActiveArtifactDraft(call, toolCalls, live))),
    [toolCalls, live],
  )
  const lastBlock = blocks.length > 0 ? blocks[blocks.length - 1] : null
  const showPostToolContinuation =
    live &&
    !waiting &&
    approvals.length === 0 &&
    !hasActiveTool &&
    lastBlock?.type === 'toolCall'
  const committedArtifactCalls = toolCalls.filter(
    (call) =>
      call.status === 'completed' &&
      call.sideEffectCommitted &&
      !call.outcomeUncertain &&
      (call.artifactOperation === 'create' || call.artifactOperation === 'update'),
  )
  const committedArtifactWrite = committedArtifactCalls.length > 0
  const hasUnretryableTool = toolCalls.some(
    (call) => call.sideEffectCommitted || call.status === 'awaitingApproval' || call.status === 'running',
  )
  const artifactIssue = toolCalls.some(
    (call) => isArtifactToolName(call.toolName) && (call.status === 'failed' || call.outcomeUncertain),
  )
  const renderedApprovalCallIds = new Set<string>()
  for (const block of blocks) {
    if (block.type === 'toolCall' && approvalByCallId.has(block.callId)) {
      renderedApprovalCallIds.add(block.callId)
    }
  }
  const trailingApprovals = approvals.filter((a) => !renderedApprovalCallIds.has(a.event.callId))
  const hasDetails = !live && (Boolean(m.usage) || Boolean(modelName))
  const errorMessage = safeString(m.error?.message)
  const copyText = safeString(m.content)
  const canCopy = !live && copyText.trim().length > 0
  const [copied, setCopied] = useState(false)
  const copyTimerRef = useRef<number | null>(null)
  useEffect(
    () => () => {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current)
    },
    [],
  )
  const handleOpenSource = useCallback(
    (label: string) => {
      onOpenSources?.(boundSources, label)
    },
    [onOpenSources, boundSources],
  )
  const handleCopy = () => {
    void navigator.clipboard
      .writeText(copyText)
      .then(() => {
        setCopied(true)
        if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current)
        copyTimerRef.current = window.setTimeout(() => setCopied(false), 1600)
      })
      .catch(() => {})
  }

  return (
    <motion.li
      data-message-id={m.id}
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={TRANSITION_BASE}
      className={cn(
        'flex flex-col gap-2 rounded-card transition-colors',
        highlighted && '-mx-2 bg-tonal-selected/70 px-2 py-1.5',
      )}
      aria-busy={live || undefined}
    >
      {waiting ? (
        <div className="flex h-7 items-center gap-1.5" role="status" aria-label="正在生成">
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className="motion-typing-dot h-1.5 w-1.5 rounded-pill bg-muted-foreground"
              style={{ animationDelay: `${i * 140}ms` }}
            />
          ))}
        </div>
      ) : (
        blocks.map((block, idx) => {
          if (block.type === 'thinking') {
            const thinkingText = safeString(block.text)
            if (!thinkingText.trim()) return null
            const isSegmentThinking = live && idx === blocks.length - 1
            return (
              <ThinkingBlock
                key={`thinking-${idx}`}
                reasoning={thinkingText}
                isThinking={isSegmentThinking}
                mode={reasoningSummaryMode}
                intensity={thinkingIntensity}
                reasoningTokens={resolveBlockReasoningTokens(thinkingBlockCount, m.usage?.reasoningTokens ?? null)}
              />
            )
          }
          if (block.type === 'text') {
            const text = safeString(block.text)
            if (!text) return null
            return (
              <MarkdownView
                key={`text-${idx}`}
                text={text}
                sources={boundSources}
                onOpenSource={onOpenSources ? handleOpenSource : undefined}
              />
            )
          }
          const pendingApproval = approvalByCallId.get(block.callId)
          if (pendingApproval) {
            return (
              <ToolApprovalCard
                key={`approval-${pendingApproval.event.approvalId}`}
                event={pendingApproval.event}
                submitting={pendingApproval.submitting}
              />
            )
          }
          const call = toolCallById.get(block.callId)
          if (!call || !shouldRenderToolCallBlock(call, blocks, idx, toolCalls, false)) return null
          const isActiveDraft = isActiveArtifactDraft(call, toolCalls, live)
          const isActive = live && isActiveToolCall(call, isActiveDraft)
          const isProminent = isProminentToolCall(call) || isActiveDraft
          const hasArtifactAction = Boolean(call.artifactId && call.sideEffectCommitted && onOpenWorkspace)
          const summaryText = toolSummaryText(call, isActiveDraft).trim()
          const activeDetailText = isActive ? toolActiveDetail(call, isActiveDraft) : ''
          const isCompleted =
            call.status === 'completed' &&
            !call.outcomeUncertain &&
            !isActiveDraft
          const isWarn = call.outcomeUncertain || call.status === 'failed'
          const prevBlock = idx > 0 ? blocks[idx - 1] : null
          const nextBlock = idx + 1 < blocks.length ? blocks[idx + 1] : null
          const prevIsTool = Boolean(
            prevBlock && prevBlock.type === 'toolCall' && !approvalByCallId.has(prevBlock.callId) &&
            shouldRenderToolCallBlock(toolCallById.get(prevBlock.callId), blocks, idx - 1, toolCalls, false),
          )
          const nextIsTool = Boolean(
            nextBlock && nextBlock.type === 'toolCall' && !approvalByCallId.has(nextBlock.callId) &&
            shouldRenderToolCallBlock(toolCallById.get(nextBlock.callId), blocks, idx + 1, toolCalls, false),
          )
          const showTimeline = prevIsTool || nextIsTool
          const conciseSingleLine = isCompleted && summaryText.length > 0
          return (
            <div
              key={`tool-${call.callId}`}
              className={cn(
                'relative flex flex-col gap-1.5 text-xs text-muted-foreground',
                showTimeline ? 'pl-4 py-0.5' : isProminent ? 'py-0.5' : 'px-0.5 py-0.5',
              )}
            >
              {showTimeline && (
                <>
                  {prevIsTool && (
                    <span
                      aria-hidden="true"
                      className="pointer-events-none absolute top-0 left-1.5 h-2.5 w-px bg-border"
                    />
                  )}
                  {nextIsTool && (
                    <span
                      aria-hidden="true"
                      className="pointer-events-none absolute top-3.5 bottom-0 left-1.5 w-px bg-border"
                    />
                  )}
                  <span
                    aria-hidden="true"
                    className={cn(
                      'pointer-events-none absolute top-2 left-1 h-1.5 w-1.5 rounded-pill',
                      isWarn
                        ? 'bg-warning'
                        : isActive
                          ? 'bg-accent motion-typing-dot'
                          : isCompleted
                            ? 'bg-accent/70'
                            : 'bg-border-control',
                    )}
                  />
                </>
              )}
              <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
                {conciseSingleLine ? (
                  <span className="inline-flex min-w-0 items-center gap-1.5 text-muted-foreground">
                    <CheckIcon className={cn(iconSize.xs, 'shrink-0 text-accent')} aria-hidden="true" />
                    <span className="min-w-0 break-words">{summaryText}</span>
                  </span>
                ) : isActive ? (
                  <span
                    role="status"
                    aria-live="polite"
                    className="inline-flex min-w-0 flex-wrap items-center gap-1.5 rounded-control bg-tonal px-2.5 py-1 text-foreground"
                  >
                    <ToolGlyph
                      toolName={call.toolName}
                      active
                      className={cn(iconSize.xs, 'shrink-0 text-accent')}
                    />
                    <span className="font-medium">{toolActiveHeading(call, isActiveDraft)}</span>
                    {activeDetailText && (
                      <span className="min-w-0 break-words text-muted-foreground">· {activeDetailText}</span>
                    )}
                    <CircleNotchIcon
                      className={cn(iconSize.xs, 'shrink-0 text-muted-foreground motion-spin')}
                      aria-hidden="true"
                    />
                  </span>
                ) : (
                  <>
                    <span
                      className={cn(
                        'inline-flex items-center gap-1.5',
                        isProminent ? 'font-medium' : 'font-normal',
                        isWarn
                          ? 'text-warning'
                          : isProminent
                            ? 'text-foreground'
                            : 'text-muted-foreground',
                      )}
                    >
                      <ToolGlyph toolName={call.toolName} className={cn(iconSize.xs, 'shrink-0')} />
                      <span>
                        {toolStatusLabel(call, isActiveDraft)} · {friendlyToolLabel(call.toolName, call.toolDisplayName)}
                      </span>
                    </span>
                    {summaryText && <span className="min-w-0 break-words">{summaryText}</span>}
                  </>
                )}
              </div>
              {call.computeResult && (
                <div className="mt-1 w-full max-w-2xl">
                  <PythonResultCard result={call.computeResult} />
                </div>
              )}
              {hasArtifactAction && (
                <button
                  type="button"
                  onClick={onOpenWorkspace}
                  className="group mt-0.5 flex w-full max-w-sm items-center gap-3 rounded-card bg-surface px-3.5 py-2.5 text-left shadow-soft ring-1 ring-border/70 transition-colors motion-press hover:bg-tonal/50 active:bg-tonal-active"
                >
                  <span className="artifact-card-badge flex shrink-0 items-center justify-center rounded-control bg-tonal text-foreground">
                    <ArtifactTypeGlyph type={call.artifactType} className={iconSize.md} />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-sm font-medium text-foreground">
                      {call.artifactTitle?.trim() || '查看作品'}
                    </span>
                    <span className="block truncate text-xs text-muted-foreground">
                      {artifactTypeShortLabel(call.artifactType)} · 查看作品
                    </span>
                  </span>
                  <CaretRightIcon
                    className={cn(
                      iconSize.sm,
                      'shrink-0 text-muted-foreground transition-transform group-hover:translate-x-0.5 group-hover:text-foreground',
                    )}
                    aria-hidden="true"
                  />
                </button>
              )}
            </div>
          )
        })
      )}

      {showPostToolContinuation && (
        <div className="flex h-6 items-center gap-1.5 pl-0.5" role="status" aria-label="正在整理回复">
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className="motion-typing-dot h-1.5 w-1.5 rounded-pill bg-muted-foreground"
              style={{ animationDelay: `${i * 140}ms` }}
            />
          ))}
        </div>
      )}

      {m.status === 'error' && (
        <div role="alert" className="flex items-start gap-3 rounded-card bg-danger-soft px-4 py-3 text-sm text-danger">
          <WarningCircleIcon className={cn(iconSize.md, 'shrink-0')} aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">
            {committedArtifactWrite ? '作品已写入，但后续回复失败。' : ''}
            {m.error
              ? artifactIssue && m.error.kind === 'invalid'
                ? (errorMessage.startsWith('这次没能') || errorMessage.startsWith('有些内容')
                    ? errorMessage
                    : '这次没能完成修改，请查看作品后再试。')
                : errorText(m.error)
              : '这次没能完成回复，请重试。'}
          </span>
          {canRetry && !hasUnretryableTool && (
            <button type="button" onClick={() => onRetry(m.conversationId, m.id)} className={buttonClass('tonal', 'sm', '-my-1.5 bg-surface')}>
              <ArrowClockwiseIcon className={iconSize.sm} aria-hidden="true" />
              重试
            </button>
          )}
        </div>
      )}

      <AnimatePresence initial={false}>
        {trailingApprovals.map(({ event, submitting }) => (
          <ToolApprovalCard key={event.approvalId} event={event} submitting={submitting} />
        ))}
      </AnimatePresence>

      {!live && (m.status === 'cancelled' || interrupted || hasDetails || canCopy) && (
        <div className="flex flex-col gap-1.5">
          <div className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
            {(m.status === 'cancelled' || interrupted) && (
              <span>{interrupted ? '上次生成被中断，未完成' : '已停止生成'}</span>
            )}
            {(m.status === 'cancelled' || interrupted) && canRetry && !hasUnretryableTool && (
              <button
                type="button"
                onClick={() => onRetry(m.conversationId, m.id)}
                className="inline-flex items-center gap-1 rounded-control px-1 transition-colors hover:text-foreground"
              >
                <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                重新生成
              </button>
            )}
            {canCopy && (
              <button
                type="button"
                onClick={handleCopy}
                aria-label={copied ? '已复制回复' : '复制回复'}
                title={copied ? '已复制' : '复制回复'}
                className="inline-flex items-center gap-1 rounded-control px-1 transition-colors hover:text-foreground"
              >
                {copied ? (
                  <CheckIcon className={iconSize.xs} aria-hidden="true" />
                ) : (
                  <CopyIcon className={iconSize.xs} aria-hidden="true" />
                )}
                {copied ? '已复制' : '复制'}
              </button>
            )}
            {boundSources.length > 0 && onOpenSources && (
              <button
                type="button"
                onClick={() => onOpenSources(boundSources, null)}
                className="inline-flex items-center gap-1 rounded-control px-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
              >
                <LinkSimpleIcon className={iconSize.xs} aria-hidden="true" />
                {boundSources.length} 条来源
              </button>
            )}
            {hasDetails && (
              <button
                type="button"
                aria-expanded={detailsOpen}
                onClick={() => setDetailsOpen((v) => !v)}
                className="inline-flex items-center gap-1 rounded-control px-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
              >
                <CaretRightIcon
                  className={cn(iconSize.xs, 'transition-transform', detailsOpen && 'rotate-90')}
                  aria-hidden="true"
                />
                消息详情
              </button>
            )}
            {m.usage?.tps != null && (
              <span
                className="tabular-nums opacity-45 transition-opacity hover:opacity-100"
                title="生成速率（Tokens / 秒）"
              >
                {formatTps(m.usage.tps)}
              </span>
            )}
            {m.role === 'assistant' && m.status === 'done' && <MemoryPill messageId={m.id} />}
            {onToggleFavorite && (
              <button
                type="button"
                onClick={() => onToggleFavorite(m, !isFavorite)}
                aria-label={isFavorite ? '取消收藏' : '收藏'}
                title={isFavorite ? '取消收藏' : '收藏'}
                className={cn(
                  'inline-flex items-center gap-1 rounded-control px-1 transition-colors hover:text-foreground',
                  isFavorite && 'text-warning',
                )}
              >
                <StarIcon
                  weight={isFavorite ? 'fill' : undefined}
                  className={iconSize.xs}
                  aria-hidden="true"
                />
                {isFavorite ? '已收藏' : '收藏'}
              </button>
            )}
            {onOpenEvidence && (
              <button
                type="button"
                onClick={onOpenEvidence}
                className="inline-flex items-center gap-1 rounded-control px-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
              >
                <ShieldCheckIcon className={iconSize.xs} aria-hidden="true" />
                证据核查
              </button>
            )}
            {onBranchRetry && branchModels.length > 0 && (
              <button
                type="button"
                aria-expanded={branchMenuOpen}
                onClick={() => setBranchMenuOpen((v) => !v)}
                className={cn(
                  'inline-flex items-center gap-1 rounded-control px-1 text-xs transition-colors hover:text-foreground',
                  branchMenuOpen ? 'text-foreground' : 'text-muted-foreground',
                )}
              >
                <GitBranchIcon className={iconSize.xs} aria-hidden="true" />
                分支重答
              </button>
            )}
            {onSelectVariant && m.parentMessageId && variantSiblings.length > 0 && (
              <span className="inline-flex items-center gap-1">
                <button
                  type="button"
                  onClick={() => onSelectVariant(m.parentMessageId!, '__original__')}
                  className={buttonClass('ghost', 'sm')}
                >
                  切回原回复 {m.parentMessageId.slice(0, 6)}
                </button>
                {variantSiblings.map((sib) => (
                  <button
                    key={sib.id}
                    type="button"
                    onClick={() => onSelectVariant(m.parentMessageId!, sib.variantId!)}
                    className={buttonClass(sib.id === m.id ? 'tonal' : 'ghost', 'sm')}
                  >
                    切分支 {sib.variantId!.slice(0, 6)}
                  </button>
                ))}
              </span>
            )}
          </div>
          {branchMenuOpen && onBranchRetry && branchModels.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5 rounded-control border border-border bg-surface px-2.5 py-2 text-xs">
              <select
                aria-label="选择分支重答模型"
                value={branchModelId || branchModels[0]?.id || ''}
                onChange={(e) => onBranchModelChange?.(e.target.value)}
                className="rounded-control border border-border bg-tonal/50 px-2 py-1 text-foreground"
              >
                {branchModels.map((opt) => (
                  <option key={opt.id} value={opt.id}>
                    {opt.name}
                  </option>
                ))}
              </select>
              <button
                type="button"
                disabled={branchBusy}
                onClick={() =>
                  onBranchRetry(
                    m.parentMessageId ?? m.id,
                    branchModelId || branchModels[0]?.id || '',
                  )
                }
                className={buttonClass('primary', 'sm')}
              >
                以此模型分支重答
              </button>
              {branchBusy && onCancelBranch && (
                <button
                  type="button"
                  onClick={onCancelBranch}
                  className={buttonClass('ghost', 'sm')}
                >
                  取消分支重答
                </button>
              )}
            </div>
          )}
          <AnimatedDisclosure open={detailsOpen && hasDetails}>
            <div className="flex flex-col gap-1 rounded-control border border-border bg-surface px-3 py-2 text-xs text-muted-foreground">
              {modelName && (
                <div>模型：<span className="text-foreground">{modelName}</span></div>
              )}
              {m.usage && (
                <div>
                  Token 用量：<span className="text-foreground tabular-nums">{m.usage.inputTokens.toLocaleString()}</span> 输入 · <span className="text-foreground tabular-nums">{m.usage.outputTokens.toLocaleString()}</span> 输出
                  {m.usage.reasoningTokens != null && m.usage.reasoningTokens > 0 && (
                    <> · <span className="text-foreground tabular-nums">{m.usage.reasoningTokens.toLocaleString()}</span> 思考</>
                  )}
                </div>
              )}
              {m.usage && (m.usage.tps != null || m.usage.durationMs != null) && (
                <div>
                  生成性能：
                  {m.usage.tps != null && (
                    <span className="text-foreground tabular-nums">{formatTps(m.usage.tps)}</span>
                  )}
                  {m.usage.tps != null && m.usage.durationMs != null && ' · '}
                  {m.usage.durationMs != null && (
                    <>耗时 <span className="text-foreground tabular-nums">{formatDuration(m.usage.durationMs)}</span></>
                  )}
                </div>
              )}
            </div>
          </AnimatedDisclosure>
        </div>
      )}
    </motion.li>
  )
}

export function artifactTypeShortLabel(type: Message['toolCalls'][number]['artifactType']): string {
  switch (type) {
    case 'markdown': return 'Markdown 文档'
    case 'code': return '代码'
    case 'html': return 'HTML 页面'
    case 'svg': return 'SVG 图形'
    case 'chart': return '数据图表'
    case 'composition': return '组合页面'
    case 'image': return '图片作品'
    case 'sheet': return '表格工作簿'
    case 'slides': return '演示文稿'
    default: return '作品'
  }
}

export function ToolGlyph({
  toolName,
  active = false,
  className,
}: {
  toolName: string | null | undefined
  active?: boolean
  className?: string
}) {
  if (toolName === 'web.search') {
    return (
      <span className={cn('inline-flex items-center justify-center', active && 'muse-searching')} aria-hidden="true">
        <GlobeIcon className={className} />
      </span>
    )
  }
  switch (toolName) {
    case 'web.fetch':
      return <LinkSimpleIcon className={className} aria-hidden="true" />
    case 'web.browse':
      return <MonitorIcon className={className} aria-hidden="true" />
    case 'python.exec':
      return <TerminalWindowIcon className={className} aria-hidden="true" />
    case 'artifact.create':
    case 'artifact.patch':
    case 'artifact.update':
    case 'artifact.commit':
      return <CanvasIcon className={className} aria-hidden="true" />
    case 'artifact.guide':
      return <BookOpenIcon className={className} aria-hidden="true" />
    case 'artifact.read':
    case 'artifact.list':
      return <FileTextIcon className={className} aria-hidden="true" />
    case 'memory.propose':
      return <BrainIcon className={className} aria-hidden="true" />
    case 'task.plan':
    case 'task.update':
      return <ListBulletsIcon className={className} aria-hidden="true" />
    case 'attachment.read_authorized':
      return <PaperclipIcon className={className} aria-hidden="true" />
    case 'conversation.search':
      return <MagnifyingGlassIcon className={className} aria-hidden="true" />
    case 'conversation.read':
      return <ChatTextIcon className={className} aria-hidden="true" />
    default:
      if (typeof toolName === 'string' && toolName.startsWith('mcp.')) {
        return <PlugIcon className={className} aria-hidden="true" />
      }
      return <WrenchIcon className={className} aria-hidden="true" />
  }
}

export function formatTps(tps: number, estimated = false): string {
  return `${estimated ? '~' : ''}${tps.toFixed(1)} tok/s`
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms}ms`
  return `${(ms / 1000).toFixed(1)}s`
}

export function ToolApprovalCard({
  event,
  submitting,
}: {
  event: import('@/state/store').PendingToolApproval['event']
  submitting: boolean
}) {
  const parameterNames = Array.isArray(event.parameterNames) ? event.parameterNames : []
  const outboundFields = Array.isArray(event.outboundFields) ? event.outboundFields : []
  return (
    <motion.section
      variants={messageEnterVariants}
      initial="initial"
      animate="animate"
      exit="exit"
      aria-label="工具授权请求"
      className="flex flex-col gap-2.5 rounded-panel border border-border bg-tonal p-3.5 text-sm"
    >
      <div>
        <h3 className="font-medium text-foreground">
          {event.headline ??
            `需要授权：${friendlyToolLabel(
              event.toolName,
              event.toolName.startsWith('mcp.') ? event.target : null,
            )}`}
        </h3>
        {event.recipient && (
          <p className="mt-1 text-xs text-muted-foreground">接收方：{event.recipient}</p>
        )}
        {event.outboundPreview && (
          event.outboundPreview === '不向外发送任何内容' ? (
            <p className="mt-1 text-xs text-muted-foreground">{event.outboundPreview}</p>
          ) : (
            <p className="mt-1 break-words rounded-control bg-surface px-2.5 py-1.5 text-xs text-foreground">
              {event.outboundPreview}
            </p>
          )
        )}
        {event.costHint && (
          <p className="mt-1.5 text-xs text-warning">{event.costHint}</p>
        )}
        {event.riskNote && (
          <p className="mt-1 text-xs text-muted-foreground">{event.riskNote}</p>
        )}
      </div>

      <details className="group text-xs text-muted-foreground">
        <summary className="flex cursor-pointer list-none items-center gap-1 font-medium hover:text-foreground">
          <CaretRightIcon className={cn(iconSize.xs, 'transition-transform group-open:rotate-90')} aria-hidden="true" />
          详细信息
        </summary>
        <dl className="mt-1.5 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
          <dt>工具</dt><dd className="font-mono">{event.toolName}</dd>
          <dt>权限</dt><dd>{event.permission}</dd>
          <dt>目标</dt><dd className="break-all">{event.target}</dd>
          <dt>请求字段</dt>
          <dd>{parameterNames.length ? parameterNames.join('、') : '无'}</dd>
          <dt>外发字段</dt>
          <dd>{outboundFields.length ? outboundFields.join('、') : '无'}</dd>
          <dt>结果去向</dt><dd>{event.resultDestination}</dd>
        </dl>
      </details>

      <div className="flex justify-end gap-2">
        <button
          type="button"
          disabled={submitting}
          onClick={() => void approveTool(event.approvalId, 'deny')}
          className={buttonClass('tonal', 'sm')}
        >
          拒绝
        </button>
        <button
          type="button"
          disabled={submitting}
          onClick={() => void approveTool(event.approvalId, 'allowOnce')}
          className={buttonClass('primary', 'sm')}
        >
          {submitting ? '处理中…' : '仅本次允许'}
        </button>
      </div>
    </motion.section>
  )
}

export const ThinkingBlock = memo(function ThinkingBlock({
  reasoning,
  isThinking,
  mode,
  intensity = 0,
  reasoningTokens,
}: {
  reasoning: string
  isThinking: boolean
  mode: ReasoningSummaryMode
  intensity?: ThinkingIntensity
  reasoningTokens?: number | null
}) {
  const THINKING_BOTTOM_THRESHOLD = 24
  const [userExpanded, setUserExpanded] = useState<boolean | null>(null)
  const autoOpen = isThinking && mode !== 'off'
  const open = userExpanded ?? autoOpen
  const safeReasoning = safeString(reasoning)
  const tokenEstimateCacheRef = useRef<TokenEstimateCache | null>(null)
  const estimatedTokens = useMemo(() => {
    const next = estimateTokensIncremental(safeReasoning, tokenEstimateCacheRef.current)
    tokenEstimateCacheRef.current = next
    return next.tokens
  }, [safeReasoning])
  const hasRealTokens = !isThinking && typeof reasoningTokens === 'number' && reasoningTokens > 0
  const targetTokens = hasRealTokens ? reasoningTokens : estimatedTokens
  const displayTokens = useAnimatedNumber(targetTokens)
  const scrollRef = useRef<HTMLDivElement>(null)
  const stickToBottomRef = useRef(true)
  const wasHiddenRef = useRef(false)
  const scrollFrameRef = useRef<number | null>(null)
  const lastScrollTopRef = useRef(0)
  const lastScrollHeightRef = useRef(0)
  const programmaticScrollTopRef = useRef<number | null>(null)
  const openRef = useRef(open)
  openRef.current = open
  const isThinkingRef = useRef(isThinking)
  isThinkingRef.current = isThinking
  const wasOpenRef = useRef(open)

  const cancelAutoScroll = useCallback(() => {
    if (scrollFrameRef.current !== null) {
      cancelAnimationFrame(scrollFrameRef.current)
      scrollFrameRef.current = null
    }
  }, [])

  const pinToBottom = useCallback((el: HTMLDivElement) => {
    if (el.clientHeight === 0) return
    const prevTop = el.scrollTop
    const goal = Math.max(0, el.scrollHeight - el.clientHeight)
    el.scrollTop = goal
    const applied = el.scrollTop
    lastScrollTopRef.current = applied
    lastScrollHeightRef.current = el.scrollHeight
    if (Math.abs(applied - prevTop) > 0.01) {
      programmaticScrollTopRef.current = applied
    }
  }, [])

  const armAutoScroll = useCallback(() => {
    const el = scrollRef.current
    if (!el || el.clientHeight === 0 || !openRef.current || !stickToBottomRef.current) return
    if (prefersReducedMotion()) {
      cancelAutoScroll()
      pinToBottom(el)
      return
    }
    // A running loop already tracks the live bottom, so only arm it when idle.
    if (scrollFrameRef.current !== null) return
    const step = () => {
      const node = scrollRef.current
      if (!node || !stickToBottomRef.current || !openRef.current) {
        scrollFrameRef.current = null
        return
      }
      if (node.clientHeight === 0) {
        wasHiddenRef.current = true
        scrollFrameRef.current = null
        return
      }
      const metrics = {
        scrollTop: node.scrollTop,
        scrollHeight: node.scrollHeight,
        clientHeight: node.clientHeight,
      }
      if (shouldAbortAnimationBeforeWrite(node.scrollTop, lastScrollTopRef.current, metrics)) {
        stickToBottomRef.current = false
        programmaticScrollTopRef.current = null
        lastScrollTopRef.current = node.scrollTop
        lastScrollHeightRef.current = node.scrollHeight
        scrollFrameRef.current = null
        return
      }
      const goal = Math.max(0, node.scrollHeight - node.clientHeight)
      if (node.scrollTop >= goal - 0.5) {
        lastScrollTopRef.current = node.scrollTop
        lastScrollHeightRef.current = node.scrollHeight
        scrollFrameRef.current = null
        return
      }
      const prevTop = node.scrollTop
      const next = easeScrollTop(node.scrollTop, goal)
      node.scrollTop = next
      let applied = node.scrollTop
      const quantized = resolveQuantizedStep(prevTop, next, applied, goal)
      if (quantized.fallbackTarget !== null) {
        node.scrollTop = quantized.fallbackTarget
        applied = node.scrollTop
      }
      lastScrollTopRef.current = applied
      lastScrollHeightRef.current = node.scrollHeight
      if (Math.abs(applied - prevTop) > 0.01) {
        programmaticScrollTopRef.current = applied
      }
      const stuckAtClamp = quantized.fallbackTarget !== null && applied <= prevTop + 0.01
      if (quantized.reachedEnd || stuckAtClamp || applied >= goal - 0.5) {
        scrollFrameRef.current = null
        return
      }
      scrollFrameRef.current = requestAnimationFrame(step)
    }
    scrollFrameRef.current = requestAnimationFrame(step)
  }, [cancelAutoScroll])

  useLayoutEffect(() => {
    const justOpened = open && !wasOpenRef.current
    wasOpenRef.current = open
    if (!open) {
      wasHiddenRef.current = false
      cancelAutoScroll()
      programmaticScrollTopRef.current = null
      return
    }
    const el = scrollRef.current
    if (justOpened) {
      lastScrollTopRef.current = el && el.clientHeight > 0 ? el.scrollTop : 0
      lastScrollHeightRef.current = el && el.clientHeight > 0 ? el.scrollHeight : 0
      programmaticScrollTopRef.current = null
      if (isThinking) {
        stickToBottomRef.current = true
      }
    }
    if (el && el.clientHeight === 0) {
      wasHiddenRef.current = true
      cancelAutoScroll()
      return
    }
    if (!isThinking || !stickToBottomRef.current) return
    armAutoScroll()
  }, [open, isThinking, reasoning, armAutoScroll, cancelAutoScroll])

  useEffect(() => {
    if (!open || typeof ResizeObserver === 'undefined') return
    const el = scrollRef.current
    if (!el) return
    const observer = new ResizeObserver(() => {
      if (el.clientHeight === 0) {
        wasHiddenRef.current = true
        cancelAutoScroll()
        return
      }
      if (wasHiddenRef.current) {
        wasHiddenRef.current = false
        cancelAutoScroll()
        if (stickToBottomRef.current) {
          pinToBottom(el)
        } else {
          const maxScrollTop = Math.max(0, el.scrollHeight - el.clientHeight)
          const targetTop = Math.min(lastScrollTopRef.current, maxScrollTop)
          el.scrollTop = targetTop
          const applied = el.scrollTop
          lastScrollTopRef.current = applied
          lastScrollHeightRef.current = el.scrollHeight
          programmaticScrollTopRef.current = applied
        }
        return
      }
      if (stickToBottomRef.current && isThinkingRef.current) {
        armAutoScroll()
      }
    })
    observer.observe(el)
    return () => observer.disconnect()
  }, [open, armAutoScroll, cancelAutoScroll, pinToBottom])

  useEffect(() => cancelAutoScroll, [cancelAutoScroll])

  const handleScroll = () => {
    const el = scrollRef.current
    if (!el || el.clientHeight === 0) return
    const metrics = {
      scrollTop: el.scrollTop,
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
    }
    const resolution = resolveScrollEvent(
      {
        stick: stickToBottomRef.current,
        lastScrollTop: lastScrollTopRef.current,
        lastScrollHeight: lastScrollHeightRef.current,
        programmaticScrollTop: programmaticScrollTopRef.current,
        animActive: scrollFrameRef.current !== null,
      },
      metrics,
      THINKING_BOTTOM_THRESHOLD,
    )
    lastScrollTopRef.current = metrics.scrollTop
    lastScrollHeightRef.current = metrics.scrollHeight
    programmaticScrollTopRef.current = resolution.programmaticScrollTop
    stickToBottomRef.current = resolution.stick
    if (resolution.cancelAnimation) {
      cancelAutoScroll()
    } else if (resolution.shouldReengageAnimation && openRef.current && isThinkingRef.current) {
      armAutoScroll()
    }
  }

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    const el = scrollRef.current
    if (!el || el.clientHeight === 0) return
    const metrics = {
      scrollTop: el.scrollTop,
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
    }
    const intent = resolveWheelIntent(e.deltaY, metrics, THINKING_BOTTOM_THRESHOLD)
    if (intent === 'detach') {
      stickToBottomRef.current = false
      programmaticScrollTopRef.current = null
      cancelAutoScroll()
    } else if (intent === 'attach') {
      stickToBottomRef.current = true
      if (openRef.current && isThinkingRef.current) {
        armAutoScroll()
      }
    }
  }

  return (
    <div className="rounded-control border border-border bg-tonal">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setUserExpanded((prev) => !(prev ?? autoOpen))}
        className="flex w-full items-center gap-1.5 px-2.5 py-1.5 text-left text-xs text-muted-foreground transition-colors hover:text-foreground"
      >
        <AnimatedThinkingBulb intensity={isThinking ? intensity : 0} active={isThinking} size="xs" />
        <span className="shrink-0 font-medium text-foreground">
          {isThinking ? '正在思考' : '思考过程'}
        </span>
        <span className="min-w-0 flex-1 truncate text-muted-foreground tabular-nums">
          · {hasRealTokens ? '' : '≈ '}
          {displayTokens.toLocaleString()} token
        </span>
        <CaretRightIcon
          className={cn(iconSize.xs, 'shrink-0 transition-transform', open && 'rotate-90')}
          aria-hidden="true"
        />
      </button>
      <AnimatedDisclosure open={open}>
        <div
          ref={scrollRef}
          onScroll={handleScroll}
          onWheel={handleWheel}
          className={cn(
            'max-h-64 overflow-y-auto border-t border-border/70 px-3 py-2.5 text-xs leading-relaxed whitespace-pre-wrap break-words text-muted-foreground',
            isThinking && 'scroll-fade-thinking',
          )}
        >
          {safeReasoning}
        </div>
      </AnimatedDisclosure>
    </div>
  )
})

export function ThinkingPicker({
  options,
  value,
  intensity,
  active = false,
  disabled,
  onChange,
}: {
  options: ThinkingOption[]
  value: string | null
  intensity: ThinkingIntensity
  active?: boolean
  disabled: boolean
  onChange: (id: string | null) => void
}) {
  if (options.length === 0) return null
  const selectOptions = [
    { value: '', label: '默认' },
    ...options.map((option) => ({ value: option.id, label: option.label })),
  ]
  const highlighted = active || intensity >= 2

  return (
    <span className="inline-flex shrink-0" title="思考等级">
      <Select
        aria-label="思考等级"
        value={value ?? ''}
        disabled={disabled}
        options={selectOptions}
        onChange={(next) => onChange(next || null)}
        variant="ghost"
        placement="top"
        menuWidth="auto"
        triggerIcon={<AnimatedThinkingBulb intensity={intensity} active={active} size="xs" />}
        className={cn(
          'composer-compact-pill h-(--control-composer) max-w-36 shrink-0 rounded-popover px-2 whitespace-nowrap',
          highlighted
            ? 'bg-warning-soft/80 text-warning hover:bg-warning-soft'
            : 'composer-ghost-control text-muted-foreground hover:text-foreground',
        )}
      />
    </span>
  )
}

export function ManualSearchPopover({
  streaming,
  searchMode,
  providers,
  defaultProviderId,
  tempProviderId,
  attachedSources,
  onChangeTempProvider,
  onAttachSources,
  onClose,
}: {
  streaming: boolean
  searchMode: 'off' | 'manual' | 'model'
  providers: SearchProviderInfo[]
  defaultProviderId: string | null
  tempProviderId: string | null
  attachedSources: AttachedSearchSource[]
  onChangeTempProvider: (id: string | null) => void
  onAttachSources: (sources: AttachedSearchSource[]) => void
  onClose: () => void
}) {
  const [query, setQuery] = useState('')
  const [result, setResult] = useState<WebSearchResult | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const batchSeqRef = useRef(0)

  const effectiveId = tempProviderId ?? defaultProviderId ?? ''
  const selectedProvider = providers.find((sp) => sp.id === effectiveId) ?? null
  const selectedUrlSet = new Set(attachedSources.map((s) => `${s.providerId}:${s.url}`))

  const canSearch = searchMode !== 'off' && Boolean(selectedProvider?.hasKey) && !streaming && !busy

  const runSearch = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const trimmed = query.trim()
    if (!trimmed || !canSearch || !selectedProvider) return
    setBusy(true)
    setError(null)
    try {
      const res = await api.webSearchExecute(
        selectedProvider.id,
        selectedProvider.revision,
        trimmed,
        null,
        null,
        5,
      )
      batchSeqRef.current += 1
      setResult(res)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setBusy(false)
    }
  }

  const toggleSource = (source: WebSearchResult['sources'][number], checked: boolean) => {
    if (!result || !selectedProvider) return
    const key = `${selectedProvider.id}:${source.url}`
    if (!checked) {
      onAttachSources(attachedSources.filter((item) => `${item.providerId}:${item.url}` !== key))
      return
    }
    if (selectedUrlSet.has(key)) return
    const uniqueId = `S${attachedSources.length + 1}`
    const attached: AttachedSearchSource = {
      id: uniqueId,
      title: source.title,
      url: source.url,
      snippet: source.snippet,
      publishedAt: source.publishedAt,
      retrievedAt: source.retrievedAt,
      providerId: selectedProvider.id,
      providerName: selectedProvider.name,
      query: result.query ?? query.trim(),
    }
    onAttachSources([...attachedSources, attached])
  }

  return (
    <div className="mx-auto w-full max-w-reading px-6 pb-1.5">
      <div className="flex flex-col gap-2.5 rounded-panel border border-border bg-surface p-3 shadow-soft">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2 text-xs font-medium text-foreground">
            <GlobeIcon className={iconSize.sm} aria-hidden="true" />
            <span>联网检索</span>
          </div>
          <div className="flex items-center gap-2">
            {providers.length > 0 && (
              <Select
                aria-label="选择本次搜索服务"
                value={effectiveId}
                options={providers.map((sp) => ({
                  value: sp.id,
                  label: sp.hasKey
                    ? (sp.id === defaultProviderId ? `${sp.name}（默认）` : sp.name)
                    : `${sp.name}（缺少密钥）`,
                }))}
                onChange={(next) => {
                  onChangeTempProvider(next === defaultProviderId ? null : next)
                  setResult(null)
                  setError(null)
                }}
                variant="compact"
                menuWidth="auto"
              />
            )}
            <button
              type="button"
              onClick={onClose}
              aria-label="收起手动检索"
              className={cn(buttonClass('ghost', 'sm'), controlSquare.xs, 'px-0')}
            >
              <XIcon className={iconSize.xs} aria-hidden="true" />
            </button>
          </div>
        </div>

        {searchMode === 'off' ? (
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>联网检索当前已关闭。</span>
            <button type="button" onClick={() => openSettings('tools:web-search')} className="underline hover:text-foreground">
              前往设置
            </button>
          </div>
        ) : !selectedProvider ? (
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>尚未添加或选择默认搜索服务商。</span>
            <button type="button" onClick={() => openSettings('tools:web-search')} className="underline hover:text-foreground">
              添加服务
            </button>
          </div>
        ) : !selectedProvider.hasKey ? (
          <div className="flex items-center justify-between gap-2 text-xs text-warning">
            <span>「{selectedProvider.name}」缺少 API Key。</span>
            <button type="button" onClick={() => openSettings('tools:web-search')} className="underline hover:text-foreground">
              配置密钥
            </button>
          </div>
        ) : (
          <form className="flex items-center gap-2" onSubmit={(e) => void runSearch(e)}>
            <label htmlFor="manual-search-query" className="min-w-0 flex-1">
              <span className="sr-only">联网检索关键词</span>
              <input
                id="manual-search-query"
                name="query"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                maxLength={512}
                disabled={streaming || busy}
                placeholder={`输入要发送给 ${selectedProvider.name} 的关键词…`}
                className={inputClass}
              />
            </label>
            <button type="submit" disabled={!canSearch || !query.trim()} className={buttonClass('primary', 'md', 'h-(--control-md) shrink-0')}>
              {busy ? '检索中…' : '检索'}
            </button>
          </form>
        )}

        {error && <p role="alert" className="text-xs text-danger">检索失败：{error}</p>}

        {result && (
          <div className="flex max-h-60 flex-col gap-2 overflow-y-auto border-t border-border pt-2">
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
              <span>
                {result.sources.length === 0
                  ? '未找到可附加的来源。'
                  : `来自 ${result.providerName ?? result.provider} 的 ${result.sources.length} 条摘要（仅勾选要随本次消息发送的条目）。`}
              </span>
              {result.unsupportedFilters && result.unsupportedFilters.length > 0 && (
                <span className="text-warning">未支持的过滤项：{result.unsupportedFilters.join('、')}</span>
              )}
            </div>
            {result.sources.map((source) => {
              const checked = Boolean(selectedProvider && selectedUrlSet.has(`${selectedProvider.id}:${source.url}`))
              return (
                <label key={`${batchSeqRef.current}:${source.id}:${source.url}`} className="flex items-start gap-2 rounded-control border border-border p-2 text-xs">
                  <input
                    type="checkbox"
                    checked={checked}
                    onChange={(e) => toggleSource(source, e.target.checked)}
                    className="mt-0.5 accent-primary"
                  />
                  <span className="min-w-0 flex-1">
                    <span className="block font-medium text-foreground">{source.title}</span>
                    <a href={source.url} target="_blank" rel="noreferrer" className="mt-0.5 block truncate text-primary underline underline-offset-2">
                      {source.url}
                    </a>
                    <span className="mt-1 block whitespace-pre-wrap text-muted-foreground">{source.snippet}</span>
                  </span>
                </label>
              )
            })}
            <p className="text-xs text-muted-foreground">仅含搜索摘要，未读取网页全文。</p>
          </div>
        )}
      </div>
    </div>
  )
}

export interface ComposerProps {
  draft: string
  onDraftChange: (text: string) => void
  disabled: boolean
  streaming: boolean
  sending: boolean
  attachedSources: AttachedSearchSource[]
  onRemoveSource: (id: string) => void
  pendingTarget: ArtifactEditTargetRef | null
  onRemovePendingTarget: () => void
  stagedAssets: StagedAttachment[]
  onPreviewStagedAsset: (localId: string) => void
  onToggleStagedAssetSend: (localId: string, send: boolean) => void
  onCancelStagedAsset?: (localId: string) => void
  onRemoveStagedAsset: (localId: string) => void
  tempSearchProvider: SearchProviderInfo | null
  onResetTempSearchProvider: () => void
  onSend: () => void
  onStop: () => void
  tpsMetric: { value: number; estimated: boolean } | null
  picker: React.ReactNode
  rightExtra?: React.ReactNode
  focusKey: string | null
}

export function Composer({
  draft,
  onDraftChange,
  disabled,
  streaming,
  sending,
  attachedSources,
  onRemoveSource,
  pendingTarget,
  onRemovePendingTarget,
  stagedAssets,
  onPreviewStagedAsset,
  onToggleStagedAssetSend,
  onCancelStagedAsset,
  onRemoveStagedAsset,
  tempSearchProvider,
  onResetTempSearchProvider,
  onSend,
  onStop,
  tpsMetric,
  picker,
  rightExtra,
  focusKey,
}: ComposerProps) {
  const ref = useRef<HTMLTextAreaElement>(null)
  const [expandedSourceId, setExpandedSourceId] = useState<string | null>(null)

  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 192)}px`
  }, [draft])

  useLayoutEffect(() => {
    ref.current?.focus()
  }, [focusKey])

  const hasAttachment = stagedAssets.some((item) => item.status === 'ready' && item.selectedForSend && item.selectedSlice !== null && item.asset !== null)
  const canSend = !disabled && !streaming && !sending && (draft.trim().length > 0 || hasAttachment)
  const isGenerating = streaming || sending
  const submit = () => {
    if (!canSend) return
    onSend()
  }

  return (
    <form
      className="mx-auto w-full max-w-reading px-6 pt-2 pb-4"
      onSubmit={(e) => {
        e.preventDefault()
        submit()
      }}
    >
      <span className="sr-only" role="status" aria-live="polite">
        {streaming ? '正在生成回复' : ''}
      </span>
      <div className="composer-frame relative" data-streaming={isGenerating ? 'true' : undefined}>
        <div className="composer-stream-halo pointer-events-none" aria-hidden="true" />
        <div className="composer-shell relative flex flex-col gap-1 rounded-workspace-composer p-2">
        {stagedAssets.length > 0 && (
          <div className="px-2 pt-1">
            <StagedAttachmentStrip
              items={stagedAssets}
              onPreview={onPreviewStagedAsset}
              onToggleSend={onToggleStagedAssetSend}
              onCancelParse={onCancelStagedAsset}
              onRemove={onRemoveStagedAsset}
            />
          </div>
        )}
        {(attachedSources.length > 0 || tempSearchProvider || pendingTarget) && (
          <div className="flex flex-wrap items-center gap-1.5 px-2 pt-1">
            <AnimatePresence initial={false}>
              {pendingTarget && (
                <motion.span
                  key="pending-target"
                  layout
                  variants={pillChipVariants}
                  initial="initial"
                  animate="animate"
                  exit="exit"
                  className="inline-flex max-w-64 items-center gap-1 rounded-control border border-selected-border bg-tonal-selected px-2 py-0.5 text-xs text-foreground"
                >
                  <SquaresFourIcon className={iconSize.xs} aria-hidden="true" />
                  <span className="truncate" title={pendingTarget.originalFragment}>
                    修改目标：{pendingTarget.artifactTitle}
                  </span>
                  <button
                    type="button"
                    aria-label="移除修改目标"
                    onClick={onRemovePendingTarget}
                    className="shrink-0 text-muted-foreground hover:text-foreground"
                  >
                    <XIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                </motion.span>
              )}
              {tempSearchProvider && (
                <motion.span
                  key={`temp-search-${tempSearchProvider.id}`}
                  layout
                  variants={pillChipVariants}
                  initial="initial"
                  animate="animate"
                  exit="exit"
                  className="inline-flex items-center gap-1 rounded-control bg-tonal px-2 py-0.5 text-xs text-foreground"
                >
                  <GlobeIcon className={iconSize.xs} aria-hidden="true" />
                  本次：{tempSearchProvider.name}
                  <button
                    type="button"
                    aria-label="恢复默认搜索服务"
                    onClick={onResetTempSearchProvider}
                    className="text-muted-foreground hover:text-foreground"
                  >
                    <XIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                </motion.span>
              )}
              {attachedSources.map((s) => (
                <motion.span
                  key={`${s.id}:${s.url}`}
                  layout
                  variants={pillChipVariants}
                  initial="initial"
                  animate="animate"
                  exit="exit"
                  className="inline-flex max-w-52 items-center gap-1 rounded-control bg-tonal px-2 py-0.5 text-xs text-foreground"
                >
                  <button
                    type="button"
                    onClick={() => setExpandedSourceId((cur) => cur === s.id ? null : s.id)}
                    className="truncate text-left hover:underline"
                    title={s.title}
                  >
                    [{s.id}] {s.title}
                  </button>
                  <button
                    type="button"
                    aria-label={`移除来源 ${s.title}`}
                    onClick={() => onRemoveSource(s.id)}
                    className="shrink-0 text-muted-foreground hover:text-foreground"
                  >
                    <XIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                </motion.span>
              ))}
            </AnimatePresence>
          </div>
        )}
        <AnimatedDisclosure
          open={Boolean(expandedSourceId && attachedSources.some((s) => s.id === expandedSourceId))}
        >
          {(() => {
            const item = attachedSources.find((s) => s.id === expandedSourceId)
            if (!item) return null
            return (
              <div className="mx-2 rounded-control border border-border bg-canvas px-2.5 py-2 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-medium text-foreground">{item.title}</span>
                  <span className="text-muted-foreground">{item.providerName}</span>
                </div>
                <a href={item.url} target="_blank" rel="noreferrer" className="block truncate text-primary underline underline-offset-2">
                  {item.url}
                </a>
                <p className="mt-1 text-muted-foreground">{item.snippet}</p>
              </div>
            )
          })()}
        </AnimatedDisclosure>
        <textarea
          id="chat-composer-input"
          name="message"
          ref={ref}
          value={draft}
          onChange={(e) => onDraftChange(e.target.value)}
          onKeyDown={(e) => {
            // `isComposing` covers most IMEs; keyCode 229 is the WebView2/Chromium fallback
            // for the Enter that commits a composition and must never send the message.
            if (
              e.key === 'Enter' &&
              !e.shiftKey &&
              !e.nativeEvent.isComposing &&
              e.nativeEvent.keyCode !== 229
            ) {
              e.preventDefault()
              submit()
            }
          }}
          rows={1}
          placeholder={disabled ? '发送前请选择模型' : '输入消息…'}
          aria-label="消息输入框"
          className="focus-ring-delegated max-h-48 min-h-(--control-md) resize-none bg-transparent px-2.5 py-2 text-base placeholder:text-muted-foreground disabled:cursor-not-allowed"
        />
        <div className="composer-toolbar flex items-center justify-between gap-2 pl-2.5">
          {picker}
          <div className="flex shrink-0 items-center gap-1.5">
            {rightExtra}
            <AnimatePresence initial={false}>
              {streaming && tpsMetric && (
                <motion.span
                  key="composer-tps"
                  initial={{ opacity: 0, x: 4 }}
                  animate={{ opacity: 1, x: 0 }}
                  exit={{ opacity: 0, x: 4 }}
                  transition={TRANSITION_FAST}
                  className="composer-tps-indicator shrink-0"
                  aria-label={`当前生成速率 ${formatTps(tpsMetric.value, tpsMetric.estimated)}`}
                  title={tpsMetric.estimated ? '当前流式生成速率（估算）' : '实时生成速率'}
                >
                  <span>
                    {tpsMetric.estimated ? '~' : ''}
                    {tpsMetric.value.toFixed(1)}
                  </span>
                  <span className="composer-tps-unit-full">&nbsp;tok/s</span>
                  <span className="composer-tps-unit-short" aria-hidden="true">&nbsp;t/s</span>
                </motion.span>
              )}
            </AnimatePresence>
            {streaming ? (
              <button type="button" onClick={onStop} aria-label="停止生成" title="停止生成" className={primarySquare}>
                <AnimatePresence mode="wait" initial={false}>
                  <motion.span
                    key="stop"
                    initial={{ scale: 0.75, opacity: 0 }}
                    animate={{ scale: 1, opacity: 1 }}
                    exit={{ scale: 0.75, opacity: 0 }}
                    transition={TRANSITION_FAST}
                    className="inline-flex items-center justify-center"
                  >
                    <StopIcon weight="fill" className={iconSize.sm} aria-hidden="true" />
                  </motion.span>
                </AnimatePresence>
              </button>
            ) : (
              <button type="submit" disabled={!canSend} aria-label="发送" title="发送（Enter）" className={primarySquare}>
                <AnimatePresence mode="wait" initial={false}>
                  <motion.span
                    key="send"
                    initial={{ scale: 0.75, opacity: 0 }}
                    animate={{ scale: 1, opacity: 1 }}
                    exit={{ scale: 0.75, opacity: 0 }}
                    transition={TRANSITION_FAST}
                    className="inline-flex items-center justify-center"
                  >
                    <ArrowUpIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
                  </motion.span>
                </AnimatePresence>
              </button>
            )}
          </div>
        </div>
        </div>
      </div>
    </form>
  )
}
