import { useCallback, useEffect, useRef, useState } from 'react'
import { FolderOpenIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ArtifactDocument, WebAppImportPreview } from '@/lib/contract'
import { watchWebAppExpiry } from './expiry'
import { formatWebAppBytes, webAppError } from './manifest'

interface ImportProps {
  conversationId: string
  artifactId?: string | null
  baseVersionId?: string | null
  title?: string
  onImported: (doc: ArtifactDocument) => void
}

/** Native directory picking and staging are one backend-authorized operation, never a host path input. */
export function WebAppImportButton({ compact = false, className, ...props }: ImportProps & { compact?: boolean; className?: string }) {
  const [session, setSession] = useState<ImportProps | null>(null)
  useEffect(() => { setSession(null) }, [props.conversationId, props.artifactId, props.baseVersionId])
  const label = props.artifactId ? '重新导入产物' : '导入网页产物'
  const sameTarget = session?.conversationId === props.conversationId
    && session?.artifactId === props.artifactId && session?.baseVersionId === props.baseVersionId
  return (
    <>
      <button
        type="button"
        aria-label={label}
        title={label}
        onClick={() => setSession({ ...props })}
        className={className ?? buttonClass('ghost', 'sm')}
      >
        <FolderOpenIcon className={iconSize.sm} aria-hidden="true" />
        {!compact && label}
      </button>
      {session && sameTarget && <ImportSession {...session} onClose={() => setSession(null)} />}
    </>
  )
}

function ImportSession({ conversationId, artifactId = null, baseVersionId = null, title, onImported, onClose }: ImportProps & { onClose: () => void }) {
  const [preview, setPreview] = useState<WebAppImportPreview | null>(null)
  const [picking, setPicking] = useState(true)
  const [committing, setCommitting] = useState(false)
  const [expired, setExpired] = useState(false)
  const [draftTitle, setDraftTitle] = useState(title ?? '网页产物')
  const [error, setError] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  const active = useRef(false)
  const staged = useRef<string | null>(null)
  const commitInFlight = useRef(false)
  const onCloseRef = useRef(onClose)
  onCloseRef.current = onClose
  const previewLimited = preview !== null && (preview.totalBytes > 32 * 1024 * 1024 || preview.files.some((file) => file.sizeBytes > 16 * 1024 * 1024))
  const discardStaged = useCallback(() => {
    const id = staged.current
    staged.current = null
    if (id) void api.artifactWebappCancelImport(id).catch(() => {})
  }, [])

  useEffect(() => {
    active.current = true
    return () => {
      active.current = false
      // A submitted commit is authoritative; cancelling that same token mid-transaction
      // would misrepresent whether an artifact was published. Other staging is disposable.
      if (staged.current && !commitInFlight.current) {
        discardStaged()
      }
    }
  }, [discardStaged])

  useEffect(() => {
    let cancelled = false
    setPicking(true)
    setError(null)
    setPreview(null)
    setExpired(false)
    // StrictMode replays mount effects in development. Defer only until its
    // synchronous cleanup has run, so one user gesture opens one native picker.
    void Promise.resolve().then(async () => {
      if (cancelled || !active.current) return
      const result = await api.artifactWebappPickImport(conversationId)
      if (cancelled || !active.current) {
        if (result) void api.artifactWebappCancelImport(result.importId).catch(() => {})
        return
      }
      if (!result) { onCloseRef.current(); return }
      staged.current = result.importId
      setPreview(result)
      setPicking(false)
    }).catch((reason: unknown) => {
      if (cancelled || !active.current) return
      setPicking(false)
      setError(webAppError(reason, '网页产物预检失败，请重新选择目录'))
    })
    return () => { cancelled = true }
  }, [conversationId, attempt])

  useEffect(() => {
    if (!preview) return
    return watchWebAppExpiry(preview.expiresAt, () => {
      if (commitInFlight.current) return
      setExpired(true)
      discardStaged()
    })
  }, [preview, discardStaged])

  const cancel = useCallback(() => {
    if (!commitInFlight.current) onCloseRef.current()
  }, [])

  const commit = async () => {
    if (!preview || commitInFlight.current || !draftTitle.trim() || expired) return
    // Timers may be throttled while a native picker or a background window is open.
    if (!Number.isSafeInteger(preview.expiresAt) || preview.expiresAt <= Date.now()) {
      setExpired(true)
      discardStaged()
      return
    }
    commitInFlight.current = true
    setCommitting(true)
    setError(null)
    try {
      const result = await api.artifactWebappCommitImport(conversationId, preview.importId, draftTitle.trim(), artifactId, baseVersionId)
      staged.current = null
      if (!active.current) return
      onImported(result)
      onCloseRef.current()
    } catch (reason) {
      // Native commit capabilities may be single-use even when publication fails.
      // Never keep offering to resubmit a consumed token; require a fresh preflight.
      discardStaged()
      if (!active.current) {
        return
      }
      setPreview(null)
      setError(webAppError(reason, '网页产物导入失败；请重新选择目录或取消'))
    } finally {
      commitInFlight.current = false
      if (active.current) setCommitting(false)
    }
  }

  return (
    <ConfirmDialog
      open
      title={artifactId ? '重新导入网页产物' : '导入网页产物'}
      description="选择已在外部构建好的 dist 目录。只导入产物，不执行构建脚本或安装依赖。"
      confirmLabel={committing ? '正在导入…' : '确认导入'}
      confirmVariant="primary"
      confirmDisabled={picking || committing || !preview || !draftTitle.trim() || expired}
      cancelLabel={committing ? '正在提交，请稍候' : '取消'}
      onConfirm={() => void commit()}
      onCancel={cancel}
    >
      <div className="flex min-w-0 flex-col gap-3 text-xs text-foreground" aria-busy={picking || committing}>
        {picking && <p role="status" className="text-muted-foreground">正在选择目录并预检文件…可取消等待。</p>}
        {preview && (
          <>
            <label className="flex min-w-0 flex-col gap-1.5">
              <span>网页产物标题</span>
              <input aria-label="网页产物标题" value={draftTitle} maxLength={256} disabled={committing} onChange={(event) => setDraftTitle(event.target.value)} className={inputClass} />
            </label>
            <p className="text-muted-foreground">产物文件·只读 · {preview.files.length} 个文件 · {formatWebAppBytes(preview.totalBytes)}</p>
            <p className="break-all">入口：<code>{preview.entryPoint}</code></p>
            <p className="text-muted-foreground">仅承诺相对 base 与 hash 路由；不保证根路径资源或 history 路由。原生隔离验证未完成时，仅文件浏览和导出。</p>
            {previewLimited && <p role="status" className="rounded-control bg-warning-soft p-3 text-warning">此产物超过运行预览限制（单文件 16 MiB 或总量 32 MiB），仅文件浏览和导出。仍可在导入限额内（单文件 20 MiB、总量 100 MiB）确认导入，完整保留文件。</p>}
            <details className="min-w-0 rounded-control border border-border px-3 py-2">
              <summary className="cursor-pointer">查看文件清单（{preview.files.length}）</summary>
              <ul aria-label="导入文件清单" className="mt-2 max-h-40 overflow-auto font-mono">
                {preview.files.map((file) => <li key={file.path} className="flex min-w-0 justify-between gap-2 py-0.5"><span className="break-all">{file.path}</span><span className="shrink-0 text-muted-foreground">{formatWebAppBytes(file.sizeBytes)}</span></li>)}
              </ul>
            </details>
            {preview.warnings.length > 0 && <ul aria-label="导入警告" className="list-inside list-disc rounded-control bg-warning-soft p-3 text-warning">{preview.warnings.map((warning, index) => <li key={index} className="break-words">{warning}</li>)}</ul>}
          </>
        )}
        {expired && <p role="alert" className="text-warning">导入预检已过期，请重新选择目录。</p>}
        {error && <p role="alert" className="break-words text-danger">{error}</p>}
        {!picking && !committing && (error || expired) && (
          <button type="button" className={buttonClass('tonal', 'sm')} onClick={() => {
            discardStaged()
            setAttempt((value) => value + 1)
          }}>重新选择目录</button>
        )}
      </div>
    </ConfirmDialog>
  )
}
