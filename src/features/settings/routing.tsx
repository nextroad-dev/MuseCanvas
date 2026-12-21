/**
 * Task-based model routing & consented fallback panel (D01).
 * Never mutates global manual model selection; switches only on 429 rate limits when consented.
 */
import { useEffect, useState } from 'react'
import { CheckIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { Model, TaskRoutingRule } from '@/lib/contract'

const TASK_KINDS = [
  { key: 'writing', label: '写作与编辑' },
  { key: 'coding', label: '代码与页面' },
  { key: 'analysis', label: '分析与研究' },
] as const

export function TaskRoutingPanel({ models }: { models: Model[] }) {
  const [rules, setRules] = useState<TaskRoutingRule[]>([])
  const [saving, setSaving] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)

  useEffect(() => {
    void api.routingRulesGet().then((loaded) => {
      if (loaded.length > 0) {
        setRules(loaded)
      } else {
        setRules(
          TASK_KINDS.map((k) => ({
            taskKind: k.key,
            primaryId: null,
            allowedFallbacks: [],
            consent: false,
          })),
        )
      }
    })
  }, [])

  const updateRule = (taskKind: string, patch: Partial<TaskRoutingRule>) => {
    setRules((prev) =>
      prev.map((r) => (r.taskKind === taskKind ? { ...r, ...patch } : r)),
    )
  }

  const handleSave = async () => {
    setSaving(true)
    setNotice(null)
    try {
      const saved = await api.routingRulesSave(rules)
      setRules(saved)
      setNotice('已保存任务路由与备用授权规则（不影响全局手选模型）')
    } finally {
      setSaving(false)
    }
  }

  return (
    <section aria-label="按任务选模与备用授权" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-4 text-sm">
      <div className="flex items-center justify-between gap-2">
        <div>
          <h3 className="font-medium text-foreground">按任务选模与备用模型</h3>
          <p className="text-xs text-muted-foreground">
            仅在主模型限流 (429) 且已授权时切换至适配备用模型；认证失败始终提示重登，不修改全局手选模型。
          </p>
        </div>
        <button
          type="button"
          disabled={saving}
          onClick={() => void handleSave()}
          className={buttonClass('primary', 'sm')}
        >
          <CheckIcon className={iconSize.xs} aria-hidden="true" />
          {saving ? '保存中…' : '保存规则'}
        </button>
      </div>

      {notice && (
        <div role="status" className="flex items-center gap-1.5 rounded-control bg-accent-soft px-3 py-1.5 text-xs text-accent-strong dark:text-accent">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          {notice}
        </div>
      )}

      <div className="flex flex-col gap-2">
        {rules.map((rule) => {
          const meta = TASK_KINDS.find((k) => k.key === rule.taskKind)
          return (
            <div key={rule.taskKind} className="flex flex-wrap items-center justify-between gap-3 rounded-control border border-border/70 bg-tonal/50 px-3 py-2 text-xs">
              <span className="font-medium text-foreground">{meta?.label ?? rule.taskKind}</span>
              <div className="flex flex-wrap items-center gap-2">
                <select
                  aria-label={`${meta?.label ?? rule.taskKind}主模型`}
                  value={rule.primaryId ?? ''}
                  onChange={(e) => updateRule(rule.taskKind, { primaryId: e.target.value || null })}
                  className="rounded-control border border-border bg-surface px-2 py-1 text-foreground"
                >
                  <option value="">沿用会话模型</option>
                  {models.map((m) => (
                    <option key={m.id} value={m.id}>{m.name}</option>
                  ))}
                </select>
                <label className="inline-flex items-center gap-1.5 text-muted-foreground">
                  <input
                    type="checkbox"
                    checked={rule.consent}
                    onChange={(e) => updateRule(rule.taskKind, { consent: e.target.checked })}
                  />
                  授权限流切换备用
                </label>
              </div>
            </div>
          )
        })}
      </div>
    </section>
  )
}
