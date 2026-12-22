/**
 * Storage usage analytics, deduplicated blob inspection, quarantine-first cleanup,
 * and backup retention management (F04).
 */
import { useEffect, useState } from 'react'
import { CheckIcon, TrashIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { StorageBlobEntry, StorageCleanupPreview } from '@/lib/contract'

export function StorageSettingsPanel() {
  const [blobs, setBlobs] = useState<StorageBlobEntry[]>([])
  const [preview, setPreview] = useState<StorageCleanupPreview | null>(null)
  const [retention, setRetention] = useState(5)

  useEffect(() => {
    void api.storageUsageReport().then(setBlobs)
  }, [])

  const totalBytes = blobs.reduce((acc, b) => acc + b.bytes, 0)

  const handlePreviewCleanup = async () => {
    const p = await api.storageCleanupPreview()
    setPreview(p)
  }

  const handleCommitCleanup = async () => {
    if (!preview) return
    const committed = await api.storageCleanupCommit(preview.previewId)
    setPreview(committed)
    const next = await api.storageUsageReport()
    setBlobs(next)
  }

  return (
    <section aria-label="存储空间与备份保留" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-4 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h3 className="m-0 text-sm font-medium text-foreground">存储空间去重与清理</h3>
          <p className="m-0 text-muted-foreground">
            共 {blobs.length} 个去重对象 · 实际占用 {(totalBytes / 1024).toFixed(1)} KiB（跨项目共享资产仅占一份）
          </p>
        </div>
        <button type="button" onClick={() => void handlePreviewCleanup()} className={buttonClass('tonal', 'sm')}>
          <TrashIcon className={iconSize.xs} aria-hidden="true" />
          扫描可清理空间
        </button>
      </div>

      {preview && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-control border border-border bg-tonal/60 px-3 py-2">
          <span>
            预览 {preview.previewId}：可回收 {preview.reclaimableBytes} B（{preview.quarantinedHashes.length} 个零引用对象）
            {preview.committed ? ' · 已提交清理' : ''}
          </span>
          {!preview.committed && (
            <button type="button" onClick={() => void handleCommitCleanup()} className={buttonClass('primary', 'sm')}>
              <CheckIcon className={iconSize.xs} aria-hidden="true" />
              确认释放
            </button>
          )}
        </div>
      )}

      <div className="flex items-center justify-between gap-2 border-t border-border pt-2">
        <label className="flex items-center gap-2 text-foreground">
          保留最近可恢复备份份数
          <input
            type="number"
            min={1}
            max={50}
            value={retention}
            onChange={(e) => setRetention(Math.max(1, Number(e.target.value) || 1))}
            className="w-16 rounded-control border border-border bg-tonal/50 px-2 py-1 text-foreground"
          />
        </label>
        <button
          type="button"
          onClick={() => void api.backupRetentionApply({ retention, keepLatest: true })}
          className={buttonClass('tonal', 'sm')}
        >
          应用保留策略
        </button>
      </div>
    </section>
  )
}
