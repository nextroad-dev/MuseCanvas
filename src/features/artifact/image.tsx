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
import type { ArtifactDocument, ImageCapabilities, ImageGenerateResult } from '@/lib/contract'

interface ImageArtifactData {
  prompt?: string
  seed?: number
  modelId?: string
  width?: number
  height?: number
  pngBase64?: string
  lastEditParams?: Record<string, unknown>
}

// Survives renderer remounts (tab switches / version updates) so before/after compare remains usable.
const previousPngByArtifact = new Map<string, string>()

export interface ImageArtifactCallbacks {
  onUpdated?: (doc: ArtifactDocument) => void
  onSelectArtifact?: (doc: ArtifactDocument) => void
}

/** Notifies the host to refresh the artifact list and explicitly select the newly committed image. */
export function notifyImageArtifactCommitted(
  doc: ArtifactDocument,
  callbacks: ImageArtifactCallbacks,
): void {
  callbacks.onUpdated?.(doc)
  callbacks.onSelectArtifact?.(doc)
}

export function imageCapabilityModelId(artifactModelId?: string | null): string | null {
  const trimmed = artifactModelId?.trim()
  return trimmed ? trimmed : null
}

export function ImageArtifactView({
  artifact,
  onUpdated,
  onSelectArtifact,
}: {
  artifact: ArtifactDocument
  onUpdated?: (doc: ArtifactDocument) => void
  onSelectArtifact?: (doc: ArtifactDocument) => void
}) {
  const data = useMemo<ImageArtifactData>(() => {
    try {
      return JSON.parse(artifact.content) as ImageArtifactData
    } catch {
      return {}
    }
  }, [artifact.content])

  const [caps, setCaps] = useState<ImageCapabilities>({
    inpaint: false,
    outpaint: false,
    crop: true,
    upscale: true,
    matting: false,
  })
  const [busy, setBusy] = useState(false)
  const [compareBefore, setCompareBefore] = useState(false)
  const [genPrompt, setGenPrompt] = useState(data.prompt ?? '')
  const [genModelId, setGenModelId] = useState(data.modelId ?? '')
  const [genResult, setGenResult] = useState<ImageGenerateResult | null>(null)
  const [error, setError] = useState<string | null>(null)

  const handleGenerateCandidates = async () => {
    if (!genPrompt.trim() || !genModelId.trim()) return
    setBusy(true)
    setError(null)
    try {
      const res = await api.imageGenerateCandidates({
        conversationId: artifact.conversationId,
        prompt: genPrompt.trim(),
        referenceIds: [],
        count: 3,
        seed: data.seed ?? null,
        modelId: genModelId.trim(),
      })
      setGenResult(res)
    } catch (e) {
      setError(e instanceof Error ? e.message : '图片候选生成失败')
    } finally {
      setBusy(false)
    }
  }

  const handleCommitCandidate = async (candidateId: string) => {
    setBusy(true)
    setError(null)
    try {
      const doc = await api.imageCommitCandidate(
        artifact.conversationId,
        candidateId,
        artifact.title,
      )
      setGenResult(null)
      notifyImageArtifactCommitted(doc, { onUpdated, onSelectArtifact })
    } catch (e) {
      setError(e instanceof Error ? e.message : '保存候选图片失败')
    } finally {
      setBusy(false)
    }
  }

  // E02: capability lookup must follow the image artifact's own model, not the editable generation input.
  const artifactModelId = imageCapabilityModelId(data.modelId)
  useEffect(() => {
    let cancelled = false
    void api
      .imageCapabilitiesGet(artifactModelId)
      .then((next) => {
        if (!cancelled) setCaps(next)
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [artifactModelId])

  const [prevPngBase64, setPrevPngBase64] = useState<string | null>(
    () => previousPngByArtifact.get(artifact.id) ?? null,
  )
  useEffect(() => {
    setPrevPngBase64(previousPngByArtifact.get(artifact.id) ?? null)
    setCompareBefore(false)
  }, [artifact.id])
  const hasPreviousImage = Boolean(prevPngBase64)
  useEffect(() => {
    if (!hasPreviousImage) setCompareBefore(false)
  }, [hasPreviousImage])
  const [cropRect, setCropRect] = useState({ x: 0, y: 0, width: 64, height: 64 })

  const runEdit = async (patch: {
    maskId?: string
    crop?: { x: number; y: number; width: number; height: number }
    padding?: { top: number; right: number; bottom: number; left: number }
    scale?: number
    alpha?: boolean
  }) => {
    setBusy(true)
    setError(null)
    try {
      if (data.pngBase64) {
        previousPngByArtifact.set(artifact.id, data.pngBase64)
        setPrevPngBase64(data.pngBase64)
      }
      const next = await api.imageEditApply({
        conversationId: artifact.conversationId,
        artifactId: artifact.id,
        versionId: artifact.versionId,
        maskId: patch.maskId ?? null,
        crop: patch.crop ?? null,
        padding: patch.padding ?? null,
        scale: patch.scale ?? null,
        alpha: patch.alpha ?? null,
        params: { reusedSeed: data.seed ?? null, ...patch },
      })
      onUpdated?.(next)
    } catch (e) {
      setError(e instanceof Error ? e.message : '图像编辑失败')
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
            disabled={busy || !caps.crop}
            onClick={() =>
              void runEdit({
                crop: {
                  x: cropRect.x,
                  y: cropRect.y,
                  width: Math.min(cropRect.width, data.width ?? cropRect.width),
                  height: Math.min(cropRect.height, data.height ?? cropRect.height),
                },
              })
            }
            className={buttonClass('tonal', 'sm')}
          >
            裁剪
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
            disabled={!hasPreviousImage}
            title={!hasPreviousImage ? '暂无上一版图像可对比，请先执行一次编辑' : undefined}
            onClick={() => setCompareBefore((v) => !v)}
            className={buttonClass(compareBefore ? 'primary' : 'ghost', 'sm')}
          >
            <SlidersHorizontalIcon className={iconSize.xs} aria-hidden="true" />
            {compareBefore ? '退出对比' : '前后对比'}
          </button>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2 text-2xs text-muted-foreground">
        <span>裁剪区域：</span>
        <label className="inline-flex items-center gap-1">
          W
          <input
            type="number"
            min={1}
            value={cropRect.width}
            onChange={(e) => setCropRect((r) => ({ ...r, width: Math.max(1, Number(e.target.value) || 1) }))}
            className="w-14 rounded-control border border-border bg-surface px-1 py-0.5 text-foreground"
          />
        </label>
        <label className="inline-flex items-center gap-1">
          H
          <input
            type="number"
            min={1}
            value={cropRect.height}
            onChange={(e) => setCropRect((r) => ({ ...r, height: Math.max(1, Number(e.target.value) || 1) }))}
            className="w-14 rounded-control border border-border bg-surface px-1 py-0.5 text-foreground"
          />
        </label>
      </div>

      <div className="flex min-h-48 flex-1 items-center justify-center gap-4 rounded-control border border-border bg-tonal/40 p-4">
        {compareBefore && prevPngBase64 ? (
          <div className="grid w-full grid-cols-2 gap-3">
            <figure className="m-0 flex flex-col items-center gap-1">
              <figcaption className="text-2xs text-muted-foreground">编辑前</figcaption>
              <img
                src={`data:image/png;base64,${prevPngBase64}`}
                alt="编辑前"
                className="max-h-64 max-w-full rounded-sm object-contain"
              />
            </figure>
            <figure className="m-0 flex flex-col items-center gap-1">
              <figcaption className="text-2xs text-foreground">编辑后</figcaption>
              {data.pngBase64 && (
                <img
                  src={`data:image/png;base64,${data.pngBase64}`}
                  alt="编辑后"
                  className="max-h-64 max-w-full rounded-sm object-contain"
                />
              )}
            </figure>
          </div>
        ) : data.pngBase64 ? (
          <img
            src={`data:image/png;base64,${data.pngBase64}`}
            alt={data.prompt ?? artifact.title}
            className="max-h-full max-w-full rounded-sm object-contain"
          />
        ) : (
          <span className="text-muted-foreground">暂无可预览的图像数据</span>
        )}
      </div>

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-3 py-1.5 text-danger">
          {error}
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2 rounded-control border border-border/70 bg-tonal/40 p-2">
        <input
          type="text"
          value={genPrompt}
          onChange={(e) => setGenPrompt(e.target.value)}
          placeholder="输入新提示词生成多候选图（支持参考图）"
          className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
        />
        <input
          type="text"
          value={genModelId}
          onChange={(e) => setGenModelId(e.target.value)}
          placeholder="图片模型 ID（必填）"
          aria-label="图片模型 ID"
          className="w-40 rounded-control border border-border bg-surface px-2 py-1 text-foreground"
        />
        <button
          type="button"
          disabled={busy || !genPrompt.trim() || !genModelId.trim()}
          onClick={() => void handleGenerateCandidates()}
          className={buttonClass('primary', 'sm')}
        >
          生成多候选
        </button>
      </div>

      {genResult && genResult.candidates.length > 0 && (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
          {genResult.candidates.map((cand) => (
            <div key={cand.id} className="flex flex-col gap-1.5 rounded-control border border-border bg-tonal/30 p-2">
              {cand.pngBase64 ? (
                <img
                  src={`data:image/png;base64,${cand.pngBase64}`}
                  alt={`候选 ${cand.index + 1}`}
                  className="h-24 w-full rounded-sm object-contain"
                />
              ) : (
                <div className="flex h-24 items-center justify-center text-danger">
                  {cand.error ?? '生成失败'}
                </div>
              )}
              <button
                type="button"
                disabled={busy || !cand.pngBase64}
                onClick={() => void handleCommitCandidate(cand.id)}
                className={buttonClass('tonal', 'sm')}
              >
                采用候选 #{cand.index + 1}
              </button>
            </div>
          ))}
        </div>
      )}

      {data.prompt && (
        <div className="flex items-center gap-1.5 text-muted-foreground">
          <CheckIcon className={iconSize.xs} aria-hidden="true" />
          <span className="truncate">提示词：{data.prompt}</span>
        </div>
      )}
    </div>
  )
}
