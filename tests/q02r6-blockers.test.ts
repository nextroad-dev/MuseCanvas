/**
 * Q02 round-6 regression tests for the concrete review blockers:
 * D04 unambiguous locate scope, A06 non-string digest guard.
 */
import { describe, expect, test } from 'bun:test'
import { isExportPreviewFresh } from '@/features/artifact/export-preview'
import { buildEvidenceLocateScope } from '@/features/sources/evidence'
import { executeSheetPython } from '@/features/artifact/sheet'
import type { ArtifactExportPreview } from '@/lib/contract'

function preview(overrides: Partial<ArtifactExportPreview> = {}): ArtifactExportPreview {
  return {
    artifactId: 'art-1',
    versionId: 'v1',
    mode: 'pdf',
    pageBreaks: [],
    pageCount: 1,
    manifest: [],
    digest: 'sha256:abc',
    hasInlineScripts: false,
    missingImages: [],
    externalLinks: [],
    ...overrides,
  }
}

describe('Q02R6-01 D04 evidence locate scope', () => {
  test('never mixes message and artifact selectors, bindingId is authoritative', () => {
    expect(
      buildEvidenceLocateScope(
        {
          conversationId: 'conv-1',
          projectId: 'proj-1',
          messageId: 'msg-latest',
          artifactId: 'art-1',
          versionId: 'ver-1',
        },
        'bind-1',
      ),
    ).toEqual({
      conversationId: 'conv-1',
      projectId: 'proj-1',
      bindingId: 'bind-1',
      messageId: null,
      artifactId: null,
      versionId: null,
    })
    expect(buildEvidenceLocateScope({ conversationId: 'conv-1' })).toEqual({
      conversationId: 'conv-1',
      projectId: null,
      bindingId: null,
      messageId: null,
      artifactId: null,
      versionId: null,
    })
  })
})

describe('Q02R6-09 A06 export preview freshness', () => {
  test('requires a non-empty string digest', () => {
    expect(isExportPreviewFresh(preview(), 'v1')).toBe(true)
    expect(isExportPreviewFresh(preview({ digest: '' }), 'v1')).toBe(false)
    expect(isExportPreviewFresh(preview({ digest: '   ' }), 'v1')).toBe(false)
    expect(isExportPreviewFresh({ ...preview(), digest: undefined } as unknown as ArtifactExportPreview, 'v1')).toBe(false)
    expect(isExportPreviewFresh({ ...preview(), digest: null } as unknown as ArtifactExportPreview, 'v1')).toBe(false)
    expect(isExportPreviewFresh(preview(), 'v2')).toBe(false)
  })
})

describe('Q02R6-07 E03 sheet Python error handling', () => {
  test('executeSheetPython converts rejection into a displayable error and returns success payload', async () => {
    const failed = await executeSheetPython(
      {
        sheetRunPythonAnalysis: async () => {
          throw new Error('Python 沙箱超时')
        },
      },
      {
        conversationId: 'conv-1',
        artifactId: 'sheet-1',
        range: 'A1:Z100',
        script: 'RESULT = 1',
        query: { sheetName: null, filters: [], pivot: null },
      },
    )
    expect(failed).toEqual({ ok: false, error: 'Python 沙箱超时' })

    const ok = await executeSheetPython(
      {
        sheetRunPythonAnalysis: async () => ({ isolated: true, scriptHash: 'sha-1' }),
      },
      {
        conversationId: 'conv-1',
        artifactId: 'sheet-1',
        range: 'A1:Z100',
        script: 'RESULT = 1',
        query: { sheetName: null, filters: [], pivot: null },
      },
    )
    expect(ok).toEqual({ ok: true, result: { isolated: true, scriptHash: 'sha-1' } })
  })
})
