import { useCallback, useEffect, useRef, useState } from 'react'
import {
  ArrowSquareOutIcon,
  ArrowsClockwiseIcon,
  CaretDownIcon,
  CaretRightIcon,
  CheckIcon,
  CircleNotchIcon,
  CopyIcon,
  ShieldCheckIcon,
  SignOutIcon,
} from '@phosphor-icons/react'
import { ProviderIcon } from '@/components/icons/provider-icon'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { iconSize } from '@/components/ui/size'
import { errorText } from '@/features/chat/chat-pane'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type { AppError, CodexAuthStart, Provider } from '@/lib/contract'
import { isTauriDesktop } from '@/lib/desktop'
import { refreshProviderModels, toAppError, upsertProvider } from '@/state/store'

const POLL_INTERVAL_MS = 1200

function formatPlanLabel(planType: string | null | undefined): string {
  if (!planType) return '已订阅'
  const lower = planType.toLowerCase()
  if (lower === 'plus') return 'Plus'
  if (lower === 'pro') return 'Pro'
  if (lower === 'team') return 'Team'
  if (lower === 'enterprise') return 'Enterprise'
  return planType
}

function formatExpiryHint(expiresAt: number | null | undefined): string {
  if (!expiresAt) return '授权凭据已保存在操作系统安全凭据库中'
  const date = new Date(expiresAt)
  if (Number.isNaN(date.getTime())) return '授权凭据已保存在操作系统安全凭据库中'
  return `当前令牌有效期至 ${date.toLocaleString('zh-CN', { hour12: false })}`
}

export interface CodexAuthCardProps {
  provider?: Provider
  onAuthenticated?: (provider: Provider) => void
  onUpdated?: (provider: Provider) => void
}

export function CodexAuthCard({ provider, onAuthenticated, onUpdated }: CodexAuthCardProps) {
  const [authSession, setAuthSession] = useState<CodexAuthStart | null>(null)
  const [starting, setStarting] = useState(false)
  const [copied, setCopied] = useState(false)
  const [manualOpen, setManualOpen] = useState(false)
  const [callbackUrl, setCallbackUrl] = useState('')
  const [completing, setCompleting] = useState(false)
  const [confirmLogout, setConfirmLogout] = useState(false)
  const [busyLogout, setBusyLogout] = useState(false)
  const [error, setError] = useState<AppError | null>(null)

  const pollTimerRef = useRef<number | null>(null)
  const mountedRef = useRef(true)

  const stopPolling = useCallback(() => {
    if (pollTimerRef.current !== null) {
      window.clearInterval(pollTimerRef.current)
      pollTimerRef.current = null
    }
  }, [])

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
      stopPolling()
    }
  }, [stopPolling])

  // Reset transient login state when switching to a different provider.
  useEffect(() => {
    stopPolling()
    setAuthSession(null)
    setManualOpen(false)
    setCallbackUrl('')
    setError(null)
  }, [provider?.id, stopPolling])

  const finishAuthenticated = useCallback(
    async (authenticatedProvider: Provider) => {
      stopPolling()
      if (!mountedRef.current) return
      setAuthSession(null)
      setManualOpen(false)
      setCallbackUrl('')
      setError(null)
      upsertProvider(authenticatedProvider)
      await refreshProviderModels(authenticatedProvider.id)
      if (!mountedRef.current) return
      onAuthenticated?.(authenticatedProvider)
      onUpdated?.(authenticatedProvider)
    },
    [onAuthenticated, onUpdated, stopPolling],
  )

  const openAuthPage = useCallback(async (url: string) => {
    setError(null)
    if (isTauriDesktop()) {
      try {
        await api.openExternalUrl(url)
      } catch (e) {
        if (mountedRef.current) setError(toAppError(e))
      }
      return
    }
    window.open(url, '_blank', 'noopener,noreferrer')
  }, [])

  const startLogin = async () => {
    if (starting) return
    stopPolling()
    setStarting(true)
    setError(null)
    try {
      const start = await api.codexLoginStart(provider?.id ?? null)
      if (!mountedRef.current) return
      setAuthSession(start)
      void openAuthPage(start.authUrl)

      const poll = async () => {
        try {
          const status = await api.codexLoginStatus(start.loginId)
          if (!mountedRef.current) return
          if (status.state === 'succeeded') {
            if (status.provider) {
              await finishAuthenticated(status.provider)
            } else {
              stopPolling()
              setAuthSession(null)
            }
          } else if (status.state === 'failed') {
            stopPolling()
            setAuthSession(null)
            setError(status.error ?? { kind: 'auth', message: 'ChatGPT / Codex 登录失败，请重试' })
          } else if (status.state === 'cancelled') {
            stopPolling()
            setAuthSession(null)
          }
        } catch (e) {
          if (!mountedRef.current) return
          stopPolling()
          setAuthSession(null)
          setError(toAppError(e))
        }
      }

      pollTimerRef.current = window.setInterval(() => {
        void poll()
      }, POLL_INTERVAL_MS)
    } catch (e) {
      if (mountedRef.current) setError(toAppError(e))
    } finally {
      if (mountedRef.current) setStarting(false)
    }
  }

  const cancelLogin = async () => {
    const loginId = authSession?.loginId
    stopPolling()
    setAuthSession(null)
    setManualOpen(false)
    setCallbackUrl('')
    if (!loginId) return
    try {
      await api.codexLoginCancel(loginId)
    } catch {
      /* ignore cancellation cleanup errors */
    }
  }

  const copyAuthUrl = async () => {
    if (!authSession) return
    try {
      await navigator.clipboard.writeText(authSession.authUrl)
      setCopied(true)
      window.setTimeout(() => {
        if (mountedRef.current) setCopied(false)
      }, 1800)
    } catch {
      setError({ kind: 'internal', message: '无法访问剪贴板，请手动复制或重新打开授权页' })
    }
  }

  const completeManualUrl = async () => {
    if (!authSession || !callbackUrl.trim() || completing) return
    setCompleting(true)
    setError(null)
    try {
      const updated = await api.codexLoginCompleteUrl(authSession.loginId, callbackUrl.trim())
      await finishAuthenticated(updated)
    } catch (e) {
      if (mountedRef.current) setError(toAppError(e))
    } finally {
      if (mountedRef.current) setCompleting(false)
    }
  }

  const logout = async () => {
    if (!provider || busyLogout) return
    setConfirmLogout(false)
    setBusyLogout(true)
    setError(null)
    try {
      const updated = await api.codexLogout(provider.id)
      if (!mountedRef.current) return
      upsertProvider(updated)
      onUpdated?.(updated)
    } catch (e) {
      if (mountedRef.current) setError(toAppError(e))
    } finally {
      if (mountedRef.current) setBusyLogout(false)
    }
  }

  const isLoggedIn = Boolean(provider?.hasKey)
  const isWaiting = authSession !== null

  return (
    <section aria-label="ChatGPT / Codex 订阅登录" className="flex flex-col gap-4 rounded-card border border-border bg-surface p-4">
      <div className="flex items-start justify-between gap-3">
        <div className="flex items-center gap-3">
          <div className="flex h-(--control-md) w-(--control-md) shrink-0 items-center justify-center rounded-control bg-tonal">
            <ProviderIcon presetId="openai-codex" size="lg" />
          </div>
          <div>
            <h2 className="text-subtitle">ChatGPT / Codex 订阅登录</h2>
            <p className="mt-0.5 text-xs text-muted-foreground">使用 ChatGPT Plus / Pro / Team 订阅额度直接对话</p>
          </div>
        </div>
        <Badge variant={isLoggedIn ? 'success' : 'neutral'}>{isLoggedIn ? '已登录' : '未登录'}</Badge>
      </div>

      {/* Explicit non-alarmist risk notice */}
      <div className="flex items-start gap-2.5 rounded-control bg-tonal p-3 text-xs leading-relaxed text-muted-foreground">
        <ShieldCheckIcon className={cn(iconSize.sm, 'mt-0.5 shrink-0 text-foreground')} aria-hidden="true" />
        <p>
          本功能通过 Codex CLI 的 OAuth 通道完成登录，属于非公开接口接入方式；它作为可插拔的独立厂商运行，不影响其他 API Key 厂商的使用。授权令牌仅保存在操作系统安全凭据存储中（如 Windows 凭据管理器），不会以明文落盘。
        </p>
      </div>

      {/* Waiting for browser OAuth */}
      {isWaiting && authSession && (
        <div className="flex flex-col gap-3 rounded-card bg-canvas p-4">
          <div className="flex items-center gap-2 text-sm font-medium text-foreground">
            <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin text-foreground')} aria-hidden="true" />
            <span>正在等待浏览器完成授权…</span>
          </div>
          <p className="text-xs text-muted-foreground">
            请在打开的浏览器页面中完成 ChatGPT 登录并同意授权，完成后会自动返回并同步可用模型。
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" onClick={() => void openAuthPage(authSession.authUrl)} className={buttonClass('tonal', 'sm')}>
              <ArrowSquareOutIcon className={iconSize.sm} aria-hidden="true" />
              重新打开授权页
            </button>
            <button type="button" onClick={() => void copyAuthUrl()} className={buttonClass('tonal', 'sm')}>
              {copied ? <CheckIcon className={iconSize.sm} aria-hidden="true" /> : <CopyIcon className={iconSize.sm} aria-hidden="true" />}
              {copied ? '已复制链接' : '复制链接'}
            </button>
            <button type="button" onClick={() => void cancelLogin()} className={buttonClass('ghost', 'sm')}>
              取消
            </button>
          </div>

          <div className="pt-1">
            <button
              type="button"
              onClick={() => setManualOpen((v) => !v)}
              aria-expanded={manualOpen}
              className="inline-flex items-center gap-1 text-xs font-medium text-muted-foreground hover:text-foreground"
            >
              {manualOpen ? (
                <CaretDownIcon className={iconSize.xs} aria-hidden="true" />
              ) : (
                <CaretRightIcon className={iconSize.xs} aria-hidden="true" />
              )}
              手动粘贴回调链接
            </button>
            {manualOpen && (
              <form
                className="mt-2.5 flex flex-col gap-2"
                onSubmit={(e) => {
                  e.preventDefault()
                  void completeManualUrl()
                }}
              >
                <p className="text-xs text-muted-foreground">
                  如果浏览器未自动跳回本地回调地址（{authSession.redirectUri}），可复制地址栏中的完整回调链接粘贴到此处：
                </p>
                <div className="flex gap-2">
                  <input
                    value={callbackUrl}
                    onChange={(e) => setCallbackUrl(e.target.value)}
                    placeholder={`${authSession.redirectUri}?code=...&state=...`}
                    spellCheck={false}
                    autoComplete="off"
                    className={cn(inputClass, 'font-mono')}
                  />
                  <button type="submit" disabled={!callbackUrl.trim() || completing} className={buttonClass('primary')}>
                    {completing && <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin')} aria-hidden="true" />}
                    完成授权
                  </button>
                </div>
              </form>
            )}
          </div>
        </div>
      )}

      {/* Logged-in state */}
      {isLoggedIn && provider && !isWaiting && (
        <div className="flex flex-col gap-4 rounded-card bg-canvas p-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="text-sm font-medium text-foreground">
                {provider.accountMeta?.email ?? '已连接 ChatGPT 账号'}
              </span>
              {provider.accountMeta?.planType && (
                <Badge variant="accent">{formatPlanLabel(provider.accountMeta.planType)}</Badge>
              )}
            </div>
          </div>
          <p className="text-xs text-muted-foreground">{formatExpiryHint(provider.accountMeta?.expiresAt)}</p>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" onClick={() => void startLogin()} disabled={starting} className={buttonClass('tonal', 'sm')}>
              {starting ? (
                <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin')} aria-hidden="true" />
              ) : (
                <ArrowsClockwiseIcon className={iconSize.sm} aria-hidden="true" />
              )}
              重新登录
            </button>
            <button
              type="button"
              onClick={() => setConfirmLogout(true)}
              disabled={busyLogout}
              className={buttonClass('dangerGhost', 'sm')}
            >
              <SignOutIcon className={iconSize.sm} aria-hidden="true" />
              退出登录
            </button>
          </div>
        </div>
      )}

      {/* Logged-out idle state */}
      {!isLoggedIn && !isWaiting && (
        <div className="flex items-center gap-3">
          <button type="button" onClick={() => void startLogin()} disabled={starting} className={buttonClass('primary')}>
            {starting && <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin')} aria-hidden="true" />}
            使用 ChatGPT / Codex 登录
          </button>
        </div>
      )}

      {error && (
        <p role="alert" className="rounded-control bg-danger-soft px-3 py-2 text-sm text-danger">
          {errorText(error)}
        </p>
      )}

      <ConfirmDialog
        open={confirmLogout}
        title="退出 Codex 登录？"
        description="退出后将清除本地保存的 ChatGPT / Codex OAuth 凭据，已添加的厂商配置与模型列表会保留。"
        confirmLabel="退出登录"
        onCancel={() => setConfirmLogout(false)}
        onConfirm={() => void logout()}
      />
    </section>
  )
}
