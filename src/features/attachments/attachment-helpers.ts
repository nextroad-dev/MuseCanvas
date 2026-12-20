import type {
  AssetKind,
  AssetPreview,
  AssetSliceSelector,
  CapabilityState,
  ProjectAssetBinding,
} from '@/lib/contract'
import type { AttachmentCitationRef, StagedAttachment } from './types'

export const MAX_BATCH_ITEMS = 10
export const MAX_ITEM_BYTES = 25 * 1024 * 1024
export const MAX_BATCH_BYTES = 60 * 1024 * 1024

export const ALLOWED_EXTENSIONS = [
  'png',
  'jpg',
  'jpeg',
  'webp',
  'txt',
  'log',
  'md',
  'markdown',
  'csv',
  'tsv',
  'pdf',
  'xlsx',
  'docx',
] as const

export const BLOCKED_MACRO_EXTENSIONS = [
  'xlsm',
  'xlsb',
  'xltm',
  'xlam',
  'docm',
  'dotm',
  'pptm',
  'potm',
  'ppam',
  'vba',
  'vbs',
] as const

export const ACCEPTED_INPUT_EXTENSIONS = ALLOWED_EXTENSIONS.map((e) => `.${e}`).join(',')

export function extractExtension(filename: string): string {
  const base = filename.split(/[/\\]/).pop() ?? filename
  const idx = base.lastIndexOf('.')
  if (idx <= 0 || idx === base.length - 1) return ''
  return base.slice(idx + 1).trim().toLowerCase()
}

export function inferAssetKindHint(filename: string, mime?: string): AssetKind {
  const ext = extractExtension(filename)
  if (ext === 'png' || ext === 'jpg' || ext === 'jpeg' || ext === 'webp') return 'image'
  if (ext === 'md' || ext === 'markdown') return 'markdown'
  if (ext === 'csv' || ext === 'tsv') return 'csv'
  if (ext === 'pdf') return 'pdf'
  if (ext === 'xlsx') return 'xlsx'
  if (ext === 'docx') return 'docx'
  if (ext === 'txt' || ext === 'log') return 'text'
  if (mime === 'image/png' || mime === 'image/jpeg' || mime === 'image/webp') return 'image'
  if (mime === 'application/pdf') return 'pdf'
  if (mime === 'text/csv') return 'csv'
  if (mime === 'text/markdown') return 'markdown'
  if (mime === 'text/plain') return 'text'
  return 'other'
}

export interface FileBatchCandidate {
  name: string
  size: number
  type?: string
}

export interface FileBatchRejection {
  name: string
  reason: string
}

export interface FileBatchValidation {
  accepted: FileBatchCandidate[]
  rejected: FileBatchRejection[]
  batchError: string | null
}

/** Client-side preflight check mirroring Rust `attachments::limits` (Rust still re-sniffs real magic bytes). */
export function validateAttachmentBatch(files: readonly FileBatchCandidate[]): FileBatchValidation {
  if (files.length === 0) {
    return { accepted: [], rejected: [], batchError: '未选择任何文件' }
  }
  if (files.length > MAX_BATCH_ITEMS) {
    return {
      accepted: [],
      rejected: [],
      batchError: `单次最多添加 ${MAX_BATCH_ITEMS} 个附件（当前选择了 ${files.length} 个）`,
    }
  }
  const accepted: FileBatchCandidate[] = []
  const rejected: FileBatchRejection[] = []
  let totalBytes = 0

  for (const file of files) {
    const ext = extractExtension(file.name)
    if ((BLOCKED_MACRO_EXTENSIONS as readonly string[]).includes(ext)) {
      rejected.push({
        name: file.name,
        reason: `不支持含宏或脚本的文件（.${ext}），请另存为只读 .xlsx 或 .docx`,
      })
      continue
    }
    if (ext && !(ALLOWED_EXTENSIONS as readonly string[]).includes(ext)) {
      rejected.push({
        name: file.name,
        reason: `不支持的文件格式（.${ext}），仅支持 PNG/JPEG/WebP、TXT/MD、CSV、PDF、XLSX、DOCX`,
      })
      continue
    }
    if (!ext && inferAssetKindHint(file.name, file.type) === 'other') {
      rejected.push({
        name: file.name,
        reason: '无法识别的文件类型，请使用受支持的文件扩展名',
      })
      continue
    }
    if (file.size <= 0) {
      rejected.push({ name: file.name, reason: '文件为空，已拒绝导入' })
      continue
    }
    if (file.size > MAX_ITEM_BYTES) {
      rejected.push({
        name: file.name,
        reason: `超过单文件上限 ${Math.round(MAX_ITEM_BYTES / (1024 * 1024))} MiB（当前 ${formatBytes(file.size)}）`,
      })
      continue
    }
    totalBytes += file.size
    accepted.push(file)
  }

  if (totalBytes > MAX_BATCH_BYTES) {
    return {
      accepted: [],
      rejected,
      batchError: `单次总大小超过上限 ${Math.round(MAX_BATCH_BYTES / (1024 * 1024))} MiB（当前 ${formatBytes(totalBytes)}）`,
    }
  }

  return { accepted, rejected, batchError: null }
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`
}

export function formatAssetKindLabel(kind: AssetKind): string {
  switch (kind) {
    case 'image':
      return '图片'
    case 'text':
      return '文本'
    case 'markdown':
      return 'Markdown'
    case 'csv':
      return 'CSV 表格'
    case 'pdf':
      return 'PDF 文档'
    case 'xlsx':
      return 'XLSX 工作簿'
    case 'docx':
      return 'DOCX 文档'
    default:
      return '附件'
  }
}

export function formatSliceSummary(kind: AssetKind, slice: AssetSliceSelector | null): string {
  if (!slice) return '未选取范围（仅预览，不发送）'
  if (slice.includeAsImage || kind === 'image') return '完整图像'
  if (kind === 'pdf') {
    const start = slice.pageStart ?? 1
    const end = slice.pageEnd ?? start
    return start === end ? `第 ${start} 页` : `第 ${start}-${end} 页`
  }
  if (kind === 'xlsx') {
    const sheet = slice.sheetName
      ? /^\d+$/.test(slice.sheetName)
        ? `工作表 #${Number(slice.sheetName) + 1}`
        : `工作表「${slice.sheetName}」`
      : '工作表 1'
    const rStart = slice.rowStart ?? 1
    const rEnd = slice.rowEnd ?? rStart
    const cStart = slice.colStart ?? 1
    const cEnd = slice.colEnd ?? cStart
    return `${sheet} · 行 ${rStart}-${rEnd} · 列 ${cStart}-${cEnd}`
  }
  if (kind === 'csv') {
    const rStart = slice.rowStart ?? 1
    const rEnd = slice.rowEnd ?? rStart
    const cStart = slice.colStart ?? 1
    const cEnd = slice.colEnd ?? cStart
    return `行 ${rStart}-${rEnd} · 列 ${cStart}-${cEnd}`
  }
  if (kind === 'docx') {
    const pStart = slice.lineStart ?? 1
    const pEnd = slice.lineEnd ?? pStart
    return pStart === pEnd ? `第 ${pStart} 段` : `第 ${pStart}-${pEnd} 段`
  }
  const lStart = slice.lineStart ?? 1
  const lEnd = slice.lineEnd ?? lStart
  return lStart === lEnd ? `第 ${lStart} 行` : `第 ${lStart}-${lEnd} 行`
}

export function validateSliceRange(kind: AssetKind, slice: AssetSliceSelector): string | null {
  if (kind === 'image' || slice.includeAsImage) return null
  if (kind === 'pdf') {
    const s = slice.pageStart ?? 1
    const e = slice.pageEnd ?? s
    if (!Number.isInteger(s) || !Number.isInteger(e) || s < 1 || e < s) {
      return 'PDF 页码范围无效（起始页须 >= 1 且结束页 >= 起始页）'
    }
    return null
  }
  if (kind === 'csv' || kind === 'xlsx') {
    const rs = slice.rowStart ?? 1
    const re = slice.rowEnd ?? rs
    const cs = slice.colStart ?? 1
    const ce = slice.colEnd ?? cs
    if (!Number.isInteger(rs) || !Number.isInteger(re) || rs < 1 || re < rs) {
      return '行范围无效（起始行须 >= 1 且结束行 >= 起始行）'
    }
    if (!Number.isInteger(cs) || !Number.isInteger(ce) || cs < 1 || ce < cs) {
      return '列范围无效（起始列须 >= 1 且结束列 >= 起始列）'
    }
    return null
  }
  const ls = slice.lineStart ?? 1
  const le = slice.lineEnd ?? ls
  if (!Number.isInteger(ls) || !Number.isInteger(le) || ls < 1 || le < ls) {
    return kind === 'docx'
      ? '段落范围无效（起始段须 >= 1 且结束段 >= 起始段）'
      : '行号范围无效（起始行须 >= 1 且结束行 >= 起始行）'
  }
  return null
}

/** Returns ONLY explicitly selected, ready staged attachments for outbound send (visibility != sendability). */
export function selectSendableAttachments(items: readonly StagedAttachment[]): StagedAttachment[] {
  return items.filter(
    (item) =>
      item.status === 'ready' &&
      item.asset !== null &&
      item.selectedForSend &&
      item.selectedSlice !== null,
  )
}

/** Checks vision gate message matching backend rules (never claims image was read when unverified). */
export function visionGateMessage(
  visionState: CapabilityState,
  authMode: 'api-key' | 'codex-oauth',
  hasImages: boolean,
): string | null {
  if (!hasImages) return null
  if (visionState === 'supported') return null
  if (authMode === 'codex-oauth') {
    return 'ChatGPT / Codex 订阅通道的图像输入协议尚未经验证，无法发送图片。请切换到已验证视觉能力的官方 API 模型（未假装已读图）。'
  }
  if (visionState === 'unsupported') {
    return '当前模型不支持图像输入，请切换支持视觉能力的模型后再发送图片。'
  }
  return '当前模型或端点未验证图像输入能力，已阻止发送图片；请切换到已验证视觉能力的模型。'
}

/** Returns a sensible default slice for a newly selected attachment. */
export function defaultSliceForKind(
  kind: AssetKind,
  preview?: Pick<AssetPreview, 'pageCount' | 'sheetNames' | 'rowCount' | 'colCount'> | null,
): AssetSliceSelector {
  switch (kind) {
    case 'image':
      return { includeAsImage: true }
    case 'pdf':
      return { pageStart: 1, pageEnd: Math.min(3, Math.max(1, preview?.pageCount ?? 1)) }
    case 'xlsx':
      return {
        sheetName: preview?.sheetNames[0] ?? '0',
        rowStart: 1,
        rowEnd: Math.min(30, Math.max(1, preview?.rowCount ?? 30)),
        colStart: 1,
        colEnd: Math.min(10, Math.max(1, preview?.colCount ?? 10)),
      }
    case 'csv':
      return {
        rowStart: 1,
        rowEnd: Math.min(30, Math.max(1, preview?.rowCount ?? 30)),
        colStart: 1,
        colEnd: Math.min(12, Math.max(1, preview?.colCount ?? 12)),
      }
    case 'docx':
      return { lineStart: 1, lineEnd: Math.min(20, Math.max(1, preview?.rowCount ?? 20)) }
    default:
      return { lineStart: 1, lineEnd: Math.min(80, Math.max(1, preview?.rowCount ?? 80)) }
  }
}

/** Derives the asset kind from the citation locator & filename so the slice summary matches the real file. */
function citationCitationKind(cit: AttachmentCitationRef): AssetKind {
  const loc = cit.locator
  if (loc.includeAsImage) return 'image'
  if (loc.pageStart != null) return 'pdf'
  if (loc.sheetName != null) return 'xlsx'
  if (loc.rowStart != null) return 'csv'
  const hinted = inferAssetKindHint(cit.originalName)
  if (loc.lineStart != null) {
    if (hinted === 'text' || hinted === 'markdown' || hinted === 'docx') return hinted
    return cit.sourceKind === 'attachmentPage' ? 'docx' : 'text'
  }
  if (hinted !== 'other') return hinted
  return cit.sourceKind === 'tableRow' ? 'csv' : 'pdf'
}

/** Creates an immutable citation label/summary for attachment sources (`F1`, `F2`...). */
export function formatAttachmentCitationBadge(cit: AttachmentCitationRef): string {
  const shortSha = cit.sha256.slice(0, 8)
  const sliceText = formatSliceSummary(citationCitationKind(cit), cit.locator)
  return `[${cit.localLabel}] ${cit.originalName}（${sliceText} · #${shortSha}）`
}

/** Returns ONLY explicitly enabled project assets (strictly enforces visibility != sendability). */
export function filterContextSelectedProjectAssets(
  bindings: readonly ProjectAssetBinding[],
): ProjectAssetBinding[] {
  return bindings.filter((b) => b.selectedForContext && b.asset.parseStatus === 'parsed')
}

/** Guard mirroring Rust search isolation: warns if a search query contains verbatim attachment text. */
export function queryContainsAttachmentExcerpt(
  query: string,
  excerpts: readonly string[],
): boolean {
  const qNorm = query.trim().toLowerCase()
  if (!qNorm) return false
  for (const excerpt of excerpts) {
    const exNorm = excerpt.trim().toLowerCase()
    if (exNorm.length < 16) continue
    const probe = exNorm.slice(0, 32)
    if (probe && qNorm.includes(probe)) return true
  }
  return false
}
