import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ArrowClockwiseIcon, DownloadSimpleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ArtifactDocument, ArtifactPreviewRegistration, WebAppPreviewRegistration } from '@/lib/contract'
import { useStore } from '@/state/store'
import { WebAppFileBrowser } from './file-browser'
import { WebAppImportButton } from './import-button'
import { watchWebAppExpiry } from './expiry'
import { formatWebAppBytes, parseWebAppManifest, readableWebAppFiles, webAppError } from './manifest'

interface WebAppViewProps {
  artifact: ArtifactDocument
  filesMode?: boolean
  onViewFiles?: () => void
  onSelectArtifact?: (doc: ArtifactDocument) => void
  /** Historical / proposal / compare views must not offer reimport over the current version. */
  readOnly?: boolean
  /** Hidden split panes must not keep running imported scripts. */
  previewActive?: boolean
}

export function WebAppArtifactView(props: WebAppViewProps) {
  const { artifact } = props
  return <WebAppVersionView key={`${artifact.conversationId}:${artifact.id}:${artifact.versionId}`} {...props} />
}

function WebAppVersionView({ artifact, filesMode = false, onViewFiles, onSelectArtifact, readOnly = true, previewActive = true }: WebAppViewProps) {
  const strictOffline = useStore((state) => state.strictOffline)
  const offlinePreviewBlocked = useStore((state) => state.strictOffline || state.webappPreviewOfflineBlocked)
  const parsed = useMemo(() => parseWebAppManifest(artifact.content), [artifact.content])
  const files = useMemo(() => parsed.ok ? parsed.value.files : readableWebAppFiles(artifact.content), [parsed, artifact.content])
  const [localFiles, setLocalFiles] = useState(false)
  const [attempt, setAttempt] = useState(0)
  const root = useRef<HTMLDivElement>(null)
  const focusRequested = useRef(false)
  const showFiles = filesMode || localFiles
  const viewFiles = () => {
    focusRequested.current = true
    if (onViewFiles) onViewFiles(); else setLocalFiles(true)
  }
  useEffect(() => {
    if (!focusRequested.current) return
    focusRequested.current = false
    const target = showFiles ? root.current?.querySelector<HTMLElement>('nav [aria-current="true"]') ?? root.current?.querySelector<HTMLElement>('nav') : root.current
    target?.focus()
  }, [showFiles])
  return (
    <div ref={root} role="region" aria-label={`${artifact.title} · 产物 v${artifact.versionNumber}`} tabIndex={-1} className="@container flex h-full min-h-0 min-w-0 flex-col bg-surface text-foreground outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-tonal/30 px-3 py-2 text-xs">
        <div className="min-w-0">
          <p className="font-medium">产物文件·只读</p>
          <p className="mt-0.5 break-all text-muted-foreground">导入版本 v{artifact.versionNumber} · {files.length} 个文件{parsed.ok ? ` · 入口 ${parsed.value.entryPoint}` : ''}</p>
          {parsed.ok && <details className="mt-1 min-w-0 text-muted-foreground">
            <summary className="cursor-pointer rounded-control focus-visible:ring-2 focus-visible:ring-ring">产物信息</summary>
            <dl className="mt-2 grid min-w-0 grid-cols-[auto_1fr] gap-x-3 gap-y-1">
              <dt>来源</dt><dd className="min-w-0 break-words">导入 dist（不含源工程，未执行构建）</dd>
              <dt>总大小</dt><dd>{formatWebAppBytes(files.reduce((total, file) => total + file.sizeBytes, 0))}</dd>
              <dt>产物指纹</dt><dd className="min-w-0 font-mono break-all">{parsed.value.treeHash}</dd>
            </dl>
            <p className="mt-2 break-words">显示的是此导入版本的冻结产物，不依赖原目录。重新预览或切换产物会重置页面交互状态。</p>
          </details>}
        </div>
        <div className="flex min-w-0 max-w-full flex-wrap items-center gap-1">
          {!readOnly && onSelectArtifact && <WebAppImportButton conversationId={artifact.conversationId} artifactId={artifact.id} baseVersionId={artifact.versionId} title={artifact.title} onImported={onSelectArtifact} />}
          <WebAppExportButton artifact={artifact} />
        </div>
      </div>
      {!parsed.ok && <p role="alert" className="shrink-0 break-words border-b border-border bg-warning-soft px-3 py-2 text-xs text-warning">{parsed.error}</p>}
      {showFiles ? (
        <>
          {localFiles && !filesMode && <button type="button" onClick={() => { focusRequested.current = true; setLocalFiles(false) }} className={buttonClass('ghost', 'sm', 'self-start')}>返回产物预览</button>}
          <div className="min-h-0 min-w-0 flex-1 overflow-hidden"><WebAppFileBrowser artifact={artifact} files={files} entryPoint={parsed.ok ? parsed.value.entryPoint : undefined} /></div>
        </>
      ) : offlinePreviewBlocked ? (
        <div className="flex min-h-0 flex-1 flex-col items-start gap-3 overflow-auto p-4 text-xs">
          <p role="status" className="rounded-control bg-warning-soft p-3 text-warning">{strictOffline ? '严格离线模式已停用网页产物预览；仅文件浏览和导出可用。' : '已请求严格离线，产物预览已停用；原生离线策略尚未确认，仍可浏览文件和导出。'}</p>
          <button type="button" onClick={viewFiles} className={buttonClass('tonal', 'sm')}>浏览产物文件</button>
        </div>
      ) : parsed.ok && previewActive ? (
        <WebAppPreview key={attempt} artifact={artifact} onRetry={() => setAttempt((value) => value + 1)} onViewFiles={viewFiles} />
      ) : (
        <div className="p-4 text-xs"><button type="button" onClick={viewFiles} className={buttonClass('tonal', 'sm')}>浏览产物文件</button></div>
      )}
    </div>
  )
}

function previewUrlAllowed(registration: ArtifactPreviewRegistration): boolean {
  try {
    const url = new URL(registration.url)
    if (!/^[a-zA-Z0-9_-]+$/.test(registration.id) || url.username || url.password || url.port || url.search || url.hash
      || url.pathname !== `/webapp/${registration.id}/index.html`) return false
    if (url.protocol === 'musecanvas-artifact:') return url.hostname === 'localhost'
    return (url.protocol === 'http:' || url.protocol === 'https:') && url.hostname === 'musecanvas-artifact.localhost'
  } catch { return false }
}

/** Own registration per mount/attempt; neither HTML registration nor srcDoc is a fallback. */
function WebAppPreview({ artifact, onRetry, onViewFiles }: { artifact: ArtifactDocument; onRetry: () => void; onViewFiles: () => void }) {
  const [registration, setRegistration] = useState<WebAppPreviewRegistration | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loaded, setLoaded] = useState(false)
  const [slow, setSlow] = useState(false)
  const [cancelled, setCancelled] = useState(false)
  const dispose = useRef<(() => void) | null>(null)
  const nativeGateError = error?.startsWith('webappPreviewUnavailable:') ?? false
  const expire = useCallback(() => {
    dispose.current?.()
    setRegistration(null)
    setLoaded(false)
    setError('产物预览注册已过期，已停止此预览；请重新预览或浏览文件。重新预览会重置页面交互状态。')
  }, [])

  useEffect(() => {
    let disposed = false
    let registrationId: string | null = null
    const release = (id: string) => { void api.artifactWebappPreviewRelease(id).catch(() => {}) }
    dispose.current = () => {
      disposed = true
      if (registrationId) { release(registrationId); registrationId = null }
    }
    void Promise.resolve().then(async () => {
      if (disposed) return
      const result = await api.artifactWebappPreviewRegister(artifact.conversationId, artifact.id, artifact.versionId)
      if (disposed) { release(result.id); return }
      registrationId = result.id
      if (!previewUrlAllowed(result)) throw new Error('原生预览返回了不受支持的隔离地址；已拒绝加载。仍可浏览文件和导出。')
      // Webapp registrations need an explicit native deadline; never guess a TTL
      // from the legacy HTML registration DTO or leave loaded scripts running forever.
      const expiresAt = 'expiresAt' in result ? result.expiresAt : undefined
      if (typeof expiresAt !== 'number' || !Number.isSafeInteger(expiresAt)) throw new Error('原生预览未提供有效期，已拒绝加载；仍可浏览文件和导出。')
      if (expiresAt <= Date.now()) throw new Error('产物预览注册已过期；请重新预览或浏览文件。')
      setRegistration({ ...result, expiresAt })
    }).catch((reason: unknown) => {
      if (disposed) return
      if (registrationId) { release(registrationId); registrationId = null }
      setError(webAppError(reason, '原生隔离验证尚未完成，当前仅文件浏览和导出'))
    })
    return () => { dispose.current?.() }
  }, [artifact.conversationId, artifact.id, artifact.versionId])

  useEffect(() => {
    if (!registration) return
    return watchWebAppExpiry(registration.expiresAt, expire)
  }, [registration, expire])

  useEffect(() => {
    if (loaded || error || cancelled) return
    const timer = window.setTimeout(() => setSlow(true), 8000)
    return () => window.clearTimeout(timer)
  }, [loaded, error, cancelled])

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-1.5 text-xs">
        <span role="status" className="text-muted-foreground">{error ? '产物预览不可用' : cancelled ? '已取消预览' : loaded ? '预览文档已加载；资源与业务功能未检查' : slow ? '仍在等待产物预览…' : '正在注册并加载隔离预览…'}</span>
        <div className="flex items-center gap-1">
          {!loaded && !error && !cancelled && <button type="button" onClick={() => { dispose.current?.(); setRegistration(null); setCancelled(true) }} className={buttonClass('ghost', 'sm')}>取消预览</button>}
          <button type="button" onClick={onRetry} title="重新预览会重置页面交互状态" className={buttonClass('ghost', 'sm')}><ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />重新预览</button>
        </div>
      </div>
      {error || cancelled ? (
        <div className="flex flex-col items-start gap-3 overflow-auto p-4 text-xs">
          {error && <p role="alert" className="w-full break-words rounded-control bg-warning-soft p-3 text-warning">{nativeGateError ? '原生隔离验证尚未完成，当前仅文件浏览和导出。' : error}</p>}
          {nativeGateError && <details className="w-full min-w-0 text-muted-foreground"><summary className="cursor-pointer">查看预览限制详情</summary><p className="mt-2 break-words">{error?.replace(/^webappPreviewUnavailable:\s*/, '')}</p></details>}
          <p className="text-muted-foreground">为保护应用，不会在主窗口中执行站点或绕过原生隔离。默认只支持相对 base 与 hash 路由；根路径及 history 路由未承诺兼容。</p>
          <button type="button" onClick={onViewFiles} className={buttonClass('tonal', 'sm')}>浏览产物文件</button>
        </div>
      ) : registration ? (
        <iframe
          title={`${artifact.title} · 产物预览 v${artifact.versionNumber}`}
          src={registration.url} sandbox="allow-scripts" referrerPolicy="no-referrer"
          className="min-h-0 w-full flex-1 border-0 bg-surface"
          onLoad={() => { if (registration.expiresAt <= Date.now()) expire(); else setLoaded(true) }}
          onErrorCapture={() => { dispose.current?.(); setRegistration(null); setError('产物预览文档加载失败；请重试或浏览文件。') }}
        />
      ) : <div className="min-h-0 flex-1" aria-busy="true" />}
    </div>
  )
}

function WebAppExportButton({ artifact }: { artifact: ArtifactDocument }) {
  const [open, setOpen] = useState(false)
  const [acknowledged, setAcknowledged] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const active = useRef(false)
  const inFlight = useRef(false)
  useEffect(() => { active.current = true; return () => { active.current = false } }, [])
  const close = useCallback(() => { if (!inFlight.current) setOpen(false) }, [])
  const runExport = async () => {
    if (!acknowledged || inFlight.current) return
    inFlight.current = true
    setBusy(true)
    setError(null)
    try {
      const name = `${artifact.title.replace(/[\\/:*?"<>|\u0000-\u001f]/g, '_')}-v${artifact.versionNumber}-runnable.zip`
      const selected = await api.artifactPickExportPath(name, 'zip')
      if (!selected || !active.current) return
      const result = await api.artifactWebappExport(artifact.conversationId, artifact.id, artifact.versionId, selected.path, selected.overwriteConfirmed)
      if (!active.current) return
      setNotice(`已导出至 ${result.path}${result.warnings.length ? `；${result.warnings.join('；')}` : ''}`)
      setOpen(false)
    } catch (reason) {
      if (active.current) setError(webAppError(reason, '站点包导出失败，请重试'))
    } finally {
      inFlight.current = false
      if (active.current) setBusy(false)
    }
  }
  return (
    <>
      <button type="button" onClick={() => { setOpen(true); setAcknowledged(false); setError(null) }} className={buttonClass('ghost', 'sm')}><DownloadSimpleIcon className={iconSize.sm} aria-hidden="true" />导出可运行站点 ZIP</button>
      {notice && <span role="status" className="max-w-full text-xs break-all text-muted-foreground">{notice}</span>}
      <ConfirmDialog open={open} title="导出可运行站点包" description={`导出当前显示的 v${artifact.versionNumber} 完整产物文件。此 ZIP 保留可运行脚本，不是“安全静态副本”。不要运行不信任的站点包。`} confirmLabel={busy ? '正在导出…' : '选择位置并导出'} confirmVariant="primary" confirmDisabled={busy || !acknowledged} onConfirm={() => void runExport()} onCancel={close}>
        <label className="flex items-start gap-2 text-xs text-foreground"><input type="checkbox" checked={acknowledged} disabled={busy} onChange={(event) => setAcknowledged(event.target.checked)} className="mt-0.5 accent-accent" />我理解此站点包包含可运行脚本，导出不代表通过安全审查。</label>
        {error && <p role="alert" className="mt-2 break-words text-xs text-danger">{error}</p>}
      </ConfirmDialog>
    </>
  )
}
