import { useEffect, useState } from 'react'
import { buttonClass } from '@/components/ui/button'
import { Field } from '@/components/ui/field'
import { PreferenceRow } from '@/components/ui/preference-row'
import { SegmentedControl, type SegmentedOption } from '@/components/ui/segmented-control'
import type { ReasoningSummaryMode } from '@/lib/contract'
import { updateRuntimePreferences, useStore } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import { formatStyleSummary } from './style-editor'

const REASONING_SUMMARY_OPTIONS: readonly SegmentedOption<ReasoningSummaryMode>[] = [
  { value: 'off', label: '关闭' },
  { value: 'concise', label: '简洁' },
  { value: 'detailed', label: '详细' },
]

const MAX_INSTRUCTIONS = 64_000

export function memoryStatusLabel(enabled: boolean | null): string | undefined {
  if (enabled === null) return undefined
  return enabled ? '已开启' : '已关闭'
}

export function PersonalizationOverview({
  memoryEnabled,
  onOpenStyle,
  onOpenInstructions,
  onOpenMemory,
}: {
  memoryEnabled: boolean | null
  onOpenStyle: () => void
  onOpenInstructions: () => void
  onOpenMemory: () => void
}) {
  const preferences = useStore((s) => s.preferences)
  const stylePacks = useStore((s) => s.stylePacks)
  const hasInstructions = preferences.globalInstructions.trim().length > 0
  const memoryStatus = memoryStatusLabel(memoryEnabled)
  const styleStatus = formatStyleSummary(preferences.styleProfile, stylePacks)

  return (
    <section aria-label="个性化" className="settings-card flex flex-col">
      <SettingsDrillRow
        data-focus-key="personalization:style"
        title="风格偏好"
        status={styleStatus}
        onClick={onOpenStyle}
      />
      <SettingsDrillRow
        data-focus-key="personalization:instructions"
        title="自定义指令"
        status={hasInstructions ? '已设置' : '未设置'}
        onClick={onOpenInstructions}
      />
      <SettingsDrillRow
        data-focus-key="personalization:memory"
        title="长期记忆"
        status={memoryStatus}
        onClick={onOpenMemory}
      />
      <PreferenceRow title="思考摘要">
        <SegmentedControl<ReasoningSummaryMode>
          aria-label="思考摘要"
          value={preferences.reasoningSummaryMode}
          onChange={(reasoningSummaryMode) => void updateRuntimePreferences({ reasoningSummaryMode })}
          options={REASONING_SUMMARY_OPTIONS}
        />
      </PreferenceRow>
    </section>
  )
}

export function GlobalInstructionsPage({ onDirtyChange }: { onDirtyChange?: (dirty: boolean) => void }) {
  const saved = useStore((s) => s.preferences.globalInstructions)
  const [text, setText] = useState(saved)
  const [saving, setSaving] = useState(false)
  const [savedNotice, setSavedNotice] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    setText(saved)
  }, [saved])

  const dirty = text !== saved
  useEffect(() => {
    onDirtyChange?.(dirty)
    return () => onDirtyChange?.(false)
  }, [dirty, onDirtyChange])

  const save = async () => {
    if (saving) return
    setSaving(true)
    setSavedNotice(false)
    setError(null)
    try {
      const updated = await updateRuntimePreferences({ globalInstructions: text })
      if (updated) setSavedNotice(true)
      else setError('保存失败，请重试。')
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <Field label="自定义指令" htmlFor="global-instructions">
        <textarea
          id="global-instructions"
          value={text}
          maxLength={MAX_INSTRUCTIONS}
          rows={10}
          onChange={(e) => {
            setText(e.target.value)
            setSavedNotice(false)
            setError(null)
          }}
          placeholder="例如：默认使用简洁清晰的中文回答。"
          className="w-full resize-y rounded-control border border-border-control bg-surface px-3 py-2 text-sm text-foreground outline-none focus:border-border-focus"
        />
      </Field>
      {error && <p role="alert" className="text-xs text-danger">{error}</p>}
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs text-muted-foreground">
          {savedNotice ? '已保存' : `${text.length.toLocaleString()} / ${MAX_INSTRUCTIONS.toLocaleString()}`}
        </span>
        <div className="flex gap-2">
          {dirty && (
            <button type="button" onClick={() => setText(saved)} className={buttonClass('ghost', 'sm')}>
              还原
            </button>
          )}
          <button type="button" disabled={saving || !dirty} onClick={() => void save()} className={buttonClass('primary', 'sm')}>
            {saving ? '保存中…' : '保存'}
          </button>
        </div>
      </div>
    </div>
  )
}
