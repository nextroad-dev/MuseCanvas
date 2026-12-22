import type { ArtifactDocument, ArtifactExportMode, ArtifactExportPreview } from '@/lib/contract'
import { collectLocalAssetRefs } from './export-client'
import { buildPaginatedPrintableHtml } from './export-client'
import { renderCompositionToPrintHtml } from './composition-pdf'
import { parseCompositionSpec } from './spec'

export interface ExportPreviewClient {
  artifactExportPreview: (
    conversationId: string,
    artifactId: string,
    mode: ArtifactExportMode,
    versionId?: string | null,
    pageBreaks?: number[] | null,
    knownLocalPaths?: string[] | null,
    pdfHtml?: string | null,
  ) => Promise<ArtifactExportPreview>
}

export async function buildDefaultPdfHtml(
  doc: Pick<ArtifactDocument, 'type' | 'title' | 'content'> & { versionNumber?: number },
  pageBreaks: number[],
): Promise<string> {
  if (doc.type === 'composition') {
    const parsed = parseCompositionSpec(doc.content)
    if (!parsed.ok) throw new Error(`组合页面配置校验失败：${parsed.error}`)
    return renderCompositionToPrintHtml(parsed.value, {
      title: doc.title,
      versionNumber: doc.versionNumber ?? 1,
    })
  }
  if (doc.type === 'slides' || doc.type === 'html' || doc.type === 'markdown') {
    return buildPaginatedPrintableHtml(
      { type: doc.type, title: doc.title, content: doc.content },
      pageBreaks,
    ).html
  }
  throw new Error('PDF 导出仅适用于组合页面、演示文稿、Markdown 或 HTML 作品')
}

export interface ExportPreviewFreshnessExpectation {
  artifactId?: string
  mode?: ArtifactExportMode
  pageBreaks?: number[] | null
}

export function normalizePageBreaks(pageBreaks: number[] | null | undefined): number[] {
  return [...new Set((pageBreaks ?? []).filter((n) => Number.isFinite(n) && n > 0))].sort(
    (a, b) => a - b,
  )
}

/** Version + artifact + mode + pagination freshness check (never accepts a blank digest). */
export function isExportPreviewFresh(
  preview: ArtifactExportPreview | null,
  currentVersionId: string | null | undefined,
  expected?: ExportPreviewFreshnessExpectation,
): boolean {
  if (!preview || !currentVersionId) return false
  if (preview.versionId !== currentVersionId) return false
  if (typeof preview.digest === 'string' && !preview.digest.trim()) return false
  if (expected?.artifactId && preview.artifactId !== expected.artifactId) return false
  if (expected?.mode && preview.mode !== expected.mode) return false
  if (expected?.pageBreaks !== undefined) {
    const actual = normalizePageBreaks(preview.pageBreaks)
    const wanted = normalizePageBreaks(expected.pageBreaks)
    if (actual.length !== wanted.length || actual.some((value, index) => value !== wanted[index])) {
      return false
    }
  }
  return true
}

/**
 * Requests a fresh export preview for the exact artifact version/mode/pagination
 * and rejects responses whose digest/version cannot be trusted for submission.
 */
export async function requestFreshExportPreview(
  client: ExportPreviewClient,
  doc: Pick<ArtifactDocument, 'id' | 'conversationId' | 'versionId' | 'content'> &
    Partial<Pick<ArtifactDocument, 'type' | 'title' | 'versionNumber'>>,
  mode: ArtifactExportMode,
  pageBreaks: number[] | null = [],
  pdfHtmlOverride: string | null = null,
): Promise<ArtifactExportPreview> {
  const breaks = normalizePageBreaks(pageBreaks)
  const knownLocalPaths = collectLocalAssetRefs(doc.content)
  let pdfHtml: string | null = null
  if (mode === 'pdf') {
    pdfHtml =
      pdfHtmlOverride?.trim() ||
      (await buildDefaultPdfHtml(
        {
          type: doc.type ?? 'html',
          title: doc.title ?? '',
          content: doc.content,
          versionNumber: doc.versionNumber,
        },
        breaks,
      ))
  }
  const preview = await client.artifactExportPreview(
    doc.conversationId,
    doc.id,
    mode,
    doc.versionId,
    breaks,
    knownLocalPaths,
    pdfHtml,
  )
  if (
    !preview ||
    preview.artifactId !== doc.id ||
    preview.versionId !== doc.versionId ||
    preview.mode !== mode ||
    !preview.digest ||
    !preview.digest.trim()
  ) {
    throw new Error('导出预览摘要已过期或作品版本已变化，请重新预检后再导出')
  }
  return preview
}
