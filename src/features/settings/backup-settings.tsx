import { useEffect, useRef, useState } from 'react'
import { CaretRightIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { PreferenceRow } from '@/components/ui/preference-row'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { BackupRestoreResult } from '@/lib/contract'
import {
  createBackupWorkflow,
  initialBackupWorkflowState,
  type BackupWorkflowApi,
  type BackupWorkflowState,
} from './backup-controller'
import {
  extractFileName,
  formatBackupBytes,
  formatBackupCountsSummary,
  formatExcludedCategory,
  formatReconfigureSummary,
  formatTimestampZh,
} from './backup-helpers'

export type BackupSettingsApi = BackupWorkflowApi

export function BackupSettings({
  api,
  onRestored,
}: {
  api: BackupSettingsApi
  onRestored?: (result: BackupRestoreResult) => void
}) {
  const [state, setState] = useState<BackupWorkflowState>(() => initialBackupWorkflowState())
  const [exportPathInput, setExportPathInput] = useState('')
  const [restorePathInput, setRestorePathInput] = useState('')

  const onRestoredRef = useRef(onRestored)
  onRestoredRef.current = onRestored

  const [workflow, setWorkflow] = useState<ReturnType<typeof createBackupWorkflow> | null>(null)

  // Own the workflow entirely inside the effect lifecycle: StrictMode's
  // setup → cleanup → setup cycle disposes the first instance and leaves the
  // second live instance bound to state and handlers. Changing `api` disposes
  // the old instance and creates a fresh one with synchronized state.
  useEffect(() => {
    const wf = createBackupWorkflow(api, {
      onState: setState,
      onRestored: (result) => onRestoredRef.current?.(result),
    })
    setState(wf.getState())
    setWorkflow(wf)
    return () => {
      wf.dispose()
    }
  }, [api])

  const wf = workflow
  const preview = state.preview
  const previewFileName = preview ? extractFileName(preview.archivePath) : ''
  const previewCounts = preview ? formatBackupCountsSummary(preview.manifest.counts) : ''
  const previewTime = preview && Number.isFinite(preview.manifest.createdAt) && preview.manifest.createdAt > 0
    ? formatTimestampZh(preview.manifest.createdAt)
    : null
  const previewReconfigure = preview ? formatReconfigureSummary(preview.reconfigureNotices) : []

  const exportResultFileName = state.exportResult ? extractFileName(state.exportResult.path) : ''
  const exportResultCounts = state.exportResult ? formatBackupCountsSummary(state.exportResult.manifest.counts) : ''

  const restoreResultCounts = state.restoreResult ? formatBackupCountsSummary(state.restoreResult.counts) : ''
  const restoreResultReconfigure = state.restoreResult ? formatReconfigureSummary(state.restoreResult.reconfigureNotices) : []
  const handleStartRestorePick = () => void wf?.startRestorePick()

  return (
    <>
      <section aria-label="数据与备份" className="settings-card flex flex-col">
        {/* Row 1: Export Backup */}
        <PreferenceRow title="导出备份">
          <button
            type="button"
            disabled={state.exportBusy || state.restoreBusy}
            onClick={() => void wf?.startExportPick()}
            className={buttonClass('primary', 'sm')}
          >
            {state.exportBusy ? '正在导出…' : '导出备份…'}
          </button>
        </PreferenceRow>

        {state.exportError && (
          <div role="alert" className="flex flex-wrap items-center justify-between gap-2 border-b border-border py-2.5 text-xs text-danger last:border-b-0">
            <span className="min-w-0 flex-1">{state.exportError}</span>
            <div className="flex shrink-0 items-center gap-1.5">
              {state.exportFallbackAvailable && !state.exportFallbackOpen && (
                <button
                  type="button"
                  onClick={() => wf?.openExportFallback()}
                  className={buttonClass('ghost', 'sm', 'h-(--control-xs) px-2 text-xs')}
                >
                  手动输入路径
                </button>
              )}
              <button
                type="button"
                disabled={state.exportBusy}
                onClick={() => void wf?.retryExport()}
                className={buttonClass('tonal', 'sm', 'h-(--control-xs) px-2 text-xs')}
              >
                重试
              </button>
            </div>
          </div>
        )}

        {state.exportFallbackOpen && (
          <form
            className="flex flex-wrap items-center gap-2 border-b border-border py-2.5 last:border-b-0"
            onSubmit={(e) => {
              e.preventDefault()
              void wf?.runExportManual(exportPathInput)
            }}
          >
            <input
              type="text"
              aria-label="备份文件保存路径"
              value={exportPathInput}
              onChange={(e) => setExportPathInput(e.target.value)}
              placeholder="请输入备份文件完整保存路径（.zip）"
              className={cn(inputClass, 'h-(--control-sm) min-w-0 flex-1 font-mono text-xs')}
            />
            <button type="submit" disabled={state.exportBusy || !exportPathInput.trim()} className={buttonClass('primary', 'sm')}>
              导出
            </button>
            <button type="button" onClick={() => wf?.closeExportFallback()} className={buttonClass('ghost', 'sm')}>
              取消
            </button>
          </form>
        )}

        {state.exportResult && (
          <div role="status" className="flex flex-col gap-1.5 border-b border-border py-2.5 text-xs last:border-b-0">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-medium text-success">备份导出完成</span>
              <span className="text-muted-foreground">
                {exportResultFileName} · {formatBackupBytes(state.exportResult.sizeBytes)}
              </span>
            </div>
            <details className="group text-xs text-muted-foreground">
              <summary className="inline-flex cursor-pointer list-none items-center gap-1 hover:text-foreground">
                <CaretRightIcon className={cn(iconSize.xs, 'transition-transform group-open:rotate-90')} aria-hidden="true" />
                查看详情
              </summary>
              <div className="mt-1.5 flex flex-col gap-1 pl-4">
                <div className="select-text break-all font-mono">保存路径：{state.exportResult.path}</div>
                {exportResultCounts && <div>包含内容：{exportResultCounts}</div>}
                {state.exportResult.manifest.excludedCategories.length > 0 && (
                  <div>
                    未包含项：{state.exportResult.manifest.excludedCategories.map(formatExcludedCategory).join('、')}
                  </div>
                )}
              </div>
            </details>
          </div>
        )}

        {/* Row 2: Restore Backup */}
        <PreferenceRow title="恢复备份">
          <button
            type="button"
            disabled={state.inspectBusy || state.restoreBusy}
            onClick={handleStartRestorePick}
            className={buttonClass('tonal', 'sm')}
          >
            {state.restoreBusy ? '正在恢复…' : state.inspectBusy ? '正在校验…' : '选择备份文件…'}
          </button>
        </PreferenceRow>

        {state.restoreError && (
          <div role="alert" className="flex flex-wrap items-center justify-between gap-2 border-b border-border py-2.5 text-xs text-danger last:border-b-0">
            <span className="min-w-0 flex-1">{state.restoreError}</span>
            <div className="flex shrink-0 items-center gap-1.5">
              {state.restoreFallbackAvailable && !state.restoreFallbackOpen && (
                <button
                  type="button"
                  onClick={() => wf?.openRestoreFallback()}
                  className={buttonClass('ghost', 'sm', 'h-(--control-xs) px-2 text-xs')}
                >
                  手动输入路径
                </button>
              )}
              <button
                type="button"
                disabled={state.inspectBusy || state.restoreBusy}
                onClick={handleStartRestorePick}
                className={buttonClass('tonal', 'sm', 'h-(--control-xs) px-2 text-xs')}
              >
                重新选择文件…
              </button>
            </div>
          </div>
        )}

        {state.restoreFallbackOpen && (
          <form
            className="flex flex-wrap items-center gap-2 border-b border-border py-2.5 last:border-b-0"
            onSubmit={(e) => {
              e.preventDefault()
              void wf?.inspectPath(restorePathInput)
            }}
          >
            <input
              type="text"
              aria-label="备份文件路径"
              value={restorePathInput}
              onChange={(e) => setRestorePathInput(e.target.value)}
              placeholder="请输入备份文件完整路径（.zip）"
              className={cn(inputClass, 'h-(--control-sm) min-w-0 flex-1 font-mono text-xs')}
            />
            <button type="submit" disabled={state.inspectBusy || !restorePathInput.trim()} className={buttonClass('tonal', 'sm')}>
              校验
            </button>
            <button type="button" onClick={() => wf?.closeRestoreFallback()} className={buttonClass('ghost', 'sm')}>
              取消
            </button>
          </form>
        )}

        {preview && (
          <div className="flex flex-col gap-2 border-b border-border py-3 text-xs last:border-b-0">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0 flex-1">
                <div className="truncate text-sm font-medium text-foreground">{previewFileName}</div>
                <div className="mt-0.5 text-xs text-muted-foreground">
                  {[previewTime, previewCounts].filter(Boolean).join(' · ') || '校验已通过'}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  disabled={state.restoreBusy}
                  onClick={() => wf?.clearRestoreSelection()}
                  className={buttonClass('ghost', 'sm')}
                >
                  取消
                </button>
                <button
                  type="button"
                  disabled={state.restoreBusy || state.inspectBusy}
                  onClick={() => wf?.openRestoreConfirm()}
                  className={buttonClass('danger', 'sm')}
                >
                  恢复备份…
                </button>
              </div>
            </div>

            {(preview.warnings.length > 0 || previewReconfigure.length > 0) && (
              <details className="group text-xs text-muted-foreground">
                <summary className="inline-flex cursor-pointer list-none items-center gap-1 hover:text-foreground">
                  <CaretRightIcon className={cn(iconSize.xs, 'transition-transform group-open:rotate-90')} aria-hidden="true" />
                  查看详情
                </summary>
                <div className="mt-1.5 flex flex-col gap-1 pl-4">
                  {preview.warnings.map((w) => (
                    <div key={w} className="text-warning">{w}</div>
                  ))}
                  {previewReconfigure.length > 0 && (
                    <div>恢复后需重新配置：{previewReconfigure.join('；')}</div>
                  )}
                </div>
              </details>
            )}
          </div>
        )}

        {state.restoreResult && (
          <div role="status" className="flex flex-col gap-1.5 border-b border-border py-2.5 text-xs last:border-b-0">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-medium text-success">备份恢复完成</span>
              {restoreResultCounts && <span className="text-muted-foreground">{restoreResultCounts}</span>}
            </div>
            {restoreResultReconfigure.length > 0 && (
              <div className="text-warning">
                共有 {restoreResultReconfigure.length} 项服务需重新登录或重新配置密钥。
              </div>
            )}
            {(state.restoreResult.safetyBackupPath || restoreResultReconfigure.length > 0) && (
              <details className="group text-xs text-muted-foreground">
                <summary className="inline-flex cursor-pointer list-none items-center gap-1 hover:text-foreground">
                  <CaretRightIcon className={cn(iconSize.xs, 'transition-transform group-open:rotate-90')} aria-hidden="true" />
                  查看详情
                </summary>
                <div className="mt-1.5 flex flex-col gap-1 pl-4">
                  {state.restoreResult.safetyBackupPath && (
                    <div className="select-text break-all font-mono">
                      恢复前安全备份路径：{state.restoreResult.safetyBackupPath}
                    </div>
                  )}
                  {restoreResultReconfigure.length > 0 && (
                    <ul className="list-disc space-y-0.5 pl-4">
                      {restoreResultReconfigure.map((line) => (
                        <li key={line}>{line}</li>
                      ))}
                    </ul>
                  )}
                </div>
              </details>
            )}
          </div>
        )}
      </section>

      <ConfirmDialog
        open={state.pendingOverwritePath !== null}
        title="确认覆盖已有文件"
        description={
          state.pendingOverwritePath
            ? `目标文件「${extractFileName(state.pendingOverwritePath)}」已存在，继续导出将覆盖原文件。`
            : undefined
        }
        cancelLabel="取消"
        confirmLabel="覆盖文件"
        confirmVariant="danger"
        confirmDisabled={state.exportBusy}
        onCancel={() => wf?.cancelOverwrite()}
        onConfirm={() => void wf?.confirmOverwrite()}
      />

      <ConfirmDialog
        open={state.restoreConfirmOpen}
        title="确认恢复备份"
        description="此操作将使用所选备份覆盖当前本地数据。恢复前系统将自动为当前数据创建安全备份。"
        cancelLabel="取消"
        confirmLabel="确认恢复"
        confirmVariant="danger"
        confirmDisabled={state.restoreBusy}
        onCancel={() => wf?.cancelRestoreConfirm()}
        onConfirm={() => void wf?.confirmRestore()}
      >
        {previewReconfigure.length > 0 && (
          <div className="text-xs text-muted-foreground">
            <div className="font-medium text-foreground">恢复后需重新配置以下服务：</div>
            <ul className="mt-1 list-disc space-y-0.5 pl-4">
              {previewReconfigure.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
          </div>
        )}
      </ConfirmDialog>
    </>
  )
}
