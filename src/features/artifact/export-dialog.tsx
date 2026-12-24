/**
 * Six-type Artifact Export dialog with:
 * - Unsaved-edit guard ("先保存再导出" / "导出已保存版本 vN" / "取消").
 * - Explicit distinction between RAW HTML/SVG vs SAFE STATIC COPY (CSP + stripped active content),
 *   requiring explicit acknowledgement before exporting raw HTML/SVG.
 * - Standalone PNG export option for `svg` and `chart`.
 * - Optional separate source attribution sidecar export (`markdown` or `json`).
 * - Explicit target path authorization & overwrite confirmation (never auto-opens exported files).
 */
import { useEffect, useRef, useState, type ChangeEvent } from 'react'
import { motion } from 'motion/react'
import { DownloadSimpleIcon, ShieldCheckIcon, WarningCircleIcon, XIcon } from '@/components/icons/muse'
import { cn } from '@/lib/cn'
import { dialogPanelVariants } from '@/lib/motion'
import { buttonClass, inputClass } from '@/components/ui/button'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { OverlayPortalProvider } from '@/components/ui/overlay-portal'
import { Select } from '@/components/ui/select'
import { controlSquare, iconSize } from '@/components/ui/size'
import type {
  ArtifactDocument,
  ArtifactExportMode,
  ArtifactExportPathSelection,
  ArtifactExportPreview,
  ArtifactExportResult,
  ArtifactExportSourcesFormat,
  ArtifactType,
} from '@/lib/contract'
import { api } from '@/lib/backend'
import { artifactTypeLabel } from './extract-blocks'
import {
  detectHorizontalOverflow,
  measureHtmlLayoutFromMarkup,
  measureHtmlLayoutWithDom,
  planFullPageCaptureTiles,
} from './export-client'
import {
  buildDefaultPdfHtml,
  isExportPreviewFresh,
  normalizePageBreaks,
  requestFreshExportPreview,
} from './export-preview'

export { isExportPreviewFresh } from './export-preview'

export interface ExportSubmitPayload {
  mode: ArtifactExportMode
  targetPath: string
  allowOverwrite: boolean
  sourcesFormat: ArtifactExportSourcesFormat
  acknowledgeRawUntrusted: boolean
  pageBreaks?: number[]
  allowTiledLongScreenshot?: boolean
  previewDigest?: string | null
  /** Exact PDF print HTML bound into previewDigest; must be reused for export submission. */
  pdfHtml?: string | null
}

export function exportDialogSupportsMode(type: ArtifactType, mode: ArtifactExportMode): boolean {
  if (type === 'webapp') return false // Uses the explicit runnable-site export flow, never SafeStatic/raw manifest.
  if (type === 'composition') return mode === 'pdf' || mode === 'raw'
  if (mode === 'pdf') return type === 'html' || type === 'slides' || type === 'markdown'
  if (mode === 'png') return type === 'svg' || type === 'chart' || type === 'html' || type === 'image'
  if (mode === 'safeStatic') return type === 'html' || type === 'svg'
  if (mode === 'zip') return type === 'html' || type === 'svg' || type === 'markdown'
  if (mode === 'pptx') return type === 'slides'
  if (mode === 'raw') return true
  return false
}

export interface ExportDialogProps {
  open: boolean
  artifact: ArtifactDocument | null
  initialMode?: ArtifactExportMode | null
  draftDirty: boolean
  exporting: boolean
  error: string | null
  lastResult: ArtifactExportResult | null
  onSaveDraftFirst: () => Promise<boolean>
  onPickSavePath?: (defaultName: string, extension: string) => Promise<ArtifactExportPathSelection | null>
  onSubmit: (payload: ExportSubmitPayload) => Promise<void>
  onClose: () => void
  /** Shared PDF print-HTML builder so preview digest and submitted export bind identical HTML. */
  buildPdfHtml?: (artifact: ArtifactDocument, pageBreaks: number[]) => Promise<string | null>
}

export function defaultExportModeForType(type: ArtifactType): ArtifactExportMode {
  if (type === 'composition') return 'pdf'
  if (type === 'slides') return 'pptx'
  if (type === 'image') return 'png'
  if (type === 'html' || type === 'svg') return 'safeStatic'
  return 'raw'
}

export function defaultExtForMode(type: ArtifactType, mode: ArtifactExportMode, language?: string | null): string {
  if (mode === 'pdf') return 'pdf'
  if (type === 'composition') return 'json'
  if (mode === 'pptx') return 'pptx'
  if (mode === 'png') return 'png'
  if (mode === 'zip') return 'zip'
  if (type === 'markdown') return 'md'
  if (type === 'html') return 'html'
  if (type === 'svg') return 'svg'
  if (type === 'chart') return 'json'
  if (type === 'image') return 'png'
  if (type === 'sheet') return 'csv'
  if (type === 'slides') return 'pptx'
  const lang = (language ?? '').toLowerCase()
  const map: Record<string, string> = {
    ts: 'ts', typescript: 'ts', tsx: 'tsx', js: 'js', javascript: 'js', jsx: 'jsx',
    py: 'py', python: 'py', rs: 'rs', rust: 'rs', sql: 'sql', json: 'json',
    css: 'css', html: 'html', svg: 'svg', yaml: 'yaml', yml: 'yaml', toml: 'toml',
    sh: 'sh', bash: 'sh', ps1: 'ps1', go: 'go', java: 'java', c: 'c', cpp: 'cpp',
  }
  return map[lang] ?? 'txt'
}

export function suggestedExportFileName(
  artifact: Pick<ArtifactDocument, 'title' | 'versionNumber' | 'type' | 'language'>,
  mode: ArtifactExportMode,
): string {
  const ext = defaultExtForMode(artifact.type, mode, artifact.language)
  const suffix = mode === 'safeStatic' && (artifact.type === 'html' || artifact.type === 'svg') ? '-safe' : ''
  return `${artifact.title}-v${artifact.versionNumber}${suffix}.${ext}`
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`
}

export function ExportDialog({
  open,
  artifact,
  initialMode,
  draftDirty,
  exporting,
  error,
  lastResult,
  onSaveDraftFirst,
  onPickSavePath,
  onSubmit,
  onClose,
  buildPdfHtml,
}: ExportDialogProps) {
  const [mode, setMode] = useState<ArtifactExportMode>('raw')
  const handleModeChange = (e: ChangeEvent<HTMLInputElement>) => {
    if (e.target.checked) setMode(e.target.value as ArtifactExportMode)
  }
  const [targetPath, setTargetPath] = useState('')
  const [allowOverwrite, setAllowOverwrite] = useState(false)
  const [sourcesFormat, setSourcesFormat] = useState<ArtifactExportSourcesFormat>('none')
  const [acknowledgeRaw, setAcknowledgeRaw] = useState(false)
  const [unsavedAcknowledged, setUnsavedAcknowledged] = useState(false)
  const [savingFirst, setSavingFirst] = useState(false)
  const [pageBreaks, setPageBreaks] = useState<number[]>([])
  const [allowTiledLongScreenshot, setAllowTiledLongScreenshot] = useState(false)
  const [exportPreview, setExportPreview] = useState<ArtifactExportPreview | null>(null)
  const [previewPdfHtml, setPreviewPdfHtml] = useState<string | null>(null)
  const [previewError, setPreviewError] = useState<string | null>(null)
  const [previewLoading, setPreviewLoading] = useState(false)
  const [previewNonce, setPreviewNonce] = useState(0)
  const [domHtmlLayout, setDomHtmlLayout] = useState<{
    fullHeight: number
    elements: Array<{ selector: string; left: number; right: number; top: number; height: number }>
  } | null>(null)
  const [portalEl, setPortalEl] = useState<HTMLDivElement | null>(null)
  const dialogRef = useRef<HTMLDivElement>(null)
  const closeRef = useRef(onClose)
  closeRef.current = onClose
  const lastArtifactRef = useRef<ArtifactDocument | null>(null)
  if (artifact) lastArtifactRef.current = artifact
  const activeArtifact = artifact ?? lastArtifactRef.current

  useEffect(() => {
    if (!open || !artifact) {
      setExportPreview(null)
      setPreviewPdfHtml(null)
      setPreviewError(null)
      setPreviewLoading(false)
      return
    }
    let cancelled = false
    setExportPreview(null)
    setPreviewPdfHtml(null)
    setPreviewError(null)
    setPreviewLoading(true)
    void (async () => {
      try {
        let html: string | null = null
        if (mode === 'pdf') {
          html = buildPdfHtml
            ? await buildPdfHtml(artifact, pageBreaks)
            : await buildDefaultPdfHtml(artifact, pageBreaks)
        }
        if (cancelled) return
        setPreviewPdfHtml(html)
        const res = await requestFreshExportPreview(
          { artifactExportPreview: api.artifactExportPreview },
          artifact,
          mode,
          pageBreaks,
          html,
        )
        if (cancelled) return
        setExportPreview(res.versionId === artifact.versionId ? res : null)
      } catch (err) {
        if (cancelled) return
        setExportPreview(null)
        setPreviewPdfHtml(null)
        setPreviewError(err instanceof Error ? err.message : '导出预检失败，请重试')
      } finally {
        if (!cancelled) setPreviewLoading(false)
      }
    })()
    return () => {
      cancelled = true
    }
  }, [open, artifact, mode, pageBreaks, previewNonce, buildPdfHtml])

  useEffect(() => {
    if (!open || !artifact || artifact.type !== 'html') {
      setDomHtmlLayout(null)
      return
    }
    let cancelled = false
    setDomHtmlLayout(null)
    void measureHtmlLayoutWithDom(artifact.content, 390, 844).then((measured) => {
      if (!cancelled) setDomHtmlLayout(measured)
    })
    return () => {
      cancelled = true
    }
  }, [open, artifact])

  useEffect(() => {
    if (!open || !artifact) return
    const nextDefault: ArtifactExportMode =
      artifact.type === 'composition'
        ? 'pdf'
        : (initialMode ?? defaultExportModeForType(artifact.type))
    setMode(nextDefault)
    setAllowOverwrite(false)
    setSourcesFormat('none')
    setAcknowledgeRaw(false)
    setUnsavedAcknowledged(false)
    // Start empty so users explicitly enter or pick an absolute target path (never a rejected relative filename).
    setTargetPath('')
  }, [open, artifact, initialMode])

  useEffect(() => {
    if (!open) return
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const focusables = () => Array.from(dialogRef.current?.querySelectorAll<HTMLElement>(
      'button:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex="0"]',
    ) ?? [])
    const focusFrame = requestAnimationFrame(() => focusables()[0]?.focus())
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        closeRef.current()
      } else if (event.key === 'Tab') {
        const elements = focusables()
        const first = elements[0]
        const last = elements[elements.length - 1]
        const outside = !dialogRef.current?.contains(document.activeElement)
        if (event.shiftKey && (document.activeElement === first || outside)) {
          event.preventDefault()
          last?.focus()
        } else if (!event.shiftKey && (document.activeElement === last || outside)) {
          event.preventDefault()
          first?.focus()
        }
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => {
      cancelAnimationFrame(focusFrame)
      window.removeEventListener('keydown', onKey, true)
      if (opener?.isConnected) opener.focus()
    }
  }, [open])

  const isComposition = activeArtifact?.type === 'composition'
  const isSlides = activeArtifact?.type === 'slides'
  const supportsSafeStatic = activeArtifact ? exportDialogSupportsMode(activeArtifact.type, 'safeStatic') : false
  const supportsZip = activeArtifact ? exportDialogSupportsMode(activeArtifact.type, 'zip') : false
  const supportsPng = activeArtifact ? exportDialogSupportsMode(activeArtifact.type, 'png') : false
  const supportsPdf = activeArtifact ? exportDialogSupportsMode(activeArtifact.type, 'pdf') : false
  const htmlLongPlan =
    activeArtifact?.type === 'html'
      ? (() => {
          const measured =
            domHtmlLayout ?? measureHtmlLayoutFromMarkup(activeArtifact.content, 390, 844)
          return {
            overflows: detectHorizontalOverflow(390, measured.elements),
            plan: planFullPageCaptureTiles({ width: 390, height: 844 }, measured.fullHeight, 4096),
          }
        })()
      : null
  const needsTiledAck = Boolean(
    mode === 'png' && htmlLongPlan?.plan.requiresTiling && !allowTiledLongScreenshot,
  )
  const previewFresh = Boolean(
    activeArtifact &&
      exportPreview?.digest?.trim() &&
      (mode !== 'pdf' || previewPdfHtml?.trim()) &&
      isExportPreviewFresh(exportPreview, activeArtifact.versionId, {
        artifactId: activeArtifact.id,
        mode,
        pageBreaks,
      }),
  )
  const previewIsStale = Boolean(
    exportPreview &&
      activeArtifact &&
      !isExportPreviewFresh(exportPreview, activeArtifact.versionId, {
        artifactId: activeArtifact.id,
        mode,
        pageBreaks,
      }),
  )
  const previewMissing = !previewFresh
  const needsRawAck = supportsSafeStatic && mode === 'raw' && !acknowledgeRaw
  const needsUnsavedChoice = draftDirty && !unsavedAcknowledged
  const ext = activeArtifact ? defaultExtForMode(activeArtifact.type, mode, activeArtifact.language) : 'txt'
  const suggestedName = activeArtifact ? suggestedExportFileName(activeArtifact, mode) : ''

  const handleBrowse = async () => {
    if (!onPickSavePath) return
    const selection = await onPickSavePath(suggestedName, ext)
    if (selection) {
      setTargetPath(selection.path)
      setAllowOverwrite(selection.overwriteConfirmed)
    }
  }

  return (
    <AnimatedModalShell open={open && Boolean(activeArtifact)} onBackdropClick={onClose} containerClassName="p-4">
      {activeArtifact && (
        <motion.div
          ref={dialogRef}
          role="dialog"
          aria-modal="true"
          aria-label="导出作品"
          variants={dialogPanelVariants}
          className="relative flex w-[min(560px,100%)] flex-col overflow-hidden rounded-panel border border-border bg-surface shadow-modal"
        >
          <OverlayPortalProvider container={portalEl}>
          <header className="flex items-center justify-between gap-2 border-b border-border px-4 py-3">
            <div className="min-w-0">
              <h2 className="truncate text-module text-foreground">
                导出作品 · {activeArtifact.title}（v{activeArtifact.versionNumber}）
              </h2>
              <p className="text-xs text-muted-foreground">
                {artifactTypeLabel(activeArtifact.type)}
              </p>
            </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭导出窗口"
            className={cn(
              'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground',
              controlSquare.xs,
            )}
          >
            <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
          </button>
        </header>

        <div className="flex flex-col gap-4 p-4 text-sm">
          {needsUnsavedChoice && (
            <div role="alert" className="flex flex-col gap-2 rounded-control border border-warning-border bg-warning-soft p-3 text-xs text-warning">
              <div className="flex items-center gap-1.5 font-medium">
                <WarningCircleIcon className={iconSize.sm} aria-hidden="true" />
                当前编辑区有尚未保存的更改
              </div>
              <p className="m-0">
                请先保存生成新版本再导出，或明确选择导出当前已保存版本 v{activeArtifact.versionNumber}。
              </p>
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <button
                  type="button"
                  disabled={savingFirst}
                  onClick={() => {
                    setSavingFirst(true)
                    void onSaveDraftFirst()
                      .then((ok) => {
                        if (ok) setUnsavedAcknowledged(true)
                      })
                      .finally(() => setSavingFirst(false))
                  }}
                  className={buttonClass('primary', 'sm')}
                >
                  {savingFirst ? '保存中…' : '先保存再导出'}
                </button>
                <button
                  type="button"
                  onClick={() => setUnsavedAcknowledged(true)}
                  className={buttonClass('tonal', 'sm')}
                >
                  导出已保存版本 v{activeArtifact.versionNumber}
                </button>
              </div>
            </div>
          )}

            {exportPreview && exportPreview.versionId === activeArtifact.versionId && (
              <div
                data-export-digest={exportPreview.digest}
                className="flex flex-col gap-1.5 rounded-control border border-border bg-tonal p-2.5 text-xs"
              >
                <div className="flex items-center justify-between gap-2 text-foreground">
                  <span className="font-medium">
                    导出预检 · 预计 {exportPreview.pageCount} 页
                  </span>
                  <span className="font-mono text-muted-foreground">
                    摘要 {exportPreview.digest.slice(0, 12)}
                  </span>
                </div>
                {mode === 'pdf' && (
                  <label className="flex items-center gap-2 text-muted-foreground">
                    <span>分页位置 (px，逗号分隔)：</span>
                    <input
                      type="text"
                      value={pageBreaks.join(',')}
                      onChange={(e) => {
                        const parsed = e.target.value
                          .split(',')
                          .map((s) => Number(s.trim()))
                          .filter((n) => Number.isFinite(n) && n > 0)
                        setPageBreaks(parsed)
                      }}
                      className={cn(inputClass, 'h-7 flex-1 text-xs')}
                    />
                  </label>
                )}
                {exportPreview.manifest.length > 0 && (
                  <ul className="m-0 flex flex-col gap-0.5 pl-4 text-warning">
                    {exportPreview.manifest.map((risk, i) => (
                      <li key={`${risk.kind}-${i}`}>{risk.detail}</li>
                    ))}
                  </ul>
                )}
              </div>
            )}

            <fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
            <legend className="mb-1 text-xs font-medium text-muted-foreground">导出格式</legend>
            {isComposition ? (
              <>
              <label className="flex cursor-pointer items-start gap-2.5 rounded-control border border-border bg-tonal-selected p-2.5 text-xs">
                <input
                  type="radio"
                  name="export-mode"
                  checked={mode === 'pdf'}
                  value="pdf" onChange={handleModeChange}
                  className="mt-0.5"
                />
                <div className="flex flex-col gap-0.5">
                  <span className="font-medium text-foreground">PDF 文档 (.pdf)</span>
                  <span className="text-muted-foreground">
                    将组合页面排版为离线可打印、文字可选中的 A4 PDF 文档。
                  </span>
                </div>
              </label>
              <label className={cn('flex cursor-pointer items-start gap-2.5 rounded-control border border-border p-2.5 text-xs', mode === 'raw' && 'bg-tonal-selected')}>
                <input type="radio" name="export-mode" checked={mode === 'raw'} value="raw" onChange={handleModeChange} className="mt-0.5" />
                <span className="flex flex-col gap-0.5">
                  <span className="font-medium text-foreground">组合页面 JSON (.json)</span>
                  <span className="text-muted-foreground">保留页面内容与结构；PDF 不可用时仍可保存文件。</span>
                </span>
              </label>
              </>
            ) : (
              <>
                {supportsSafeStatic && (
                  <label className={cn(
                    'flex cursor-pointer items-start gap-2.5 rounded-control border p-2.5 text-xs',
                    mode === 'safeStatic' ? 'border-border bg-tonal-selected' : 'border-border hover:bg-surface-hover',
                  )}>
                    <input
                      type="radio"
                      name="export-mode"
                      checked={mode === 'safeStatic'}
                      value="safeStatic" onChange={handleModeChange}
                      className="mt-0.5"
                    />
                    <div className="flex flex-col gap-0.5">
                      <span className="inline-flex items-center gap-1 font-medium text-foreground">
                        <ShieldCheckIcon className={cn(iconSize.xs, 'text-accent')} aria-hidden="true" />
                        安全静态副本（推荐）
                      </span>
                      <span className="text-muted-foreground">
                        移除脚本和外部引用，适合离线查看与分享。
                      </span>
                    </div>
                  </label>
                )}
                <label className={cn(
                  'flex cursor-pointer items-start gap-2.5 rounded-control border p-2.5 text-xs',
                  mode === 'raw' ? 'border-border bg-tonal-selected' : 'border-border hover:bg-surface-hover',
                )}>
                  <input
                    type="radio"
                    name="export-mode"
                    checked={mode === 'raw'}
                    value="raw" onChange={handleModeChange}
                    className="mt-0.5"
                  />
                  <div className="flex flex-col gap-0.5">
                    <span className="font-medium text-foreground">
                      {supportsSafeStatic ? '原始文件（未过滤）' : '原始文件'}
                    </span>
                    <span className="text-muted-foreground">
                      {activeArtifact.type === 'markdown'
                        ? '导出为 Markdown 文件。'
                        : activeArtifact.type === 'chart'
                          ? '导出为 JSON 文件。'
                          : supportsSafeStatic
                            ? '保留原始代码，打开前请确认内容可信。'
                            : '导出为源码文件。'}
                    </span>
                  </div>
                </label>
                {supportsZip && (
                  <label className={cn(
                    'flex cursor-pointer items-start gap-2.5 rounded-control border p-2.5 text-xs',
                    mode === 'zip' ? 'border-border bg-tonal-selected' : 'border-border hover:bg-surface-hover',
                  )}>
                    <input
                      type="radio"
                      name="export-mode"
                      checked={mode === 'zip'}
                      value="zip" onChange={handleModeChange}
                      className="mt-0.5"
                    />
                    <div className="flex flex-col gap-0.5">
                      <span className="font-medium text-foreground">离线便携 ZIP 包 (.zip)</span>
                      <span className="text-muted-foreground">
                        本地化静态资源、去外链并附带资源清单，断网解压可读。
                      </span>
                    </div>
                  </label>
                )}
                {isSlides && (
                  <label className={cn(
                    'flex cursor-pointer items-start gap-2.5 rounded-control border p-2.5 text-xs',
                    mode === 'pptx' ? 'border-border bg-tonal-selected' : 'border-border hover:bg-surface-hover',
                  )}>
                    <input
                      type="radio"
                      name="export-mode"
                      checked={mode === 'pptx'}
                      value="pptx" onChange={handleModeChange}
                      className="mt-0.5"
                    />
                    <div className="flex flex-col gap-0.5">
                      <span className="font-medium text-foreground">可编辑演示文稿 (.pptx)</span>
                      <span className="text-muted-foreground">
                        导出原生 OOXML 幻灯片，保留可编辑文本框、形状与演讲者备注。
                      </span>
                    </div>
                  </label>
                )}
                {supportsPdf && (
                  <label className={cn(
                    'flex cursor-pointer items-start gap-2.5 rounded-control border p-2.5 text-xs',
                    mode === 'pdf' ? 'border-border bg-tonal-selected' : 'border-border hover:bg-surface-hover',
                  )}>
                    <input
                      type="radio"
                      name="export-mode"
                      checked={mode === 'pdf'}
                      value="pdf" onChange={handleModeChange}
                      className="mt-0.5"
                    />
                    <div className="flex flex-col gap-0.5">
                      <span className="font-medium text-foreground">PDF 文档 (.pdf)</span>
                      <span className="text-muted-foreground">
                        按预览分页位置输出离线可打印 PDF（与预检页数一致）。
                      </span>
                    </div>
                  </label>
                )}
                {supportsPng && (
                  <label className={cn(
                    'flex cursor-pointer items-start gap-2.5 rounded-control border p-2.5 text-xs',
                    mode === 'png' ? 'border-border bg-tonal-selected' : 'border-border hover:bg-surface-hover',
                  )}>
                    <input
                      type="radio"
                      name="export-mode"
                      checked={mode === 'png'}
                      value="png" onChange={handleModeChange}
                      className="mt-0.5"
                    />
                    <div className="flex flex-col gap-0.5">
                      <span className="font-medium text-foreground">PNG 长图 / 图片</span>
                      <span className="text-muted-foreground">
                        离线渲染为完整 PNG 图片（超长 HTML 提示分片，不静默截断）。
                      </span>
                    </div>
                  </label>
                )}
              </>
            )}
          </fieldset>

          {mode === 'png' && htmlLongPlan && (htmlLongPlan.overflows.length > 0 || htmlLongPlan.plan.requiresTiling) && (
            <div className="flex flex-col gap-1.5 rounded-control border border-warning-border bg-warning-soft px-3 py-2 text-xs text-warning">
              {htmlLongPlan.overflows.map((ov, i) => (
                <div key={`${ov.selector}-${i}`}>
                  横向溢出：{ov.selector} 超出视口 +{ov.overflowPx}px（右边界 {ov.right}px）
                </div>
              ))}
              {htmlLongPlan.plan.requiresTiling && (
                <label className="flex cursor-pointer items-start gap-2 pt-1">
                  <input
                    type="checkbox"
                    checked={allowTiledLongScreenshot}
                    onChange={(e) => setAllowTiledLongScreenshot(e.target.checked)}
                    className="mt-0.5"
                  />
                  <span>
                    页面总高 {htmlLongPlan.plan.totalHeight}px 超出单图上限，确认按 {htmlLongPlan.plan.tiles.length} 片分片完整合成至末行（不截断）
                  </span>
                </label>
              )}
            </div>
          )}

          {previewLoading && (
            <p role="status" className="m-0 rounded-control bg-tonal px-3 py-2 text-xs text-muted-foreground">
              正在生成当前版本的导出预检…
            </p>
          )}

          {previewError && (
            <div
              role="alert"
              className="flex flex-wrap items-center justify-between gap-2 rounded-control bg-warning-soft px-3 py-2 text-xs text-warning"
            >
              <span>{previewError}</span>
              <button
                type="button"
                onClick={() => setPreviewNonce((n) => n + 1)}
                className={buttonClass('tonal', 'sm')}
              >
                重新预检
              </button>
            </div>
          )}

          {previewIsStale && (
            <p role="alert" className="m-0 rounded-control bg-warning-soft px-3 py-2 text-xs text-warning">
              作品版本、导出模式或分页已变化，旧导出预览摘要已失效，请重新预检后再导出。
            </p>
          )}

          {supportsSafeStatic && mode === 'raw' && (
            <label className="flex cursor-pointer items-start gap-2 rounded-control border border-warning-border bg-warning-soft px-3 py-2 text-xs text-warning">
              <input
                type="checkbox"
                checked={acknowledgeRaw}
                onChange={(e) => setAcknowledgeRaw(e.target.checked)}
                className="mt-0.5"
              />
              <span>我了解原始文件未经过滤，打开前会自行确认内容可信。</span>
            </label>
          )}

          <div className="flex flex-col gap-1.5">
            <label htmlFor="export-target-path" className="text-xs font-medium text-muted-foreground">
              保存位置
            </label>
            <div className="flex items-center gap-2">
              <input
                id="export-target-path"
                name="targetPath"
                type="text"
                value={targetPath}
                onChange={(e) => setTargetPath(e.target.value)}
                placeholder={suggestedName}
                className={cn(inputClass, 'h-(--control-sm) min-w-0 flex-1 font-mono text-xs')}
              />
              {onPickSavePath && (
                <button type="button" onClick={() => void handleBrowse()} className={buttonClass('tonal', 'sm')}>
                  选择位置…
                </button>
              )}
            </div>
            <div className="flex flex-wrap items-center justify-between gap-3 pt-1 text-xs text-muted-foreground">
              <label className="flex cursor-pointer items-center gap-1.5">
                <input
                  type="checkbox"
                  checked={allowOverwrite}
                  onChange={(e) => setAllowOverwrite(e.target.checked)}
                />
                允许覆盖同名已有文件
              </label>
              <div className="flex items-center gap-1.5">
                <span>附带来源说明</span>
                <Select<ArtifactExportSourcesFormat>
                  aria-label="附带来源说明格式"
                  variant="compact"
                  value={sourcesFormat}
                  onChange={setSourcesFormat}
                  options={[
                    { value: 'none', label: '不另存' },
                    { value: 'markdown', label: 'Markdown (.sources.md)' },
                    { value: 'json', label: 'JSON 清单 (.sources.json)' },
                  ]}
                />
              </div>
            </div>
          </div>

          {error && (
            <p role="alert" className="m-0 rounded-control bg-danger-soft px-3 py-2 text-xs text-danger">
              {error}
            </p>
          )}

          {lastResult && (
            <div role="status" className="flex flex-col gap-1 rounded-control border border-success-border bg-success-soft px-3 py-2 text-xs text-success">
              <div className="font-medium">导出完成</div>
              <div className="font-mono break-all text-foreground">{lastResult.path}</div>
              {lastResult.sidecarPath && (
                <div className="text-muted-foreground">附带来源文件：{lastResult.sidecarPath}</div>
              )}
              <div className="font-mono text-muted-foreground">
                大小：{formatBytes(lastResult.bytesWritten)}
              </div>
              {lastResult.warnings.map((w, i) => (
                <div key={i} className="text-warning">{w}</div>
              ))}
            </div>
          )}
        </div>

        <footer className="flex items-center justify-end gap-2 border-t border-border px-4 py-2.5">
          <button type="button" onClick={onClose} className={buttonClass('ghost', 'sm')}>
            关闭
          </button>
          <button
            type="button"
            disabled={exporting || needsUnsavedChoice || needsRawAck || needsTiledAck || previewMissing || !targetPath.trim()}
            onClick={() => {
              if (!activeArtifact || !exportPreview?.digest?.trim()) return
              const stillFresh = isExportPreviewFresh(exportPreview, activeArtifact.versionId, {
                artifactId: activeArtifact.id,
                mode,
                pageBreaks,
              })
              if (!stillFresh) return
              void onSubmit({
                mode,
                targetPath: targetPath.trim(),
                allowOverwrite,
                sourcesFormat,
                acknowledgeRawUntrusted: acknowledgeRaw,
                pageBreaks: normalizePageBreaks(pageBreaks),
                allowTiledLongScreenshot,
                previewDigest: exportPreview.digest,
                pdfHtml: mode === 'pdf' ? previewPdfHtml : null,
              })
            }}
            className={buttonClass('primary', 'sm')}
          >
            <DownloadSimpleIcon className={iconSize.xs} aria-hidden="true" />
            {exporting ? '导出中…' : '确认导出'}
          </button>
        </footer>
          <div ref={setPortalEl} />
          </OverlayPortalProvider>
        </motion.div>
      )}
    </AnimatedModalShell>
  )
}
