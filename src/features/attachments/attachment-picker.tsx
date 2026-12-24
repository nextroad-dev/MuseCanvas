import {
  useCallback,
  useRef,
  useState,
  type ClipboardEvent,
  type DragEvent,
  type ReactNode,
} from 'react'
import { AnimatePresence, motion } from 'motion/react'
import {
  Eye,
  FileCsv,
  FileDoc,
  FilePdf,
  PaperclipIcon,
  FileText,
  FileXls,
  Image as ImageIcon,
  WarningCircle,
  X,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { controlSquare, iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { pillChipVariants, TRANSITION_FAST } from '@/lib/motion'
import {
  ACCEPTED_INPUT_EXTENSIONS,
  formatAssetKindLabel,
  formatBytes,
  formatSliceSummary,
  validateAttachmentBatch,
  type FileBatchRejection,
} from './attachment-helpers'
import type { AssetKind, StagedAttachment } from './types'

function kindIcon(kind: AssetKind): ReactNode {
  switch (kind) {
    case 'image':
      return <ImageIcon className={iconSize.xs} weight="duotone" />
    case 'csv':
      return <FileCsv className={iconSize.xs} weight="duotone" />
    case 'pdf':
      return <FilePdf className={iconSize.xs} weight="duotone" />
    case 'xlsx':
      return <FileXls className={iconSize.xs} weight="duotone" />
    case 'docx':
      return <FileDoc className={iconSize.xs} weight="duotone" />
    default:
      return <FileText className={iconSize.xs} weight="duotone" />
  }
}

export interface AttachmentPickerButtonProps {
  disabled?: boolean
  onFilesSelected: (files: File[]) => void
  onFilesRejected?: (rejected: FileBatchRejection[], batchError: string | null) => void
  size?: 'sm' | 'composer'
  className?: string
  label?: string
}

/** Compact file-add button opening a native `<input type="file">` with client preflight limits. */
export function AttachmentPickerButton({
  disabled = false,
  onFilesSelected,
  onFilesRejected,
  size = 'sm',
  className,
  label = '添加附件',
}: AttachmentPickerButtonProps) {
  const inputRef = useRef<HTMLInputElement | null>(null)

  return (
    <>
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
        type="button"
        disabled={disabled}
        title={label}
        aria-label={label}
        onClick={() => inputRef.current?.click()}
        className={
          size === 'composer'
            ? cn(
                'composer-ghost-control inline-flex shrink-0 items-center justify-center rounded-popover text-muted-foreground motion-press hover:text-foreground active:bg-tonal-active disabled:cursor-not-allowed disabled:opacity-(--opacity-disabled)',
                controlSquare.composer,
                className,
              )
            : cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0', className)
        }
      >
        <PaperclipIcon className={iconSize.sm} aria-hidden="true" />
      </button>
    </>
  )
}

export interface AttachmentDropzoneProps {
  disabled?: boolean
  onFilesAccepted: (files: File[], rejected: FileBatchRejection[], batchError: string | null) => void
  children: ReactNode
  className?: string
}

/** Wraps the composer to accept drag-and-drop and clipboard image/file paste cleanly. */
export function AttachmentDropzone({
  disabled = false,
  onFilesAccepted,
  children,
  className,
}: AttachmentDropzoneProps) {
  const [dragging, setDragging] = useState(false)
  const depthRef = useRef(0)

  const handleFiles = useCallback(
    (rawFiles: File[]) => {
      if (disabled || rawFiles.length === 0) return
      const validation = validateAttachmentBatch(
        rawFiles.map((f) => ({ name: f.name, size: f.size, type: f.type })),
      )
      if (validation.batchError) {
        onFilesAccepted([], validation.rejected, validation.batchError)
        return
      }
      const acceptedNames = new Set(validation.accepted.map((a) => `${a.name}:${a.size}`))
      const acceptedFiles = rawFiles.filter((f) => acceptedNames.has(`${f.name}:${f.size}`))
      onFilesAccepted(acceptedFiles, validation.rejected, null)
    },
    [disabled, onFilesAccepted],
  )

  const onDragEnter = (e: DragEvent<HTMLDivElement>) => {
    if (disabled || !e.dataTransfer.types.includes('Files')) return
    e.preventDefault()
    depthRef.current += 1
    setDragging(true)
  }

  const onDragOver = (e: DragEvent<HTMLDivElement>) => {
    if (disabled || !e.dataTransfer.types.includes('Files')) return
    e.preventDefault()
    e.dataTransfer.dropEffect = 'copy'
  }

  const onDragLeave = (e: DragEvent<HTMLDivElement>) => {
    if (!dragging) return
    e.preventDefault()
    depthRef.current = Math.max(0, depthRef.current - 1)
    if (depthRef.current === 0) setDragging(false)
  }

  const onDrop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault()
    depthRef.current = 0
    setDragging(false)
    const dropped = Array.from(e.dataTransfer.files)
    if (dropped.length > 0) handleFiles(dropped)
  }

  const onPaste = (e: ClipboardEvent<HTMLDivElement>) => {
    if (disabled) return
    const plainText = e.clipboardData.getData('text/plain')
    const seen = new Set<string>()
    const pastedFiles: File[] = []
    const pushFile = (file: File | null) => {
      if (!file) return
      const key = `${file.name}:${file.size}:${file.type}:${file.lastModified}`
      if (seen.has(key)) return
      seen.add(key)
      pastedFiles.push(file)
    }

    for (const file of Array.from(e.clipboardData.files)) {
      pushFile(file)
    }
    for (const item of Array.from(e.clipboardData.items ?? [])) {
      if (item.kind === 'file') {
        pushFile(item.getAsFile())
      }
    }

    if (pastedFiles.length > 0) {
      // Never swallow rich/plain text paste when the clipboard also carries text.
      if (!plainText) {
        e.preventDefault()
      }
      handleFiles(pastedFiles)
    }
  }

  return (
    <div
      onDragEnter={onDragEnter}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
      onPaste={onPaste}
      className={cn('relative', className)}
    >
      {children}
      <AnimatePresence>
        {dragging && (
          <motion.div
            key="dropzone-overlay"
            aria-live="polite"
            initial={{ opacity: 0, scale: 0.98 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.98 }}
            transition={TRANSITION_FAST}
            className="pointer-events-none absolute inset-0 z-(--z-index-overlay) flex items-center justify-center rounded-card border border-dashed border-border-focus bg-primary-soft/90 text-sm font-medium text-foreground"
          >
            松开添加附件
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  )
}

export interface StagedAttachmentStripProps {
  items: readonly StagedAttachment[]
  visionBlockedReason?: string | null
  onPreview: (localId: string) => void
  onToggleSend: (localId: string, send: boolean) => void
  onCancelParse?: (localId: string) => void
  onRemove: (localId: string) => void
  onOpenSendBudget?: () => void
  className?: string
}

/** Inline chip strip inside the composer showing parse state, explicit slice scope, and sendability. */
export function StagedAttachmentStrip({
  items,
  visionBlockedReason = null,
  onPreview,
  onToggleSend,
  onCancelParse,
  onRemove,
  onOpenSendBudget,
  className,
}: StagedAttachmentStripProps) {
  if (items.length === 0) return null

  const readyCount = items.filter((i) => i.status === 'ready').length
  const sendableCount = items.filter(
    (i) => i.status === 'ready' && i.selectedForSend && i.selectedSlice !== null,
  ).length

  return (
    <div className={cn('space-y-2', className)}>
      <div className="flex flex-wrap items-center gap-1.5">
        <AnimatePresence initial={false}>
          {items.map((item) => {
            const isReady = item.status === 'ready'
            const isSending = isReady && item.selectedForSend && item.selectedSlice !== null
            return (
              <motion.div
                key={item.localId}
                layout
                variants={pillChipVariants}
                initial="initial"
                animate="animate"
                exit="exit"
                className={cn(
                  'flex max-w-full items-center gap-1.5 rounded-control border px-2 py-1 text-xs transition-colors',
                  item.status === 'error' || item.status === 'unsupported'
                    ? 'border-danger-border bg-danger-soft text-danger'
                    : isSending
                      ? 'border-border-control bg-surface text-foreground'
                      : 'border-border bg-tonal text-muted-foreground',
                )}
              >
              {item.kindHint === 'image' && item.preview?.imageDataUrl ? (
                <img
                  src={item.preview.imageDataUrl}
                  alt={item.fileName}
                  className="size-[24px] shrink-0 rounded-control border border-border object-cover"
                />
              ) : (
                <span className="shrink-0">{kindIcon(item.kindHint)}</span>
              )}
              <span className="max-w-40 truncate font-medium text-foreground" title={item.fileName}>
                {item.fileName}
              </span>
              <span className="shrink-0 text-muted-foreground">{formatBytes(item.sizeBytes)}</span>

              {item.kindHint === 'image' && isSending && visionBlockedReason && (
                <span title={visionBlockedReason} className="inline-flex">
                  <Badge variant="warning" className="max-w-44 truncate">
                    <WarningCircle className={iconSize.xs} />
                    当前模型不支持识图
                  </Badge>
                </span>
              )}

              {item.status === 'parsing' && (
                <>
                  <Badge variant="info">解析中…</Badge>
                  {onCancelParse && (
                    <button
                      type="button"
                      onClick={() => onCancelParse(item.localId)}
                      className="rounded-control px-1 text-muted-foreground hover:bg-tonal-hover hover:text-foreground"
                    >
                      取消
                    </button>
                  )}
                </>
              )}

              {item.status === 'unsupported' && (
                <Badge variant="warning">
                  <WarningCircle className={iconSize.xs} />
                  需转图片或解密
                </Badge>
              )}

              {item.status === 'error' && (
                <Badge variant="danger" className="max-w-48 truncate">
                  {item.error ?? '解析失败'}
                </Badge>
              )}

              {isReady && (
                <>
                  <button
                    type="button"
                    onClick={() => onToggleSend(item.localId, !item.selectedForSend)}
                    className={cn(
                      'rounded-pill px-1.5 py-0.5 text-xs font-medium transition-colors',
                      isSending
                        ? 'bg-primary text-on-primary'
                        : 'bg-neutral-soft text-neutral-status hover:bg-tonal-active',
                    )}
                    title={isSending ? '本次发送将包含此附件' : '仅本地预览，点击设为发送'}
                  >
                    {isSending ? '发送' : '仅预览'}
                  </button>
                  <span
                    className="max-w-36 truncate text-muted-foreground"
                    title={formatSliceSummary(item.kindHint, item.selectedSlice)}
                  >
                    {formatSliceSummary(item.kindHint, item.selectedSlice)}
                  </span>
                </>
              )}

              <button
                type="button"
                aria-label={`预览 ${item.fileName}（${formatAssetKindLabel(item.kindHint)}）`}
                title="预览与选取范围"
                onClick={() => onPreview(item.localId)}
                className={cn(
                  'inline-flex items-center justify-center rounded-control text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                  controlSquare.xs,
                )}
              >
                <Eye className={iconSize.xs} />
              </button>
              <button
                type="button"
                aria-label={`移除 ${item.fileName}`}
                title="移除附件"
                onClick={() => onRemove(item.localId)}
                className={cn(
                  'inline-flex items-center justify-center rounded-control text-muted-foreground hover:bg-danger-soft hover:text-danger',
                  controlSquare.xs,
                )}
              >
                <X className={iconSize.xs} />
              </button>
              </motion.div>
            )
          })}
        </AnimatePresence>
      </div>

      {readyCount > 0 && onOpenSendBudget && (
        <div className="flex items-center justify-between text-xs text-muted-foreground">
          <span>
            将发送 {sendableCount} / {readyCount} 个附件（按所选范围，超预算会提示缩小）
          </span>
          <button
            type="button"
            onClick={onOpenSendBudget}
            className="font-medium text-foreground underline-offset-2 hover:underline"
          >
            查看发送内容
          </button>
        </div>
      )}
    </div>
  )
}
