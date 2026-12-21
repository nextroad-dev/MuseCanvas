/**
 * Slides Deck Artifact renderer (E05 & E06): thumbnail rail with reorder, speaker notes,
 * hidden script during presentation mode, and single-slide redo isolation.
 */
import { useMemo, useState } from 'react'
import { ArrowClockwiseIcon, ArrowsOutSimpleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ArtifactDocument, SlideDeckSpec } from '@/lib/contract'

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

  const [activeIdx, setActiveIdx] = useState(0)
  const [presenting, setPresenting] = useState(false)
  const [draftNotes, setDraftNotes] = useState<string | null>(null)
  const [draftScript, setDraftScript] = useState<string | null>(null)
  const pages = deck?.pages ?? []
  const current = pages[activeIdx] ?? null

  const moveSlide = async (idx: number, delta: -1 | 1) => {
    const target = idx + delta
    if (target < 0 || target >= pages.length) return
    const nextOrder = pages.map((p) => p.id)
    const [moved] = nextOrder.splice(idx, 1)
    nextOrder.splice(target, 0, moved)
    const next = await api.slidesReorder(
      artifact.conversationId,
      artifact.id,
      artifact.versionId,
      nextOrder,
    )
    setActiveIdx(target)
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
      `${current.title}（重做）`,
      current.notes,
    )
    onUpdated?.(next)
  }

  return (
    <div className="flex h-full flex-col gap-3 overflow-auto bg-surface p-4 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-2">
        <span className="font-medium text-foreground">
          {artifact.title} · 共 {pages.length} 页 · 主题 {deck?.theme ?? 'default'}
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
              <option value="editorial">杂志主题 (editorial)</option>
              <option value="minimal">极简主题 (minimal)</option>
              <option value="contrast">高对比主题 (contrast)</option>
              <option value="warm">暖纸主题 (warm)</option>
            </select>
          )}
          {current && (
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
          <aside aria-label="幻灯片缩略图" className="flex w-44 shrink-0 flex-col gap-1.5 overflow-auto">
            {pages.map((p, idx) => (
              <div key={p.id} className="flex items-center gap-1">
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
                  onClick={() => void moveSlide(idx, -1)}
                  className="rounded-sm px-1 text-xs text-muted-foreground hover:bg-tonal-hover disabled:opacity-40"
                >
                  ↑
                </button>
                <button
                  type="button"
                  disabled={idx === pages.length - 1}
                  aria-label={`下移第 ${idx + 1} 页`}
                  onClick={() => void moveSlide(idx, 1)}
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
              <div className="flex min-h-48 flex-1 flex-col justify-center rounded-control border border-border bg-tonal/40 p-6">
                <h2 className="m-0 text-lg font-semibold text-foreground">{current.title}</h2>
                <div className="mt-3 flex flex-col gap-1.5 text-sm text-foreground">
                  {current.shapes.map((s) => (
                    <p key={s.id} className="m-0">{s.text ?? `[${s.kind}]`}</p>
                  ))}
                </div>
              </div>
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
