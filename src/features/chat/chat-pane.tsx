import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { ArrowClockwiseIcon, ArrowUpIcon, GearSixIcon, StopIcon, WarningCircleIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { buttonClass } from '@/components/ui/button'
import { controlSquare, iconSize } from '@/components/ui/size'
import type { AppError, ErrorKind, Message } from '@/lib/contract'
import {
  availableModels,
  cancel,
  effectiveModelId,
  isStreaming,
  openSettings,
  retry,
  selectModel,
  send,
  useStore,
} from '@/state/store'
import { MarkdownView } from './markdown'
import { ModelPicker } from './model-picker'

const EMPTY: Message[] = []

const ERROR_LABEL: Record<ErrorKind, string> = {
  auth: '认证失败',
  network: '网络错误',
  rateLimit: '请求过于频繁',
  provider: '模型服务出错',
  invalid: '请求无效',
  notFound: '未找到',
  internal: '内部错误',
}

export function errorText(e: AppError) {
  return `${ERROR_LABEL[e.kind] ?? '错误'}：${e.message}`
}

const primarySquare = cn(
  'inline-flex shrink-0 items-center justify-center rounded-control bg-primary text-on-primary',
  'hover:bg-primary-hover active:bg-primary-active motion-press disabled:opacity-(--opacity-disabled) disabled:cursor-not-allowed',
  controlSquare.sm,
)

export function ChatPane() {
  const activeId = useStore((s) => s.activeId)
  const messages = useStore((s) => (s.activeId ? s.messages[s.activeId] : undefined)) ?? EMPTY
  const inflight = useStore((s) => s.inflight)
  const providers = useStore((s) => s.providers)
  const models = useStore((s) => s.models)
  const selectedModelId = useStore((s) => s.selectedModelId)
  const providersLoaded = useStore((s) => s.providersLoaded)

  const groups = useMemo(() => availableModels({ providers, models }), [providers, models])
  const modelId = useMemo(
    () => effectiveModelId({ providers, models, selectedModelId }),
    [providers, models, selectedModelId],
  )
  const streaming = isStreaming({ inflight }, activeId)
  const liveId = Object.entries(inflight).find(([, f]) => f.conversationId === activeId)?.[0]
  const noModels = providersLoaded && groups.length === 0

  // ---- auto-scroll: follow the stream unless the user has scrolled up
  const scrollRef = useRef<HTMLDivElement>(null)
  const stickRef = useRef(true)
  const onScroll = () => {
    const el = scrollRef.current
    if (el) stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48
  }
  useLayoutEffect(() => {
    stickRef.current = true
  }, [activeId])
  useLayoutEffect(() => {
    const el = scrollRef.current
    if (el && stickRef.current) el.scrollTop = el.scrollHeight
  }, [messages, activeId])

  const onSend = useCallback((text: string) => {
    stickRef.current = true
    void send(text)
  }, [])

  return (
    <section aria-label="对话" className="flex h-full min-w-0 flex-1 flex-col bg-canvas">
      <div ref={scrollRef} onScroll={onScroll} className="min-h-0 flex-1 overflow-y-auto">
        {noModels && messages.length === 0 ? (
          <NoModelState />
        ) : messages.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 px-6 pb-12 text-center">
            <img
              src="/favicon.png"
              alt=""
              aria-hidden="true"
              className="mb-1 h-(--icon-xl) w-(--icon-xl) rounded-card object-contain opacity-(--opacity-muted)"
            />
            <h2 className="text-section">有什么可以帮你？</h2>
            <p className="text-xs text-muted-foreground">在下方输入消息开始对话 · Enter 发送 · Shift + Enter 换行</p>
          </div>
        ) : (
          <ol className="mx-auto flex max-w-reading flex-col gap-(--space-message-gap) px-6 py-5 select-text">
            {messages.map((m, i) => (
              <MessageItem
                key={m.id}
                message={m}
                live={m.id === liveId}
                canRetry={!streaming && !!modelId && i === messages.length - 1}
                onRetry={() => {
                  stickRef.current = true
                  void retry(m.conversationId, m.id)
                }}
              />
            ))}
          </ol>
        )}
      </div>

      <Composer
        disabled={!modelId}
        streaming={streaming}
        onSend={onSend}
        onStop={() => {
          if (liveId) void cancel(liveId)
        }}
        picker={groups.length > 0 ? <ModelPicker groups={groups} value={modelId} onChange={selectModel} /> : <span />}
        focusKey={activeId}
      />
    </section>
  )
}

function NoModelState() {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 px-6 pb-12 text-center">
      <img
        src="/favicon.png"
        alt=""
        aria-hidden="true"
        className="h-(--icon-xl) w-(--icon-xl) rounded-card object-contain"
      />
      <div className="flex max-w-form flex-col items-center gap-1.5">
        <h2 className="text-subtitle">还没有可用的模型</h2>
        <p className="text-xs text-muted-foreground">
          在设置中添加模型厂商（支持 ChatGPT / Codex 登录、OpenAI 或 Anthropic），即可开始对话。
        </p>
      </div>
      <div className="mt-1 flex items-center gap-3">
        <button type="button" onClick={openSettings} className={buttonClass('primary', 'md')}>
          <GearSixIcon className={iconSize.sm} aria-hidden="true" />
          配置模型
        </button>
        <span className="font-mono text-xs text-muted-foreground">Ctrl+,</span>
      </div>
    </div>
  )
}

interface MessageItemProps {
  message: Message
  live: boolean
  canRetry: boolean
  onRetry: () => void
}

function MessageItem({ message: m, live, canRetry, onRetry }: MessageItemProps) {
  if (m.role === 'user') {
    return (
      <li className="flex flex-col items-end">
        <div className="max-w-[85%] rounded-card bg-tonal px-4 py-2 text-base whitespace-pre-wrap">{m.content}</div>
      </li>
    )
  }

  const waiting = live && !m.content
  return (
    <li className="flex flex-col gap-2" aria-busy={live || undefined}>
      {waiting ? (
        <div className="flex h-7 items-center gap-1" role="status" aria-label="正在生成">
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className="h-1.5 w-1.5 animate-pulse rounded-pill bg-muted-foreground"
              style={{ animationDelay: `${i * 150}ms` }}
            />
          ))}
        </div>
      ) : (
        m.content && <MarkdownView text={m.content} />
      )}

      {m.status === 'error' && m.error && (
        <div role="alert" className="flex items-start gap-3 rounded-card bg-danger-soft px-4 py-3 text-sm text-danger">
          <WarningCircleIcon className={cn(iconSize.md, 'shrink-0')} aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">{errorText(m.error)}</span>
          {canRetry && (
            <button type="button" onClick={onRetry} className={buttonClass('tonal', 'sm', '-my-1.5 bg-surface')}>
              <ArrowClockwiseIcon className={iconSize.sm} aria-hidden="true" />
              重试
            </button>
          )}
        </div>
      )}

      {!live && (m.status === 'cancelled' || m.usage) && (
        <div className="flex items-center gap-3 text-xs text-muted-foreground">
          {m.status === 'cancelled' && <span>已停止生成</span>}
          {m.usage && (
            <span title="输入 / 输出 token 数">
              {m.usage.inputTokens.toLocaleString()} 输入 · {m.usage.outputTokens.toLocaleString()} 输出 tokens
            </span>
          )}
          {m.status === 'cancelled' && canRetry && (
            <button
              type="button"
              onClick={onRetry}
              className="inline-flex items-center gap-1 rounded-control px-1 transition-colors hover:text-foreground"
            >
              <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
              重新生成
            </button>
          )}
        </div>
      )}
    </li>
  )
}

interface ComposerProps {
  disabled: boolean
  streaming: boolean
  onSend: (text: string) => void
  onStop: () => void
  picker: React.ReactNode
  focusKey: string | null
}

function Composer({ disabled, streaming, onSend, onStop, picker, focusKey }: ComposerProps) {
  const [draft, setDraft] = useState('')
  const ref = useRef<HTMLTextAreaElement>(null)

  // Autosize up to max-h-48 (192px), then scroll.
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 192)}px`
  }, [draft])

  useLayoutEffect(() => {
    ref.current?.focus()
  }, [focusKey])

  const canSend = !disabled && !streaming && draft.trim().length > 0
  const submit = () => {
    if (!canSend) return
    onSend(draft)
    setDraft('')
  }

  return (
    <form
      className="mx-auto w-full max-w-reading px-6 pt-1 pb-4"
      onSubmit={(e) => {
        e.preventDefault()
        submit()
      }}
    >
      <div className="flex flex-col gap-1 rounded-panel border border-border bg-surface p-2 transition-colors focus-within:border-border-focus">
        <textarea
          ref={ref}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            // Enter sends; Shift+Enter inserts a newline; never send mid-IME composition.
            if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault()
              submit()
            }
          }}
          rows={1}
          disabled={disabled}
          placeholder={disabled ? '请先在设置中添加模型 (Ctrl+,)' : '给 Agent 发消息…'}
          aria-label="消息输入框"
          className="max-h-48 min-h-(--control-md) resize-none bg-transparent px-2.5 py-1.5 text-sm outline-none placeholder:text-muted-foreground disabled:cursor-not-allowed"
        />
        <div className="flex items-center justify-between gap-2 pl-1">
          {picker}
          <div className="flex items-center gap-2">
            {!disabled && !streaming && <span className="hidden text-[11px] text-muted-foreground sm:inline">Enter 发送</span>}
            {streaming ? (
              <button type="button" onClick={onStop} aria-label="停止生成" title="停止生成" className={primarySquare}>
                <StopIcon weight="fill" className={iconSize.sm} aria-hidden="true" />
              </button>
            ) : (
              <button type="submit" disabled={!canSend} aria-label="发送" title="发送（Enter）" className={primarySquare}>
                <ArrowUpIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
              </button>
            )}
          </div>
        </div>
      </div>
    </form>
  )
}
