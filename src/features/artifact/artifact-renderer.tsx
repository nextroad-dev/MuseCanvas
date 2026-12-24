/**
 * Unified ArtifactRenderer dispatching all 6 Artifact types:
 * `markdown`, `code`, `html`, `svg`, `chart`, and `composition`.
 * Retains invalid-spec repair callback ("让 AI 修复") and read-only source badges.
 * HTML previews run in a dedicated origin (`musecanvas-artifact://`) with `sandbox="allow-scripts"`
 * and no same-origin access; SVG previews (including SVG inside composition) stay fully static
 * inside `sandbox=""`.
 */
import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from 'react'
import { ArrowClockwiseIcon, CodeIcon, PencilSimpleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { api } from '@/lib/backend'
import { useStore } from '@/state/store'
import { isTauriDesktop } from '@/lib/desktop'
import type {
  ArtifactDocument,
  ArtifactEditTargetRef,
  CustomArtifactTypeDefinition,
  IsolatedNodeSelection,
  SourceBindingView,
  VisualNodeOperation,
} from '@/lib/contract'
import { MarkdownView } from '@/features/chat/markdown'
import { CodeSnippet, CompositionRenderer } from './composition-renderer'
import { ChatScope } from './component-chat'
import {
  buildScopedThemeStyle,
  createPreviewPaneState,
  DEVICE_VIEWPORT_PRESETS,
  HTML_PREVIEW_SANDBOX,
  injectPreviewStyle,
  rotateViewport,
  useHtmlPreview,
  type PreviewPaneState,
  type PreviewPaneTheme,
} from './html-preview'
import {
  PREVIEW_SLOW_THRESHOLD_MS,
  type PreviewPhase,
  type PreviewStage,
  type PreviewTargetIdentity,
} from './preview-recovery'
import { parseChartSpec, parseCompositionSpec } from './spec'
import { SvgPreview } from './svg-preview'
import { sha256Hex } from './target-locator'
import { ImageArtifactView } from './image'
import { SheetArtifactView } from './sheet'
import { SlidesArtifactView } from './slides'
import { WebAppArtifactView } from './webapp/webapp-view'

const LazyEChartsRenderer = lazy(() =>
  import('./echarts-renderer').then((m) => ({ default: m.EChartsRenderer })),
)

export interface ManagedPreviewState {
  stage: PreviewStage
  phase: PreviewPhase
  statusText: string | null
  errorMessage: string | null
  previewSrc: string | null
  previewSrcDoc: string | null
  /** Raw HTML content of the displayed version, used for independent pane theme injection. */
  displayedContent: string | null
  canContinueWaiting: boolean
  retryDisabled: boolean
  currentAttempt: PreviewTargetIdentity | null
  displayedAttempt: PreviewTargetIdentity | null
  onContinueWaiting: () => void
  onIframeLoad: (identity: PreviewTargetIdentity) => void
  onSanitizeError?: (reason: string) => void
}

/** Verifies one-time overlay message nonce before accepting isolated HTML/SVG edits. */
export function verifyOverlayMessageNonce(nonce: string, expectedNonce: string): boolean {
  if (!nonce || !expectedNonce || nonce.length !== expectedNonce.length) return false
  let diff = 0
  for (let i = 0; i < nonce.length; i += 1) {
    diff |= nonce.charCodeAt(i) ^ expectedNonce.charCodeAt(i)
  }
  return diff === 0
}

export interface ArtifactRendererProps {
  live?: boolean
  previewActive?: boolean
  artifact: ArtifactDocument
  customArtifactType?: CustomArtifactTypeDefinition | null
  onSelectTarget?: (targetRef: ArtifactEditTargetRef) => void
  selectedIsolatedNode?: IsolatedNodeSelection | null
  overlayNonce?: string | null
  onSelectIsolatedNode?: (selection: IsolatedNodeSelection) => void
  sources?: SourceBindingView[]
  onOpenSource?: (localLabel: string) => void
  previewAttemptKey?: string | number
  slowThresholdMs?: number
  onRetryPreview?: () => void
  onViewSource?: () => void
  onPreviewSettled?: (attemptKey: string | number) => void
  managedPreview?: ManagedPreviewState
  selectedNodeIds?: string[]
  lockedNodeIds?: string[]
  onSelectionChange?: (nodeIds: string[]) => void
  onNodeOp?: (op: VisualNodeOperation) => void
  onDocumentUpdated?: (doc: ArtifactDocument) => void
  /** Trusted outer-layer isolated node list (from backend inspect); enables real overlay sender. */
  isolatedNodes?: IsolatedNodeSelection[]
  /** Selects the newly created artifact (import/commit/candidate) and refreshes the list. */
  onSelectArtifact?: (doc: ArtifactDocument) => void
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** Structural guard mirroring backend `IsolatedNodeSelection`. */
export function isIsolatedNodeSelection(value: unknown): value is IsolatedNodeSelection {
  if (!isRecord(value)) return false
  if (typeof value.tag !== 'string' || value.tag.trim().length === 0) return false
  if (typeof value.nodeFingerprint !== 'string' || value.nodeFingerprint.trim().length === 0) return false
  if (typeof value.dynamicReadonly !== 'boolean') return false
  if (typeof value.textPreview !== 'string') return false
  if (value.idAttr !== undefined && value.idAttr !== null && typeof value.idAttr !== 'string') return false
  const range = value.sourceRange
  if (!isRecord(range)) return false
  if (typeof range.start !== 'number' || typeof range.end !== 'number') return false
  if (!Number.isInteger(range.start) || !Number.isInteger(range.end)) return false
  if (range.start < 0 || range.end < range.start) return false
  return true
}

/**
 * Validates an outer-layer `muse:isolated-selection` message against the expected
 * single-use nonce and (when available) the canonical backend-inspected node list.
 */
export function parseIsolatedSelectionMessage(
  data: unknown,
  expectedNonce: string | null | undefined,
  canonicalNodes?: readonly IsolatedNodeSelection[],
): IsolatedNodeSelection | null {
  if (!expectedNonce || !isRecord(data)) return null
  if (data.type !== 'muse:isolated-selection') return null
  if (typeof data.nonce !== 'string' || !verifyOverlayMessageNonce(data.nonce, expectedNonce)) return null
  if (!isIsolatedNodeSelection(data.selection)) return null
  if (canonicalNodes) {
    const incoming = data.selection
    const canonical = canonicalNodes.find(
      (node) =>
        node.nodeFingerprint === incoming.nodeFingerprint &&
        node.tag === incoming.tag &&
        node.sourceRange.start === incoming.sourceRange.start &&
        node.sourceRange.end === incoming.sourceRange.end,
    )
    return canonical ?? null
  }
  return data.selection
}

/** Sends a real `muse:isolated-selection` message from the trusted outer overlay layer. */
export function postIsolatedSelectionMessage(
  selection: IsolatedNodeSelection,
  nonce: string,
  target?: { postMessage: (message: unknown, targetOrigin: string) => void } | null,
  targetOrigin?: string,
): void {
  if (!nonce || !isIsolatedNodeSelection(selection)) return
  const win = target ?? (typeof window !== 'undefined' ? window : null)
  if (!win) return
  const origin =
    targetOrigin ?? (typeof window !== 'undefined' && window.location ? window.location.origin : '*')
  win.postMessage({ type: 'muse:isolated-selection', nonce, selection }, origin)
}

function IsolatedSelectionOverlay({
  nodes,
  nonce,
  selected,
}: {
  nodes?: readonly IsolatedNodeSelection[]
  nonce?: string | null
  selected?: IsolatedNodeSelection | null
}) {
  if (!nonce || !nodes || nodes.length === 0) return null
  return (
    <div
      role="group"
      aria-label="隔离节点选择覆盖层"
      data-isolated-overlay="true"
      className="flex shrink-0 flex-col gap-1 border-b border-border bg-tonal/50 px-3 py-1.5 text-2xs"
    >
      <span className="text-muted-foreground">隔离节点覆盖层（点击节点通过一次性 nonce 消息选择）：</span>
      <div className="flex flex-wrap items-center gap-1">
        {nodes.map((node) => {
          const active = selected?.nodeFingerprint === node.nodeFingerprint
          return (
            <button
              key={node.nodeFingerprint}
              type="button"
              disabled={node.dynamicReadonly}
              aria-pressed={active}
              title={node.textPreview}
              onClick={() => postIsolatedSelectionMessage(node, nonce)}
              className={cn(
                'inline-flex items-center gap-1 rounded-pill border px-2 py-0.5 font-mono text-2xs motion-press',
                active
                  ? 'border-accent bg-accent-soft text-accent-strong'
                  : 'border-border bg-surface text-foreground hover:bg-tonal-hover',
                node.dynamicReadonly && 'cursor-not-allowed opacity-50',
              )}
            >
              &lt;{node.tag}&gt;{node.idAttr ? `#${node.idAttr}` : ''}
              {node.dynamicReadonly ? ' (只读)' : ''}
            </button>
          )
        })}
      </div>
    </div>
  )
}

function PreviewStatusBanner({
  slow,
  showRetry = slow,
  onContinueWaiting,
  onRetryPreview,
  onViewSource,
}: {
  slow: boolean
  showRetry?: boolean
  onContinueWaiting: () => void
  onRetryPreview?: () => void
  onViewSource?: () => void
}) {
  return (
    <div
      role="status"
      className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-tonal/80 px-4 py-2 text-xs text-foreground"
    >
      <span className="inline-flex items-center gap-2">
        <span className="size-(--status-dot) rounded-pill bg-accent motion-safe:animate-pulse" aria-hidden="true" />
        {slow ? '仍在等待' : '正在加载'}
      </span>
      {(slow || showRetry) && (
        <div className="flex flex-wrap items-center gap-1.5">
          {slow && (
            <button
              type="button"
              onClick={onContinueWaiting}
              className={buttonClass('ghost', 'sm', 'h-6 px-2 text-xs')}
            >
              继续等待
            </button>
          )}
          {showRetry && onRetryPreview && (
            <button
              type="button"
              onClick={onRetryPreview}
              className={buttonClass('tonal', 'sm', 'h-6 px-2 text-xs')}
            >
              <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
              重新预览
            </button>
          )}
          {onViewSource && (
            <button
              type="button"
              onClick={onViewSource}
              className={buttonClass('tonal', 'sm', 'h-6 px-2 text-xs')}
            >
              <CodeIcon className={iconSize.xs} aria-hidden="true" />
              查看源码
            </button>
          )}
        </div>
      )}
    </div>
  )
}

function InvalidSpecFallback({
  label,
  error,
  content,
  onRepair,
}: {
  label: string
  error: string
  content: string
  onRepair?: () => void
}) {
  return (
    <div className="flex h-full flex-col gap-3 p-5">
      <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-control bg-warning-soft px-3.5 py-2.5 text-xs text-warning">
        <span className="min-w-0 flex-1 break-words">
          {label}校验失败：{error}
        </span>
        {onRepair && (
          <button
            type="button"
            onClick={onRepair}
            className="inline-flex h-6 shrink-0 items-center gap-1 rounded-sm bg-surface px-2 text-xs text-foreground motion-press hover:bg-tonal-hover"
          >
            <PencilSimpleIcon className={iconSize.xs} aria-hidden="true" />
            让 AI 修复
          </button>
        )}
      </div>
      <pre className="m-0 min-h-0 flex-1 overflow-auto rounded-control border border-border bg-surface p-3 font-mono text-xs whitespace-pre-wrap text-foreground">
        {content}
      </pre>
    </div>
  )
}

function PreviewNetworkControl({ blocked, allowed, onChange }: { blocked: boolean; allowed: boolean; onChange: () => void }) {
  return <div className="flex items-center justify-between gap-3 border-b border-border px-3 py-2 text-xs text-muted-foreground">
    <span>{allowed ? '此预览可加载外部资源并向外部网站发送数据。' : '默认显示安全静态预览；允许联网后将运行页面脚本。'}</span>
    <button type="button" disabled={blocked} className={buttonClass('ghost', 'sm')} onClick={onChange}>{allowed ? '撤回联网授权' : '允许此预览联网'}</button>
  </div>
}

/**
 * Controller-managed HTML preview driven by `preview-recovery.ts`.
 * Captures each mounted frame's `PreviewTargetIdentity` so a late `load` event from an
 * older version can never settle a newer pending read or retry attempt.
 */
function ManagedHtmlArtifactPreview({
  title,
  attemptKey,
  managedPreview,
  onRetryPreview,
  onViewSource,
}: {
  title: string
  attemptKey: string | number
  managedPreview: ManagedPreviewState
  onRetryPreview?: () => void
  onViewSource?: () => void
}) {
  const [pane, setPane] = useState<PreviewPaneState>(() =>
    createPreviewPaneState('main-pane', 'desktop', 'system'),
  )
  const isContentPhase = managedPreview.phase === 'list' || managedPreview.phase === 'content'
  // Read retained preview URL and identity from the controller snapshot so source-mode
  // round-trips never lose the already-displayed version or pass the pending version's identity.
  const effectiveSrc = managedPreview.previewSrc
  const effectiveSrcDoc = managedPreview.previewSrcDoc
  const effectiveIdentity = managedPreview.displayedAttempt
  const desktop = isTauriDesktop()
  const rawHtml = managedPreview.displayedContent ?? effectiveSrcDoc
  const blocked = useStore((state) => state.strictOffline || state.webappPreviewOfflineBlocked)
  const [networkConsent, setNetworkConsent] = useState<string | null>(null)
  const allowNetwork = networkConsent === rawHtml && !blocked
  const consentPreview = useHtmlPreview(rawHtml ? injectPreviewStyle(rawHtml, buildScopedThemeStyle(pane.theme, pane.paneId)) : '', allowNetwork)
  useEffect(() => { if (blocked) setNetworkConsent(null) }, [blocked])
  const effectiveIframeSrc = rawHtml ? consentPreview.src : effectiveSrc
  const effectiveIframeSrcDoc = rawHtml ? consentPreview.srcDoc : effectiveSrcDoc
  const themeError = consentPreview.error
  const waitingForThemedFrame = desktop && Boolean(rawHtml) && !consentPreview.ready

  const hasError = !isContentPhase && managedPreview.stage === 'error' && managedPreview.errorMessage
  const showStatus = !isContentPhase && (managedPreview.stage === 'loading' || managedPreview.stage === 'slow')
  const isSlow = managedPreview.stage === 'slow'
  const showRetry = isSlow || !managedPreview.retryDisabled
  const isConstrained = pane.width !== 1280 || pane.height !== 800

  return (
    <div
      className="flex h-full flex-col bg-surface"
      data-preview-pane={pane.paneId}
      data-preview-theme={pane.theme}
    >
      <div
        role="toolbar"
        aria-label="HTML 预览视口与独立主题控制"
        className="flex flex-wrap items-center justify-between gap-1.5 border-b border-border bg-tonal/40 px-2.5 py-1 text-2xs"
      >
        <div className="flex flex-wrap items-center gap-1">
          <button
            type="button"
            onClick={() => setPane((p) => createPreviewPaneState(p.paneId, 'desktop', p.theme))}
            className={buttonClass(!isConstrained ? 'primary' : 'ghost', 'sm')}
          >
            桌面
          </button>
          <button
            type="button"
            onClick={() => setPane((p) => createPreviewPaneState(p.paneId, 'mobile', p.theme))}
            className={buttonClass(isConstrained ? 'primary' : 'ghost', 'sm')}
          >
            手机 390×844
          </button>
          <button
            type="button"
            onClick={() => setPane((p) => ({ ...p, ...rotateViewport(p) }))}
            className={buttonClass('ghost', 'sm')}
          >
            旋转 ({pane.width}×{pane.height})
          </button>
        </div>
        <div className="flex items-center gap-1">
          {(['system', 'light', 'dark'] as const).map((t) => (
            <button
              key={t}
              type="button"
              onClick={() => setPane((p) => ({ ...p, theme: t }))}
              className={buttonClass(pane.theme === t ? 'primary' : 'ghost', 'sm')}
            >
              {t === 'system' ? '默认主题' : t === 'light' ? '独立浅色' : '独立深色'}
            </button>
          ))}
        </div>
      </div>
      <PreviewNetworkControl blocked={blocked} allowed={allowNetwork} onChange={() => setNetworkConsent(allowNetwork ? null : rawHtml)} />
      {showStatus && (
        <PreviewStatusBanner
          slow={isSlow}
          showRetry={showRetry}
          onContinueWaiting={managedPreview.onContinueWaiting}
          onRetryPreview={onRetryPreview}
          onViewSource={onViewSource}
        />
      )}
      {blocked ? <div role="status" className="p-4 text-sm text-muted-foreground">严格离线已停用 HTML 预览，仍可查看源码和导出。</div> : hasError ? (
        <div role="alert" className="flex flex-wrap items-center justify-between gap-3 p-5 text-xs text-warning">
          <span className="rounded-control bg-warning-soft px-3 py-2">HTML 预览不可用：{managedPreview.errorMessage}</span>
          <div className="flex shrink-0 items-center gap-2">
            {onRetryPreview && (
              <button
                type="button"
                onClick={onRetryPreview}
                className={buttonClass('tonal', 'sm')}
              >
                <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                重新预览
              </button>
            )}
            {onViewSource && (
              <button
                type="button"
                onClick={onViewSource}
                className={buttonClass('tonal', 'sm')}
              >
                <CodeIcon className={iconSize.xs} aria-hidden="true" />
                查看源码
              </button>
            )}
          </div>
        </div>
      ) : themeError ? (
        <div role="alert" className="px-4 py-3 text-xs text-danger">
          独立主题预览加载失败：{themeError}
        </div>
      ) : waitingForThemedFrame ? (
        <div className="min-h-0 flex-1" aria-busy="true" />
      ) : effectiveIframeSrc || effectiveIframeSrcDoc ? (
        <div className="flex min-h-0 flex-1 items-start justify-center overflow-auto bg-canvas/40 p-2">
          <iframe
            key={String(attemptKey) + pane.paneId + pane.theme + allowNetwork}
            title={title}
            sandbox={HTML_PREVIEW_SANDBOX}
            referrerPolicy="no-referrer"
            src={effectiveIframeSrc ?? undefined}
            srcDoc={effectiveIframeSrc ? undefined : (effectiveIframeSrcDoc ?? undefined)}
            style={
              isConstrained
                ? { width: `${pane.width}px`, height: `${pane.height}px` }
                : undefined
            }
            onLoad={() => {
              if (effectiveIdentity) {
                managedPreview.onIframeLoad(effectiveIdentity)
              }
            }}
            className={
              isConstrained
                ? 'shrink-0 rounded-control border border-border bg-surface shadow-soft'
                : 'h-full min-h-0 w-full flex-1 border-0 bg-surface'
            }
          />
        </div>
      ) : (
        <div className="min-h-0 flex-1" aria-busy="true" />
      )}
    </div>
  )
}

/** Standalone HTML preview for callers without a panel recovery controller (e.g. compare/proposal modals). */
function HtmlArtifactPreview({
  title,
  html: rawHtml,
  attemptKey,
  paneId = 'primary',
  slowThresholdMs = PREVIEW_SLOW_THRESHOLD_MS,
  onRetryPreview,
  onViewSource,
  onPreviewSettled,
}: {
  title: string
  html: string
  attemptKey: string | number
  paneId?: string
  slowThresholdMs?: number
  onRetryPreview?: () => void
  onViewSource?: () => void
  onPreviewSettled?: (attemptKey: string | number) => void
}) {
  const [pane, setPane] = useState<PreviewPaneState>(() =>
    createPreviewPaneState(paneId, 'desktop', 'system'),
  )
  const html = useMemo(() => {
    const css = buildScopedThemeStyle(pane.theme, pane.paneId)
    return css ? injectPreviewStyle(rawHtml, css) : rawHtml
  }, [rawHtml, pane.theme, pane.paneId])
  const blocked = useStore((state) => state.strictOffline || state.webappPreviewOfflineBlocked)
  const [networkConsent, setNetworkConsent] = useState<string | null>(null)
  const allowNetwork = networkConsent === rawHtml && !blocked
  useEffect(() => { if (blocked) setNetworkConsent(null) }, [blocked])
  const preview = useHtmlPreview(html, allowNetwork)
  const [iframeLoaded, setIframeLoaded] = useState(false)
  const [slow, setSlow] = useState(false)
  const [waitingDismissed, setWaitingDismissed] = useState(false)
  const [overflowNotice, setOverflowNotice] = useState<string | null>(null)
  const presetEntries = Object.entries(DEVICE_VIEWPORT_PRESETS) as Array<[
    keyof typeof DEVICE_VIEWPORT_PRESETS,
    (typeof DEVICE_VIEWPORT_PRESETS)[keyof typeof DEVICE_VIEWPORT_PRESETS],
  ]>
  const handleRotate = () => setPane((p) => ({ ...p, ...rotateViewport(p) }))
  const handleThemeChange = (theme: PreviewPaneTheme) => setPane((p) => ({ ...p, theme }))
  const handleMeasureOverflow = async () => {
    try {
      const result = await api.artifactPreviewMeasure(rawHtml, pane.width, pane.height)
      setOverflowNotice(
        result.overflowRects.length > 0
          ? `检测到 ${result.overflowRects.length} 处横向溢出（整页高 ${result.fullHeight}px）`
          : `布局正常（整页高 ${result.fullHeight}px，无横向溢出）`,
      )
    } catch {
      setOverflowNotice('当前预览不支持布局测量')
    }
  }

  useEffect(() => {
    if (preview.error || iframeLoaded) return
    const timer = window.setTimeout(() => {
      setSlow(true)
    }, slowThresholdMs)
    return () => window.clearTimeout(timer)
  }, [preview.error, iframeLoaded, slowThresholdMs])

  useEffect(() => {
    if (preview.error) {
      onPreviewSettled?.(attemptKey)
    }
  }, [preview.error, attemptKey, onPreviewSettled])

  const showStatus = !preview.error && !iframeLoaded

  return (
    <div className="flex h-full flex-col bg-surface" data-pane-id={pane.paneId} data-pane-theme={pane.theme}>
      <div
        role="toolbar"
        aria-label="预览视口与主题"
        className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border/70 bg-tonal/40 px-3 py-1 text-xs"
      >
        <div className="flex items-center gap-1">
          {presetEntries.map(([key, spec]) => (
            <button
              key={key}
              type="button"
              onClick={() => setPane((p) => ({ ...p, width: spec.width, height: spec.height }))}
              className={buttonClass(pane.width === spec.width && pane.height === spec.height ? 'primary' : 'ghost', 'sm')}
            >
              {spec.label}
            </button>
          ))}
          <button type="button" onClick={handleRotate} className={buttonClass('ghost', 'sm')}>
            旋转 ({pane.width}×{pane.height})
          </button>
          <button type="button" onClick={() => void handleMeasureOverflow()} className={buttonClass('ghost', 'sm')}>
            溢出检查
          </button>
        </div>
        <div className="flex items-center gap-1">
          {(['system', 'light', 'dark'] as const).map((t) => (
            <button
              key={t}
              type="button"
              onClick={() => handleThemeChange(t)}
              className={buttonClass(pane.theme === t ? 'tonal' : 'ghost', 'sm')}
            >
              {t === 'system' ? '跟随' : t === 'light' ? '浅色' : '深色'}
            </button>
          ))}
        </div>
      </div>
      <PreviewNetworkControl blocked={blocked} allowed={allowNetwork} onChange={() => setNetworkConsent(allowNetwork ? null : rawHtml)} />
      {overflowNotice && (
        <div role="status" className="border-b border-border/60 bg-tonal/60 px-3 py-1 text-xs text-muted-foreground">
          {overflowNotice}
        </div>
      )}
      {showStatus && (
        <PreviewStatusBanner
          slow={slow && !waitingDismissed}
          onContinueWaiting={() => setWaitingDismissed(true)}
          onRetryPreview={onRetryPreview}
          onViewSource={onViewSource}
        />
      )}
      {blocked ? <div role="status" className="p-4 text-sm text-muted-foreground">严格离线已停用 HTML 预览，仍可查看源码和导出。</div> : preview.error ? (
        <div role="alert" className="flex flex-wrap items-center justify-between gap-3 p-5 text-xs text-warning">
          <span className="rounded-control bg-warning-soft px-3 py-2">HTML 预览不可用：{preview.error}</span>
          <div className="flex shrink-0 items-center gap-2">
            {onRetryPreview && (
              <button
                type="button"
                onClick={onRetryPreview}
                className={buttonClass('tonal', 'sm')}
              >
                <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                重新预览
              </button>
            )}
            {onViewSource && (
              <button
                type="button"
                onClick={onViewSource}
                className={buttonClass('tonal', 'sm')}
              >
                <CodeIcon className={iconSize.xs} aria-hidden="true" />
                查看源码
              </button>
            )}
          </div>
        </div>
      ) : preview.ready && (preview.src || preview.srcDoc) ? (
        <iframe
          key={String(attemptKey) + allowNetwork}
          title={title}
          sandbox={HTML_PREVIEW_SANDBOX}
          referrerPolicy="no-referrer"
          src={preview.src ?? undefined}
          srcDoc={preview.src ? undefined : (preview.srcDoc ?? undefined)}
          onLoad={() => {
            setIframeLoaded(true)
            setSlow(false)
            onPreviewSettled?.(attemptKey)
          }}
          className="min-h-0 w-full flex-1 border-0 bg-surface"
        />
      ) : (
        <div className="min-h-0 flex-1" aria-busy="true" />
      )}
    </div>
  )
}

function SvgArtifactPreview({
  title,
  content,
  attemptKey,
  slowThresholdMs = PREVIEW_SLOW_THRESHOLD_MS,
  onRetryPreview,
  onViewSource,
  onPreviewSettled,
  managedPreview,
}: {
  title: string
  content: string
  attemptKey: string | number
  slowThresholdMs?: number
  onRetryPreview?: () => void
  onViewSource?: () => void
  onPreviewSettled?: (attemptKey: string | number) => void
  managedPreview?: ManagedPreviewState
  selectedNodeIds?: string[]
  lockedNodeIds?: string[]
  onSelectionChange?: (nodeIds: string[]) => void
  onNodeOp?: (op: VisualNodeOperation) => void
  onDocumentUpdated?: (doc: ArtifactDocument) => void
}) {
  const [iframeLoaded, setIframeLoaded] = useState(false)
  const [sanitizeFailed, setSanitizeFailed] = useState(false)
  const [slow, setSlow] = useState(false)
  const [waitingDismissed, setWaitingDismissed] = useState(false)

  const isContentPhase = managedPreview ? (managedPreview.phase === 'list' || managedPreview.phase === 'content') : false

  useEffect(() => {
    if (managedPreview) return
    if (iframeLoaded || sanitizeFailed) return
    const timer = window.setTimeout(() => {
      setSlow(true)
    }, slowThresholdMs)
    return () => window.clearTimeout(timer)
  }, [managedPreview, iframeLoaded, sanitizeFailed, slowThresholdMs])

  const handleLoad = useCallback(() => {
    if (managedPreview) {
      const id = managedPreview.displayedAttempt
      if (id) managedPreview.onIframeLoad(id)
      return
    }
    setIframeLoaded(true)
    setSlow(false)
    onPreviewSettled?.(attemptKey)
  }, [managedPreview, attemptKey, onPreviewSettled])

  const handleSanitizeError = useCallback((reason: string) => {
    if (managedPreview) {
      if (managedPreview.phase !== 'sanitize') {
        managedPreview.onSanitizeError?.(reason)
      }
      return
    }
    setSanitizeFailed(true)
    setSlow(false)
    onPreviewSettled?.(attemptKey)
  }, [managedPreview, attemptKey, onPreviewSettled])

  const showStatus = managedPreview
    ? !isContentPhase && (managedPreview.stage === 'loading' || managedPreview.stage === 'slow') && managedPreview.phase !== 'sanitize'
    : !iframeLoaded && !sanitizeFailed && Boolean(onRetryPreview || onViewSource)

  const isSlow = managedPreview ? managedPreview.stage === 'slow' : slow && !waitingDismissed
  const showRetry = managedPreview ? (isSlow || !managedPreview.retryDisabled) : isSlow

  return (
    <div className="flex h-full min-h-0 flex-col bg-surface">
      {showStatus && (
        <PreviewStatusBanner
          slow={isSlow}
          showRetry={showRetry}
          onContinueWaiting={() => {
            if (managedPreview) managedPreview.onContinueWaiting()
            else setWaitingDismissed(true)
          }}
          onRetryPreview={onRetryPreview}
          onViewSource={onViewSource}
        />
      )}
      <div className="min-h-0 flex-1">
        <SvgPreview
          title={title}
          content={content}
          previewKey={attemptKey}
          onRetry={onRetryPreview}
          onViewSource={onViewSource}
          onLoad={handleLoad}
          onSanitizeError={handleSanitizeError}
        />
      </div>
    </div>
  )
}

function SourcesFooter({
  sources,
  onOpenSource,
}: {
  sources: SourceBindingView[]
  onOpenSource?: (localLabel: string) => void
}) {
  if (sources.length === 0) return null
  return (
    <footer
      aria-label="作品引用来源"
      className="flex shrink-0 flex-wrap items-center gap-1.5 border-t border-border bg-tonal/60 px-4 py-2 text-xs"
    >
      <span className="text-muted-foreground">来源：</span>
      {sources.map((src) => (
        <button
          key={src.bindingId}
          type="button"
          onClick={() => onOpenSource?.(src.localLabel)}
          className="inline-flex items-center gap-1 rounded-pill border border-border bg-surface px-2 py-0.5 font-mono text-xs text-foreground motion-press hover:bg-tonal-hover"
          title={src.snapshot.title}
        >
          <span>[{src.localLabel}]</span>
          <span className="max-w-36 truncate font-sans text-muted-foreground">{src.snapshot.title}</span>
          {src.verificationStatus === 'assetMissing' && (
            <span className="font-sans text-warning">（附件缺失）</span>
          )}
          {src.verificationStatus === 'unverified' && (
            <span className="font-sans text-warning">（待核实）</span>
          )}
        </button>
      ))}
    </footer>
  )
}

export function ArtifactRenderer({
  live,
  previewActive,
  artifact,
  customArtifactType,
  onSelectTarget,
  selectedIsolatedNode,
  overlayNonce,
  onSelectIsolatedNode,
  sources,
  onOpenSource,
  previewAttemptKey,
  slowThresholdMs,
  onRetryPreview,
  onViewSource,
  onPreviewSettled,
  managedPreview,
  selectedNodeIds,
  lockedNodeIds,
  onSelectionChange,
  onNodeOp,
  onDocumentUpdated,
  isolatedNodes,
  onSelectArtifact,
}: ArtifactRendererProps) {
  const effectiveAttemptKey = previewAttemptKey ?? `${artifact.id}:${artifact.versionId}`
  const isolatedFingerprint = selectedIsolatedNode?.nodeFingerprint ?? undefined
  const [overlayNonceValid, setOverlayNonceValid] = useState(false)
  useEffect(() => {
    setOverlayNonceValid(false)
    if (!overlayNonce) return
    const handleMessage = (event: MessageEvent) => {
      // The real sender is the trusted outer overlay in this same window. Untrusted
      // preview iframes have an opaque sandboxed origin and must not spoof selections.
      if (event.origin !== window.location.origin) return
      if (event.source !== window) return
      const selection = parseIsolatedSelectionMessage(event.data, overlayNonce, isolatedNodes)
      if (!selection) return
      setOverlayNonceValid(true)
      onSelectIsolatedNode?.(selection)
    }
    window.addEventListener('message', handleMessage)
    return () => window.removeEventListener('message', handleMessage)
  }, [overlayNonce, onSelectIsolatedNode, isolatedNodes])
  const chartParsed = useMemo(
    () => (artifact.type === 'chart' ? parseChartSpec(artifact.content) : null),
    [artifact.type, artifact.content],
  )
  const compParsed = useMemo(
    () => (artifact.type === 'composition' ? parseCompositionSpec(artifact.content) : null),
    [artifact.type, artifact.content],
  )

  const emitRepairRequest = async (error: string) => {
    if (!onSelectTarget) return
    const originalHash = await sha256Hex(artifact.content)
    const brief = error.replace(/\s+/g, ' ').slice(0, 120)
    onSelectTarget({
      conversationId: artifact.conversationId,
      artifactId: artifact.id,
      versionId: artifact.versionId,
      artifactTitle: artifact.title,
      artifactType: artifact.type,
      target: {
        kind: 'wholeDocument',
        headingPath: [],
        previewText: `校验失败，请修复：${brief}`,
      },
      originalHash,
      originalFragment: artifact.content,
    })
  }

  const withIsolatedOverlay = (body: React.ReactNode) => (
    <div className="flex h-full min-h-0 flex-col">
      {onSelectIsolatedNode && (
        <IsolatedSelectionOverlay
          nodes={isolatedNodes}
          nonce={overlayNonce}
          selected={selectedIsolatedNode}
        />
      )}
      <div className="min-h-0 flex-1 overflow-hidden">{body}</div>
    </div>
  )

  const withSourcesFooter = (body: React.ReactNode) => (
    <div
      className="flex h-full min-h-0 flex-col bg-surface"
      data-isolated-fingerprint={isolatedFingerprint}
      data-overlay-nonce-valid={overlayNonceValid ? 'true' : 'false'}
    >
      <div className="min-h-0 flex-1 overflow-hidden">{body}</div>
      {sources && sources.length > 0 && (
        <SourcesFooter sources={sources} onOpenSource={onOpenSource} />
      )}
    </div>
  )

  switch (artifact.type) {
    case 'webapp':
      return withSourcesFooter(<WebAppArtifactView artifact={artifact} previewActive={previewActive} onViewFiles={onViewSource} />)
    case 'markdown':
      return withSourcesFooter(
        <div className="h-full overflow-auto bg-surface">
          <MarkdownView text={artifact.content} className="mx-auto max-w-reading px-6 py-6" />
        </div>,
      )
    case 'code':
      return withSourcesFooter(
        <CodeSnippet
          code={artifact.content}
          language={artifact.language}
          title={artifact.title}
          fullHeight
        />,
      )
    case 'html': {
      if (managedPreview) {
        return withSourcesFooter(
          withIsolatedOverlay(
            <ManagedHtmlArtifactPreview
              key={effectiveAttemptKey}
              title={artifact.title}
              attemptKey={effectiveAttemptKey}
              managedPreview={managedPreview}
              onRetryPreview={onRetryPreview}
              onViewSource={onViewSource}
            />,
          ),
        )
      }
      return withSourcesFooter(
        withIsolatedOverlay(
          <HtmlArtifactPreview
            key={effectiveAttemptKey}
            title={artifact.title}
            html={artifact.content}
            attemptKey={effectiveAttemptKey}
            slowThresholdMs={slowThresholdMs}
            onRetryPreview={onRetryPreview}
            onViewSource={onViewSource}
            onPreviewSettled={onPreviewSettled}
          />,
        ),
      )
    }
    case 'svg':
      return withSourcesFooter(
        withIsolatedOverlay(
          <SvgArtifactPreview
            key={effectiveAttemptKey}
            title={artifact.title}
            content={artifact.content}
            attemptKey={effectiveAttemptKey}
            slowThresholdMs={slowThresholdMs}
            onRetryPreview={onRetryPreview}
            onViewSource={onViewSource}
            onPreviewSettled={onPreviewSettled}
            managedPreview={managedPreview}
          />,
        ),
      )
    case 'chart': {
      if (!chartParsed || !chartParsed.ok) {
        return withSourcesFooter(
          <InvalidSpecFallback
            label="图表配置"
            error={chartParsed && !chartParsed.ok ? chartParsed.error : '未知错误'}
            content={artifact.content}
            onRepair={onSelectTarget ? () => void emitRepairRequest(chartParsed && !chartParsed.ok ? chartParsed.error : '未知错误') : undefined}
          />,
        )
      }
      return withSourcesFooter(
        <div className="h-full overflow-auto bg-surface p-6">
          <div className="mx-auto flex max-w-content flex-col gap-3">
            <Suspense fallback={<div className="h-80 rounded-control bg-tonal/60" aria-busy="true" />}>
              <LazyEChartsRenderer
                spec={chartParsed.value}
                height={360}
                conversationId={artifact.conversationId}
                artifactId={artifact.id}
                refreshKey={artifact.versionId}
                onReload={() => onDocumentUpdated?.(artifact)}
              />
            </Suspense>
          </div>
        </div>,
      )
    }
    case 'composition': {
      if (!compParsed || !compParsed.ok) {
        return withSourcesFooter(
          <InvalidSpecFallback
            label="组合页面配置"
            error={compParsed && !compParsed.ok ? compParsed.error : '未知错误'}
            content={artifact.content}
            onRepair={onSelectTarget ? () => void emitRepairRequest(compParsed && !compParsed.ok ? compParsed.error : '未知错误') : undefined}
          />,
        )
      }
      return withSourcesFooter(
        <div className="h-full overflow-auto bg-surface">
          <ChatScope.Provider key={artifact.id+artifact.versionId} value={compParsed.value.schemaVersion===2 ? {doc:artifact,root:compParsed.value.root,live:!!live}:null}>
            <CompositionRenderer
              spec={compParsed.value}
              selectedNodeIds={selectedNodeIds}
              lockedNodeIds={lockedNodeIds}
              onSelectionChange={onSelectionChange}
              onNodeOp={onNodeOp}
            />
          </ChatScope.Provider>
        </div>,
      )
    }
    case 'image':
      return withSourcesFooter(
        <ImageArtifactView
          artifact={artifact}
          onUpdated={onDocumentUpdated}
          onSelectArtifact={onSelectArtifact}
        />,
      )
    case 'sheet':
      return withSourcesFooter(
        <SheetArtifactView
          artifact={artifact}
          onUpdated={onDocumentUpdated}
          onSelectArtifact={onSelectArtifact}
        />,
      )
    case 'slides':
      return withSourcesFooter(<SlidesArtifactView artifact={artifact} onUpdated={onDocumentUpdated} />)
    default: {
      if (customArtifactType && customArtifactType.active !== false) {
        let parsed: Record<string, unknown> = {}
        try {
          const raw = JSON.parse(artifact.content)
          if (raw && typeof raw === 'object' && !Array.isArray(raw)) parsed = raw as Record<string, unknown>
        } catch {
          parsed = {}
        }
        const renderer = (customArtifactType.renderer ?? {}) as {
          layout?: unknown
          fields?: unknown
          cardStyle?: unknown
          sections?: unknown
        }
        const layout = typeof renderer.layout === 'string' ? renderer.layout : 'card'
        const fields = Array.isArray(renderer.fields)
          ? renderer.fields.filter((f): f is string => typeof f === 'string' && f.trim().length > 0)
          : Object.keys(parsed)
        const sections = Array.isArray(renderer.sections)
          ? renderer.sections.filter((s): s is { title?: unknown; fields?: unknown } => Boolean(s && typeof s === 'object'))
          : []
        const formatValue = (value: unknown) =>
          Array.isArray(value)
            ? value.map((v) => String(v)).join(' · ')
            : typeof value === 'object' && value !== null
              ? JSON.stringify(value)
              : String(value ?? '')
        const cardStyle = renderer.cardStyle && typeof renderer.cardStyle === 'object' ? (renderer.cardStyle as Record<string, unknown>) : {}
        return withSourcesFooter(
          <div data-custom-declarative={layout} className="h-full overflow-auto bg-surface p-5 text-xs">
            <article className="rounded-control border border-border bg-tonal/40 p-4" style={{ borderRadius: typeof cardStyle.radius === 'string' ? cardStyle.radius : undefined }}>
              <header className="mb-3 flex items-center justify-between gap-2">
                <span className="font-medium text-foreground">{artifact.title}</span>
                <span className="font-mono text-muted-foreground">custom:{customArtifactType.typeKey} · {layout}</span>
              </header>
              {sections.length > 0 ? (
                sections.map((section, idx) => {
                  const sectionFields = Array.isArray(section.fields)
                    ? section.fields.filter((f): f is string => typeof f === 'string')
                    : fields
                  return (
                    <section key={idx} className="mb-3 border-t border-border pt-2">
                      {typeof section.title === 'string' && <h3 className="mb-1 text-muted-foreground">{section.title}</h3>}
                      {layout === 'table' ? (
                        <table className="w-full border-collapse text-left"><tbody>{sectionFields.map((field) => <tr key={field}><th className="border-b border-border py-1 pr-2 font-medium">{field}</th><td className="border-b border-border py-1">{formatValue(parsed[field])}</td></tr>)}</tbody></table>
                      ) : (
                        <dl className={layout === 'grid' ? 'grid grid-cols-2 gap-2' : 'flex flex-col gap-1'}>{sectionFields.map((field) => <div key={field} className="rounded-sm bg-surface px-2 py-1"><dt className="text-muted-foreground">{field}</dt><dd className="m-0 break-words text-foreground">{formatValue(parsed[field])}</dd></div>)}</dl>
                      )}
                    </section>
                  )
                })
              ) : layout === 'table' ? (
                <table className="w-full border-collapse text-left"><tbody>{fields.map((field) => <tr key={field}><th className="border-b border-border py-1 pr-2 font-medium">{field}</th><td className="border-b border-border py-1">{formatValue(parsed[field])}</td></tr>)}</tbody></table>
              ) : (
                <dl className={layout === 'grid' ? 'grid grid-cols-2 gap-2' : 'flex flex-col gap-1'}>{fields.map((field) => <div key={field} className="rounded-sm bg-surface px-2 py-1"><dt className="text-muted-foreground">{field}</dt><dd className="m-0 break-words text-foreground">{formatValue(parsed[field])}</dd></div>)}</dl>
              )}
            </article>
          </div>,
        )
      }
      return withSourcesFooter(
        <div className="h-full overflow-auto bg-surface p-5 text-xs">
          <div className="mb-2 text-muted-foreground">
            只读原始数据降级视图（未注册或已卸载的自定义作品类型）
          </div>
          <pre className="m-0 overflow-auto rounded-control border border-border bg-tonal/40 p-3 font-mono whitespace-pre-wrap text-foreground">
            {artifact.content}
          </pre>
        </div>,
      )
    }
  }
}
