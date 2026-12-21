/**
 * Single-project portable transfer export, integrity inspection, and collision-safe import (F05).
 */
import { useState } from 'react'
import { CheckIcon, DownloadSimpleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ProjectTransferImportResult,
  ProjectTransferManifest,
} from '@/lib/contract'

export function ProjectTransferPanel({ projectId }: { projectId: string }) {
  const [targetPath, setTargetPath] = useState('')
  const [manifest, setManifest] = useState<ProjectTransferManifest | null>(null)
  const [imported, setImported] = useState<ProjectTransferImportResult | null>(null)
  const [error, setError] = useState<string | null>(null)

  const handleExport = async () => {
    setError(null)
    try {
      const m = await api.projectTransferExport(projectId, targetPath, true)
      setManifest(m)
    } catch (e) {
      setError(e instanceof Error ? e.message : '项目迁移包导出失败')
    }
  }

  const handleImport = async () => {
    setError(null)
    try {
      const inspected = await api.projectTransferInspect(targetPath)
      setManifest(inspected)
      const res = await api.projectTransferImport(targetPath)
      setImported(res)
    } catch (e) {
      setError(e instanceof Error ? e.message : '迁移包校验失败（零写入）')
    }
  }

  return (
    <section aria-label="单项目完整迁移" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="font-medium text-foreground">项目完整迁移（含历史、分支、画布与流程，自动排除凭据）</div>
      <div className="flex flex-wrap items-center gap-2">
        <input
          type="text"
          value={targetPath}
          onChange={(e) => setTargetPath(e.target.value)}
          placeholder="输入迁移包路径 (.zip)"
          className="min-w-0 flex-1 rounded-control border border-border bg-tonal/50 px-2.5 py-1 text-foreground"
        />
        <button
          type="button"
          disabled={!targetPath.trim()}
          onClick={() => void handleExport()}
          className={buttonClass('tonal', 'sm')}
        >
          <DownloadSimpleIcon className={iconSize.xs} aria-hidden="true" />
          导出项目包
        </button>
        <button
          type="button"
          disabled={!targetPath.trim()}
          onClick={() => void handleImport()}
          className={buttonClass('primary', 'sm')}
        >
          <CheckIcon className={iconSize.xs} aria-hidden="true" />
          校验并导入
        </button>
      </div>

      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {error}
        </div>
      )}

      {manifest && (
        <div className="rounded-control bg-tonal/50 p-2 text-muted-foreground">
          清单 v{manifest.schemaVersion} · 项目「{manifest.projectName}」· 校验文件 {Object.keys(manifest.checksums).length} 项
        </div>
      )}

      {imported && (
        <div className="rounded-control bg-success-soft p-2 text-success">
          已导入为项目 {imported.importedProjectId}
          {imported.remappedForCollision ? '（检测到同 ID 冲突，已自动重映射全部 ID）' : ''}
        </div>
      )}
    </section>
  )
}
