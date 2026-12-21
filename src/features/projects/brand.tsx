import { useCallback, useEffect, useState } from 'react'
import { PaletteIcon, SparkleIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ProjectBrandDiffPreview, ProjectBrandProfile } from '@/lib/contract'

export interface ProjectBrandPanelProps {
  projectId: string
  projectName: string
}

export function ProjectBrandPanel({ projectId, projectName }: ProjectBrandPanelProps) {
  const [profile, setProfile] = useState<ProjectBrandProfile | null>(null)
  const [primaryHex, setPrimaryHex] = useState('')
  const [fontInput, setFontInput] = useState('Google Sans, Noto Sans SC')
  const [diffPreview, setDiffPreview] = useState<ProjectBrandDiffPreview | null>(null)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const load = useCallback(async () => {
    setError(null)
    try {
      const data = await api.projectBrandGet(projectId)
      setProfile(data)
      const p = typeof data.palette.primary === 'string' ? data.palette.primary : ''
      setPrimaryHex(p)
      if (data.fontRefs.length > 0) setFontInput(data.fontRefs.join(', '))
    } catch (e) {
      setError(e instanceof Error ? e.message : '加载项目品牌规范失败')
    }
  }, [projectId])

  useEffect(() => {
    void load()
  }, [load])

  const parsedFonts = fontInput
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)

  const handlePreviewDiff = async () => {
    setError(null)
    try {
      const preview = await api.projectBrandPreviewDiff(
        projectId,
        { ...(profile?.palette ?? {}), primary: primaryHex },
        parsedFonts,
        profile?.assetIds ?? [],
      )
      setDiffPreview(preview)
    } catch (e) {
      setError(e instanceof Error ? e.message : '生成品牌差异预览失败')
    }
  }

  const handleSave = async () => {
    setSaving(true)
    setError(null)
    try {
      const saved = await api.projectBrandSave(
        projectId,
        { ...(profile?.palette ?? {}), primary: primaryHex },
        parsedFonts,
        profile?.assetIds ?? [],
      )
      setProfile(saved)
      setDiffPreview(null)
    } catch (e) {
      setError(e instanceof Error ? e.message : '保存项目品牌规范失败')
    } finally {
      setSaving(false)
    }
  }

  return (
    <section className="flex flex-col gap-3 rounded-card border border-border bg-surface p-4">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <PaletteIcon className={iconSize.sm} aria-hidden="true" />
          <h3 className="text-module text-foreground">品牌规范 · {projectName}</h3>
        </div>
        <span className="text-xs text-muted-foreground">按项目隔离，互不串用</span>
      </div>

      {error && (
        <div role="alert" className="flex items-center gap-1.5 rounded-control bg-danger-soft px-3 py-2 text-xs text-danger">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          <span>品牌主色值</span>
          <input
            type="text"
            value={primaryHex}
            onChange={(e) => setPrimaryHex(e.target.value)}
            className={inputClass}
          />
        </label>
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          <span>品牌字体栈（逗号分隔）</span>
          <input
            type="text"
            value={fontInput}
            onChange={(e) => setFontInput(e.target.value)}
            className={inputClass}
          />
        </label>
      </div>

      {diffPreview && (
        <div className="rounded-control border border-border bg-tonal p-2.5 text-xs text-foreground">
          <div className="font-medium">应用差异预览</div>
          <ul className="mt-1 list-disc pl-4 text-muted-foreground">
            {diffPreview.changes.map((c, idx) => (
              <li key={idx}>{c}</li>
            ))}
          </ul>
          {diffPreview.fontFallbacks.length > 0 && (
            <p className="mt-1 text-warning">缺字体替代提示：{diffPreview.fontFallbacks.join('；')}</p>
          )}
        </div>
      )}

      <div className="flex items-center gap-2">
        <button type="button" onClick={() => void handlePreviewDiff()} className={buttonClass('tonal', 'sm')}>
          <SparkleIcon className={iconSize.xs} aria-hidden="true" />
          <span>预览品牌差异</span>
        </button>
        <button type="button" disabled={saving} onClick={() => void handleSave()} className={buttonClass('primary', 'sm')}>
          <span>{saving ? '保存中…' : '保存品牌规范'}</span>
        </button>
      </div>
    </section>
  )
}
