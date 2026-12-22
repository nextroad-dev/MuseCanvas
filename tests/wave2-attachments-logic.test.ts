import { describe, expect, it } from 'bun:test'
import * as attachmentsIndex from '@/features/attachments'
import type * as AttachmentTypes from '@/features/attachments/types'
import {
  formatAssetKindLabel,
  formatAttachmentCitationBadge,
  formatSliceSummary,
  inferAssetKindHint,
  validateAttachmentBatch,
  validateSliceRange,
  filterContextSelectedProjectAssets,
  queryContainsAttachmentExcerpt,
} from '@/features/attachments/attachment-helpers'
import {
  extractClipboardImages,
  isSupportedImageFile,
  type ClipboardDataLike,
} from '@/features/attachments/clipboard-image'
import type { AttachmentCitationRef, ProjectAssetBinding } from '@/features/attachments/types'

describe('wave2 attachments helpers remaining branches', () => {
  it('exposes the public barrel and type module', () => {
    expect(attachmentsIndex.AttachmentDropzone).toBeFunction()
    expect(attachmentsIndex.AttachmentPickerButton).toBeFunction()
    expect(attachmentsIndex.AttachmentPreviewModal).toBeFunction()
    expect(attachmentsIndex.ProjectAssetList).toBeFunction()
    expect(attachmentsIndex.ConversationAssetPicker).toBeFunction()
    expect(attachmentsIndex.ACCEPTED_INPUT_EXTENSIONS).toContain('.pdf')
    expect(attachmentsIndex.formatBytes(2048)).toBe('2.0 KiB')
    // Type-only export aliases keep the barrel surface aligned with the contract types.
    const typeProbe: AttachmentTypes.StagedAttachment['status'] = 'ready'
    expect(typeProbe).toBe('ready')
  })

  it('infers asset kinds from mime types when the extension is missing or unknown', () => {
    expect(inferAssetKindHint('blob', 'image/png')).toBe('image')
    expect(inferAssetKindHint('blob', 'image/jpeg')).toBe('image')
    expect(inferAssetKindHint('blob', 'image/webp')).toBe('image')
    expect(inferAssetKindHint('blob', 'application/pdf')).toBe('pdf')
    expect(inferAssetKindHint('blob', 'text/csv')).toBe('csv')
    expect(inferAssetKindHint('blob', 'text/markdown')).toBe('markdown')
    expect(inferAssetKindHint('blob', 'text/plain')).toBe('text')
    expect(inferAssetKindHint('blob', 'application/octet-stream')).toBe('other')
    expect(inferAssetKindHint('notes.md', '')).toBe('markdown')
    expect(inferAssetKindHint('sheet.csv', '')).toBe('csv')
    expect(inferAssetKindHint('data.tsv', '')).toBe('csv')
    expect(inferAssetKindHint('table.xlsx', '')).toBe('xlsx')
    expect(inferAssetKindHint('doc.docx', '')).toBe('docx')
    expect(inferAssetKindHint('log.txt', '')).toBe('text')
    expect(inferAssetKindHint('run.log', '')).toBe('text')
  })

  it('rejects empty batches and files with no recognizable type', () => {
    const empty = validateAttachmentBatch([])
    expect(empty.accepted).toEqual([])
    expect(empty.rejected).toEqual([])
    expect(empty.batchError).toBe('未选择任何文件')

    const unknown = validateAttachmentBatch([{ name: 'README', size: 12, type: 'application/octet-stream' }])
    expect(unknown.accepted).toEqual([])
    expect(unknown.rejected).toHaveLength(1)
    expect(unknown.rejected[0]?.reason).toContain('无法识别的文件类型')
    expect(unknown.batchError).toBeNull()

    const acceptedByNameOnly = validateAttachmentBatch([{ name: 'notes.md', size: 12 }])
    expect(acceptedByNameOnly.accepted).toHaveLength(1)
    expect(acceptedByNameOnly.rejected).toHaveLength(0)
  })

  it('covers every asset kind label', () => {
    expect(formatAssetKindLabel('image')).toBe('图片')
    expect(formatAssetKindLabel('text')).toBe('文本')
    expect(formatAssetKindLabel('markdown')).toBe('Markdown')
    expect(formatAssetKindLabel('csv')).toBe('CSV 表格')
    expect(formatAssetKindLabel('pdf')).toBe('PDF 文档')
    expect(formatAssetKindLabel('xlsx')).toBe('XLSX 工作簿')
    expect(formatAssetKindLabel('docx')).toBe('DOCX 文档')
    expect(formatAssetKindLabel('other')).toBe('附件')
  })

  it('formats every slice summary variant', () => {
    expect(formatSliceSummary('pdf', null)).toBe('未选取范围（仅预览，不发送）')
    expect(formatSliceSummary('image', {})).toBe('完整图像')
    expect(formatSliceSummary('pdf', { includeAsImage: true })).toBe('完整图像')
    expect(formatSliceSummary('pdf', { pageStart: 2, pageEnd: 2 })).toBe('第 2 页')
    expect(formatSliceSummary('pdf', { pageStart: 2, pageEnd: 4 })).toBe('第 2-4 页')
    expect(formatSliceSummary('pdf', {})).toBe('第 1 页')
    expect(formatSliceSummary('xlsx', { sheetName: '2', rowStart: 1, rowEnd: 5, colStart: 1, colEnd: 3 })).toBe(
      '工作表 #3 · 行 1-5 · 列 1-3',
    )
    expect(formatSliceSummary('xlsx', { sheetName: '数据', rowStart: 2, colStart: 3 })).toBe(
      '工作表「数据」 · 行 2-2 · 列 3-3',
    )
    expect(formatSliceSummary('xlsx', null)).toBe('未选取范围（仅预览，不发送）')
    expect(formatSliceSummary('xlsx', {})).toBe('工作表 1 · 行 1-1 · 列 1-1')
    expect(formatSliceSummary('csv', { rowStart: 2, rowEnd: 4, colStart: 1, colEnd: 2 })).toBe('行 2-4 · 列 1-2')
    expect(formatSliceSummary('csv', {})).toBe('行 1-1 · 列 1-1')
    expect(formatSliceSummary('docx', { lineStart: 1, lineEnd: 1 })).toBe('第 1 段')
    expect(formatSliceSummary('docx', { lineStart: 1, lineEnd: 3 })).toBe('第 1-3 段')
    expect(formatSliceSummary('text', { lineStart: 4, lineEnd: 4 })).toBe('第 4 行')
    expect(formatSliceSummary('text', { lineStart: 4, lineEnd: 9 })).toBe('第 4-9 行')
  })

  it('validates slice ranges for csv, xlsx, docx and text', () => {
    expect(validateSliceRange('image', {})).toBeNull()
    expect(validateSliceRange('pdf', { includeAsImage: true })).toBeNull()
    expect(validateSliceRange('pdf', { pageStart: 0 })).toContain('PDF 页码范围无效')
    expect(validateSliceRange('pdf', { pageStart: 3, pageEnd: 2 })).toContain('PDF 页码范围无效')
    expect(validateSliceRange('pdf', { pageStart: 1.5 })).toContain('PDF 页码范围无效')
    expect(validateSliceRange('csv', { rowStart: 1, rowEnd: 2, colStart: 1, colEnd: 1 })).toBeNull()
    expect(validateSliceRange('csv', { rowStart: 3, rowEnd: 2 })).toContain('行范围无效')
    expect(validateSliceRange('xlsx', { rowStart: 1, rowEnd: 2, colStart: 4, colEnd: 2 })).toContain('列范围无效')
    expect(validateSliceRange('xlsx', { rowStart: 1, rowEnd: 2, colStart: 1.5, colEnd: 2 })).toContain('列范围无效')
    expect(validateSliceRange('docx', { lineStart: 1, lineEnd: 2 })).toBeNull()
    expect(validateSliceRange('docx', { lineStart: 2, lineEnd: 1 })).toContain('段落范围无效')
    expect(validateSliceRange('text', { lineStart: 2, lineEnd: 1 })).toContain('行号范围无效')
    expect(validateSliceRange('markdown', { lineStart: 0 })).toContain('行号范围无效')
  })

  it('derives attachment citation kinds from locator hints and source kind', () => {
    const base: Omit<AttachmentCitationRef, 'originalName' | 'sourceKind' | 'locator'> = {
      sourceId: 'src-1',
      assetId: 'asset-1',
      sha256: 'abcdef0123456789',
      snippetBasis: 'attachmentExcerpt',
      snippet: 'excerpt',
      localLabel: 'F1',
      warnings: [],
    }
    const textThenDocx = formatAttachmentCitationBadge({
      ...base,
      originalName: 'photo.png',
      sourceKind: 'attachmentPage',
      locator: { lineStart: 1, lineEnd: 2 },
    })
    expect(textThenDocx).toContain('第 1-2 段')

    const textThenText = formatAttachmentCitationBadge({
      ...base,
      originalName: 'photo.png',
      sourceKind: 'tableRow',
      locator: { lineStart: 1, lineEnd: 2 },
    })
    expect(textThenText).toContain('第 1-2 行')

    const hintedCsv = formatAttachmentCitationBadge({
      ...base,
      originalName: 'data.csv',
      sourceKind: 'tableRow',
      locator: {},
    })
    expect(hintedCsv).toContain('行 1-1 · 列 1-1')

    const unknownTable = formatAttachmentCitationBadge({
      ...base,
      originalName: 'blob',
      sourceKind: 'tableRow',
      locator: {},
    })
    expect(unknownTable).toContain('行 1-1 · 列 1-1')

    const unknownPage = formatAttachmentCitationBadge({
      ...base,
      originalName: 'blob',
      sourceKind: 'attachmentPage',
      locator: {},
    })
    expect(unknownPage).toContain('第 1 页')

    const includeImage = formatAttachmentCitationBadge({
      ...base,
      originalName: 'pic.bin',
      sourceKind: 'attachmentPage',
      locator: { includeAsImage: true },
    })
    expect(includeImage).toContain('完整图像')
    expect(includeImage).toContain('#abcdef01')

    const xlsxBadge = formatAttachmentCitationBadge({
      ...base,
      originalName: 'book.xlsx',
      sourceKind: 'attachmentPage',
      locator: { sheetName: '2', rowStart: 1, rowEnd: 2, colStart: 1, colEnd: 2 },
    })
    expect(xlsxBadge).toContain('工作表 #3')

    const pdfBadge = formatAttachmentCitationBadge({
      ...base,
      originalName: 'doc.pdf',
      sourceKind: 'attachmentPage',
      locator: { pageStart: 1, pageEnd: 2 },
    })
    expect(pdfBadge).toContain('第 1-2 页')
  })

  it('filters context-selected project assets and guards excerpt leakage', () => {
    const makeBinding = (id: string, selectedForContext: boolean, parseStatus: ProjectAssetBinding['asset']['parseStatus']) =>
      ({
        projectId: 'p1',
        displayName: id,
        selectedSlice: null,
        selectedForContext,
        addedAt: 1,
        asset: {
          id,
          sha256: 'a'.repeat(64),
          originalName: `${id}.txt`,
          kind: 'text',
          mime: 'text/plain',
          sizeBytes: 10,
          parseStatus,
          parseError: null,
          meta: null,
          refCount: 1,
          confirmed: true,
          createdAt: 1,
          updatedAt: 1,
        },
      }) satisfies ProjectAssetBinding
    const selected = filterContextSelectedProjectAssets([
      makeBinding('a', true, 'parsed'),
      makeBinding('b', false, 'parsed'),
      makeBinding('c', true, 'pending'),
    ])
    expect(selected.map((b) => b.asset.id)).toEqual(['a'])

    expect(queryContainsAttachmentExcerpt('', ['hello world this is a long excerpt'])).toBe(false)
    expect(queryContainsAttachmentExcerpt('short', ['short', 'another long excerpt text'])).toBe(false)
    expect(
      queryContainsAttachmentExcerpt('please find this is a long attachment excerpt inside my query', [
        '   ',
        'this is a long attachment excerpt that matches',
      ]),
    ).toBe(true)
  })
})

describe('wave2 clipboard image extraction branches', () => {
  function file(name: string, type: string, content = 'x', lastModified = 123): File {
    return new File([content], name, { type, lastModified })
  }

  it('normalizes generic filenames using extension and mime fallbacks', () => {
    expect(isSupportedImageFile({ name: 'a.png', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.jpg', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.jpeg', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.webp', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.gif', type: '' })).toBe(false)
    expect(isSupportedImageFile({ name: '', type: '' })).toBe(false)
    expect(isSupportedImageFile({ name: 'a.png', type: 'image/gif' })).toBe(false)

    const makeClipboard = (items: File[]): ClipboardDataLike => ({
      getData: () => '',
      items: items.map((f) => ({ kind: 'file', type: 'image/png', getAsFile: () => f })),
    })

    const out = extractClipboardImages(
      makeClipboard([
        file('image.jpeg', ''),
        file('image.webp', ''),
        file('image.png', ''),
        file('image', 'image/png'),
        file('blob', ''),
        file('photo.webp', 'image/webp'),
      ]),
    )
    expect(out.map((f) => f.name)).toEqual([
      'clipboard-image-1.jpg',
      'clipboard-image-2.webp',
      'clipboard-image-3.png',
      'clipboard-image-4.png',
      'photo.webp',
    ])
    expect(out.map((f) => f.type)).toEqual([
      'image/jpeg',
      'image/webp',
      'image/png',
      'image/png',
      'image/webp',
    ])
    expect(out[0]?.lastModified).toBe(123)
  })

  it('preserves named files and handles empty, duplicate and text-bearing clipboards', () => {
    expect(extractClipboardImages(null)).toEqual([])
    expect(extractClipboardImages({ getData: () => 'text', files: [file('a.png', 'image/png')] })).toEqual([])
    expect(extractClipboardImages({ getData: () => '' })).toEqual([])

    const img = file('photo.png', 'image/png', 'abc', 555)
    const dup = file('photo.png', 'image/png', 'abc', 555)
    const out = extractClipboardImages({
      getData: () => '',
      items: [
        { kind: 'string', type: 'text/plain', getAsFile: () => img },
        { kind: 'file', type: 'text/plain', getAsFile: () => img },
        { kind: 'file', type: 'image/png', getAsFile: () => null },
        { kind: 'file', type: 'image/png', getAsFile: () => img },
      ],
      files: [img, dup, file('notes.txt', 'text/plain')],
    })
    expect(out).toHaveLength(1)
    expect(out[0]).toBe(img)
    expect(out[0]?.name).toBe('photo.png')
  })
})
