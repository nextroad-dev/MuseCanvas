import { useCallback, useEffect, useRef, useState } from 'react'
import {
  ArrowSquareOutIcon,
  ArrowsClockwiseIcon,
  CaretDownIcon,
  CaretRightIcon,
  CheckIcon,
  CircleNotchIcon,
  CopyIcon,
  SignOutIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { iconSize } from '@/components/ui/size'
import { errorText } from '@/features/chat/chat-pane'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type { AppError, CodexAuthStart, Provider } from '@/lib/contract'
import { isTauriDesktop } from '@/lib/desktop'
import { bumpCapabilitiesRevision, refreshProviderModels, toAppError, upsertProvider } from '@/state/store'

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

function formatExpiry(expiresAt: number | null | undefined): string | null {
  if (!expiresAt) return null
  const date = new Date(expiresAt)
  if (Number.isNaN(date.getTime())) return null
  return `有效期至 ${date.toLocaleString('zh-CN', { hour12: false })}`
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
      bumpCapabilitiesRevision()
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
            setError(status.error ?? { kind: 'auth', message: '登录失败，请重试' })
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
      setError({ kind: 'internal', message: '无法复制链接，请重新打开授权页' })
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
      bumpCapabilitiesRevision()
      onUpdated?.(updated)
    } catch (e) {
      if (mountedRef.current) setError(toAppError(e))
    } finally {
      if (mountedRef.current) setBusyLogout(false)
    }
  }

  const isLoggedIn = Boolean(provider?.hasKey)
  const isWaiting = authSession !== null
  const expiryText = formatExpiry(provider?.accountMeta?.expiresAt)

  return (
    <section aria-label="ChatGPT / Codex 订阅登录" className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">
              {isLoggedIn && provider?.accountMeta?.email
                ? provider.accountMeta.email
                : 'ChatGPT / Codex 订阅'}
            </span>
            <Badge variant={isLoggedIn ? 'success' : 'neutral'}>
              {isLoggedIn ? '已登录' : '未登录'}
            </Badge>
            {isLoggedIn && provider?.accountMeta?.planType && (
              <Badge variant="accent">{formatPlanLabel(provider.accountMeta.planType)}</Badge>
            )}
          </div>
          <p className="mt-1 text-xs text-muted-foreground">
            {expiryText ?? '使用非公开订阅登录通道，可能受账号政策或接口调整影响。'}
          </p>
        </div>

        {!isWaiting && isLoggedIn && (
          <div className="flex shrink-0 items-center gap-2">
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
        )}

        {!isWaiting && !isLoggedIn && (
          <button type="button" onClick={() => void startLogin()} disabled={starting} className={buttonClass('primary', 'sm')}>
            {starting && <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin')} aria-hidden="true" />}
            登录…
          </button>
        )}
      </div>

      {isWaiting && authSession && (
        <div className="flex flex-col gap-3 rounded-control bg-canvas px-3.5 py-3">
          <div className="flex items-center gap-2 text-sm text-foreground">
            <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin text-foreground')} aria-hidden="true" />
            <span>请在浏览器中完成授权…</span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" onClick={() => void openAuthPage(authSession.authUrl)} className={buttonClass('tonal', 'sm')}>
              <ArrowSquareOutIcon className={iconSize.sm} aria-hidden="true" />
              重新打开
            </button>
            <button type="button" onClick={() => void copyAuthUrl()} className={buttonClass('tonal', 'sm')}>
              {copied ? <CheckIcon className={iconSize.sm} aria-hidden="true" /> : <CopyIcon className={iconSize.sm} aria-hidden="true" />}
              {copied ? '已复制' : '复制链接'}
            </button>
            <button type="button" onClick={() => void cancelLogin()} className={buttonClass('ghost', 'sm')}>
              取消
            </button>
          </div>

          <div>
            <button
              type="button"
              onClick={() => setManualOpen((v) => !v)}
              aria-expanded={manualOpen}
              className="inline-flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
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
                className="mt-2 flex gap-2"
                onSubmit={(e) => {
                  e.preventDefault()
                  void completeManualUrl()
                }}
              >
                <input
                  value={callbackUrl}
                  onChange={(e) => setCallbackUrl(e.target.value)}
                  placeholder={`${authSession.redirectUri}?code=...&state=...`}
                  spellCheck={false}
                  autoComplete="off"
                  className={cn(inputClass, 'font-mono text-xs')}
                />
                <button type="submit" disabled={!callbackUrl.trim() || completing} className={buttonClass('primary', 'sm')}>
                  {completing && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
                  完成
                </button>
              </form>
            )}
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="text-xs text-danger">
          {errorText(error)}
        </p>
      )}

      <ConfirmDialog
        open={confirmLogout}
        title="退出 Codex 登录？"
        description="将清除本地登录凭据，保留厂商配置与模型列表。"
        confirmLabel="退出登录"
        onCancel={() => setConfirmLogout(false)}
        onConfirm={() => void logout()}
      />
    </section>
  )
}
