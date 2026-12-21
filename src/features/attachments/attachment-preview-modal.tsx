import { useEffect, useRef, useState } from 'react'
import { motion } from 'motion/react'
import { CheckCircle, Warning, WarningCircle, X } from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { Field } from '@/components/ui/field'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { OverlayPortalProvider } from '@/components/ui/overlay-portal'
import { Select } from '@/components/ui/select'
import { controlSquare, iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { cn } from '@/lib/cn'
import { dialogPanelVariants } from '@/lib/motion'
import {
  defaultSliceForKind,
  formatAssetKindLabel,
  formatBytes,
  formatSliceSummary,
  validateSliceRange,
  visionGateMessage,
} from './attachment-helpers'
import type {
  AssetSendPreview,
  AssetSliceSelector,
  StagedAttachment,
  TargetModelSummary,
} from './types'

export interface AttachmentPreviewModalProps {
  open: boolean
  item: StagedAttachment | null
  targetModel: TargetModelSummary | null
  sendPreview: AssetSendPreview | null
  loadingPreview?: boolean
  onClose: () => void
  onApplySelection: (localId: string, slice: AssetSliceSelector, send: boolean) => void
  onRequestSendPreview?: (localId: string, slice: AssetSliceSelector) => void
}

function defaultSliceFor(item: StagedAttachment): AssetSliceSelector {
  if (item.selectedSlice) return { ...item.selectedSlice }
  return defaultSliceForKind(item.kindHint, item.preview)
}

function parsePositiveInt(raw: string): number | null {
  const n = Number.parseInt(raw, 10)
  return Number.isFinite(n) && n >= 1 ? n : null
}

/** Local preview modal with explicit range selectors and exact send-budget inspection. */
export function AttachmentPreviewModal({
  open,
  item,
  targetModel,
  sendPreview,
  loadingPreview = false,
  onClose,
  onApplySelection,
  onRequestSendPreview,
}: AttachmentPreviewModalProps) {
  const [slice, setSlice] = useState<AssetSliceSelector>({})
  const [sendEnabled, setSendEnabled] = useState(false)
  const [rangeError, setRangeError] = useState<string | null>(null)
  const [portalEl, setPortalEl] = useState<HTMLDivElement | null>(null)
  const lastItemRef = useRef<StagedAttachment | null>(null)
  const initializedLocalIdRef = useRef<string | null>(null)
  if (item) lastItemRef.current = item
  const activeItem = item ?? lastItemRef.current

  useEffect(() => {
    if (!open || !item) {
      initializedLocalIdRef.current = null
      return
    }
    if (initializedLocalIdRef.current === item.localId) return
    initializedLocalIdRef.current = item.localId
    setSlice(defaultSliceFor(item))
    setSendEnabled(item.selectedForSend)
    setRangeError(null)
  }, [open, item])

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, onClose])

  const preview = activeItem?.preview ?? null
  const isImage = activeItem?.kindHint === 'image'
  const visionError = targetModel
    ? visionGateMessage(targetModel.visionState, targetModel.authMode, isImage && sendEnabled)
    : isImage && sendEnabled
      ? '尚未选择目标模型，无法校验图像输入能力'
      : null

  const updateSlice = (patch: Partial<AssetSliceSelector>) => {
    if (!activeItem) return
    setSlice((prev) => {
      const next = { ...prev, ...patch }
      setRangeError(validateSliceRange(activeItem.kindHint, next))
      return next
    })
  }

  const handleSave = () => {
    if (!activeItem) return
    const err = validateSliceRange(activeItem.kindHint, slice)
    if (err) {
      setRangeError(err)
      return
    }
    onApplySelection(activeItem.localId, slice, sendEnabled)
    onClose()
  }

  return (
    <AnimatedModalShell open={open && Boolean(activeItem)} onBackdropClick={onClose} containerClassName="p-4">
      {activeItem && (
        <motion.div
          role="dialog"
          aria-modal="true"
          aria-label={`附件预览：${activeItem.fileName}`}
          variants={dialogPanelVariants}
          className="relative flex max-h-[88vh] w-full max-w-(--container-dialog-wide) flex-col overflow-hidden rounded-panel bg-surface shadow-modal"
        >
          <OverlayPortalProvider container={portalEl}>
          <header className="flex items-center justify-between border-b border-border px-5 py-3.5">
            <div className="min-w-0 space-y-0.5">
              <h2 className="truncate text-module text-foreground">{activeItem.fileName}</h2>
              <p className="text-xs text-muted-foreground">
                {formatAssetKindLabel(activeItem.kindHint)} · {formatBytes(activeItem.sizeBytes)}
              </p>
            </div>
            <button
              type="button"
              aria-label="关闭预览"
              onClick={onClose}
              className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
            >
              <X className={iconSize.sm} />
            </button>
          </header>

          <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
            {activeItem.error && (
              <div className="flex items-start gap-2 rounded-control border border-danger-border bg-danger-soft px-3 py-2.5 text-sm text-danger">
                <WarningCircle className={cn(iconSize.sm, 'mt-0.5 shrink-0')} />
                <span>{activeItem.error}</span>
              </div>
            )}

            {activeItem.asset?.parseError && (
              <div className="flex items-start gap-2 rounded-control border border-warning-border bg-warning-soft px-3 py-2.5 text-sm text-warning">
                <Warning className={cn(iconSize.sm, 'mt-0.5 shrink-0')} />
                <span>{activeItem.asset.parseError}</span>
              </div>
            )}

            {activeItem.warnings.length > 0 && (
              <div className="space-y-1 rounded-control border border-warning-border bg-warning-soft px-3 py-2 text-xs text-warning">
                {activeItem.warnings.map((w, idx) => (
                  <p key={idx}>• {w}</p>
                ))}
              </div>
            )}

          {/* Local Preview Body */}
          {preview?.imageDataUrl && (
            <div className="flex flex-col items-center gap-2 rounded-card border border-border bg-tonal p-3">
              <img
                src={preview.imageDataUrl}
                alt={activeItem.fileName}
                className="max-h-72 max-w-full rounded-control object-contain"
              />
              {preview.width && preview.height && (
                <span className="text-xs text-muted-foreground">
                  {preview.width} × {preview.height} px
                </span>
              )}
            </div>
          )}

          {isImage && preview && !preview.imageDataUrl && (
            <div className="flex flex-col items-center gap-1 rounded-card border border-warning-border bg-warning-soft px-4 py-5 text-center text-xs text-warning">
              <p className="font-medium">图片超过 2 MiB，暂不在此处内联预览缩略图</p>
              <p className="text-muted-foreground">
                {preview.width && preview.height ? `${preview.width} × ${preview.height} px · ` : ''}
                发送给已验证视觉能力的模型时，仍会使用原始图片数据。
              </p>
            </div>
          )}

          {preview?.textPreview && (
            <div className="space-y-1.5">
              <p className="text-overline uppercase text-muted-foreground">本机预览片段</p>
              <pre className="select-text max-h-48 overflow-auto rounded-control border border-border bg-tonal p-3 font-mono text-xs whitespace-pre-wrap text-foreground">
                {preview.textPreview}
              </pre>
            </div>
          )}

          {/* Explicit Slice Selector */}
          <section className="space-y-3 rounded-card border border-border bg-canvas p-3.5">
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-sm font-medium text-foreground">发送范围</p>
                <p className="text-xs text-muted-foreground">
                  仅发送所选范围的内容
                </p>
              </div>
              <div className="flex items-center gap-2">
                <label htmlFor="mc-att-send-toggle" className="text-xs font-medium text-foreground">
                  本次发送
                </label>
                <Switch
                  id="mc-att-send-toggle"
                  checked={sendEnabled}
                  disabled={activeItem.status !== 'ready'}
                  onCheckedChange={setSendEnabled}
                />
              </div>
            </div>

            {activeItem.kindHint === 'pdf' && (
              <div className="grid grid-cols-2 gap-3">
                <Field label={`起始页（共 ${preview?.pageCount ?? '?'} 页）`} htmlFor="mc-att-p-start">
                  <input
                    id="mc-att-p-start"
                    type="number"
                    min={1}
                    max={preview?.pageCount ?? undefined}
                    className={inputClass}
                    value={slice.pageStart ?? 1}
                    onChange={(e) => updateSlice({ pageStart: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
                <Field label="结束页" htmlFor="mc-att-p-end">
                  <input
                    id="mc-att-p-end"
                    type="number"
                    min={1}
                    max={preview?.pageCount ?? undefined}
                    className={inputClass}
                    value={slice.pageEnd ?? 1}
                    onChange={(e) => updateSlice({ pageEnd: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
              </div>
            )}

            {activeItem.kindHint === 'xlsx' && (
              <div className="space-y-3">
                <Field label="工作表" htmlFor="mc-att-sheet">
                  <Select
                    id="mc-att-sheet"
                    value={slice.sheetName ?? preview?.sheetNames[0] ?? '0'}
                    onChange={(next) => updateSlice({ sheetName: next })}
                    options={
                      preview?.sheetNames && preview.sheetNames.length > 0
                        ? preview.sheetNames.map((name) => ({ value: name, label: name }))
                        : [{ value: '0', label: '工作表 1' }]
                    }
                  />
                </Field>
                <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                  <Field label="起始行" htmlFor="mc-att-xr-s">
                    <input
                      id="mc-att-xr-s"
                      type="number"
                      min={1}
                      className={inputClass}
                      value={slice.rowStart ?? 1}
                      onChange={(e) => updateSlice({ rowStart: parsePositiveInt(e.target.value) ?? 1 })}
                    />
                  </Field>
                  <Field label="结束行" htmlFor="mc-att-xr-e">
                    <input
                      id="mc-att-xr-e"
                      type="number"
                      min={1}
                      className={inputClass}
                      value={slice.rowEnd ?? 30}
                      onChange={(e) => updateSlice({ rowEnd: parsePositiveInt(e.target.value) ?? 1 })}
                    />
                  </Field>
                  <Field label="起始列" htmlFor="mc-att-xc-s">
                    <input
                      id="mc-att-xc-s"
                      type="number"
                      min={1}
                      className={inputClass}
                      value={slice.colStart ?? 1}
                      onChange={(e) => updateSlice({ colStart: parsePositiveInt(e.target.value) ?? 1 })}
                    />
                  </Field>
                  <Field label="结束列" htmlFor="mc-att-xc-e">
                    <input
                      id="mc-att-xc-e"
                      type="number"
                      min={1}
                      className={inputClass}
                      value={slice.colEnd ?? 10}
                      onChange={(e) => updateSlice({ colEnd: parsePositiveInt(e.target.value) ?? 1 })}
                    />
                  </Field>
                </div>
              </div>
            )}

            {activeItem.kindHint === 'csv' && (
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                <Field label={`起始行（总 ${preview?.rowCount ?? '?'}）`} htmlFor="mc-att-cr-s">
                  <input
                    id="mc-att-cr-s"
                    type="number"
                    min={1}
                    className={inputClass}
                    value={slice.rowStart ?? 1}
                    onChange={(e) => updateSlice({ rowStart: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
                <Field label="结束行" htmlFor="mc-att-cr-e">
                  <input
                    id="mc-att-cr-e"
                    type="number"
                    min={1}
                    className={inputClass}
                    value={slice.rowEnd ?? 30}
                    onChange={(e) => updateSlice({ rowEnd: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
                <Field label={`起始列（总 ${preview?.colCount ?? '?'}）`} htmlFor="mc-att-cc-s">
                  <input
                    id="mc-att-cc-s"
                    type="number"
                    min={1}
                    className={inputClass}
                    value={slice.colStart ?? 1}
                    onChange={(e) => updateSlice({ colStart: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
                <Field label="结束列" htmlFor="mc-att-cc-e">
                  <input
                    id="mc-att-cc-e"
                    type="number"
                    min={1}
                    className={inputClass}
                    value={slice.colEnd ?? 10}
                    onChange={(e) => updateSlice({ colEnd: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
              </div>
            )}

            {(activeItem.kindHint === 'text' || activeItem.kindHint === 'markdown' || activeItem.kindHint === 'docx') && (
              <div className="grid grid-cols-2 gap-3">
                <Field
                  label={
                    activeItem.kindHint === 'docx'
                      ? `起始段落（总 ${preview?.rowCount ?? '?'}）`
                      : `起始行（总 ${preview?.rowCount ?? '?'}）`
                  }
                  htmlFor="mc-att-l-start"
                >
                  <input
                    id="mc-att-l-start"
                    type="number"
                    min={1}
                    className={inputClass}
                    value={slice.lineStart ?? 1}
                    onChange={(e) => updateSlice({ lineStart: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
                <Field label={activeItem.kindHint === 'docx' ? '结束段落' : '结束行'} htmlFor="mc-att-l-end">
                  <input
                    id="mc-att-l-end"
                    type="number"
                    min={1}
                    className={inputClass}
                    value={slice.lineEnd ?? 40}
                    onChange={(e) => updateSlice({ lineEnd: parsePositiveInt(e.target.value) ?? 1 })}
                  />
                </Field>
              </div>
            )}

            {rangeError && <p className="text-xs text-danger">{rangeError}</p>}

            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <span className="text-xs text-muted-foreground">
                当前选取：{formatSliceSummary(activeItem.kindHint, slice)}
              </span>
              {onRequestSendPreview && activeItem.status === 'ready' && (
                <button
                  type="button"
                  disabled={Boolean(rangeError) || loadingPreview}
                  onClick={() => onRequestSendPreview(activeItem.localId, slice)}
                  className={buttonClass('tonal', 'sm')}
                >
                  {loadingPreview ? '计算预算中…' : '查看发送内容'}
                </button>
              )}
            </div>
          </section>

          {/* Target Model & Vision Gate */}
          <section className="space-y-2 rounded-card border border-border bg-surface p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-sm font-medium text-foreground">
                目标模型：{targetModel?.displayName ?? '未选择'}
              </span>
              {isImage && (
                <Badge variant={visionError ? 'danger' : 'success'}>
                  {visionError ? '图像能力未验证 / 不支持' : '已验证图像输入'}
                </Badge>
              )}
            </div>
            {visionError && (
              <p className="text-xs text-danger">{visionError}</p>
            )}
            {sendPreview && (
              <div className="space-y-2 pt-1 text-xs">
                <div className="flex flex-wrap items-center gap-2">
                  <Badge variant={sendPreview.overBudget ? 'danger' : 'success'}>
                    {sendPreview.overBudget ? (
                      <>
                        <WarningCircle className={iconSize.xs} />
                        超出预算（请缩小范围）
                      </>
                    ) : (
                      <>
                        <CheckCircle className={iconSize.xs} />
                        在预算内
                      </>
                    )}
                  </Badge>
                  <span className="text-muted-foreground">
                    预估 {sendPreview.estimatedTokens} / 预算 {sendPreview.budgetLimitTokens} tokens ·{' '}
                    {formatBytes(sendPreview.totalBytes)}
                  </span>
                </div>
                {sendPreview.blockedReason && (
                  <p className="rounded-control border border-danger-border bg-danger-soft px-2.5 py-2 text-danger">
                    {sendPreview.blockedReason}
                  </p>
                )}
                {sendPreview.slices.some((s) => s.text) && (
                  <pre className="select-text max-h-40 overflow-auto rounded-control border border-border bg-tonal p-2.5 font-mono whitespace-pre-wrap text-foreground">
                    {sendPreview.slices
                      .map((s) => s.text)
                      .filter(Boolean)
                      .join('\n\n')}
                  </pre>
                )}
              </div>
            )}
          </section>
        </div>

        <footer className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
          <button type="button" onClick={onClose} className={buttonClass('ghost', 'sm')}>
            取消
          </button>
          <button
            type="button"
            disabled={
              Boolean(rangeError) ||
              Boolean(visionError) ||
              Boolean(sendPreview?.overBudget) ||
              Boolean(sendPreview?.blockedReason)
            }
            onClick={handleSave}
            className={buttonClass('primary', 'sm')}
          >
            确定
          </button>
        </footer>
          <div ref={setPortalEl} />
          </OverlayPortalProvider>
        </motion.div>
      )}
    </AnimatedModalShell>
  )
}
