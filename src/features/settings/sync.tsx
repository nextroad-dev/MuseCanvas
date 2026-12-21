/**
 * Opt-in client-side E2E encrypted cross-device sync panel (F08).
 * Disabled by default (zero uploads); requires explicit HTTPS endpoint, device pairing,
 * explicit per-project checkboxes (default none selected), per-project scope preview,
 * strict offline pause, dual-version conflict preservation, and confirmed remote deletion.
 */
import { useEffect, useState } from 'react'
import { CheckIcon, ShieldCheckIcon, WarningCircleIcon, XIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ProjectSummary, SyncConfig, SyncScopePreview, SyncState } from '@/lib/contract'

export function CrossDeviceSyncPanel() {
  const [projects, setProjects] = useState<ProjectSummary[]>([])
  const [config, setConfig] = useState<SyncConfig>({
    enabled: false,
    endpoint: null,
    projectIds: [],
    pairedDeviceId: null,
  })
  const [endpoint, setEndpoint] = useState('')
  const [deviceId, setDeviceId] = useState('')
  const [pairingSecret, setPairingSecret] = useState('')
  const [scopePreview, setScopePreview] = useState<SyncScopePreview | null>(null)
  const [deleteObjectId, setDeleteObjectId] = useState('')
  const [deleteReceiptId, setDeleteReceiptId] = useState('')
  const [deleteNotice, setDeleteNotice] = useState<string | null>(null)
  const [state, setState] = useState<SyncState | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    void api.syncConfigGet().then((cfg) => {
      setConfig(cfg)
      setEndpoint(cfg.endpoint ?? '')
      setDeviceId(cfg.pairedDeviceId ?? '')
    })
    void api
      .projectList()
      .then(setProjects)
      .catch(() => {})
  }, [])

  const toggleProject = (projectId: string, checked: boolean) => {
    setConfig((prev) => ({
      ...prev,
      projectIds: checked
        ? Array.from(new Set([...prev.projectIds, projectId]))
        : prev.projectIds.filter((id) => id !== projectId),
    }))
  }

  const handlePreviewScope = async () => {
    setError(null)
    const targetProjectId = config.projectIds[0]
    if (!targetProjectId) {
      setError('请先勾选至少一个要同步的项目后再预览同步清单')
      return
    }
    try {
      const preview = await api.syncPreviewScope(targetProjectId, [], true)
      setScopePreview(preview)
    } catch (e) {
      setError(e instanceof Error ? e.message : '预览同步范围失败')
    }
  }

  const handleConfirmRemoteDelete = async () => {
    if (!deleteObjectId.trim()) return
    const targetProjectId = config.projectIds[0]
    if (!targetProjectId) {
      setError('请先勾选对应同步项目再执行远端删除确认')
      return
    }
    setError(null)
    setDeleteNotice(null)
    try {
      const res = await api.syncConfirmRemoteDelete(
        targetProjectId,
        deleteObjectId.trim(),
        true,
        deleteReceiptId.trim() || null,
      )
      setDeleteNotice(
        res.remoteConfirmed
          ? `远端对象 ${res.objectId} 删除回执已核验 (${res.receiptId ?? 'ok'})`
          : '警告：无法核验远端删除回执，可能存在残留',
      )
    } catch (e) {
      setError(e instanceof Error ? e.message : '远端删除确认失败')
    }
  }

  const handleEnable = async () => {
    setError(null)
    if (config.projectIds.length === 0) {
      setError('默认不选任何项目，请先勾选至少一个项目后再启用同步')
      return
    }
    try {
      const next = await api.syncEnable(
        endpoint,
        config.projectIds,
        deviceId,
        null,
        true,
        true,
        pairingSecret.trim() || null,
      )
      setConfig(next)
      setPairingSecret('')
    } catch (e) {
      setError(e instanceof Error ? e.message : '启用同步失败')
    }
  }

  const handleRun = async () => {
    setError(null)
    try {
      const s = await api.syncRunOnce()
      setState(s)
    } catch (e) {
      setError(e instanceof Error ? e.message : '同步执行失败')
    }
  }

  const handleRevoke = async () => {
    const next = await api.syncDisableAndRevoke()
    setConfig(next)
    setState(null)
  }

  return (
    <section aria-label="自选跨设备加密同步" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-4 text-xs">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <ShieldCheckIcon className={iconSize.sm} aria-hidden="true" />
          <div>
            <h3 className="m-0 text-sm font-medium text-foreground">端到端加密跨设备同步（默认关闭）</h3>
            <p className="m-0 text-muted-foreground">
              仅同步获选项目内勾选的作品版本、依赖资源与画布；默认排除聊天、原文来源、记忆、日志与凭据；严格离线优先级高于同步。
            </p>
          </div>
        </div>
        {config.enabled && (
          <button type="button" onClick={() => void handleRevoke()} className={buttonClass('tonal', 'sm')}>
            <XIcon className={iconSize.xs} aria-hidden="true" />
            停用并撤销令牌
          </button>
        )}
      </div>

      {error && (
        <div role="alert" className="flex items-center gap-1.5 rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          {error}
        </div>
      )}

      <div className="flex flex-col gap-1.5 rounded-control border border-border/70 bg-tonal/30 p-2.5">
        <span className="font-medium text-foreground">
          选择要同步的项目（默认不选，已选 {config.projectIds.length} 个）
        </span>
        {projects.length === 0 ? (
          <span className="text-muted-foreground">当前工作区暂无可同步项目，请先在「项目」中创建项目。</span>
        ) : (
          <div className="flex flex-wrap gap-2">
            {projects.map((p) => {
              const checked = config.projectIds.includes(p.project.id)
              return (
                <label key={p.project.id} className="inline-flex items-center gap-1.5 rounded-sm bg-surface px-2 py-1 text-foreground">
                  <input
                    type="checkbox"
                    checked={checked}
                    onChange={(e) => toggleProject(p.project.id, e.target.checked)}
                  />
                  {p.project.name}
                </label>
              )
            })}
          </div>
        )}
      </div>

      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        <input
          type="url"
          value={endpoint}
          onChange={(e) => setEndpoint(e.target.value)}
          placeholder="自定义 HTTPS 同步端点 (https://...)"
          className="rounded-control border border-border bg-tonal/50 px-2.5 py-1 text-foreground"
        />
        <input
          type="text"
          value={deviceId}
          onChange={(e) => setDeviceId(e.target.value)}
          placeholder="已配对设备标识"
          className="rounded-control border border-border bg-tonal/50 px-2.5 py-1 text-foreground"
        />
        <input
          type="password"
          value={pairingSecret}
          onChange={(e) => setPairingSecret(e.target.value)}
          placeholder="配对密钥（新设备共享，≥12 字符；已有设备留空保留原密钥）"
          className="rounded-control border border-border bg-tonal/50 px-2.5 py-1 text-foreground"
        />
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={config.projectIds.length === 0}
          onClick={() => void handlePreviewScope()}
          className={buttonClass('tonal', 'sm')}
        >
          预览同步清单
        </button>
        <button
          type="button"
          disabled={config.projectIds.length === 0}
          onClick={() => void handleEnable()}
          className={buttonClass('primary', 'sm')}
        >
          <CheckIcon className={iconSize.xs} aria-hidden="true" />
          {config.enabled ? '更新同步配置' : '启用加密同步'}
        </button>
        {config.enabled && (
          <button type="button" onClick={() => void handleRun()} className={buttonClass('tonal', 'sm')}>
            立即同步一次
          </button>
        )}
      </div>

      {scopePreview && (
        <div className="rounded-control border border-border/70 bg-tonal/40 p-2 text-muted-foreground">
          待同步作品版本：{scopePreview.includedVersions.length} · 排除敏感类别：{scopePreview.excludedCategories.join('、') || '默认全排除'}
          {scopePreview.missingDependencies.length > 0 && (
            <div className="mt-1 text-warning">缺少依赖：{scopePreview.missingDependencies.join(', ')}</div>
          )}
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2 border-t border-border/60 pt-2">
        <input
          type="text"
          value={deleteObjectId}
          onChange={(e) => setDeleteObjectId(e.target.value)}
          placeholder="远端对象 ID"
          className="rounded-control border border-border bg-tonal/50 px-2 py-1 text-foreground"
        />
        <input
          type="text"
          value={deleteReceiptId}
          onChange={(e) => setDeleteReceiptId(e.target.value)}
          placeholder="回执 ID（可选）"
          className="rounded-control border border-border bg-tonal/50 px-2 py-1 text-foreground"
        />
        <button type="button" onClick={() => void handleConfirmRemoteDelete()} className={buttonClass('ghost', 'sm')}>
          确认远端删除
        </button>
      </div>

      {deleteNotice && (
        <div role="status" className="rounded-control bg-tonal/50 px-2.5 py-1.5 text-muted-foreground">
          {deleteNotice}
        </div>
      )}

      {state && (
        <div role="status" className="rounded-control bg-tonal/50 px-2.5 py-1.5 text-muted-foreground">
          {state.pausedOffline
            ? '严格离线模式已开启：同步已自动暂停（零外连）'
            : `同步游标：${state.cursor} · 冲突保留双版：${state.conflicts.length} · 已同步对象：${state.syncedObjects}`}
        </div>
      )}
    </section>
  )
}
