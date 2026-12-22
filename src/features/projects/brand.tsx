import { useCallback, useEffect, useMemo, useState } from 'react'
import { PaletteIcon, SparkleIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ArtifactType,
  LibraryArtifactItem,
  ProjectAssetBinding,
  ProjectBrandDiffPreview,
  ProjectBrandProfile,
} from '@/lib/contract'

export interface ProjectBrandPanelProps {
  projectId: string
  projectName: string
}

export interface BrandVisualDiffResult {
  beforeSnippet: string
  afterSnippet: string
  appliedContent: string
  summaryLines: string[]
}

/**
 * Computes deterministic branded content & visual diff when applying a project's brand profile
 * (palette, font stack, and bound logo/asset IDs) to an HTML, Composition, or Slides artifact.
 */
export function buildBrandAppliedContent(
  content: string,
  type: ArtifactType,
  palette: Record<string, unknown>,
  fontRefs: string[],
  assetIds: string[],
): BrandVisualDiffResult {
  const rawPrimary = typeof palette.primary === 'string' ? palette.primary.trim() : ''
  // Only accept strict hex colors / safe font tokens so brand values can never break out of CSS.
  const primary = /^#[0-9a-fA-F]{3,8}$/.test(rawPrimary) ? rawPrimary : ''
  const safeFonts = fontRefs
    .map((f) => f.replace(/[^a-zA-Z0-9\u4e00-\u9fff _-]/g, '').trim())
    .filter(Boolean)
  const fontStack =
    safeFonts.length > 0 ? safeFonts.join(', ') : 'Google Sans, Noto Sans SC, sans-serif'
  const summaryLines: string[] = []
  if (primary) summaryLines.push(`主题主色 -> ${primary}`)
  if (safeFonts.length > 0) summaryLines.push(`字体栈 -> ${fontStack}`)
  if (assetIds.length > 0) summaryLines.push(`绑定品牌资源 -> ${assetIds.length} 项`)

  if (type === 'html') {
    const cssFont = safeFonts.length > 0 ? `${fontStack}, sans-serif` : fontStack
    const cssRule = `<style data-brand-profile="true">:root{${primary ? `--brand-primary:${primary};` : ''}--brand-font:${cssFont};}body{font-family:${cssFont};}</style>`
    const stripped = content.replace(/<style data-brand-profile="true">[\s\S]*?<\/style>/gi, '')
    const appliedContent = stripped.includes('</head>')
      ? stripped.replace('</head>', `${cssRule}</head>`)
      : `${cssRule}${stripped}`
    return {
      beforeSnippet: content.slice(0, 140),
      afterSnippet: appliedContent.slice(0, 180),
      appliedContent,
      summaryLines,
    }
  }

  if (type === 'composition') {
    try {
      const parsed = JSON.parse(content) as Record<string, unknown>
      if (parsed.schemaVersion === 2) {
        const prevTheme = (parsed.theme as Record<string, unknown> | undefined) ?? {}
        const nextTheme: Record<string, unknown> = { ...prevTheme }
        if (primary) nextTheme.accent = primary
        if (safeFonts.length > 0) {
          nextTheme.font = fontStack.toLowerCase().includes('serif') ? 'serif' : 'sans'
        }
        const appliedContent = JSON.stringify({ ...parsed, theme: nextTheme }, null, 2)
        return {
          beforeSnippet: JSON.stringify(prevTheme),
          afterSnippet: JSON.stringify(nextTheme),
          appliedContent,
          summaryLines,
        }
      }
      // Composition v1 strictly forbids top-level `theme`; apply the brand accent via valid
      // node style tokens (Text.tone = "accent") so the resulting spec always stays valid.
      const applied = JSON.parse(content) as {
        root?: { type?: string; tone?: string; children?: unknown[] }
      }
      const visit = (node: unknown) => {
        if (!node || typeof node !== 'object') return
        const obj = node as { type?: string; tone?: string; children?: unknown[] }
        if (primary && obj.type === 'Text') obj.tone = 'accent'
        if (Array.isArray(obj.children)) obj.children.forEach(visit)
      }
      if (applied.root) visit(applied.root)
      const appliedContent = JSON.stringify(applied, null, 2)
      return {
        beforeSnippet: content.slice(0, 140),
        afterSnippet: appliedContent.slice(0, 180),
        appliedContent,
        summaryLines,
      }
    } catch {
      return { beforeSnippet: content.slice(0, 120), afterSnippet: content.slice(0, 120), appliedContent: content, summaryLines }
    }
  }

  if (type === 'slides') {
    try {
      const parsed = JSON.parse(content) as Record<string, unknown>
      const prevTheme = String(parsed.theme ?? 'editorial')
      const nextTheme = primary ? 'contrast' : prevTheme
      const appliedContent = JSON.stringify(
        {
          ...parsed,
          theme: nextTheme,
          brandPalette: primary ? { primary } : {},
          brandFonts: safeFonts,
        },
        null,
        2,
      )
      return {
        beforeSnippet: `theme: ${prevTheme}`,
        afterSnippet: `theme: ${nextTheme} · fonts: ${fontStack}`,
        appliedContent,
        summaryLines,
      }
    } catch {
      return { beforeSnippet: content.slice(0, 120), afterSnippet: content.slice(0, 120), appliedContent: content, summaryLines }
    }
  }

  return {
    beforeSnippet: content.slice(0, 120),
    afterSnippet: content.slice(0, 120),
    appliedContent: content,
    summaryLines,
  }
}

export function ProjectBrandPanel({ projectId, projectName }: ProjectBrandPanelProps) {
  const [profile, setProfile] = useState<ProjectBrandProfile | null>(null)
  const [primaryHex, setPrimaryHex] = useState('')
  const [fontInput, setFontInput] = useState('Google Sans, Noto Sans SC')
  const [boundAssetIds, setBoundAssetIds] = useState<string[]>([])
  const [projectAssets, setProjectAssets] = useState<ProjectAssetBinding[]>([])
  const [projectArtifacts, setProjectArtifacts] = useState<LibraryArtifactItem[]>([])
  const [selectedArtifactId, setSelectedArtifactId] = useState<string>('')
  const [diffPreview, setDiffPreview] = useState<ProjectBrandDiffPreview | null>(null)
  const [visualDiff, setVisualDiff] = useState<BrandVisualDiffResult | null>(null)
  const [visualDiffBinding, setVisualDiffBinding] = useState<{ projectId: string; artifactId: string; versionId: string } | null>(null)
  const [applyNotice, setApplyNotice] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  const [applying, setApplying] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const load = useCallback(async () => {
    setError(null)
    try {
      const [data, assets, artifactsRes] = await Promise.all([
        api.projectBrandGet(projectId),
        api.projectListAssets(projectId).catch(() => [] as ProjectAssetBinding[]),
        api.libraryListArtifacts({ scope: 'project', projectId }).catch(() => ({ items: [] as LibraryArtifactItem[], total: 0, hasMore: false })),
      ])
      const artifacts = Array.isArray(artifactsRes) ? artifactsRes : artifactsRes.items
      setProfile(data)
      setBoundAssetIds(data.assetIds ?? [])
      setProjectAssets(assets)
      setProjectArtifacts(artifacts)
      if (artifacts.length > 0 && !selectedArtifactId) {
        setSelectedArtifactId(artifacts[0].artifactId)
      }
      const p = typeof data.palette.primary === 'string' ? data.palette.primary : ''
      setPrimaryHex(p)
      if (data.fontRefs.length > 0) setFontInput(data.fontRefs.join(', '))
    } catch (e) {
      setError(e instanceof Error ? e.message : '加载项目品牌规范失败')
    }
  }, [projectId, selectedArtifactId])

  useEffect(() => {
    void load()
  }, [load])

  const parsedFonts = useMemo(
    () =>
      fontInput
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
    [fontInput],
  )

  const handlePreviewDiff = async () => {
    setError(null)
    setApplyNotice(null)
    try {
      const nextPalette = { ...(profile?.palette ?? {}), primary: primaryHex }
      const preview = await api.projectBrandPreviewDiff(
        projectId,
        nextPalette,
        parsedFonts,
        boundAssetIds,
      )
      setDiffPreview(preview)
      if (selectedArtifactId) {
        const doc = await api.artifactRead(selectedArtifactId)
        setVisualDiff(
          buildBrandAppliedContent(doc.content, doc.type, nextPalette, parsedFonts, boundAssetIds),
        )
        setVisualDiffBinding({ projectId, artifactId: doc.id, versionId: doc.versionId })
      } else {
        setVisualDiff(null)
        setVisualDiffBinding(null)
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : '生成品牌差异预览失败')
    }
  }

  const handleApplyToArtifact = async () => {
    if (!selectedArtifactId || !visualDiff || !visualDiffBinding) return
    setApplying(true)
    setError(null)
    try {
      const doc = await api.artifactRead(selectedArtifactId)
      if (
        visualDiffBinding.projectId !== projectId ||
        doc.id !== selectedArtifactId ||
        doc.id !== visualDiffBinding.artifactId ||
        doc.versionId !== visualDiffBinding.versionId
      ) {
        setVisualDiff(null)
        setVisualDiffBinding(null)
        throw new Error('目标作品或项目已切换/版本已变化，请重新预览品牌差异后再应用')
      }
      const updated = await api.artifactUpdate(
        doc.id,
        doc.versionId,
        visualDiff.appliedContent,
        doc.title,
        `应用项目「${projectName}」品牌规范`,
      )
      setApplyNotice(`已将品牌规范应用到「${updated.title}」并生成新版本 v${updated.versionNumber}`)
    } catch (e) {
      setError(e instanceof Error ? e.message : '应用品牌规范到作品失败')
    } finally {
      setApplying(false)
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
        boundAssetIds,
      )
      setProfile(saved)
      setDiffPreview(null)
      setApplyNotice('项目品牌规范已保存，引用中的品牌资源已受防误删保护')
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
        <span className="text-xs text-muted-foreground">按项目隔离，引用资源禁止误删</span>
      </div>

      {error && (
        <div role="alert" className="flex items-center gap-1.5 rounded-control bg-danger-soft px-3 py-2 text-xs text-danger">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {applyNotice && (
        <div role="status" className="rounded-control bg-success-soft px-3 py-2 text-xs text-success">
          {applyNotice}
        </div>
      )}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          <span>品牌主色值</span>
          <input
            type="text"
            value={primaryHex}
            onChange={(e) => setPrimaryHex(e.target.value)}
            placeholder="例如品牌主色值（如 accent 色号）"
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

      {projectAssets.length > 0 && (
        <div className="flex flex-col gap-1.5 rounded-control border border-border bg-tonal/40 p-2.5 text-xs">
          <span className="font-medium text-foreground">绑定品牌资源（标志/模板，引用期间禁止误删）</span>
          <div className="flex flex-wrap gap-2">
            {projectAssets.map((binding) => {
              const checked = boundAssetIds.includes(binding.asset.id)
              return (
                <label key={binding.asset.id} className="inline-flex cursor-pointer items-center gap-1.5 text-foreground">
                  <input
                    type="checkbox"
                    checked={checked}
                    onChange={(e) =>
                      setBoundAssetIds((prev) =>
                        e.target.checked
                          ? [...new Set([...prev, binding.asset.id])]
                          : prev.filter((id) => id !== binding.asset.id),
                      )
                    }
                  />
                  <span>{binding.displayName || binding.asset.originalName}</span>
                </label>
              )
            })}
          </div>
        </div>
      )}

      {projectArtifacts.length > 0 && (
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          <span>选择目标作品预览并应用品牌视觉差异</span>
          <select
            aria-label="品牌应用目标作品"
            value={selectedArtifactId}
            onChange={(e) => {
              setSelectedArtifactId(e.target.value)
              setVisualDiff(null)
              setVisualDiffBinding(null)
              setApplyNotice(null)
            }}
            className={inputClass}
          >
            {projectArtifacts.map((art) => (
              <option key={art.artifactId} value={art.artifactId}>
                {art.title}（{art.type} · v{art.versionCount}）
              </option>
            ))}
          </select>
        </label>
      )}

      {diffPreview && (
        <div className="flex flex-col gap-2 rounded-control border border-border bg-tonal p-2.5 text-xs text-foreground">
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium">应用视觉差异预览</span>
            {primaryHex.trim() && (
              <span className="inline-flex items-center gap-1.5 font-mono text-2xs text-muted-foreground">
                <span
                  className="inline-block h-3.5 w-3.5 rounded-sm border border-border"
                  style={{ backgroundColor: primaryHex.trim() }}
                />
                {primaryHex.trim()}
              </span>
            )}
          </div>
          <ul className="m-0 list-disc pl-4 text-muted-foreground">
            {diffPreview.changes.map((c, idx) => (
              <li key={idx}>{c}</li>
            ))}
          </ul>
          {visualDiff && (
            <div className="grid grid-cols-1 gap-2 pt-1 sm:grid-cols-2">
              <div className="rounded-sm border border-border bg-surface p-2">
                <div className="text-2xs text-muted-foreground">应用前</div>
                <pre className="mt-1 max-h-24 overflow-auto font-mono text-2xs whitespace-pre-wrap text-foreground">
                  {visualDiff.beforeSnippet}
                </pre>
              </div>
              <div
                className="rounded-sm border border-border bg-surface p-2"
                style={{
                  fontFamily: parsedFonts.join(', ') || undefined,
                  borderTopColor: primaryHex.trim() || undefined,
                  borderTopWidth: primaryHex.trim() ? '3px' : undefined,
                }}
              >
                <div className="text-2xs text-muted-foreground">应用后预览</div>
                <pre className="mt-1 max-h-24 overflow-auto font-mono text-2xs whitespace-pre-wrap text-foreground">
                  {visualDiff.afterSnippet}
                </pre>
              </div>
            </div>
          )}
          {diffPreview.fontFallbacks.length > 0 && (
            <p className="m-0 text-warning">缺字体替代提示：{diffPreview.fontFallbacks.join('；')}</p>
          )}
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2">
        <button type="button" onClick={() => void handlePreviewDiff()} className={buttonClass('tonal', 'sm')}>
          <SparkleIcon className={iconSize.xs} aria-hidden="true" />
          <span>预览品牌差异</span>
        </button>
        {visualDiff && selectedArtifactId && (
          <button
            type="button"
            disabled={applying}
            onClick={() => void handleApplyToArtifact()}
            className={buttonClass('tonal', 'sm')}
          >
            <span>{applying ? '应用中…' : '应用品牌到所选作品'}</span>
          </button>
        )}
        <button type="button" disabled={saving} onClick={() => void handleSave()} className={buttonClass('primary', 'sm')}>
          <span>{saving ? '保存中…' : '保存品牌规范'}</span>
        </button>
      </div>
    </section>
  )
}
