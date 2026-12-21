/** Pure formatting & validation helpers for backup settings. */

import type { BackupCounts, BackupReconfigureKind, BackupReconfigureNotice } from '@/lib/contract'
import { isAppError } from '@/lib/contract'

const EXCLUDED_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  credentials: 'API Key 与凭据',
  oauthTokens: 'OAuth 令牌',
  toolApprovals: '工具授权记录',
  capabilityEvidence: '验证记录',
  environmentVariables: '环境变量',
  rebuildableCaches: '可重建缓存',
  tempFiles: '临时文件',
  userMemories: '长期记忆（个人偏好）',
}

const RECONFIGURE_ACTION_LABELS: Readonly<Record<BackupReconfigureKind, string>> = {
  modelProvider: '需重新配置密钥或登录',
  searchProvider: '需重新填写密钥',
  fetchProvider: '需重新填写抓取密钥',
  mcpServer: '需检查配置并手动连接',
}

export function formatExcludedCategory(category: string): string {
  return EXCLUDED_CATEGORY_LABELS[category] ?? category
}

export function formatProtectionNote(note: string): string {
  const trimmed = note.trim()
  if (trimmed.length > 0) return trimmed
  return '未加密本地归档（依赖操作系统文件权限保护）'
}

export function formatDefaultBackupFileName(date: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0')
  return `MuseCanvas-${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}.zip`
}

export function extractFileName(filePath: string): string {
  const trimmed = filePath.trim()
  if (!trimmed) return ''
  const parts = trimmed.split(/[\\/]/)
  return parts[parts.length - 1] || trimmed
}

export function formatBackupBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B'
  if (bytes < 1024) return `${Math.round(bytes)} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GiB`
}

export function formatTimestampZh(unixMs: number): string {
  if (!Number.isFinite(unixMs) || unixMs <= 0) return '未知时间'
  const date = new Date(unixMs)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`
}

export function validateBackupPathInput(raw: string): string | null {
  const trimmed = raw.trim()
  if (trimmed.length === 0) return '请输入有效的本地文件路径'
  if (trimmed.includes('\0')) return '文件路径包含非法字符'
  if (trimmed.endsWith('/') || trimmed.endsWith('\\')) return '请指定具体的备份文件名，而非目录'
  return null
}

export function buildPrivacyDisclosureSummary(): string {
  return '本地备份包含个人数据且未加密，不包含 API Key、OAuth 令牌、工具授权记录、验证记录、本地缓存及长期记忆。'
}

export function formatBackupCountsSummary(
  counts: Partial<BackupCounts> | null | undefined,
): string {
  if (!counts) return ''
  const fields: [keyof BackupCounts, string][] = [
    ['projects', '项目'],
    ['conversations', '会话'],
    ['messages', '消息'],
    ['artifacts', '作品'],
    ['assets', '资料'],
  ]
  const parts: string[] = []
  for (const [key, label] of fields) {
    const val = counts[key]
    if (typeof val === 'number' && Number.isFinite(val) && val >= 0) {
      parts.push(`${label} ${Math.floor(val)}`)
    }
  }
  return parts.join(' · ')
}

export function formatReconfigureSummary(
  notices: readonly BackupReconfigureNotice[] | null | undefined,
): string[] {
  if (!notices || notices.length === 0) return []
  return notices.map((item) => {
    const action = item.kind === 'modelProvider' && item.message.includes('登录')
      ? '需重新登录'
      : RECONFIGURE_ACTION_LABELS[item.kind]
    return `${item.name}（${action}）`
  })
}

export function isFileExistsError(reason: unknown): boolean {
  const text = isAppError(reason)
    ? reason.message
    : reason instanceof Error
      ? reason.message
      : String(reason ?? '')
  return /已存在|already exists/i.test(text)
}

export function formatBackupError(reason: unknown): string {
  const raw = isAppError(reason)
    ? reason.message
    : reason instanceof Error
      ? reason.message
      : String(reason ?? '')
  const trimmed = raw.trim()
  if (!trimmed) return '操作失败，请重试。'
  if (/not found|no such file|找不到/i.test(trimmed)) return '未找到所选备份文件，请重新选择。'
  if (/changed after preview|TOCTOU/i.test(trimmed)) return '备份文件在校验后发生变更，请重新选择并校验。'
  if (/corrupt|truncated|CRC|manifest|trailing|header|invalid backup|not valid SQLite|unlisted|missing listed|missing referenced|hash mismatch|compression|Zip64|encrypted|multi-disk/i.test(trimmed)) {
    return '备份文件已损坏或不受支持，请选择有效的 MuseCanvas 备份文件。'
  }
  if (/newer|unsupported.*version|higher.*schema|schema version/i.test(trimmed)) {
    return '该备份文件由更高版本生成，请先更新应用后再恢复。'
  }
  if (/integrity|foreign key/i.test(trimmed)) return '备份数据校验未通过，无法恢复。'
  if (/permission|access is denied|read-only|拒绝访问/i.test(trimmed)) {
    return '无法读写所选路径，请检查访问权限或更换目录后重试。'
  }
  if (/dialog|选择器当前不可用|仅在桌面端可用/i.test(trimmed)) {
    return '系统文件选择器当前不可用，请改用手动输入路径。'
  }
  return trimmed
}

export function buildRestoreConfirmGuard(params: {
  archiveSha256: string
  integrityOk: boolean
  foreignKeysOk: boolean
  confirmed: boolean
  submitting?: boolean
}): { canRestore: boolean; reason: string | null } {
  if (params.submitting) {
    return { canRestore: false, reason: '正在执行恢复，请勿重复提交' }
  }
  if (!/^[0-9a-fA-F]{64}$/.test(params.archiveSha256.trim())) {
    return { canRestore: false, reason: '备份校验值无效，请重新选择文件' }
  }
  if (!params.integrityOk || !params.foreignKeysOk) {
    return { canRestore: false, reason: '备份校验未通过，无法恢复' }
  }
  if (!params.confirmed) {
    return { canRestore: false, reason: '请先确认覆盖当前数据' }
  }
  return { canRestore: true, reason: null }
}
