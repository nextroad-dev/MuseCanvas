/**
 * Preview recovery state machine and shared UI constants (specs/001-preview-recovery).
 *
 * Pure TypeScript with zero DOM dependencies so it runs identically inside the browser/WebView
 * and Bun unit tests. Tracks preview attempts by `(conversationId, artifactId, versionId, attempt)`,
 * enforces slow-loading notices without auto-resending, deduplicates retries, confirms HTML reloads,
 * and releases stale registrations at most once.
 */

export const PREVIEW_SLOW_THRESHOLD_MS = 10_000
export const HTML_RELOAD_CONFIRM_MESSAGE = '页面内的输入和交互可能重置'
export const SOURCE_UNAVAILABLE_MESSAGE = '源码暂不可用'
export const PREVIEW_LOADING_LABEL = '正在加载'
export const PREVIEW_WAITING_LABEL = '仍在等待'

export type PreviewKind = 'html' | 'svg' | 'markdown' | 'code' | 'chart' | 'composition' | 'image' | 'sheet' | 'slides' | 'webapp' | `custom:${string}`

export type PreviewStage = 'idle' | 'empty' | 'loading' | 'slow' | 'ready' | 'error'

export type PreviewPhase = 'none' | 'list' | 'content' | 'register' | 'iframe' | 'sanitize' | 'render'

export interface PreviewTargetIdentity {
  conversationId: string
  artifactId: string
  versionId: string
  attempt: number
}

export interface PreviewArtifactSummary {
  id: string
  title: string
  type: PreviewKind
}

export interface PreviewArtifactDoc {
  conversationId: string
  id: string
  title: string
  type: PreviewKind
  versionId: string
  versionNumber: number
  content: string
}

export interface PreviewRegistration {
  id: string
  url: string
}

export interface PreviewSanitizeResult {
  safe: boolean
  srcDoc: string
  reason?: string
}

export interface PreviewClock {
  now(): number
  setTimeout(callback: () => void, ms: number): number
  clearTimeout(id: number): void
}

export interface HtmlReloadConfirmState {
  open: boolean
  target: PreviewTargetIdentity | null
  message: string
}

export interface OpenConversationOptions {
  preferredId?: string
  preferredVersionId?: string | null
  skipPreview?: boolean
  preserveDisplayedVersion?: boolean
}

export interface PreviewRecoverySnapshot {
  conversationId: string | null
  panelOpen: boolean
  stage: PreviewStage
  phase: PreviewPhase
  statusText: string | null
  errorMessage: string | null
  failedVersionId: string | null
  activeArtifactId: string | null
  selectedVersionId: string | null
  displayedVersionId: string | null
  displayedContent: string | null
  displayedReadOnly: boolean
  latestVersionId: string | null
  sourceAvailable: boolean
  sourceTargetVersionId: string | null
  sourceVisible: boolean
  sourceMode: boolean
  draftTitle: string
  draftContent: string
  draftDirty: boolean
  previewSrc: string | null
  previewSrcDoc: string | null
  iframeGeneration: number
  errorBoundaryResetKey: string | null
  retryDisabled: boolean
  canContinueWaiting: boolean
  confirmReload: HtmlReloadConfirmState
  currentAttempt: PreviewTargetIdentity | null
  displayedAttempt: PreviewTargetIdentity | null
  activeTimerCount: number
  chatDraft: string
  historyVersionIds: string[]
  modelCallCount: number
  saveCallCount: number
  revertCallCount: number
  discardCallCount: number
}

export interface PreviewRecoveryDeps {
  listArtifacts(conversationId: string): Promise<PreviewArtifactSummary[]>
  readArtifact(artifactId: string, versionId?: string): Promise<PreviewArtifactDoc>
  registerHtml(html: string, identity: PreviewTargetIdentity): Promise<PreviewRegistration>
  releaseHtml(registrationId: string): void
  sanitizeSvg(content: string): PreviewSanitizeResult
  clock: PreviewClock
  slowThresholdMs?: number
  initialHistoryVersionIds?: string[]
  initialChatDraft?: string
  isDesktop?: boolean
  formatVersionLabel?: (versionId: string) => string
  onChange?: (snapshot: PreviewRecoverySnapshot) => void
  onListAccepted?: (conversationId: string, list: PreviewArtifactSummary[], selectedId: string | null) => void
  onLatestAccepted?: (doc: PreviewArtifactDoc) => void
  onDocAccepted?: (doc: PreviewArtifactDoc, isLatest: boolean) => void
}

export interface PreviewRecoveryController {
  getSnapshot(): PreviewRecoverySnapshot
  openConversation(conversationId: string, options?: OpenConversationOptions): Promise<void>
  selectArtifact(artifactId: string): Promise<void>
  selectVersion(versionId: string): Promise<void>
  closePanel(): void
  reopenPanel(): boolean
  syncDocument(doc: PreviewArtifactDoc, options?: { isLatest?: boolean; startPreview?: boolean }): void
  requestRetry(): void
  confirmHtmlReload(): void
  cancelHtmlReload(): void
  continueWaiting(): void
  retryDataLoad(): Promise<void>
  openSource(): void
  editSourceDraft(nextContent: string, nextTitle?: string): void
  setChatDraft(text: string): void
  notifyIframeLoad(identity: PreviewTargetIdentity): void
  notifyRenderError(message: string): void
  recoverRenderError(): void
  dispose(): void
}

/** Browser/WebView clock backed by `globalThis` timers. */
export function createBrowserPreviewClock(): PreviewClock {
  return {
    now: () => Date.now(),
    setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms) as unknown as number,
    clearTimeout: (id) => {
      globalThis.clearTimeout(id as unknown as ReturnType<typeof globalThis.setTimeout>)
    },
  }
}

function formatErrorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message.trim()
  }
  if (error && typeof error === 'object' && 'message' in error) {
    const message = (error as { message?: unknown }).message
    if (typeof message === 'string' && message.trim().length > 0) return message.trim()
  }
  return fallback
}

function sameIdentity(a: PreviewTargetIdentity | null, b: PreviewTargetIdentity | null): boolean {
  if (!a || !b) return false
  return (
    a.conversationId === b.conversationId &&
    a.artifactId === b.artifactId &&
    a.versionId === b.versionId &&
    a.attempt === b.attempt
  )
}

function createInitialSnapshot(deps: PreviewRecoveryDeps): PreviewRecoverySnapshot {
  return {
    conversationId: null,
    panelOpen: false,
    stage: 'idle',
    phase: 'none',
    statusText: null,
    errorMessage: null,
    failedVersionId: null,
    activeArtifactId: null,
    selectedVersionId: null,
    displayedVersionId: null,
    displayedContent: null,
    displayedReadOnly: false,
    latestVersionId: null,
    sourceAvailable: false,
    sourceTargetVersionId: null,
    sourceVisible: false,
    sourceMode: false,
    draftTitle: '',
    draftContent: '',
    draftDirty: false,
    previewSrc: null,
    previewSrcDoc: null,
    iframeGeneration: 0,
    errorBoundaryResetKey: null,
    retryDisabled: false,
    canContinueWaiting: false,
    confirmReload: {
      open: false,
      target: null,
      message: HTML_RELOAD_CONFIRM_MESSAGE,
    },
    currentAttempt: null,
    displayedAttempt: null,
    activeTimerCount: 0,
    chatDraft: deps.initialChatDraft ?? '',
    historyVersionIds: [...(deps.initialHistoryVersionIds ?? [])],
    modelCallCount: 0,
    saveCallCount: 0,
    revertCallCount: 0,
    discardCallCount: 0,
  }
}

type ReadTarget =
  | { kind: 'list'; conversationId: string; options?: OpenConversationOptions }
  | { kind: 'content'; conversationId: string; artifactId: string; versionId?: string; preserveExisting: boolean; skipPreview?: boolean }

export function createPreviewRecoveryController(deps: PreviewRecoveryDeps): PreviewRecoveryController {
  const slowThresholdMs = deps.slowThresholdMs ?? PREVIEW_SLOW_THRESHOLD_MS
  const isDesktop = deps.isDesktop ?? true
  const formatVersionLabel = deps.formatVersionLabel ?? ((id: string) => id)
  const snapshot = createInitialSnapshot(deps)

  let disposed = false
  let attemptSeq = 0
  let slowTimerId: number | null = null
  let activeRegistrationId: string | null = null
  let displayedDoc: PreviewArtifactDoc | null = null
  let retryInFlight = false
  let lastReadTarget: ReadTarget | null = null
  let pendingReopenTarget: ReadTarget | null = null
  const releasedIds = new Set<string>()

  function cloneSnapshot(): PreviewRecoverySnapshot {
    return {
      ...snapshot,
      confirmReload: {
        ...snapshot.confirmReload,
        target: snapshot.confirmReload.target ? { ...snapshot.confirmReload.target } : null,
      },
      historyVersionIds: [...snapshot.historyVersionIds],
      currentAttempt: snapshot.currentAttempt ? { ...snapshot.currentAttempt } : null,
      displayedAttempt: snapshot.displayedAttempt ? { ...snapshot.displayedAttempt } : null,
    }
  }

  function emit() {
    if (disposed) return
    deps.onChange?.(cloneSnapshot())
  }

  function clearSlowTimer() {
    if (slowTimerId !== null) {
      deps.clock.clearTimeout(slowTimerId)
      slowTimerId = null
    }
    snapshot.activeTimerCount = 0
  }

  function releaseRegistrationOnce(id: string | null) {
    if (!id || releasedIds.has(id)) return
    releasedIds.add(id)
    deps.releaseHtml(id)
    if (activeRegistrationId === id) {
      activeRegistrationId = null
    }
  }

  function closeConfirm() {
    snapshot.confirmReload = {
      open: false,
      target: null,
      message: HTML_RELOAD_CONFIRM_MESSAGE,
    }
  }

  function syncSourceAvailability() {
    const hasDoc = displayedDoc !== null
    snapshot.sourceAvailable = hasDoc
    snapshot.sourceTargetVersionId = hasDoc ? displayedDoc!.versionId : null
  }

  function startSlowTimer(identity: PreviewTargetIdentity) {
    clearSlowTimer()
    snapshot.activeTimerCount = 1
    slowTimerId = deps.clock.setTimeout(() => {
      slowTimerId = null
      snapshot.activeTimerCount = 0
      if (disposed || !sameIdentity(snapshot.currentAttempt, identity)) return
      if (snapshot.stage !== 'loading') return
      retryInFlight = false
      snapshot.stage = 'slow'
      snapshot.statusText = PREVIEW_WAITING_LABEL
      snapshot.canContinueWaiting = true
      snapshot.retryDisabled = false
      syncSourceAvailability()
      emit()
    }, slowThresholdMs)
  }

  function nextAttempt(conversationId: string, artifactId: string, versionId: string): PreviewTargetIdentity {
    attemptSeq += 1
    return {
      conversationId,
      artifactId,
      versionId,
      attempt: attemptSeq,
    }
  }

  function resetBoundaryKey(identity: PreviewTargetIdentity) {
    snapshot.errorBoundaryResetKey = `${identity.conversationId}:${identity.artifactId}:${identity.versionId}:${identity.attempt}`
  }

  function cancelInFlight() {
    clearSlowTimer()
    closeConfirm()
    retryInFlight = false
    releaseRegistrationOnce(activeRegistrationId)
    // Bump sequence so any already-dispatched promise becomes stale immediately.
    attemptSeq += 1
    snapshot.currentAttempt = null
  }

  function isCurrent(identity: PreviewTargetIdentity): boolean {
    return !disposed && sameIdentity(snapshot.currentAttempt, identity)
  }

  function startPreviewRender(doc: PreviewArtifactDoc, isRetry: boolean) {
    clearSlowTimer()
    closeConfirm()
    releaseRegistrationOnce(activeRegistrationId)

    const identity = nextAttempt(doc.conversationId, doc.id, doc.versionId)
    displayedDoc = doc
    snapshot.currentAttempt = identity
    snapshot.activeArtifactId = doc.id
    snapshot.selectedVersionId = doc.versionId
    snapshot.displayedVersionId = doc.versionId
    snapshot.displayedContent = doc.content
    snapshot.displayedReadOnly = snapshot.latestVersionId !== null && doc.versionId !== snapshot.latestVersionId
    snapshot.failedVersionId = null
    snapshot.errorMessage = null
    snapshot.sourceVisible = false
    snapshot.canContinueWaiting = false
    snapshot.iframeGeneration += 1
    resetBoundaryKey(identity)
    syncSourceAvailability()
    retryInFlight = isRetry
    lastReadTarget = null
    pendingReopenTarget = null

    if (doc.type === 'html') {
      if (!isDesktop) {
        snapshot.stage = 'loading'
        snapshot.phase = 'iframe'
        snapshot.statusText = PREVIEW_LOADING_LABEL
        snapshot.previewSrc = null
        snapshot.previewSrcDoc = doc.content
        snapshot.displayedAttempt = { ...identity }
        snapshot.retryDisabled = isRetry
        startSlowTimer(identity)
        emit()
        return
      }

      snapshot.stage = 'loading'
      snapshot.phase = 'register'
      snapshot.statusText = PREVIEW_LOADING_LABEL
      snapshot.previewSrc = null
      snapshot.previewSrcDoc = null
      snapshot.displayedAttempt = null
      snapshot.retryDisabled = true
      startSlowTimer(identity)
      emit()

      void deps
        .registerHtml(doc.content, { ...identity })
        .then((registration) => {
          if (!isCurrent(identity)) {
            releaseRegistrationOnce(registration.id)
            return
          }
          activeRegistrationId = registration.id
          snapshot.previewSrc = registration.url
          snapshot.previewSrcDoc = null
          snapshot.displayedAttempt = { ...identity }
          snapshot.phase = 'iframe'
          if (snapshot.stage === 'loading') {
            snapshot.statusText = PREVIEW_LOADING_LABEL
            snapshot.retryDisabled = isRetry
          }
          emit()
        })
        .catch((error: unknown) => {
          if (!isCurrent(identity)) return
          clearSlowTimer()
          retryInFlight = false
          snapshot.stage = 'error'
          snapshot.phase = 'register'
          snapshot.statusText = null
          snapshot.canContinueWaiting = false
          snapshot.errorMessage = formatErrorMessage(error, 'HTML 预览注册失败')
          snapshot.previewSrc = null
          snapshot.previewSrcDoc = null
          snapshot.displayedAttempt = null
          snapshot.retryDisabled = false
          syncSourceAvailability()
          emit()
        })
      return
    }

    if (doc.type === 'svg') {
      snapshot.previewSrc = null
      const result = deps.sanitizeSvg(doc.content)
      if (!result.safe) {
        retryInFlight = false
        snapshot.stage = 'error'
        snapshot.phase = 'sanitize'
        snapshot.statusText = null
        snapshot.canContinueWaiting = false
        snapshot.previewSrcDoc = null
        snapshot.displayedAttempt = null
        snapshot.errorMessage = result.reason?.trim() || 'SVG 净化失败'
        snapshot.sourceVisible = true
        snapshot.retryDisabled = false
        syncSourceAvailability()
        emit()
        return
      }
      snapshot.stage = 'loading'
      snapshot.phase = 'iframe'
      snapshot.statusText = PREVIEW_LOADING_LABEL
      snapshot.previewSrcDoc = result.srcDoc
      snapshot.displayedAttempt = { ...identity }
      snapshot.retryDisabled = isRetry
      startSlowTimer(identity)
      emit()
      return
    }

    // Non-iframe types settle immediately once read succeeds.
    retryInFlight = false
    snapshot.stage = 'ready'
    snapshot.phase = 'none'
    snapshot.statusText = null
    snapshot.previewSrc = null
    snapshot.previewSrcDoc = null
    snapshot.displayedAttempt = null
    snapshot.retryDisabled = false
    emit()
  }

  async function readAndDisplay(
    conversationId: string,
    artifactId: string,
    versionId?: string,
    preserveExisting = false,
    skipPreview = false,
  ) {
    clearSlowTimer()
    closeConfirm()
    retryInFlight = false
    if (!preserveExisting) {
      releaseRegistrationOnce(activeRegistrationId)
      snapshot.previewSrc = null
      snapshot.previewSrcDoc = null
      snapshot.displayedAttempt = null
    }

    const pendingVersion = versionId ?? snapshot.latestVersionId ?? 'latest'
    const identity = nextAttempt(conversationId, artifactId, pendingVersion)
    lastReadTarget = {
      kind: 'content',
      conversationId,
      artifactId,
      versionId,
      preserveExisting,
      skipPreview,
    }
    pendingReopenTarget = null
    snapshot.currentAttempt = identity
    snapshot.activeArtifactId = artifactId
    snapshot.selectedVersionId = versionId ?? snapshot.selectedVersionId
    snapshot.stage = 'loading'
    snapshot.phase = 'content'
    snapshot.statusText = PREVIEW_LOADING_LABEL
    snapshot.errorMessage = null
    snapshot.canContinueWaiting = false
    snapshot.retryDisabled = true
    syncSourceAvailability()
    startSlowTimer(identity)
    emit()

    try {
      const doc = await deps.readArtifact(artifactId, versionId)
      if (!isCurrent(identity)) return
      const isLatest = !versionId || snapshot.latestVersionId === null || doc.versionId === snapshot.latestVersionId
      if (!versionId) {
        snapshot.latestVersionId = doc.versionId
      } else if (snapshot.latestVersionId === null) {
        snapshot.latestVersionId = doc.versionId
      }
      deps.onDocAccepted?.(doc, isLatest)
      if (skipPreview) {
        clearSlowTimer()
        displayedDoc = doc
        lastReadTarget = null
        pendingReopenTarget = null
        snapshot.activeArtifactId = doc.id
        snapshot.selectedVersionId = doc.versionId
        snapshot.displayedVersionId = doc.versionId
        snapshot.displayedContent = doc.content
        snapshot.displayedReadOnly = snapshot.latestVersionId !== null && doc.versionId !== snapshot.latestVersionId
        snapshot.failedVersionId = null
        snapshot.errorMessage = null
        snapshot.stage = 'idle'
        snapshot.phase = 'none'
        snapshot.statusText = null
        snapshot.previewSrc = null
        snapshot.previewSrcDoc = null
        snapshot.displayedAttempt = null
        snapshot.canContinueWaiting = false
        snapshot.retryDisabled = false
        resetBoundaryKey(identity)
        syncSourceAvailability()
        emit()
        return
      }
      startPreviewRender(doc, false)
    } catch (error: unknown) {
      if (!isCurrent(identity)) return
      clearSlowTimer()
      const reason = formatErrorMessage(error, '正文读取失败')
      snapshot.stage = 'error'
      snapshot.phase = 'content'
      snapshot.statusText = null
      snapshot.canContinueWaiting = false
      snapshot.retryDisabled = false
      if (preserveExisting && displayedDoc !== null && versionId) {
        const label = formatVersionLabel(versionId)
        snapshot.failedVersionId = versionId
        snapshot.errorMessage = `${label} 读取失败：${reason}`
      } else {
        displayedDoc = null
        snapshot.displayedVersionId = null
        snapshot.displayedContent = null
        snapshot.displayedReadOnly = false
        snapshot.failedVersionId = versionId ?? null
        snapshot.errorMessage = `${reason}，${SOURCE_UNAVAILABLE_MESSAGE}`
      }
      syncSourceAvailability()
      emit()
    }
  }

  async function openConversation(conversationId: string, options?: OpenConversationOptions): Promise<void> {
    if (disposed) return
    cancelInFlight()
    const preserveExisting = Boolean(options?.preserveDisplayedVersion && displayedDoc !== null)
    if (!preserveExisting) {
      displayedDoc = null
      snapshot.activeArtifactId = null
      snapshot.selectedVersionId = null
      snapshot.displayedVersionId = null
      snapshot.displayedContent = null
      snapshot.displayedReadOnly = false
      snapshot.latestVersionId = null
      snapshot.failedVersionId = null
      snapshot.sourceVisible = false
      snapshot.sourceMode = false
      snapshot.previewSrc = null
      snapshot.previewSrcDoc = null
      snapshot.displayedAttempt = null
    }
    lastReadTarget = { kind: 'list', conversationId, options }
    pendingReopenTarget = null
    snapshot.conversationId = conversationId
    snapshot.panelOpen = false
    snapshot.errorMessage = null
    snapshot.canContinueWaiting = false
    snapshot.stage = 'loading'
    snapshot.phase = 'list'
    snapshot.statusText = PREVIEW_LOADING_LABEL
    snapshot.retryDisabled = true
    syncSourceAvailability()

    const identity = nextAttempt(conversationId, '', 'list')
    snapshot.currentAttempt = identity
    startSlowTimer(identity)
    emit()

    try {
      const list = await deps.listArtifacts(conversationId)
      if (!isCurrent(identity)) return
      if (list.length === 0) {
        clearSlowTimer()
        lastReadTarget = null
        pendingReopenTarget = null
        displayedDoc = null
        snapshot.currentAttempt = null
        snapshot.panelOpen = false
        snapshot.activeArtifactId = null
        snapshot.selectedVersionId = null
        snapshot.displayedVersionId = null
        snapshot.displayedContent = null
        snapshot.displayedReadOnly = false
        snapshot.latestVersionId = null
        snapshot.failedVersionId = null
        snapshot.stage = 'empty'
        snapshot.phase = 'none'
        snapshot.statusText = null
        snapshot.errorMessage = null
        snapshot.retryDisabled = false
        syncSourceAvailability()
        deps.onListAccepted?.(conversationId, list, null)
        emit()
        return
      }
      const selected = (options?.preferredId
        ? list.find((item) => item.id === options.preferredId)
        : undefined) ?? list[0]
      const skipPreview = Boolean(options?.skipPreview)
      snapshot.panelOpen = !skipPreview
      const versionToRead = options?.preferredVersionId ?? undefined
      snapshot.activeArtifactId = selected.id
      snapshot.selectedVersionId = versionToRead ?? snapshot.selectedVersionId
      deps.onListAccepted?.(conversationId, list, selected.id)
      if (versionToRead) {
        // Always fetch the true latest version first so jumping directly to a historical version
        // keeps `latestVersionId` accurate and marks the historical document read-only.
        const latestDoc = await deps.readArtifact(selected.id, undefined)
        if (!isCurrent(identity)) return
        snapshot.latestVersionId = latestDoc.versionId
        if (versionToRead === latestDoc.versionId) {
          deps.onDocAccepted?.(latestDoc, true)
          if (skipPreview) {
            clearSlowTimer()
            displayedDoc = latestDoc
            lastReadTarget = null
            pendingReopenTarget = null
            snapshot.activeArtifactId = latestDoc.id
            snapshot.selectedVersionId = latestDoc.versionId
            snapshot.displayedVersionId = latestDoc.versionId
            snapshot.displayedContent = latestDoc.content
            snapshot.displayedReadOnly = false
            snapshot.failedVersionId = null
            snapshot.errorMessage = null
            snapshot.stage = 'idle'
            snapshot.phase = 'none'
            snapshot.statusText = null
            snapshot.previewSrc = null
            snapshot.previewSrcDoc = null
            snapshot.displayedAttempt = null
            snapshot.canContinueWaiting = false
            snapshot.retryDisabled = false
            resetBoundaryKey(identity)
            syncSourceAvailability()
            emit()
            return
          }
          startPreviewRender(latestDoc, false)
          return
        }
        deps.onLatestAccepted?.(latestDoc)
      }
      await readAndDisplay(conversationId, selected.id, versionToRead, preserveExisting, skipPreview)
    } catch (error: unknown) {
      if (!isCurrent(identity)) return
      clearSlowTimer()
      const reason = formatErrorMessage(error, '列表读取失败')
      snapshot.stage = 'error'
      snapshot.phase = 'list'
      snapshot.statusText = null
      snapshot.canContinueWaiting = false
      snapshot.retryDisabled = false
      if (!preserveExisting) {
        displayedDoc = null
        snapshot.displayedVersionId = null
        snapshot.displayedContent = null
        snapshot.displayedReadOnly = false
        snapshot.errorMessage = `${reason}，${SOURCE_UNAVAILABLE_MESSAGE}`
      } else {
        snapshot.errorMessage = reason
      }
      syncSourceAvailability()
      emit()
    }
  }

  async function selectArtifact(artifactId: string): Promise<void> {
    if (disposed || !snapshot.conversationId) return
    const conversationId = snapshot.conversationId
    snapshot.panelOpen = true
    snapshot.latestVersionId = null
    snapshot.failedVersionId = null
    displayedDoc = null
    snapshot.displayedVersionId = null
    snapshot.displayedContent = null
    snapshot.displayedReadOnly = false
    snapshot.sourceMode = false
    snapshot.sourceVisible = false
    // Refresh the artifact list so newly created artifacts (sheet import/image commit)
    // appear in the host list and get selected together with the content read.
    const listRefresh = deps
      .listArtifacts(conversationId)
      .then((list) => {
        if (disposed || snapshot.conversationId !== conversationId) return
        if (snapshot.activeArtifactId !== artifactId) return
        deps.onListAccepted?.(conversationId, list, artifactId)
      })
      .catch(() => {})
    await readAndDisplay(conversationId, artifactId, undefined, false, false)
    await listRefresh
  }

  async function selectVersion(versionId: string): Promise<void> {
    if (disposed || !snapshot.conversationId || !snapshot.activeArtifactId) return
    const preserveExisting = displayedDoc !== null
    await readAndDisplay(snapshot.conversationId, snapshot.activeArtifactId, versionId, preserveExisting, false)
  }

  function closePanel(): void {
    if (disposed) return
    const targetToResume = !displayedDoc && lastReadTarget
      ? lastReadTarget.kind === 'list'
        ? {
            kind: 'list' as const,
            conversationId: lastReadTarget.conversationId,
            options: lastReadTarget.options
              ? { ...lastReadTarget.options, skipPreview: false }
              : { skipPreview: false },
          }
        : {
            ...lastReadTarget,
            preserveExisting: false,
            skipPreview: false,
          }
      : null
    cancelInFlight()
    lastReadTarget = null
    pendingReopenTarget = targetToResume
    snapshot.panelOpen = false
    snapshot.statusText = null
    snapshot.errorMessage = null
    snapshot.failedVersionId = null
    snapshot.canContinueWaiting = false
    snapshot.retryDisabled = false
    snapshot.previewSrc = null
    snapshot.previewSrcDoc = null
    snapshot.displayedAttempt = null
    if (snapshot.stage === 'loading' || snapshot.stage === 'slow' || snapshot.stage === 'error') {
      snapshot.stage = displayedDoc ? 'ready' : 'idle'
      snapshot.phase = 'none'
    }
    emit()
  }

  function reopenPanel(): boolean {
    if (disposed) return false
    if (snapshot.panelOpen) {
      // Idempotent when already open: keep active frame, confirm dialog, and in-flight read/retry intact.
      if (displayedDoc && snapshot.stage === 'idle' && snapshot.phase === 'none') {
        startPreviewRender(displayedDoc, false)
      }
      return true
    }
    snapshot.panelOpen = true
    if (displayedDoc) {
      pendingReopenTarget = null
      startPreviewRender(displayedDoc, false)
      return true
    }
    if (pendingReopenTarget) {
      const target = pendingReopenTarget
      pendingReopenTarget = null
      if (target.kind === 'list') {
        void openConversation(target.conversationId, { ...target.options, skipPreview: false })
      } else {
        void readAndDisplay(target.conversationId, target.artifactId, target.versionId, false, false)
      }
      return true
    }
    if (snapshot.conversationId && snapshot.activeArtifactId) {
      void readAndDisplay(
        snapshot.conversationId,
        snapshot.activeArtifactId,
        snapshot.selectedVersionId ?? undefined,
        false,
        false,
      )
      return true
    }
    emit()
    return false
  }

  function syncDocument(doc: PreviewArtifactDoc, options?: { isLatest?: boolean; startPreview?: boolean }): void {
    if (disposed) return
    const shouldStartPreview = options?.startPreview ?? snapshot.panelOpen
    if (!shouldStartPreview) {
      cancelInFlight()
      lastReadTarget = null
      pendingReopenTarget = null
      snapshot.previewSrc = null
      snapshot.previewSrcDoc = null
      snapshot.displayedAttempt = null
      snapshot.statusText = null
      snapshot.canContinueWaiting = false
      snapshot.retryDisabled = false
      snapshot.stage = 'idle'
      snapshot.phase = 'none'
      snapshot.iframeGeneration += 1
      snapshot.errorBoundaryResetKey = `${doc.conversationId}:${doc.id}:${doc.versionId}:${attemptSeq}`
    }
    displayedDoc = doc
    if (options?.isLatest ?? true) {
      snapshot.latestVersionId = doc.versionId
    }
    snapshot.conversationId = doc.conversationId
    snapshot.activeArtifactId = doc.id
    snapshot.selectedVersionId = doc.versionId
    snapshot.displayedVersionId = doc.versionId
    snapshot.displayedContent = doc.content
    snapshot.displayedReadOnly = snapshot.latestVersionId !== null && doc.versionId !== snapshot.latestVersionId
    snapshot.failedVersionId = null
    snapshot.errorMessage = null
    syncSourceAvailability()
    if (shouldStartPreview) {
      startPreviewRender(doc, false)
      return
    }
    emit()
  }

  function requestRetry(): void {
    if (disposed) return
    if (snapshot.confirmReload.open) return
    if (snapshot.phase === 'list' || snapshot.phase === 'content') return
    if (!displayedDoc) return
    // Deduplicate clicks while a retry is already in flight and not yet allowed to be replaced.
    if (snapshot.stage === 'loading' && retryInFlight && snapshot.retryDisabled) {
      return
    }
    if (displayedDoc.type === 'html') {
      snapshot.confirmReload = {
        open: true,
        target: snapshot.currentAttempt ? { ...snapshot.currentAttempt } : null,
        message: HTML_RELOAD_CONFIRM_MESSAGE,
      }
      emit()
      return
    }
    startPreviewRender(displayedDoc, true)
  }

  function confirmHtmlReload(): void {
    if (disposed || !snapshot.confirmReload.open || !displayedDoc) return
    closeConfirm()
    startPreviewRender(displayedDoc, true)
  }

  function cancelHtmlReload(): void {
    if (!snapshot.confirmReload.open) return
    closeConfirm()
    emit()
  }

  function continueWaiting(): void {
    if (disposed || snapshot.stage !== 'slow') return
    retryInFlight = false
    snapshot.stage = 'loading'
    snapshot.statusText = PREVIEW_LOADING_LABEL
    snapshot.canContinueWaiting = false
    snapshot.retryDisabled = false
    if (snapshot.currentAttempt) {
      // Re-arm the slow notice so continuing to wait never drops future prompts or retries.
      startSlowTimer(snapshot.currentAttempt)
    }
    emit()
  }

  async function retryDataLoad(): Promise<void> {
    if (disposed) return
    if (snapshot.stage === 'loading' && snapshot.retryDisabled && (snapshot.phase === 'list' || snapshot.phase === 'content')) {
      return
    }
    const target = lastReadTarget
    if (target?.kind === 'list') {
      await openConversation(target.conversationId, target.options)
      return
    }
    if (target?.kind === 'content') {
      await readAndDisplay(
        target.conversationId,
        target.artifactId,
        target.versionId,
        target.preserveExisting,
        target.skipPreview,
      )
      return
    }
    if (snapshot.conversationId && !snapshot.activeArtifactId) {
      await openConversation(snapshot.conversationId)
      return
    }
    if (snapshot.conversationId && snapshot.activeArtifactId) {
      await readAndDisplay(
        snapshot.conversationId,
        snapshot.activeArtifactId,
        snapshot.failedVersionId ?? snapshot.selectedVersionId ?? undefined,
        displayedDoc !== null,
      )
    }
  }

  function openSource(): void {
    if (disposed || !snapshot.sourceAvailable) return
    snapshot.sourceMode = true
    snapshot.sourceVisible = true
    emit()
  }

  function editSourceDraft(nextContent: string, nextTitle?: string): void {
    if (disposed) return
    snapshot.draftContent = nextContent
    if (nextTitle !== undefined) {
      snapshot.draftTitle = nextTitle
    }
    snapshot.draftDirty = true
    emit()
  }

  function setChatDraft(text: string): void {
    snapshot.chatDraft = text
    emit()
  }

  function notifyIframeLoad(identity: PreviewTargetIdentity): void {
    if (!isCurrent(identity)) return
    if (snapshot.phase !== 'iframe') return
    clearSlowTimer()
    retryInFlight = false
    snapshot.stage = 'ready'
    snapshot.phase = 'none'
    snapshot.statusText = null
    snapshot.errorMessage = null
    snapshot.canContinueWaiting = false
    snapshot.retryDisabled = false
    emit()
  }

  function notifyRenderError(message: string): void {
    if (disposed) return
    clearSlowTimer()
    closeConfirm()
    retryInFlight = false
    releaseRegistrationOnce(activeRegistrationId)
    snapshot.stage = 'error'
    snapshot.phase = 'render'
    snapshot.statusText = null
    snapshot.canContinueWaiting = false
    snapshot.errorMessage = message.trim() || '该作品渲染失败'
    snapshot.retryDisabled = false
    syncSourceAvailability()
    emit()
  }

  function recoverRenderError(): void {
    if (disposed || !displayedDoc) return
    startPreviewRender(displayedDoc, true)
  }

  function dispose(): void {
    disposed = true
    cancelInFlight()
    lastReadTarget = null
    pendingReopenTarget = null
  }

  return {
    getSnapshot: cloneSnapshot,
    openConversation,
    selectArtifact,
    selectVersion,
    closePanel,
    reopenPanel,
    syncDocument,
    requestRetry,
    confirmHtmlReload,
    cancelHtmlReload,
    continueWaiting,
    retryDataLoad,
    openSource,
    editSourceDraft,
    setChatDraft,
    notifyIframeLoad,
    notifyRenderError,
    recoverRenderError,
    dispose,
  }
}
