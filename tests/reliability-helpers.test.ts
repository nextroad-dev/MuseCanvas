import { describe, expect, it } from 'bun:test'
import {
  buildPrivacyDisclosureSummary,
  buildRestoreConfirmGuard,
  extractFileName,
  formatBackupBytes,
  formatBackupCountsSummary,
  formatBackupError,
  formatDefaultBackupFileName,
  formatExcludedCategory,
  formatProtectionNote,
  formatReconfigureSummary,
  isFileExistsError,
  validateBackupPathInput,
} from '@/features/settings/backup-helpers'

describe('backup helpers', () => {
  it('maps excluded categories and protection note clearly', () => {
    expect(formatExcludedCategory('credentials')).toContain('API Key')
    expect(formatExcludedCategory('oauthTokens')).toContain('OAuth')
    expect(formatExcludedCategory('capabilityEvidence')).toContain('验证记录')
    expect(formatProtectionNote('')).toContain('未加密')
    expect(buildPrivacyDisclosureSummary()).toContain('未加密')
    expect(buildPrivacyDisclosureSummary()).toContain('API Key')
  })

  it('formats default backup filename, filenames, and sizes accurately', () => {
    const fixedDate = new Date(2026, 11, 19)
    expect(formatDefaultBackupFileName(fixedDate)).toBe('MuseCanvas-2026-12-19.zip')
    expect(extractFileName('D:\\备份 目录\\季度 复盘.zip')).toBe('季度 复盘.zip')
    expect(extractFileName('/Users/alice/Backups/MuseCanvas-2026-12-19.zip')).toBe('MuseCanvas-2026-12-19.zip')
    expect(formatBackupBytes(0)).toBe('0 B')
    expect(formatBackupBytes(512)).toBe('512 B')
    expect(formatBackupBytes(2048)).toBe('2.0 KiB')
    expect(formatBackupBytes(5 * 1024 * 1024)).toBe('5.00 MiB')
  })

  it('formats only available count fields and concise reconfigure items', () => {
    expect(formatBackupCountsSummary({ conversations: 3, messages: 24, artifacts: 5 })).toBe('会话 3 · 消息 24 · 作品 5')
    expect(formatBackupCountsSummary({ conversations: Number.NaN, messages: -1, assets: 2 })).toBe('资料 2')
    expect(
      formatReconfigureSummary([
        { kind: 'modelProvider', id: 'p1', name: 'ChatGPT Codex', message: '请重新登录' },
        { kind: 'searchProvider', id: 's1', name: 'Exa', message: '缺少密钥' },
        { kind: 'mcpServer', id: 'm1', name: 'Local MCP', message: '手动连接' },
      ]),
    ).toEqual([
      'ChatGPT Codex（需重新登录）',
      'Exa（需重新填写密钥）',
      'Local MCP（需检查配置并手动连接）',
    ])
  })

  it('maps backup errors cleanly and detects existing-file conflicts', () => {
    expect(isFileExistsError({ kind: 'invalid', message: '目标文件已存在，请确认覆盖或更改文件名' })).toBe(true)
    expect(isFileExistsError({ kind: 'invalid', message: 'backup archive is corrupted' })).toBe(false)
    expect(formatBackupError({ kind: 'invalid', message: 'CRC mismatch in backup archive' })).toContain('损坏')
    expect(formatBackupError({ kind: 'internal', message: '系统文件选择器当前不可用' })).toContain('输入路径')
    expect(formatBackupError({ kind: 'invalid', message: 'backup archive changed after preview' })).toContain('重新选择')
  })

  it('validates backup paths and restore confirmation guards', () => {
    expect(validateBackupPathInput('')).not.toBeNull()
    expect(validateBackupPathInput('D:/backups/')).not.toBeNull()
    expect(validateBackupPathInput('D:\\backups\\测试.zip\0')).not.toBeNull()
    expect(validateBackupPathInput('D:\\备份\\季度复盘.zip')).toBeNull()

    const validHash = 'a'.repeat(64)
    expect(
      buildRestoreConfirmGuard({
        archiveSha256: 'bad',
        integrityOk: true,
        foreignKeysOk: true,
        confirmed: true,
      }).canRestore,
    ).toBe(false)
    expect(
      buildRestoreConfirmGuard({
        archiveSha256: validHash,
        integrityOk: false,
        foreignKeysOk: true,
        confirmed: true,
      }).canRestore,
    ).toBe(false)
    expect(
      buildRestoreConfirmGuard({
        archiveSha256: validHash,
        integrityOk: true,
        foreignKeysOk: true,
        confirmed: false,
      }).canRestore,
    ).toBe(false)
    expect(
      buildRestoreConfirmGuard({
        archiveSha256: validHash,
        integrityOk: true,
        foreignKeysOk: true,
        confirmed: true,
        submitting: true,
      }).canRestore,
    ).toBe(false)
    expect(
      buildRestoreConfirmGuard({
        archiveSha256: validHash,
        integrityOk: true,
        foreignKeysOk: true,
        confirmed: true,
      }).canRestore,
    ).toBe(true)
  })
})
