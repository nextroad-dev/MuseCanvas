/**
 * RF04 · 查看空间、去重并管理备份保留（真实前端行为测试）
 * 覆盖规格 F04：存储清理两阶段入口、备份保留份数策略界面、备份披露与覆盖确认工作流。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createBackupWorkflow, type BackupWorkflowApi } from '@/features/settings/backup-controller'
import {
  buildPrivacyDisclosureSummary,
  buildRestoreConfirmGuard,
  formatBackupBytes,
  formatBackupCountsSummary,
  formatExcludedCategory,
  validateBackupPathInput,
} from '@/features/settings/backup-helpers'
import { BackupSettings } from '@/features/settings/backup-settings'
import { StorageSettingsPanel } from '@/features/settings/storage'
import type { BackupExportResult, BackupManifest } from '@/lib/contract'

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

const manifest: BackupManifest = {
  formatVersion: 1,
  appVersion: '0.0.2',
  schemaVersion: 1,
  createdAt: 1_766_000_000_000,
  includesPrivateHistory: true,
  fileProtectionNote: '',
  excludedCategories: ['credentials', 'oauthTokens'],
  counts: {
    projects: 1,
    conversations: 2,
    messages: 3,
    artifacts: 1,
    artifactVersions: 1,
    assets: 0,
    researchRuns: 0,
    searchBatches: 0,
    sourceSnapshots: 0,
    searchProviders: 0,
  },
  files: [],
}

describe('RF04 · 空间占用分析、去重统计与备份保留管理（真实前端行为）', () => {
  test('存储面板展示去重对象统计、两阶段清理入口与默认保留份数策略', () => {
    const html = renderToStaticMarkup(createElement(StorageSettingsPanel))
    expect(html).toContain('存储空间去重与清理')
    expect(html).toContain('共 0 个去重对象 · 实际占用 0.0 KiB（跨项目共享资产仅占一份）')
    expect(html).toContain('扫描可清理空间')
    expect(buttonAttrs(html, '扫描可清理空间')).not.toContain('disabled=""')
    expect(html).not.toContain('确认释放')
    expect(html).not.toContain('已提交清理')
    expect(html).toContain('保留最近可恢复备份份数')
    const numberInput = html.match(/<input([^>]*type="number"[^>]*)>/)?.[1] ?? ''
    expect(numberInput).toContain('min="1"')
    expect(numberInput).toContain('max="50"')
    expect(numberInput).toContain('value="5"')
    expect(buttonAttrs(html, '应用保留策略')).not.toContain('disabled=""')

    const neverApi: BackupWorkflowApi = {
      backupPickExportPath: async () => null,
      backupPickRestorePath: async () => null,
      backupExport: async () => {
        throw new Error('不应调用')
      },
      backupInspectArchive: async () => {
        throw new Error('不应调用')
      },
      backupRestoreConfirm: async () => {
        throw new Error('不应调用')
      },
    }
    const backupHtml = renderToStaticMarkup(createElement(BackupSettings, { api: neverApi }))
    expect(backupHtml).toContain('数据与备份')
    expect(backupHtml).toContain('导出备份…')
    expect(backupHtml).toContain('选择备份文件…')
  })

  test('备份格式化/校验/恢复确认守卫与隐私披露按真实规则工作', () => {
    expect(formatExcludedCategory('credentials')).toBe('API Key 与凭据')
    expect(formatExcludedCategory('oauthTokens')).toBe('OAuth 令牌')
    expect(formatExcludedCategory('toolApprovals')).toBe('工具授权记录')
    expect(formatExcludedCategory('userMemories')).toBe('长期记忆（个人偏好）')
    expect(formatExcludedCategory('customCategory')).toBe('customCategory')
    expect(formatBackupBytes(512)).toBe('512 B')
    expect(formatBackupBytes(2048)).toBe('2.0 KiB')
    expect(formatBackupCountsSummary(manifest.counts)).toBe('项目 1 · 会话 2 · 消息 3 · 作品 1 · 资料 0')
    expect(formatBackupCountsSummary(null)).toBe('')
    expect(validateBackupPathInput('')).toBe('请输入有效的本地文件路径')
    expect(validateBackupPathInput('C:\\backups\\')).toBe('请指定具体的备份文件名，而非目录')
    expect(validateBackupPathInput('C:\\backups\\a.zip')).toBeNull()
    expect(buildPrivacyDisclosureSummary()).toBe(
      '本地备份包含个人数据且未加密，不包含 API Key、OAuth 令牌、工具授权记录、验证记录、本地缓存及长期记忆。',
    )

    const sha = 'a'.repeat(64)
    expect(
      buildRestoreConfirmGuard({ archiveSha256: sha, integrityOk: true, foreignKeysOk: true, confirmed: true }),
    ).toEqual({ canRestore: true, reason: null })
    expect(
      buildRestoreConfirmGuard({ archiveSha256: 'bad', integrityOk: true, foreignKeysOk: true, confirmed: true }).canRestore,
    ).toBe(false)
    expect(
      buildRestoreConfirmGuard({ archiveSha256: sha, integrityOk: false, foreignKeysOk: true, confirmed: true }).reason,
    ).toBe('备份校验未通过，无法恢复')
    expect(
      buildRestoreConfirmGuard({ archiveSha256: sha, integrityOk: true, foreignKeysOk: true, confirmed: false }).reason,
    ).toBe('请先确认覆盖当前数据')
    expect(
      buildRestoreConfirmGuard({
        archiveSha256: sha,
        integrityOk: true,
        foreignKeysOk: true,
        confirmed: true,
        submitting: true,
      }).reason,
    ).toBe('正在执行恢复，请勿重复提交')
  })

  test('导出遇到已存在文件时不静默覆盖，必须显式确认后才以 allowOverwrite=true 重试', async () => {
    const exportCalls: Array<{ path: string; allowOverwrite: boolean }> = []
    let attempts = 0
    const result: BackupExportResult = {
      path: 'C:\\backups\\a.zip',
      sizeBytes: 2048,
      sha256: 'b'.repeat(64),
      manifest,
    }
    const api: BackupWorkflowApi = {
      backupPickExportPath: async () => ({ path: 'C:\\backups\\a.zip', overwriteConfirmed: false }),
      backupPickRestorePath: async () => null,
      backupExport: async (path, allowOverwrite = false) => {
        exportCalls.push({ path, allowOverwrite })
        attempts += 1
        if (!allowOverwrite) throw new Error('目标文件已存在')
        return result
      },
      backupInspectArchive: async () => {
        throw new Error('不应调用')
      },
      backupRestoreConfirm: async () => {
        throw new Error('不应调用')
      },
    }
    let state = createBackupWorkflow(api, { onState: () => {} }).getState()
    const workflow = createBackupWorkflow(api, { onState: (next) => { state = next } })

    await workflow.startExportPick()
    expect(attempts).toBe(1)
    expect(exportCalls).toEqual([{ path: 'C:\\backups\\a.zip', allowOverwrite: false }])
    expect(state.pendingOverwritePath).toBe('C:\\backups\\a.zip')
    expect(state.exportError).toBeNull()
    expect(state.exportResult).toBeNull()

    await workflow.confirmOverwrite()
    expect(attempts).toBe(2)
    expect(exportCalls[1]).toEqual({ path: 'C:\\backups\\a.zip', allowOverwrite: true })
    expect(state.pendingOverwritePath).toBeNull()
    expect(state.exportResult?.path).toBe('C:\\backups\\a.zip')
    expect(state.exportBusy).toBe(false)

    const cancelCalls: boolean[] = []
    let cancelState = createBackupWorkflow(api, { onState: () => {} }).getState()
    const cancelWorkflow = createBackupWorkflow({
      ...api,
      backupExport: async (_path, allowOverwrite = false) => {
        cancelCalls.push(allowOverwrite)
        throw new Error('already exists')
      },
    }, { onState: (next) => { cancelState = next } })
    await cancelWorkflow.startExportPick()
    expect(cancelState.pendingOverwritePath).toBe('C:\\backups\\a.zip')
    cancelWorkflow.cancelOverwrite()
    expect(cancelState.pendingOverwritePath).toBeNull()
    expect(cancelCalls).toEqual([false])

    let pickCalls = 0
    const dialogCancelled = createBackupWorkflow({
      ...api,
      backupPickExportPath: async () => null,
      backupExport: async () => {
        pickCalls += 1
        return result
      },
    }, { onState: () => {} })
    await dialogCancelled.startExportPick()
    expect(pickCalls).toBe(0)
    expect(dialogCancelled.getState().exportFallbackAvailable).toBe(false)
    expect(dialogCancelled.getState().pendingOverwritePath).toBeNull()
  })
})
