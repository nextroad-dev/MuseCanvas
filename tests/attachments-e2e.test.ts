import { describe, expect, test } from 'bun:test'
import {
  MAX_BATCH_BYTES,
  MAX_BATCH_ITEMS,
  MAX_ITEM_BYTES,
  defaultSliceForKind,
  filterContextSelectedProjectAssets,
  formatAttachmentCitationBadge,
  formatSliceSummary,
  inferAssetKindHint,
  selectSendableAttachments,
  validateAttachmentBatch,
  validateSliceRange,
  visionGateMessage,
} from '../src/features/attachments/attachment-helpers'
import type { ConversationAssetItem, ProjectAssetBinding } from '../src/lib/contract'
import type { AttachmentCitationRef, StagedAttachment } from '../src/features/attachments/types'

describe('attachments e2e helpers & contracts', () => {
  test('supports Chinese filenames across TXT/MD/CSV/PDF/DOCX/XLSX/PNG', () => {
    const candidates = [
      { name: '会议纪要.txt', size: 1024, type: 'text/plain' },
      { name: '产品方案.md', size: 2048, type: 'text/markdown' },
      { name: '销售数据.csv', size: 4096, type: 'text/csv' },
      { name: '年度报告.pdf', size: 8192, type: 'application/pdf' },
      { name: '合同草案.docx', size: 8192 },
      { name: '预算明细.xlsx', size: 8192 },
      { name: '界面截图.png', size: 4096, type: 'image/png' },
    ]
    const result = validateAttachmentBatch(candidates)
    expect(result.batchError).toBeNull()
    expect(result.rejected).toHaveLength(0)
    expect(result.accepted).toHaveLength(7)

    expect(inferAssetKindHint('会议纪要.txt')).toBe('text')
    expect(inferAssetKindHint('产品方案.md')).toBe('markdown')
    expect(inferAssetKindHint('销售数据.csv')).toBe('csv')
    expect(inferAssetKindHint('年度报告.pdf')).toBe('pdf')
    expect(inferAssetKindHint('合同草案.docx')).toBe('docx')
    expect(inferAssetKindHint('预算明细.xlsx')).toBe('xlsx')
    expect(inferAssetKindHint('界面截图.png')).toBe('image')
  })

  test('rejects macro files, empty files, oversized items, and over-limit batches', () => {
    const mixed = validateAttachmentBatch([
      { name: '带宏表格.xlsm', size: 1024 },
      { name: '空文件.txt', size: 0 },
      { name: '超大报告.pdf', size: MAX_ITEM_BYTES + 1 },
      { name: '正常文档.md', size: 512 },
    ])
    expect(mixed.batchError).toBeNull()
    expect(mixed.accepted.map((f) => f.name)).toEqual(['正常文档.md'])
    expect(mixed.rejected).toHaveLength(3)
    expect(mixed.rejected[0]?.reason).toContain('宏')
    expect(mixed.rejected[1]?.reason).toContain('为空')
    expect(mixed.rejected[2]?.reason).toContain('单文件上限')

    const tooMany = Array.from({ length: MAX_BATCH_ITEMS + 1 }, (_, i) => ({
      name: `文档-${i}.txt`,
      size: 64,
    }))
    expect(validateAttachmentBatch(tooMany).batchError).toContain(`${MAX_BATCH_ITEMS}`)

    const tooLargeBatch = [
      { name: 'a.pdf', size: 22 * 1024 * 1024 },
      { name: 'b.pdf', size: 22 * 1024 * 1024 },
      { name: 'c.pdf', size: 22 * 1024 * 1024 },
    ]
    expect(tooLargeBatch.reduce((s, f) => s + f.size, 0)).toBeGreaterThan(MAX_BATCH_BYTES)
    expect(validateAttachmentBatch(tooLargeBatch).batchError).toContain('总大小超过上限')
  })

  test('defaultSliceForKind produces valid slices for every supported format', () => {
    expect(defaultSliceForKind('image')).toEqual({ includeAsImage: true })
    expect(defaultSliceForKind('pdf', { pageCount: 2, sheetNames: [], rowCount: null, colCount: null })).toEqual({
      pageStart: 1,
      pageEnd: 2,
    })
    expect(
      defaultSliceForKind('xlsx', { pageCount: null, sheetNames: ['销售表'], rowCount: 15, colCount: 6 }),
    ).toEqual({
      sheetName: '销售表',
      rowStart: 1,
      rowEnd: 15,
      colStart: 1,
      colEnd: 6,
    })
    expect(
      defaultSliceForKind('xlsx', { pageCount: null, sheetNames: [], rowCount: 15, colCount: 6 }),
    ).toEqual({
      sheetName: '0',
      rowStart: 1,
      rowEnd: 15,
      colStart: 1,
      colEnd: 6,
    })
    expect(
      defaultSliceForKind('csv', { pageCount: null, sheetNames: [], rowCount: 20, colCount: 5 }),
    ).toEqual({
      rowStart: 1,
      rowEnd: 20,
      colStart: 1,
      colEnd: 5,
    })
    expect(
      defaultSliceForKind('docx', { pageCount: null, sheetNames: [], rowCount: 8, colCount: null }),
    ).toEqual({
      lineStart: 1,
      lineEnd: 8,
    })
    expect(
      defaultSliceForKind('text', { pageCount: null, sheetNames: [], rowCount: 120, colCount: null }),
    ).toEqual({
      lineStart: 1,
      lineEnd: 80,
    })

    expect(validateSliceRange('xlsx', defaultSliceForKind('xlsx'))).toBeNull()
    expect(validateSliceRange('pdf', defaultSliceForKind('pdf'))).toBeNull()
    expect(validateSliceRange('text', defaultSliceForKind('text'))).toBeNull()
    expect(validateSliceRange('csv', { rowStart: 5, rowEnd: 2, colStart: 1, colEnd: 3 })).not.toBeNull()
  })

  test('citation badge formats .txt and .md accurately instead of falling back to pdf', () => {
    const txtCit: AttachmentCitationRef = {
      sourceId: 'src-1',
      assetId: 'asset-1',
      sha256: '1234567890abcdef',
      originalName: '会议纪要.txt',
      sourceKind: 'attachmentPage',
      snippetBasis: 'attachmentExcerpt',
      locator: { lineStart: 2, lineEnd: 6 },
      snippet: '第二行内容',
      localLabel: 'F1',
      warnings: [],
    }
    const mdCit: AttachmentCitationRef = {
      sourceId: 'src-2',
      assetId: 'asset-2',
      sha256: 'fedcba0987654321',
      originalName: '方案说明.md',
      sourceKind: 'attachmentPage',
      snippetBasis: 'attachmentExcerpt',
      locator: { lineStart: 1, lineEnd: 10 },
      snippet: '# 标题',
      localLabel: 'F2',
      warnings: [],
    }
    const xlsxCit: AttachmentCitationRef = {
      sourceId: 'src-3',
      assetId: 'asset-3',
      sha256: 'abcdef1234567890',
      originalName: '预算.xlsx',
      sourceKind: 'tableRow',
      snippetBasis: 'tableRow',
      locator: { sheetName: '0', rowStart: 2, rowEnd: 5, colStart: 1, colEnd: 3 },
      snippet: '上海 | 100',
      localLabel: 'F3',
      warnings: [],
    }

    expect(formatAttachmentCitationBadge(txtCit)).toContain('第 2-6 行')
    expect(formatAttachmentCitationBadge(txtCit)).not.toContain('段')
    expect(formatAttachmentCitationBadge(mdCit)).toContain('第 1-10 行')
    expect(formatAttachmentCitationBadge(xlsxCit)).toContain('工作表 #1 · 行 2-5 · 列 1-3')
    expect(formatSliceSummary('xlsx', { sheetName: '销售表', rowStart: 2, rowEnd: 4, colStart: 1, colEnd: 2 })).toBe(
      '工作表「销售表」 · 行 2-4 · 列 1-2',
    )
  })

  test('enforces visibility != sendability and vision gates for staged/project/conversation assets', () => {
    const readySendable: StagedAttachment = {
      localId: '1',
      asset: {
        id: 'a1',
        sha256: 'a'.repeat(64),
        originalName: '报告.txt',
        kind: 'text',
        mime: 'text/plain',
        sizeBytes: 128,
        parseStatus: 'parsed',
        parseError: null,
        meta: null,
        refCount: 0,
        confirmed: true,
        createdAt: 1,
        updatedAt: 1,
      },
      fileName: '报告.txt',
      sizeBytes: 128,
      kindHint: 'text',
      status: 'ready',
      error: null,
      preview: null,
      warnings: [],
      selectedSlice: { lineStart: 1, lineEnd: 10 },
      selectedForSend: true,
    }
    const previewOnly: StagedAttachment = { ...readySendable, localId: '2', selectedForSend: false }
    const noSlice: StagedAttachment = { ...readySendable, localId: '3', selectedSlice: null }
    expect(selectSendableAttachments([readySendable, previewOnly, noSlice])).toHaveLength(1)

    expect(visionGateMessage('supported', 'api-key', true)).toBeNull()
    expect(visionGateMessage('unsupported', 'api-key', true)).toContain('不支持图像输入')
    expect(visionGateMessage('unknown', 'api-key', true)).toContain('未验证图像输入能力')
    expect(visionGateMessage('unknown', 'codex-oauth', true)).toContain('订阅通道')

    const projectBindings: ProjectAssetBinding[] = [
      {
        projectId: 'p1',
        asset: readySendable.asset!,
        displayName: '已勾选资料',
        selectedSlice: { lineStart: 1, lineEnd: 5 },
        selectedForContext: true,
        addedAt: 1,
      },
      {
        projectId: 'p1',
        asset: { ...readySendable.asset!, id: 'a2' },
        displayName: '未勾选资料',
        selectedSlice: null,
        selectedForContext: false,
        addedAt: 2,
      },
      {
        projectId: 'p1',
        asset: { ...readySendable.asset!, id: 'a3', parseStatus: 'unsupported' },
        displayName: '扫描件PDF',
        selectedSlice: null,
        selectedForContext: true,
        addedAt: 3,
      },
    ]
    expect(filterContextSelectedProjectAssets(projectBindings).map((b) => b.asset.id)).toEqual(['a1'])

    const convItem: ConversationAssetItem = {
      asset: readySendable.asset!,
      source: 'conversation',
      displayName: '报告.txt',
      lastSlice: { lineStart: 1, lineEnd: 10 },
      revoked: false,
      updatedAt: 100,
    }
    expect(Object.keys(convItem)).not.toContain('relativePath')
    expect(Object.keys(convItem.asset)).not.toContain('relativePath')
  })
})
