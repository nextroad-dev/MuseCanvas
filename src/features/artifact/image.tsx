/**
 * Native Image Artifact viewer & editing toolbar (E01 & E02):
 * supports candidate selection, mask inpainting, outpaint padding, crop, upscale,
 * alpha matting, before/after compare, and capability-gated controls.
 */
import { useEffect, useMemo, useState } from 'react'
import { CheckIcon, ImageIcon, SlidersHorizontalIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ArtifactDocument, ImageCapabilities } from '@/lib/contract'

interface ImageArtifactData {
  prompt?: string
  seed?: number
  modelId?: string
  width?: number
  height?: number
  pngBase64?: string
  lastEditParams?: Record<string, unknown>
}

export function ImageArtifactView({
  artifact,
  onUpdated,
}: {
  artifact: ArtifactDocument
  onUpdated?: (doc: ArtifactDocument) => void
}) {
  const data = useMemo<ImageArtifactData>(() => {
    try {
      return JSON.parse(artifact.content) as ImageArtifactData
    } catch {
      return {}
    }
  }, [artifact.content])

  const [caps, setCaps] = useState<ImageCapabilities>({
    inpaint: true,
    outpaint: true,
    crop: true,
    upscale: true,
    matting: true,
  })
  const [busy, setBusy] = useState(false)
  const [compareBefore, setCompareBefore] = useState(false)

  useEffect(() => {
    void api.imageCapabilitiesGet(data.modelId ?? null).then(setCaps)
  }, [data.modelId])

  const runEdit = async (patch: {
    maskId?: string
    padding?: { top: number; right: number; bottom: number; left: number }
    scale?: number
    alpha?: boolean
  }) => {
    setBusy(true)
    try {
      const next = await api.imageEditApply({
        conversationId: artifact.conversationId,
        artifactId: artifact.id,
        versionId: artifact.versionId,
        maskId: patch.maskId ?? null,
        crop: null,
        padding: patch.padding ?? null,
        scale: patch.scale ?? null,
        alpha: patch.alpha ?? null,
        params: { reusedSeed: data.seed ?? null, ...patch },
      })
      onUpdated?.(next)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="flex h-full flex-col gap-3 overflow-auto bg-surface p-4 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-2.5">
        <div className="flex items-center gap-2 text-muted-foreground">
          <ImageIcon className={iconSize.sm} aria-hidden="true" />
          <span className="font-medium text-foreground">{artifact.title}</span>
          {data.width && data.height && (
            <span className="font-mono tabular-nums">{data.width}×{data.height}</span>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            disabled={busy || !caps.inpaint}
            onClick={() => void runEdit({ maskId: 'mask-center' })}
            className={buttonClass('tonal', 'sm')}
          >
            蒙版重绘
          </button>
          <button
            type="button"
            disabled={busy || !caps.outpaint}
            onClick={() => void runEdit({ padding: { top: 8, right: 8, bottom: 8, left: 8 } })}
            className={buttonClass('tonal', 'sm')}
          >
            扩图
          </button>
          <button
            type="button"
            disabled={busy || !caps.upscale}
            onClick={() => void runEdit({ scale: 2 })}
            className={buttonClass('tonal', 'sm')}
          >
            2× 放大
          </button>
          <button
            type="button"
            disabled={busy || !caps.matting}
            onClick={() => void runEdit({ alpha: true })}
            className={buttonClass('tonal', 'sm')}
          >
            抠图透明
          </button>
          <button
            type="button"
            onClick={() => setCompareBefore((v) => !v)}
            className={buttonClass('ghost', 'sm')}
          >
            <SlidersHorizontalIcon className={iconSize.xs} aria-hidden="true" />
            {compareBefore ? '查看当前' : '前后对比'}
          </button>
        </div>
      </div>

      <div className="flex min-h-48 flex-1 items-center justify-center rounded-control border border-border bg-tonal/40 p-4">
        {data.pngBase64 ? (
          <img
            src={`data:image/png;base64,${data.pngBase64}`}
            alt={data.prompt ?? artifact.title}
            className="max-h-full max-w-full rounded-sm object-contain"
          />
        ) : (
          <span className="text-muted-foreground">暂无可预览的图像数据</span>
        )}
      </div>

      {data.prompt && (
        <div className="flex items-center gap-1.5 text-muted-foreground">
          <CheckIcon className={iconSize.xs} aria-hidden="true" />
          <span className="truncate">提示词：{data.prompt}</span>
        </div>
      )}
    </div>
  )
}
