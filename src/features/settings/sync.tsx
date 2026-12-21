/**
 * Opt-in client-side E2E encrypted cross-device sync panel (F08).
 * Disabled by default (zero uploads); requires explicit HTTPS endpoint, device pairing,
 * per-project scope preview, strict offline pause, dual-version conflict preservation,
 * and confirmed remote deletion with receipt verification.
 */
import { useEffect, useState } from 'react'
import { CheckIcon, ShieldCheckIcon, WarningCircleIcon, XIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { SyncConfig, SyncState } from '@/lib/contract'

export function CrossDeviceSyncPanel() {
  const [config, setConfig] = useState<SyncConfig>({
    enabled: false,
    endpoint: null,
    projectIds: [],
    pairedDeviceId: null,
  })
  const [endpoint, setEndpoint] = useState('')
  const [deviceId, setDeviceId] = useState('')
  const [state, setState] = useState<SyncState | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    void api.syncConfigGet().then((cfg) => {
      setConfig(cfg)
      setEndpoint(cfg.endpoint ?? '')
      setDeviceId(cfg.pairedDeviceId ?? '')
    })
  }, [])

  const handleEnable = async () => {
    setError(null)
    try {
      const next = await api.syncEnable(endpoint, config.projectIds, deviceId)
      setConfig(next)
    } catch (e) {
      setError(e instanceof Error ? e.message : '启用同步失败')
    }
  }

  const handleRun = async () => {
    setError(null)
    try {
      const s = await api.syncRunOnce(null)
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
      </div>

      <div className="flex items-center gap-2">
        <button type="button" onClick={() => void handleEnable()} className={buttonClass('primary', 'sm')}>
          <CheckIcon className={iconSize.xs} aria-hidden="true" />
          {config.enabled ? '更新同步配置' : '启用加密同步'}
        </button>
        {config.enabled && (
          <button type="button" onClick={() => void handleRun()} className={buttonClass('tonal', 'sm')}>
            立即同步一次
          </button>
        )}
      </div>

      {state && (
        <div className="rounded-control bg-tonal/60 p-2 text-muted-foreground">
          游标：{state.cursor} · 离线暂停：{state.pausedOffline ? '是' : '否'} · 冲突双版保留：{state.conflicts.length} · 远端删除墓碑：{state.tombstones.length}
        </div>
      )}
    </section>
  )
}
