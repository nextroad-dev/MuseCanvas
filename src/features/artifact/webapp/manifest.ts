import type { WebAppFile, WebAppManifest } from '@/lib/contract'

type ParseResult = { ok: true; value: WebAppManifest } | { ok: false; error: string }
const HASH = /^[a-f0-9]{64}$/
const FILE_KEYS = ['path', 'sha256', 'sizeBytes', 'mimeType', 'text']
const MANIFEST_KEYS = ['formatVersion', 'payloadKind', 'entryPoint', 'treeHash', 'files']

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function exactKeys(value: Record<string, unknown>, keys: string[]): boolean {
  return Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key))
}

/** Portable relative paths only; native validation and digest verification remain authoritative. */
export function isWebAppPath(value: unknown): value is string {
  if (typeof value !== 'string' || !value || new TextEncoder().encode(value).length > 512) return false
  if (/[\\:%?#<>"|*\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069\u2215\u2044\uff0f\uff3c]/.test(value)) return false
  return value.split('/').every((part) => Boolean(part)
    && part !== '.' && part !== '..' && !/[. ]$/.test(part)
    && !/^(con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:\.|$)/i.test(part))
}

function isFile(value: unknown): value is WebAppFile {
  return record(value) && exactKeys(value, FILE_KEYS) && isWebAppPath(value.path)
    && typeof value.sha256 === 'string' && HASH.test(value.sha256)
    && typeof value.sizeBytes === 'number' && Number.isSafeInteger(value.sizeBytes) && value.sizeBytes >= 0
    && typeof value.mimeType === 'string' && /^[\w!#$&^.+-]+\/[\w!#$&^.+-]+$/.test(value.mimeType)
    && typeof value.text === 'boolean'
}

function fileList(value: unknown): WebAppFile[] | null {
  if (!Array.isArray(value) || !value.every(isFile)) return null
  const seen = new Set<string>()
  let total = 0
  for (const file of value) {
    const path = file.path.toLowerCase()
    if (seen.has(path)) return null
    seen.add(path)
    total += file.sizeBytes
    if (!Number.isSafeInteger(total)) return null
  }
  for (const path of seen) {
    const parts = path.split('/')
    for (let i = 1; i < parts.length; i += 1) {
      if (seen.has(parts.slice(0, i).join('/'))) return null
    }
  }
  return value
}

export function parseWebAppManifest(content: string): ParseResult {
  let value: unknown
  try { value = JSON.parse(content) } catch { return { ok: false, error: '网页产物清单不是有效 JSON' } }
  if (!record(value)) return { ok: false, error: '网页产物清单格式无效' }
  if (value.formatVersion !== 1 || value.payloadKind !== 'importedDist') {
    return { ok: false, error: '当前版本不支持此网页产物格式；仍可浏览可识别的文件并导出' }
  }
  if (!exactKeys(value, MANIFEST_KEYS) || typeof value.treeHash !== 'string' || !HASH.test(value.treeHash)) {
    return { ok: false, error: '网页产物清单字段或文件树摘要无效' }
  }
  const files = fileList(value.files)
  if (!files || files.length === 0 || !isWebAppPath(value.entryPoint)) {
    return { ok: false, error: '网页产物文件列表或入口路径无效' }
  }
  const entry = files.find((file) => file.path === value.entryPoint)
  if (!entry || !entry.text || entry.mimeType !== 'text/html') {
    return { ok: false, error: '网页产物入口必须是清单中的 HTML 文本文件' }
  }
  return { ok: true, value: value as unknown as WebAppManifest }
}

/** Unsupported formats may expose known safe metadata, never executable content. */
export function readableWebAppFiles(content: string): WebAppFile[] {
  try {
    const value: unknown = JSON.parse(content)
    return record(value) ? (fileList(value.files) ?? []) : []
  } catch { return [] }
}

export function webAppError(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message
  if (record(error) && typeof error.message === 'string' && error.message) return error.message
  return typeof error === 'string' && error ? error : fallback
}

export function formatWebAppBytes(value: number): string {
  if (value < 1024) return `${value} B`
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`
  return `${(value / (1024 * 1024)).toFixed(1)} MiB`
}
