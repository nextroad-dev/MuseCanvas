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
  sync: '跨设备同步',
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
    } catch (e) {
      setError(e instanceof Error ? e.message : '切换严格离线模式失败')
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
    <div className="flex flex-col gap-6">
      <section className="divide-y divide-border rounded-card border border-border bg-surface px-4">
        <PreferenceRow
          title="严格离线模式"
          description="开启后立即取消全部在途请求、清除联网预览并切换至零外联 CSP，阻断模型、检索、抓取、MCP、登录与同步等所有外部连接；重启后保持。"
        >
          <Switch
            checked={strictOffline}
            disabled={toggling}
            aria-label="严格离线模式"
            onCheckedChange={(checked) => void handleToggleOffline(checked)}
          />
        </PreferenceRow>
        <div className="flex items-center gap-2 py-3 text-xs text-muted-foreground">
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

      <section className="flex flex-col gap-3">
        <div className="flex items-center justify-between gap-2">
          <div>
            <h2 className="text-module text-foreground">本机外发记录</h2>
            <p className="text-xs text-muted-foreground">
              仅在本机记录时间、目的地主机、类别、字节数与结果；严禁保存消息正文、请求头、系统路径或凭据。
            </p>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => void loadAudit()}
              disabled={loading}
              className={buttonClass('ghost', 'sm')}
            >
              <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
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
        </div>

        {error && (
          <div
            role="alert"
            className="flex items-center gap-2 rounded-control border border-danger-border bg-danger-soft px-3 py-2 text-xs text-danger"
          >
            <WarningCircleIcon className={iconSize.sm} aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        <div className="overflow-hidden rounded-card border border-border bg-surface">
          {entries.length === 0 ? (
            <div className="px-4 py-8 text-center text-xs text-muted-foreground">
              {loading ? '正在读取本机外发记录…' : '暂无外发记录'}
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full border-collapse text-left text-xs">
                <thead className="border-b border-border bg-tonal text-muted-foreground">
                  <tr>
                    <th className="px-3 py-2 font-medium">时间</th>
                    <th className="px-3 py-2 font-medium">目的地主机</th>
                    <th className="px-3 py-2 font-medium">类别</th>
                    <th className="px-3 py-2 font-medium">用量</th>
                    <th className="px-3 py-2 font-medium">结果</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border text-foreground">
                  {entries.map((item) => (
                    <tr key={item.id}>
                      <td className="whitespace-nowrap px-3 py-2 font-mono text-muted-foreground">
                        {formatTime(item.timestamp)}
                      </td>
                      <td className="px-3 py-2 font-mono">{item.destination}</td>
                      <td className="whitespace-nowrap px-3 py-2">
                        {CATEGORY_LABEL[item.category] ?? item.category}
                      </td>
                      <td className="whitespace-nowrap px-3 py-2 font-mono text-muted-foreground">
                        {formatBytes(item.bytes)}
                      </td>
                      <td className="whitespace-nowrap px-3 py-2">
                        {OUTCOME_LABEL[item.outcome] ?? item.outcome}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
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
