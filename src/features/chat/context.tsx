import { useCallback, useEffect, useState } from 'react'
import { ArrowCounterClockwiseIcon, MapPinIcon, ProhibitIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ContextPlan, Message } from '@/lib/contract'

export interface ContextControlPanelProps {
  conversationId: string
  messages?: Message[]
  embedded?: boolean
}

export function ContextControlPanel({
  conversationId,
  messages = [],
  embedded = false,
}: ContextControlPanelProps) {
  const [plan, setPlan] = useState<ContextPlan | null>(null)
  const [summaryDraft, setSummaryDraft] = useState('')
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const refresh = useCallback(async () => {
    setError(null)
    try {
      const next = await api.contextPlanInspect(conversationId)
      setPlan(next)
      setSummaryDraft(next.summaryText)
    } catch (e) {
      setError(e instanceof Error ? e.message : '加载上下文计划失败')
    }
  }, [conversationId])

  useEffect(() => {
    void refresh()
  }, [refresh])

  const handleToggleItem = async (itemId: string, itemKind: string, pinned: boolean, excluded: boolean) => {
    setError(null)
    try {
      const next = await api.contextItemSetPolicy(conversationId, itemId, itemKind, pinned, excluded)
      setPlan(next)
    } catch (e) {
      setError(e instanceof Error ? e.message : '更新上下文策略失败')
    }
  }

  const handleSaveSummary = async (undo = false) => {
    setSaving(true)
    setError(null)
    try {
      const next = await api.contextSummaryUpdate(conversationId, summaryDraft, undo)
      setPlan(next)
      setSummaryDraft(next.summaryText)
    } catch (e) {
      setError(e instanceof Error ? e.message : '更新摘要失败')
    } finally {
      setSaving(false)
    }
  }

  return (
    <section
      className={
        embedded
          ? 'flex flex-col gap-3 text-xs'
          : 'flex flex-col gap-3 rounded-card border border-border bg-surface p-3 text-xs'
      }
    >
      <div className="flex items-center justify-between gap-2">
        <span className="font-medium text-foreground">上下文用量与控制</span>
        {plan && (
          <span className="font-mono text-muted-foreground">
            估算 {plan.tokenEstimate} / 预算 {plan.budgetTokens}（修订 r{plan.summaryRevision}）
          </span>
        )}
      </div>

      {plan?.blockedReason && (
        <div role="alert" className="flex items-center gap-1.5 rounded-control bg-danger-soft px-2.5 py-2 text-danger">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          <span>{plan.blockedReason}</span>
        </div>
      )}

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-2 text-danger">
          {error}
        </div>
      )}

      {messages.length > 0 && (
        <div className="flex flex-col gap-1.5 rounded-control border border-border bg-tonal/30 p-2">
          <span className="font-medium text-foreground">固定 / 排除入口（消息与附件）</span>
          {messages.slice(-8).reverse().map((msg) => {
            const policy = plan?.items.find((it) => it.itemId === msg.id)
            const pinned = Boolean(policy && policy.pinned && !policy.excluded)
            const excluded = Boolean(policy?.excluded)
            return (
              <div key={msg.id} className="flex flex-wrap items-center justify-between gap-1.5">
                <span className="min-w-0 flex-1 truncate text-foreground">
                  {msg.role === 'user' ? '你' : '助手'}：{msg.content.slice(0, 36) || '（空）'}
                </span>
                <div className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    onClick={() => void handleToggleItem(msg.id, 'message', !pinned, excluded)}
                    className={buttonClass(pinned ? 'primary' : 'ghost', 'sm')}
                  >
                    {pinned ? '已固定' : '固定'}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleToggleItem(msg.id, 'message', false, !excluded)}
                    className={buttonClass(excluded ? 'danger' : 'ghost', 'sm')}
                  >
                    {excluded ? '已排除' : '排除'}
                  </button>
                </div>
                {(msg.attachments ?? []).length > 0 && (
                  <div className="flex w-full flex-col gap-1 border-l border-border pl-2">
                    {(msg.attachments ?? []).map((att) => {
                      const attPolicy = plan?.items.find((it) => it.itemId === att.assetId)
                      const attPinned = Boolean(attPolicy && attPolicy.pinned && !attPolicy.excluded)
                      const attExcluded = Boolean(attPolicy?.excluded)
                      return (
                        <div key={att.assetId} className="flex items-center justify-between gap-1.5">
                          <span className="truncate text-muted-foreground">
                            附件：{att.originalName}
                          </span>
                          <div className="flex shrink-0 items-center gap-1">
                            <button
                              type="button"
                              onClick={() =>
                                void handleToggleItem(att.assetId, 'asset', !attPinned, attExcluded)
                              }
                              className={buttonClass(attPinned ? 'primary' : 'ghost', 'sm')}
                            >
                              {attPinned ? '已固定' : '固定'}
                            </button>
                            <button
                              type="button"
                              onClick={() =>
                                void handleToggleItem(att.assetId, 'asset', false, !attExcluded)
                              }
                              className={buttonClass(attExcluded ? 'danger' : 'ghost', 'sm')}
                            >
                              {attExcluded ? '已排除' : '排除'}
                            </button>
                          </div>
                        </div>
                      )
                    })}
                  </div>
                )}
              </div>
            )
          })}
        </div>
      )}

      {plan && plan.items.length > 0 && (
        <ul className="m-0 flex list-none flex-col gap-1 p-0">
          {plan.items.map((item) => (
            <li
              key={item.itemId}
              className="flex items-center justify-between gap-2 rounded-control border border-border bg-canvas px-2.5 py-1.5"
            >
              <span className="truncate text-foreground">
                {item.itemKind} · {item.itemId} ({item.tokenEstimate} tok)
              </span>
              <div className="flex shrink-0 items-center gap-1">
                <button
                  type="button"
                  onClick={() => void handleToggleItem(item.itemId, item.itemKind, !item.pinned, false)}
                  className={buttonClass(item.pinned && !item.excluded ? 'primary' : 'ghost', 'sm')}
                >
                  <MapPinIcon className={iconSize.xs} aria-hidden="true" />
                  <span>{item.pinned ? '已固定' : '固定'}</span>
                </button>
                <button
                  type="button"
                  onClick={() => void handleToggleItem(item.itemId, item.itemKind, false, !item.excluded)}
                  className={buttonClass(item.excluded ? 'danger' : 'ghost', 'sm')}
                >
                  <ProhibitIcon className={iconSize.xs} aria-hidden="true" />
                  <span>{item.excluded ? '已排除' : '排除'}</span>
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}

      <div className="flex flex-col gap-2">
        <label className="text-muted-foreground">压缩摘要（排除项不会进入摘要或请求）</label>
        <textarea
          rows={3}
          value={summaryDraft}
          onChange={(e) => setSummaryDraft(e.target.value)}
          className={inputClass}
        />
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={saving}
            onClick={() => void handleSaveSummary(false)}
            className={buttonClass('primary', 'sm')}
          >
            保存摘要
          </button>
          <button
            type="button"
            disabled={saving}
            onClick={() => void handleSaveSummary(true)}
            className={buttonClass('ghost', 'sm')}
          >
            <ArrowCounterClockwiseIcon className={iconSize.xs} aria-hidden="true" />
            <span>撤回修改</span>
          </button>
        </div>
      </div>
    </section>
  )
}
