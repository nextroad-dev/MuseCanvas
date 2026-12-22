/**
 * Opt-in client-side E2E encrypted cross-device sync panel (F08).
 * Disabled by default (zero uploads); requires explicit HTTPS endpoint, device pairing,
 * explicit per-project and per-version checkboxes (default none selected), explicit asset/board
 * opt-in, per-project scope preview, strict offline pause, dual-version conflict preservation,
 * and confirmed remote deletion.
 */
import { useCallback, useEffect, useRef, useState } from 'react'
import { CheckIcon, ShieldCheckIcon, WarningCircleIcon, XIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ProjectSummary,
  SyncConfig,
  SyncProjectScopeInput,
  SyncScopePreview,
  SyncState,
} from '@/lib/contract'

interface ProjectVersionChoice {
  artifactId: string
  title: string
  versions: Array<{ id: string; versionNumber: number }>
}

export function CrossDeviceSyncPanel() {
  const [projects, setProjects] = useState<ProjectSummary[]>([])
  const [config, setConfig] = useState<SyncConfig>({
    enabled: false,
    endpoint: null,
    projectIds: [],
    pairedDeviceId: null,
    projectScopes: [],
  })
  const [endpoint, setEndpoint] = useState('')
  const [deviceId, setDeviceId] = useState('')
  const [pairingSecret, setPairingSecret] = useState('')
  const [projectVersions, setProjectVersions] = useState<Record<string, ProjectVersionChoice[]>>({})
  const [selectedVersions, setSelectedVersions] = useState<Record<string, string[]>>({})
  const [includeAssetsByProject, setIncludeAssetsByProject] = useState<Record<string, boolean>>({})
  const [includeBoardByProject, setIncludeBoardByProject] = useState<Record<string, boolean>>({})
  const [scopePreviews, setScopePreviews] = useState<SyncScopePreview[]>([])
  const [deleteProjectId, setDeleteProjectId] = useState('')
  const [deleteObjectId, setDeleteObjectId] = useState('')
  const [deleteNotice, setDeleteNotice] = useState<string | null>(null)
  const [state, setState] = useState<SyncState | null>(null)
  const [error, setError] = useState<string | null>(null)
  const mountedRef = useRef(true)

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])

  const loadProjectVersions = useCallback(async (projectId: string) => {
    try {
      const detail = await api.projectGet(projectId)
      const choices: ProjectVersionChoice[] = []
      for (const art of detail.artifacts ?? []) {
        const history = await api.artifactHistory(art.artifactId)
        choices.push({
          artifactId: art.artifactId,
          title: art.title,
          versions: history.map((v) => ({ id: v.id, versionNumber: v.versionNumber })),
        })
      }
      if (!mountedRef.current) return
      setProjectVersions((prev) => ({ ...prev, [projectId]: choices }))
    } catch (e) {
      if (mountedRef.current) setError(e instanceof Error ? e.message : '加载项目作品版本失败')
    }
  }, [])

  const hydrateConfig = useCallback(
    (cfg: SyncConfig) => {
      setConfig(cfg)
      setEndpoint(cfg.endpoint ?? '')
      setDeviceId(cfg.pairedDeviceId ?? '')
      // Restore persisted per-project scopes (versions/assets/board) so reopening settings never
      // overwrites the server-side scope with empty defaults.
      const scopes = cfg.projectScopes ?? []
      const scopeByProject = new Map(scopes.map((scope) => [scope.projectId, scope]))
      const nextSelected: Record<string, string[]> = {}
      const nextAssets: Record<string, boolean> = {}
      const nextBoard: Record<string, boolean> = {}
      for (const projectId of cfg.projectIds) {
        const scope = scopeByProject.get(projectId)
        nextSelected[projectId] = [...(scope?.selectedVersionIds ?? [])]
        nextAssets[projectId] = Boolean(scope?.includeAssets)
        nextBoard[projectId] = Boolean(scope?.includeBoard)
      }
      for (const scope of scopes) {
        if (!(scope.projectId in nextSelected)) {
          nextSelected[scope.projectId] = [...scope.selectedVersionIds]
          nextAssets[scope.projectId] = Boolean(scope.includeAssets)
          nextBoard[scope.projectId] = Boolean(scope.includeBoard)
        }
      }
      setSelectedVersions(nextSelected)
      setIncludeAssetsByProject(nextAssets)
      setIncludeBoardByProject(nextBoard)
      setDeleteProjectId((prev) =>
        prev && cfg.projectIds.includes(prev) ? prev : (cfg.projectIds[0] ?? ''),
      )
      for (const projectId of cfg.projectIds) {
        void loadProjectVersions(projectId)
      }
    },
    [loadProjectVersions],
  )

  useEffect(() => {
    let cancelled = false
    void api
      .syncConfigGet()
      .then((cfg) => {
        if (!cancelled) hydrateConfig(cfg)
      })
      .catch((e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : '加载同步配置失败')
      })
    void api
      .projectList()
      .then((list) => {
        if (!cancelled) setProjects(list)
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [hydrateConfig])

  const toggleProject = (projectId: string, checked: boolean) => {
    setError(null)
    setConfig((prev) => ({
      ...prev,
      projectIds: checked
        ? Array.from(new Set([...prev.projectIds, projectId]))
        : prev.projectIds.filter((id) => id !== projectId),
    }))
    if (checked) {
      void loadProjectVersions(projectId)
      setSelectedVersions((prev) => ({ ...prev, [projectId]: prev[projectId] ?? [] }))
      setIncludeAssetsByProject((prev) => ({ ...prev, [projectId]: prev[projectId] ?? false }))
      setIncludeBoardByProject((prev) => ({ ...prev, [projectId]: prev[projectId] ?? false }))
      setDeleteProjectId((prev) => prev || projectId)
    } else {
      setScopePreviews((prev) => prev.filter((item) => item.projectId !== projectId))
      setDeleteProjectId((prev) => (prev === projectId ? '' : prev))
    }
  }

  const toggleVersion = (projectId: string, versionId: string, checked: boolean) => {
    setSelectedVersions((prev) => {
      const current = prev[projectId] ?? []
      return {
        ...prev,
        [projectId]: checked
          ? Array.from(new Set([...current, versionId]))
          : current.filter((id) => id !== versionId),
      }
    })
  }

  const selectedVersionIdsFor = (projectId: string) => selectedVersions[projectId] ?? []

  const handlePreviewScope = async () => {
    setError(null)
    if (config.projectIds.length === 0) {
      setError('请先勾选至少一个要同步的项目后再预览同步清单')
      return
    }
    try {
      const previews = await Promise.all(
        config.projectIds.map((projectId) =>
          api.syncPreviewScope(
            projectId,
            selectedVersionIdsFor(projectId),
            Boolean(includeBoardByProject[projectId]),
            Boolean(includeAssetsByProject[projectId]),
          ),
        ),
      )
      setScopePreviews(previews)
    } catch (e) {
      setError(e instanceof Error ? e.message : '预览同步范围失败')
    }
  }

  const handleConfirmRemoteDelete = async () => {
    if (!deleteObjectId.trim()) return
    const targetProjectId = deleteProjectId || config.projectIds[0]
    if (!targetProjectId) {
      setError('请先勾选对应同步项目再执行远端删除确认')
      return
    }
    setError(null)
    setDeleteNotice(null)
    try {
      // The client never supplies a receipt; only the backend's own DELETE response can
      // mark the tombstone as remotely verified.
      const res = await api.syncConfirmRemoteDelete(
        targetProjectId,
        deleteObjectId.trim(),
        true,
      )
      setDeleteNotice(
        res.remoteConfirmed && res.receiptId
          ? `远端对象 ${res.objectId} 已由服务端删除确认 (${res.receiptId})`
          : '尚未获得服务端删除确认：已记录本地删除墓碑，远端可能仍有残留，请联网后重试',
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
    const projectScopes: SyncProjectScopeInput[] = config.projectIds.map((projectId) => ({
      projectId,
      selectedVersionIds: selectedVersionIdsFor(projectId),
      includeAssets: Boolean(includeAssetsByProject[projectId]),
      includeBoard: Boolean(includeBoardByProject[projectId]),
    }))
    const hasAnySelection = projectScopes.some(
      (scope) =>
        scope.selectedVersionIds.length > 0 || scope.includeAssets || scope.includeBoard,
    )
    if (!hasAnySelection) {
      setError('请逐项目勾选至少一个要同步的作品版本、依赖资源或画布后再启用')
      return
    }
    try {
      const allSelectedVersions = Array.from(
        new Set(projectScopes.flatMap((scope) => scope.selectedVersionIds)),
      )
      const next = await api.syncEnable(
        endpoint,
        config.projectIds,
        deviceId,
        allSelectedVersions,
        false,
        false,
        pairingSecret.trim() || null,
        projectScopes,
      )
      hydrateConfig(next)
      setScopePreviews([])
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
    try {
      const next = await api.syncDisableAndRevoke()
      hydrateConfig(next)
      setScopePreviews([])
      setState(null)
    } catch (e) {
      setError(e instanceof Error ? e.message : '停用并撤销同步失败')
    }
  }

  const projectName = (projectId: string) =>
    projects.find((p) => p.project.id === projectId)?.project.name ?? projectId

  return (
    <section aria-label="自选跨设备加密同步" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-4 text-xs">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <ShieldCheckIcon className={iconSize.sm} aria-hidden="true" />
          <div>
            <h3 className="m-0 text-sm font-medium text-foreground">端到端加密跨设备同步（默认关闭）</h3>
            <p className="m-0 text-muted-foreground">
              仅同步获选项目内显式勾选的作品版本、依赖资源与画布；默认排除聊天、原文来源、私有品牌资源、记忆、日志与凭据；严格离线优先级高于同步。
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
          <div className="flex flex-col gap-2">
            {projects.map((p) => {
              const projectId = p.project.id
              const checked = config.projectIds.includes(projectId)
              const versionChoices = projectVersions[projectId]
              const chosenVersions = selectedVersionIdsFor(projectId)
              return (
                <div key={projectId} className="flex flex-col gap-1.5 rounded-sm border border-border/60 bg-surface px-2 py-1.5">
                  <label className="inline-flex items-center gap-1.5 text-foreground">
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={(e) => toggleProject(projectId, e.target.checked)}
                    />
                    {p.project.name}
                  </label>
                  {checked && (
                    <div className="flex flex-col gap-1.5 pl-5">
                      {!versionChoices ? (
                        <span className="text-muted-foreground">正在加载项目作品版本…</span>
                      ) : versionChoices.length === 0 ? (
                        <span className="text-muted-foreground">该项目暂无可同步的作品版本（可单独勾选依赖资源/画布）</span>
                      ) : (
                        versionChoices.map((choice) => (
                          <div key={choice.artifactId} className="flex flex-wrap items-center gap-1.5">
                            <span className="font-medium text-foreground">{choice.title}</span>
                            {choice.versions.map((version) => (
                              <label key={version.id} className="inline-flex items-center gap-1 rounded-sm bg-tonal/40 px-1.5 py-0.5 text-muted-foreground">
                                <input
                                  type="checkbox"
                                  aria-label={`${choice.title} v${version.versionNumber}`}
                                  checked={chosenVersions.includes(version.id)}
                                  onChange={(e) => toggleVersion(projectId, version.id, e.target.checked)}
                                />
                                v{version.versionNumber}
                              </label>
                            ))}
                          </div>
                        ))
                      )}
                      <div className="flex flex-wrap gap-3 text-muted-foreground">
                        <label className="inline-flex items-center gap-1">
                          <input
                            type="checkbox"
                            checked={Boolean(includeAssetsByProject[projectId])}
                            onChange={(e) =>
                              setIncludeAssetsByProject((prev) => ({ ...prev, [projectId]: e.target.checked }))
                            }
                          />
                          同步项目依赖资源（排除私有品牌资源）
                        </label>
                        <label className="inline-flex items-center gap-1">
                          <input
                            type="checkbox"
                            checked={Boolean(includeBoardByProject[projectId])}
                            onChange={(e) =>
                              setIncludeBoardByProject((prev) => ({ ...prev, [projectId]: e.target.checked }))
                            }
                          />
                          同步项目画布
                        </label>
                      </div>
                    </div>
                  )}
                </div>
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

      {scopePreviews.length > 0 && (
        <div className="flex flex-col gap-1.5 rounded-control border border-border/70 bg-tonal/40 p-2 text-muted-foreground">
          {scopePreviews.map((preview) => (
            <div key={preview.projectId}>
              <span className="text-foreground">{projectName(preview.projectId)}：</span>
              待同步作品版本 {preview.includedVersions.length} 个 · 依赖资源 {preview.includedAssets.length} 个 ·
              画布{preview.includedBoard ? '含' : '不含'} · 排除敏感类别：
              {preview.excludedCategories.join('、') || '默认全排除'}
              {preview.missingDependencies.length > 0 && (
                <div className="mt-1 text-warning">缺少依赖：{preview.missingDependencies.join(', ')}</div>
              )}
            </div>
          ))}
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2 border-t border-border/60 pt-2">
        <select
          aria-label="远端删除所属项目"
          value={deleteProjectId || config.projectIds[0] || ''}
          onChange={(e) => setDeleteProjectId(e.target.value)}
          className="rounded-control border border-border bg-tonal/50 px-2 py-1 text-foreground"
        >
          {projects
            .filter((p) => config.projectIds.includes(p.project.id))
            .map((p) => (
              <option key={p.project.id} value={p.project.id}>
                {p.project.name}
              </option>
            ))}
        </select>
        <input
          type="text"
          value={deleteObjectId}
          onChange={(e) => setDeleteObjectId(e.target.value)}
          placeholder="远端对象 ID"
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
