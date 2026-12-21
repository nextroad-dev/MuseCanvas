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
  const pages = deck?.pages ?? []
  const current = pages[activeIdx] ?? null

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
        <div className="flex items-center gap-1.5">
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
          <aside aria-label="幻灯片缩略图" className="flex w-36 shrink-0 flex-col gap-1.5 overflow-auto">
            {pages.map((p, idx) => (
              <button
                key={p.id}
                type="button"
                onClick={() => setActiveIdx(idx)}
                className={buttonClass(idx === activeIdx ? 'primary' : 'tonal', 'sm', 'justify-start truncate')}
              >
                {idx + 1}. {p.title}
              </button>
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
                <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
                  <div className="rounded-control border border-border/70 bg-tonal/40 p-2">
                    <div className="font-medium text-muted-foreground">演讲者备注</div>
                    <p className="m-0 mt-1 text-foreground">{current.notes || '无备注'}</p>
                  </div>
                  <div className="rounded-control border border-border/70 bg-tonal/40 p-2">
                    <div className="font-medium text-muted-foreground">讲稿（播放时隐藏）</div>
                    <p className="m-0 mt-1 text-foreground">{current.script || '无讲稿'}</p>
                  </div>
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
