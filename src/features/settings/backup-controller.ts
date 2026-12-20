/**
 * Headless async workflow state machine for Backup export & restore.
 *
 * Guarantees:
 * - Cancelling the native Save/Open dialog causes zero side effects and never opens path fallback.
 * - Fallback path entry is exposed only when the native dialog itself fails/is unavailable.
 * - Existing destination files never get overwritten silently; explicit confirmation is required.
 * - Switching restore files, cancelling, or disposing invalidates stale in-flight inspections.
 * - Final restore confirmation submits at most once while in flight and requires explicit confirm.
 */

import type {
  BackupExportResult,
  BackupPreview,
  BackupRestoreResult,
  BackupSavePathSelection,
} from '@/lib/contract'
import {
  buildRestoreConfirmGuard,
  formatBackupError,
  formatDefaultBackupFileName,
  isFileExistsError,
  validateBackupPathInput,
} from './backup-helpers'

export interface BackupWorkflowApi {
  backupPickExportPath: (defaultFileName?: string | null) => Promise<BackupSavePathSelection | null>
  backupPickRestorePath: () => Promise<string | null>
  backupExport: (destinationPath: string, allowOverwrite?: boolean) => Promise<BackupExportResult>
  backupInspectArchive: (archivePath: string) => Promise<BackupPreview>
  backupRestoreConfirm: (
    archivePath: string,
    expectedArchiveSha256: string,
  ) => Promise<BackupRestoreResult>
}

export interface BackupWorkflowState {
  exportBusy: boolean
  exportResult: BackupExportResult | null
  exportError: string | null
  exportLastPath: string | null
  exportFallbackAvailable: boolean
  exportFallbackOpen: boolean
  pendingOverwritePath: string | null

  inspectBusy: boolean
  restoreBusy: boolean
  preview: BackupPreview | null
  restoreConfirmOpen: boolean
  restoreResult: BackupRestoreResult | null
  restoreError: string | null
  restoreFallbackAvailable: boolean
  restoreFallbackOpen: boolean
}

export function initialBackupWorkflowState(): BackupWorkflowState {
  return {
    exportBusy: false,
    exportResult: null,
    exportError: null,
    exportLastPath: null,
    exportFallbackAvailable: false,
    exportFallbackOpen: false,
    pendingOverwritePath: null,

    inspectBusy: false,
    restoreBusy: false,
    preview: null,
    restoreConfirmOpen: false,
    restoreResult: null,
    restoreError: null,
    restoreFallbackAvailable: false,
    restoreFallbackOpen: false,
  }
}

export interface BackupWorkflowCallbacks {
  onState: (next: BackupWorkflowState) => void
  onRestored?: (result: BackupRestoreResult) => void
  now?: () => Date
}

export function createBackupWorkflow(api: BackupWorkflowApi, callbacks: BackupWorkflowCallbacks) {
  let state = initialBackupWorkflowState()
  let inspectGen = 0
  let disposed = false
  let restoreSubmitting = false

  const emit = (patch: Partial<BackupWorkflowState>) => {
    if (disposed) return
    state = { ...state, ...patch }
    callbacks.onState(state)
  }

  const runExport = async (path: string, allowOverwrite: boolean) => {
    const trimmed = path.trim()
    const validation = validateBackupPathInput(trimmed)
    if (validation) {
      emit({ exportError: validation, exportResult: null })
      return
    }
    emit({
      exportBusy: true,
      exportError: null,
      exportResult: null,
      exportLastPath: trimmed,
      pendingOverwritePath: null,
    })
    try {
      const result = await api.backupExport(trimmed, allowOverwrite)
      emit({ exportBusy: false, exportResult: result, exportFallbackOpen: false })
    } catch (reason) {
      if (isFileExistsError(reason) && !allowOverwrite) {
        emit({
          exportBusy: false,
          exportError: null,
          pendingOverwritePath: trimmed,
        })
        return
      }
      emit({
        exportBusy: false,
        exportError: formatBackupError(reason),
      })
    }
  }

  const startExportPick = async () => {
    if (state.exportBusy) return
    let selection: BackupSavePathSelection | null
    try {
      const defaultName = formatDefaultBackupFileName(callbacks.now?.() ?? new Date())
      selection = await api.backupPickExportPath(defaultName)
    } catch (reason) {
      emit({
        exportFallbackAvailable: true,
        exportError: formatBackupError(reason),
      })
      return
    }
    if (!selection) {
      // User cancelled native dialog: zero side effects and never trigger fallback.
      return
    }
    await runExport(selection.path, selection.overwriteConfirmed)
  }

  const retryExport = async () => {
    if (state.exportBusy) return
    if (state.exportLastPath) {
      await runExport(state.exportLastPath, false)
      return
    }
    await startExportPick()
  }

  const confirmOverwrite = async () => {
    const target = state.pendingOverwritePath
    if (!target || state.exportBusy) return
    await runExport(target, true)
  }

  const cancelOverwrite = () => {
    emit({ pendingOverwritePath: null })
  }

  const inspectPath = async (rawPath: string) => {
    const trimmed = rawPath.trim()
    const validation = validateBackupPathInput(trimmed)
    if (validation) {
      inspectGen += 1
      emit({
        inspectBusy: false,
        preview: null,
        restoreConfirmOpen: false,
        restoreError: validation,
      })
      return
    }
    const gen = ++inspectGen
    emit({
      inspectBusy: true,
      preview: null,
      restoreConfirmOpen: false,
      restoreResult: null,
      restoreError: null,
    })
    try {
      const result = await api.backupInspectArchive(trimmed)
      if (disposed || gen !== inspectGen) return
      const guard = buildRestoreConfirmGuard({
        archiveSha256: result.archiveSha256,
        integrityOk: result.integrityOk,
        foreignKeysOk: result.foreignKeysOk,
        confirmed: true,
      })
      if (!guard.canRestore) {
        emit({
          inspectBusy: false,
          preview: null,
          restoreConfirmOpen: false,
          restoreError: guard.reason ?? '备份校验未通过，无法恢复。',
        })
        return
      }
      emit({
        inspectBusy: false,
        preview: result,
        restoreFallbackOpen: false,
      })
    } catch (reason) {
      if (disposed || gen !== inspectGen) return
      emit({
        inspectBusy: false,
        preview: null,
        restoreConfirmOpen: false,
        restoreError: formatBackupError(reason),
      })
    }
  }

  const startRestorePick = async () => {
    if (state.restoreBusy) return
    let picked: string | null
    try {
      picked = await api.backupPickRestorePath()
    } catch (reason) {
      emit({
        restoreFallbackAvailable: true,
        restoreError: formatBackupError(reason),
      })
      return
    }
    if (!picked) {
      // User cancelled selection: clear stale preview/confirm and never inspect or open fallback.
      inspectGen += 1
      emit({
        inspectBusy: false,
        preview: null,
        restoreConfirmOpen: false,
      })
      return
    }
    await inspectPath(picked)
  }

  const clearRestoreSelection = () => {
    inspectGen += 1
    emit({
      inspectBusy: false,
      preview: null,
      restoreConfirmOpen: false,
      restoreError: null,
    })
  }

  const openRestoreConfirm = () => {
    if (!state.preview || state.restoreBusy || state.inspectBusy) return
    emit({ restoreConfirmOpen: true })
  }

  const cancelRestoreConfirm = () => {
    emit({ restoreConfirmOpen: false })
  }

  const confirmRestore = async () => {
    const preview = state.preview
    if (!preview || !state.restoreConfirmOpen) return
    const guard = buildRestoreConfirmGuard({
      archiveSha256: preview.archiveSha256,
      integrityOk: preview.integrityOk,
      foreignKeysOk: preview.foreignKeysOk,
      confirmed: state.restoreConfirmOpen,
      submitting: restoreSubmitting,
    })
    if (!guard.canRestore) {
      if (!restoreSubmitting && guard.reason) {
        emit({ restoreConfirmOpen: false, restoreError: guard.reason })
      }
      return
    }
    restoreSubmitting = true
    emit({ restoreBusy: true, restoreConfirmOpen: false, restoreError: null })
    try {
      const result = await api.backupRestoreConfirm(
        preview.archivePath,
        preview.archiveSha256,
      )
      if (disposed) return
      inspectGen += 1
      emit({
        restoreBusy: false,
        preview: null,
        restoreResult: result,
        restoreConfirmOpen: false,
      })
      callbacks.onRestored?.(result)
    } catch (reason) {
      if (disposed) return
      emit({
        restoreBusy: false,
        restoreError: formatBackupError(reason),
      })
    } finally {
      restoreSubmitting = false
    }
  }

  return {
    getState: () => state,
    startExportPick,
    runExportManual: (path: string) => runExport(path, false),
    retryExport,
    confirmOverwrite,
    cancelOverwrite,
    openExportFallback: () => emit({ exportFallbackOpen: true }),
    closeExportFallback: () => emit({ exportFallbackOpen: false }),

    startRestorePick,
    inspectPath,
    clearRestoreSelection,
    openRestoreConfirm,
    cancelRestoreConfirm,
    confirmRestore,
    openRestoreFallback: () => emit({ restoreFallbackOpen: true }),
    closeRestoreFallback: () => emit({ restoreFallbackOpen: false }),

    dispose: () => {
      disposed = true
      inspectGen += 1
    },
  }
}
