/**
 * Slides Deck Artifact renderer (E05 & E06): drag-and-drop thumbnail rail with reorder,
 * synchronized visual themes across editing and playback, speaker notes,
 * hidden script during presentation mode, and single-slide redo isolation.
 */
import { useMemo, useState } from 'react'
import { ArrowClockwiseIcon, ArrowsOutSimpleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { cn } from '@/lib/cn'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ArtifactDocument, SlideDeckSpec, SlidePageSpec } from '@/lib/contract'

export interface SlideThemeVisual {
  label: string
  stageClass: string
  titleClass: string
  bodyClass: string
}

export const SLIDE_THEME_STYLES: Record<string, SlideThemeVisual> = {
  editorial: {
    label: '杂志主题 (editorial)',
    stageClass: 'border-border bg-surface font-serif shadow-soft',
    titleClass: 'text-foreground tracking-tight',
    bodyClass: 'text-foreground/90',
  },
  minimal: {
    label: '极简主题 (minimal)',
    stageClass: 'border-border/60 bg-surface font-sans',
    titleClass: 'text-foreground font-medium',
    bodyClass: 'text-muted-foreground',
  },
  contrast: {
    label: '高对比主题 (contrast)',
    stageClass: 'border-accent bg-tonal-selected font-sans shadow-soft',
    titleClass: 'text-accent-strong dark:text-accent font-bold',
    bodyClass: 'text-foreground',
  },
  warm: {
    label: '暖纸主题 (warm)',
    stageClass: 'border-warning-border bg-warning-soft/30 font-serif',
    titleClass: 'text-foreground',
    bodyClass: 'text-foreground/90',
  },
}

export function resolveSlideThemeStyle(theme?: string | null): SlideThemeVisual {
  return SLIDE_THEME_STYLES[theme ?? 'editorial'] ?? SLIDE_THEME_STYLES.editorial
}

// Preserves selected slide across renderer remounts (theme update / new version).
const lastSlideIndexByArtifact = new Map<string, number>()

/** Pure reorder helper preserving each slide's notes, script, shapes, and revision intact. */
export function reorderSlidesList(
  pages: SlidePageSpec[],
  fromIdx: number,
  toIdx: number,
): SlidePageSpec[] {
  if (
    fromIdx < 0 ||
    toIdx < 0 ||
    fromIdx >= pages.length ||
    toIdx >= pages.length ||
    fromIdx === toIdx
  ) {
    return pages
  }
  const next = [...pages]
  const [moved] = next.splice(fromIdx, 1)
  next.splice(toIdx, 0, moved)
  return next
}

export function SlidesArtifactView({
  artifact,
  onUpdated,
}: {
  artifact: ArtifactDocument
  onUpdated?: (doc: ArtifactDocument) => void
}) {
  const deck = useMemo<SlideDeckSpec | null>(() => {
    try {
      return JSON.parse(artifact.content) as SlideDeckSpec
    } catch {
      return null
    }
  }, [artifact.content])

  const [activeIdx, setActiveIdx] = useState(() => Math.max(0, lastSlideIndexByArtifact.get(artifact.id) ?? 0))
  const [presenting, setPresenting] = useState(false)
  const [draftNotes, setDraftNotes] = useState<string | null>(null)
  const [draftScript, setDraftScript] = useState<string | null>(null)
  const [dragFromIdx, setDragFromIdx] = useState<number | null>(null)
  const pages = deck?.pages ?? []
  const safeActiveIdx = Math.min(activeIdx, Math.max(0, pages.length - 1))
  const current = pages[safeActiveIdx] ?? null
  const themeStyle = resolveSlideThemeStyle(deck?.theme)
  lastSlideIndexByArtifact.set(artifact.id, safeActiveIdx)

  const commitReorder = async (fromIdx: number, toIdx: number) => {
    const reordered = reorderSlidesList(pages, fromIdx, toIdx)
    if (reordered === pages) return
    const next = await api.slidesReorder(
      artifact.conversationId,
      artifact.id,
      artifact.versionId,
      reordered.map((p) => p.id),
    )
    setActiveIdx(toIdx)
    onUpdated?.(next)
  }

  const saveActivePage = async () => {
    if (!current) return
    const next = await api.slidesUpdatePage(
      artifact.conversationId,
      artifact.id,
      artifact.versionId,
      {
        ...current,
        notes: draftNotes ?? current.notes,
        script: draftScript ?? current.script,
      },
      deck?.theme ?? null,
    )
    setDraftNotes(null)
    setDraftScript(null)
    onUpdated?.(next)
  }

  const redoActive = async () => {
    if (!current) return
    const next = await api.slidesRedoSinglePage(
      artifact.conversationId,
      artifact.id,
      artifact.versionId,
      current.id,
      current.title,
      current.notes,
    )
    onUpdated?.(next)
  }

  return (
    <div
      data-slides-theme={deck?.theme ?? 'editorial'}
      data-slides-presenting={presenting ? 'true' : 'false'}
      className="flex h-full flex-col gap-3 overflow-auto bg-surface p-4 text-xs"
    >
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-2">
        <span className="font-medium text-foreground">
          {artifact.title} · 共 {pages.length} 页 · 主题 {deck?.theme ?? 'editorial'}
        </span>
        <div className="flex flex-wrap items-center gap-1.5">
          {current && (
            <select
              aria-label="演示文稿主题"
              value={deck?.theme ?? 'editorial'}
              onChange={(e) => {
                const nextTheme = e.target.value
                void api
                  .slidesUpdatePage(
                    artifact.conversationId,
                    artifact.id,
                    artifact.versionId,
                    current,
                    nextTheme,
                  )
                  .then((next) => onUpdated?.(next))
              }}
              className="rounded-control border border-border bg-surface px-2 py-1 text-2xs text-foreground"
            >
              {Object.entries(SLIDE_THEME_STYLES).map(([key, cfg]) => (
                <option key={key} value={key}>
                  {cfg.label}
                </option>
              ))}
            </select>
          )}
          {current && !presenting && (
            <button type="button" onClick={() => void redoActive()} className={buttonClass('tonal', 'sm')}>
              <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
              重做当前页
            </button>
          )}
          <button
            type="button"
            onClick={() => setPresenting((v) => !v)}
            className={buttonClass(presenting ? 'primary' : 'tonal', 'sm')}
          >
            <ArrowsOutSimpleIcon className={iconSize.xs} aria-hidden="true" />
            {presenting ? '退出播放' : '全屏播放'}
          </button>
        </div>
      </div>

      <div className="flex min-h-0 flex-1 gap-3">
        {!presenting && (
          <aside aria-label="幻灯片缩略图" className="flex w-48 shrink-0 flex-col gap-1.5 overflow-auto">
            {pages.map((p, idx) => (
              <div
                key={p.id}
                draggable
                onDragStart={() => setDragFromIdx(idx)}
                onDragOver={(e) => e.preventDefault()}
                onDrop={() => {
                  if (dragFromIdx !== null && dragFromIdx !== idx) {
                    void commitReorder(dragFromIdx, idx)
                  }
                  setDragFromIdx(null)
                }}
                onDragEnd={() => setDragFromIdx(null)}
                className={cn(
                  'flex items-center gap-1 rounded-control p-0.5',
                  dragFromIdx === idx && 'opacity-50',
                )}
              >
                <button
                  type="button"
                  onClick={() => {
                    setActiveIdx(idx)
                    setDraftNotes(null)
                    setDraftScript(null)
                  }}
                  className={buttonClass(idx === activeIdx ? 'primary' : 'tonal', 'sm', 'min-w-0 flex-1 justify-start truncate')}
                >
                  {idx + 1}. {p.title}
                </button>
                <button
                  type="button"
                  disabled={idx === 0}
                  aria-label={`上移第 ${idx + 1} 页`}
                  onClick={() => void commitReorder(idx, idx - 1)}
                  className="rounded-sm px-1 text-xs text-muted-foreground hover:bg-tonal-hover disabled:opacity-40"
                >
                  ↑
                </button>
                <button
                  type="button"
                  disabled={idx === pages.length - 1}
                  aria-label={`下移第 ${idx + 1} 页`}
                  onClick={() => void commitReorder(idx, idx + 1)}
                  className="rounded-sm px-1 text-xs text-muted-foreground hover:bg-tonal-hover disabled:opacity-40"
                >
                  ↓
                </button>
              </div>
            ))}
          </aside>
        )}

        <div className="flex min-w-0 flex-1 flex-col gap-2">
          {current ? (
            <>
              <div
                className={cn(
                  'flex min-h-48 flex-1 flex-col justify-center rounded-control border p-6 transition-colors',
                  themeStyle.stageClass,
                )}
              >
                <h2 className={cn('m-0 text-lg font-semibold', themeStyle.titleClass)}>{current.title}</h2>
                <div className={cn('mt-3 flex flex-col gap-1.5 text-sm', themeStyle.bodyClass)}>
                  {current.shapes.map((s) => (
                    <p key={s.id} className="m-0">{s.text ?? `[${s.kind}]`}</p>
                  ))}
                </div>
              </div>
              {presenting && pages.length > 1 && (
                <div className="flex items-center justify-between text-muted-foreground">
                  <button
                    type="button"
                    disabled={activeIdx <= 0}
                    onClick={() => setActiveIdx((i) => Math.max(0, i - 1))}
                    className={buttonClass('tonal', 'sm')}
                  >
                    上一页
                  </button>
                  <span>第 {activeIdx + 1} / {pages.length} 页（讲稿与备注已隐藏）</span>
                  <button
                    type="button"
                    disabled={activeIdx >= pages.length - 1}
                    onClick={() => setActiveIdx((i) => Math.min(pages.length - 1, i + 1))}
                    className={buttonClass('tonal', 'sm')}
                  >
                    下一页
                  </button>
                </div>
              )}
              {!presenting && (
                <div className="flex flex-col gap-2">
                  <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
                    <div className="rounded-control border border-border/70 bg-tonal/40 p-2">
                      <div className="font-medium text-muted-foreground">演讲者备注</div>
                      <textarea
                        rows={2}
                        value={draftNotes ?? current.notes}
                        onChange={(e) => setDraftNotes(e.target.value)}
                        className="mt-1 w-full rounded-sm border border-border bg-surface p-1.5 text-foreground"
                      />
                    </div>
                    <div className="rounded-control border border-border/70 bg-tonal/40 p-2">
                      <div className="font-medium text-muted-foreground">讲稿（播放时隐藏）</div>
                      <textarea
                        rows={2}
                        value={draftScript ?? current.script}
                        onChange={(e) => setDraftScript(e.target.value)}
                        className="mt-1 w-full rounded-sm border border-border bg-surface p-1.5 text-foreground"
                      />
                    </div>
                  </div>
                  {(draftNotes !== null || draftScript !== null) && (
                    <div className="flex justify-end">
                      <button type="button" onClick={() => void saveActivePage()} className={buttonClass('primary', 'sm')}>
                        保存当前页备注与讲稿
                      </button>
                    </div>
                  )}
                </div>
              )}
            </>
          ) : (
            <div className="text-muted-foreground">暂无幻灯片页面</div>
          )}
        </div>
      </div>
    </div>
  )
}
