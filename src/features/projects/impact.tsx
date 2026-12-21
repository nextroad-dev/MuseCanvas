/**
 * Artifact dependency impact preview & selective update view (F02).
 */
import { useState } from 'react'
import { CheckIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { DependencyImpactPreview, DependencyUpdateResult } from '@/lib/contract'

export function DependencyImpactPanel({
  artifactId,
  preview,
}: {
  artifactId: string
  preview: DependencyImpactPreview
}) {
  const [selected, setSelected] = useState<string[]>(preview.affectedIds)
  const [result, setResult] = useState<DependencyUpdateResult | null>(null)
  const [busy, setBusy] = useState(false)

  const toggle = (id: string) => {
    setSelected((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]))
  }

  const apply = async () => {
    setBusy(true)
    try {
      const res = await api.artifactDependencyUpdateSelected({
        artifactId,
        fromVersion: preview.fromVersion,
        toVersion: preview.toVersion,
        updateSet: selected,
      })
      setResult(res)
    } finally {
      setBusy(false)
    }
  }

  return (
    <section aria-label="依赖影响分析与按需更新" className="flex flex-col gap-2.5 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="flex items-center justify-between gap-2">
        <span className="font-medium text-foreground">
          上游版本 {preview.fromVersion} → {preview.toVersion} · 影响 {preview.affectedIds.length} 项（已去重）
        </span>
        <button
          type="button"
          disabled={busy || preview.cycleDetected}
          onClick={() => void apply()}
          className={buttonClass('primary', 'sm')}
        >
          <CheckIcon className={iconSize.xs} aria-hidden="true" />
          更新勾选项
        </button>
      </div>

      {preview.cycleDetected && (
        <div role="alert" className="flex items-center gap-1.5 rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          检测到循环依赖，已禁止自动更新。
        </div>
      )}

      <div className="flex flex-col gap-1">
        {preview.affectedIds.map((id) => (
          <label key={id} className="flex items-center gap-2 text-foreground">
            <input type="checkbox" checked={selected.includes(id)} onChange={() => toggle(id)} />
            <span className="font-mono">{id}</span>
          </label>
        ))}
      </div>

      {result && (
        <div className="rounded-control bg-tonal px-2.5 py-1.5 text-muted-foreground">
          已更新 {result.updatedIds.length} 项，标记过期 {result.staleIds.length} 项，失败保留旧指针 {result.preservedOldPointers.length} 项。
        </div>
      )}
    </section>
  )
}
