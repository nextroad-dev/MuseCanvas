import { useCallback, useEffect, useState } from 'react'
import {
  ArrowClockwiseIcon,
  ShieldCheckIcon,
  ShieldSlashIcon,
  TrashIcon,
  WarningCircleIcon,
} from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { PreferenceRow } from '@/components/ui/preference-row'
import { iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type { OutboundAuditEntry } from '@/lib/contract'
import { setStrictOffline, useStore } from '@/state/store'

const OUTCOME_LABEL: Record<string, string> = {
  allowed: '已允许',
  blocked_offline: '严格离线已拦截',
  blocked_denied: '未授权已拒绝',
  cancelled: '已取消',
  error: '请求失败',
}

const CATEGORY_LABEL: Record<string, string> = {
  model: '模型调用',
  search: '联网检索',
  fetch: '网页抓取',
  mcp: 'MCP 连接',
  oauth: '账号登录',
  preview: '作品预览',
  catalog: '能力目录',
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

function formatTime(ts: number): string {
  try {
    return new Date(ts).toLocaleString('zh-CN', { hour12: false })
  } catch {
    return String(ts)
  }
}

function outcomeToneClass(outcome: string): string {
  switch (outcome) {
    case 'allowed':
      return 'text-accent'
    case 'blocked_offline':
    case 'blocked_denied':
      return 'text-warning'
    case 'error':
      return 'text-danger'
    default:
      return 'text-muted-foreground'
  }
}

export function PrivacySettings() {
  const strictOffline = useStore((s) => s.strictOffline)
  const [toggling, setToggling] = useState(false)
  const [entries, setEntries] = useState<OutboundAuditEntry[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [confirmClearOpen, setConfirmClearOpen] = useState(false)

  const loadAudit = useCallback(async () => {
    setLoading(true)
    setError(null)
    try {
      const list = await api.outboundAuditList(200)
      setEntries(list)
    } catch (e) {
      setError(e instanceof Error ? e.message : '无法加载外发记录')
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void loadAudit()
  }, [loadAudit])

  const handleToggleOffline = async (next: boolean) => {
    setToggling(true)
    setError(null)
    try {
      await setStrictOffline(next)
      await loadAudit()
    } finally {
      setToggling(false)
    }
  }

  const handleClear = async () => {
    setConfirmClearOpen(false)
    setError(null)
    try {
      await api.outboundAuditClear()
      setEntries([])
    } catch (e) {
      setError(e instanceof Error ? e.message : '清除外发记录失败')
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <section aria-label="严格离线模式" className="settings-card flex flex-col">
        <PreferenceRow title="严格离线模式">
          <Switch
            checked={strictOffline}
            disabled={toggling}
            aria-label="严格离线模式"
            onCheckedChange={(checked) => void handleToggleOffline(checked)}
          />
        </PreferenceRow>
        <div className="flex items-center gap-2 border-t border-border py-3 text-xs text-muted-foreground">
          {strictOffline ? (
            <>
              <ShieldCheckIcon className={cn(iconSize.sm, 'shrink-0 text-accent')} aria-hidden="true" />
              <span>当前处于严格离线状态：仅允许本机读写、本地查看与离线导出，零外部网络连接。</span>
            </>
          ) : (
            <>
              <ShieldSlashIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
              <span>当前允许按用户授权发起外部请求。已发送的数据无法由本机撤回。</span>
            </>
          )}
        </div>
      </section>

      <section aria-label="本机外发记录" className="settings-card flex flex-col">
        <PreferenceRow title="本机外发记录">
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => void loadAudit()}
              disabled={loading}
              className={buttonClass('tonal', 'sm')}
            >
              <ArrowClockwiseIcon className={cn(iconSize.xs, loading && 'motion-spin')} aria-hidden="true" />
              <span>刷新</span>
            </button>
            <button
              type="button"
              onClick={() => setConfirmClearOpen(true)}
              disabled={entries.length === 0}
              className={buttonClass('ghost', 'sm')}
            >
              <TrashIcon className={iconSize.xs} aria-hidden="true" />
              <span>清除记录</span>
            </button>
          </div>
        </PreferenceRow>

        {error && (
          <div
            role="alert"
            className="flex items-center gap-2 border-b border-border py-2.5 text-xs text-danger last:border-b-0"
          >
            <WarningCircleIcon className={iconSize.sm} aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {entries.length === 0 ? (
          <div className="py-8 text-center text-xs text-muted-foreground">
            {loading ? '正在读取本机外发记录…' : '暂无外发记录'}
          </div>
        ) : (
          <ul className="divide-y divide-border">
            {entries.map((item) => (
              <li key={item.id} className="flex items-start justify-between gap-3 py-3">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="truncate font-mono text-sm text-foreground">
                      {item.destination}
                    </span>
                    <span className="rounded-pill bg-tonal px-2 py-0.5 text-2xs text-muted-foreground">
                      {CATEGORY_LABEL[item.category] ?? item.category}
                    </span>
                  </div>
                  <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 font-mono text-xs text-muted-foreground tabular-nums">
                    <span>{formatTime(item.timestamp)}</span>
                    <span aria-hidden="true">·</span>
                    <span>{formatBytes(item.bytes)}</span>
                  </div>
                </div>
                <span className={cn('shrink-0 text-xs font-medium', outcomeToneClass(item.outcome))}>
                  {OUTCOME_LABEL[item.outcome] ?? item.outcome}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      <ConfirmDialog
        open={confirmClearOpen}
        title="清除本机外发记录？"
        description="将永久清空本机保存的所有外发审计元数据记录。此操作不会影响历史对话或已发送的数据。"
        cancelLabel="取消"
        confirmLabel="确认清除"
        confirmVariant="danger"
        onCancel={() => setConfirmClearOpen(false)}
        onConfirm={() => void handleClear()}
      />
    </div>
  )
}
