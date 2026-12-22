import { afterEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import {
  AttachmentDropzone,
  AttachmentPickerButton,
  AttachmentPreviewModal,
  ConversationAssetPicker,
  ProjectAssetList,
  StagedAttachmentStrip,
  type StagedAttachment,
} from '@/features/attachments'
import { canSelectProjectAssetInContext } from '@/features/attachments/project-asset-list'
import type {
  AssetKind,
  AssetPreview,
  AssetRecord,
  ConversationAssetItem,
  ProjectAssetBinding,
} from '@/lib/contract'

afterEach(() => {
  cleanup()
})

function makeAsset(overrides: Partial<AssetRecord> = {}): AssetRecord {
  return {
    id: 'asset-1',
    sha256: 'a'.repeat(64),
    originalName: 'file.pdf',
    kind: 'pdf',
    mime: 'application/pdf',
    sizeBytes: 2048,
    parseStatus: 'parsed',
    parseError: null,
    meta: null,
    refCount: 1,
    confirmed: true,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makePreview(overrides: Partial<AssetPreview> = {}): AssetPreview {
  return {
    asset: makeAsset(),
    textPreview: 'preview text body',
    pageCount: 5,
    sheetNames: ['Sheet1', 'Sheet2'],
    rowCount: 40,
    colCount: 12,
    width: 640,
    height: 480,
    imageDataUrl: 'data:image/png;base64,AAAA',
    warnings: ['preview warning'],
    ...overrides,
  }
}

function makeStaged(overrides: Partial<StagedAttachment> = {}): StagedAttachment {
  const asset = overrides.asset !== undefined ? overrides.asset : makeAsset()
  return {
    localId: 'local-1',
    asset,
    fileName: asset?.originalName ?? 'file.pdf',
    sizeBytes: asset?.sizeBytes ?? 2048,
    kindHint: asset?.kind ?? 'pdf',
    status: 'ready',
    error: null,
    preview: null,
    warnings: [],
    selectedSlice: { pageStart: 1, pageEnd: 2 },
    selectedForSend: true,
    ...overrides,
  }
}

function setInputFiles(input: HTMLInputElement, files: File[]) {
  Object.defineProperty(input, 'files', {
    value: files,
    configurable: true,
  })
}

function fakeFile(name: string, size = 10, type = '', lastModified = 1234): File {
  const file = new File(['x'], name, { type, lastModified })
  Object.defineProperty(file, 'size', { value: size, configurable: true })
  return file
}

function fireDrag(el: Element, type: string, dataTransfer: Record<string, unknown>) {
  const event = new Event(type, { bubbles: true, cancelable: true })
  Object.defineProperty(event, 'dataTransfer', { value: dataTransfer, configurable: true })
  fireEvent(el, event)
  return event
}

function firePaste(el: Element, clipboardData: Record<string, unknown>) {
  const event = new Event('paste', { bubbles: true, cancelable: true })
  Object.defineProperty(event, 'clipboardData', { value: clipboardData, configurable: true })
  fireEvent(el, event)
  return event
}

describe('AttachmentPickerButton', () => {
  it('passes accepted files and reports rejected files or batch errors', () => {
    const onFilesSelected = mock((_: File[]) => {})
    const onFilesRejected = mock((_: unknown[], __: string | null) => {})
    const { container, rerender } = render(
      <AttachmentPickerButton onFilesSelected={onFilesSelected} onFilesRejected={onFilesRejected} />,
    )
    const input = container.querySelector('input[type="file"]') as HTMLInputElement
    expect(input.accept).toContain('.pdf')
    expect(input.multiple).toBe(true)

    const good = fakeFile('notes.txt', 10)
    setInputFiles(input, [good])
    fireEvent.change(input)
    expect(onFilesSelected).toHaveBeenCalledTimes(1)
    expect(onFilesSelected.mock.calls[0]?.[0]).toEqual([good])
    expect(onFilesRejected).not.toHaveBeenCalled()

    const bad = fakeFile('macro.xlsm', 10)
    const ok = fakeFile('doc.docx', 20)
    setInputFiles(input, [bad, ok])
    fireEvent.change(input)
    expect(onFilesSelected.mock.calls[1]?.[0]).toEqual([ok])
    expect(onFilesRejected).toHaveBeenCalledTimes(1)
    expect(onFilesRejected.mock.calls[0]?.[1]).toBeNull()
    expect((onFilesRejected.mock.calls[0]?.[0] as { name: string }[])[0]?.name).toBe('macro.xlsm')

    const tooMany = Array.from({ length: 11 }, (_, idx) => fakeFile(`f${idx}.txt`, 5))
    setInputFiles(input, tooMany)
    fireEvent.change(input)
    expect(onFilesRejected).toHaveBeenCalledTimes(2)
    expect(String(onFilesRejected.mock.calls[1]?.[1])).toContain('单次最多添加 10 个附件')

    const beforeEmpty = onFilesSelected.mock.calls.length
    setInputFiles(input, [])
    fireEvent.change(input)
    expect(onFilesSelected.mock.calls.length).toBe(beforeEmpty)

    const noCallback = render(
      <AttachmentPickerButton onFilesSelected={() => {}} size="composer" disabled label="添加素材" className="extra" />,
    )
    const button = screen.getByRole('button', { name: '添加素材' })
    expect(button.hasAttribute('disabled')).toBe(true)
    const noCbInput = noCallback.container.querySelector('input[type="file"]') as HTMLInputElement
    setInputFiles(noCbInput, [bad])
    fireEvent.change(noCbInput)
    rerender(<AttachmentPickerButton onFilesSelected={onFilesSelected} onFilesRejected={onFilesRejected} />)
  })
})

describe('AttachmentDropzone', () => {
  it('handles drag enter/over/leave/drop and shows the overlay only for file drags', async () => {
    const onFilesAccepted = mock((_f: File[], _r: unknown[], _e: string | null) => {})
    const { container, rerender } = render(
      <AttachmentDropzone onFilesAccepted={onFilesAccepted}>
        <div data-testid="child">inner</div>
      </AttachmentDropzone>,
    )
    const zone = container.firstElementChild as HTMLDivElement
    expect(screen.getByTestId('child')).toBeTruthy()

    const noFiles = { types: ['text/plain'], files: [], dropEffect: '' }
    const enterIgnored = fireDrag(zone, 'dragenter', noFiles)
    expect(enterIgnored.defaultPrevented).toBe(false)
    expect(screen.queryByText('松开添加附件')).toBeNull()

    const dt = { types: ['Files'], files: [], dropEffect: '' }
    const enter = fireDrag(zone, 'dragenter', dt)
    expect(enter.defaultPrevented).toBe(true)
    expect(screen.getByText('松开添加附件')).toBeTruthy()

    fireDrag(zone, 'dragover', dt)
    expect(dt.dropEffect).toBe('copy')

    fireDrag(zone, 'dragleave', dt)
    // Extra dragleave while not dragging is ignored.
    fireDrag(zone, 'dragleave', dt)

    fireDrag(zone, 'dragenter', dt)
    const file = fakeFile('a.txt', 12)
    fireDrag(zone, 'drop', { types: ['Files'], files: [file], dropEffect: '' })
    expect(onFilesAccepted).toHaveBeenCalledTimes(1)
    expect(onFilesAccepted.mock.calls[0]?.[0]).toEqual([file])
    expect(onFilesAccepted.mock.calls[0]?.[1]).toEqual([])
    expect(onFilesAccepted.mock.calls[0]?.[2]).toBeNull()

    // Drop with no files only resets dragging.
    fireDrag(zone, 'dragenter', dt)
    fireDrag(zone, 'drop', { types: ['Files'], files: [], dropEffect: '' })
    expect(onFilesAccepted).toHaveBeenCalledTimes(1)

    // Rejected file only.
    const bad = fakeFile('bad.exe', 12)
    fireDrag(zone, 'drop', { types: ['Files'], files: [bad], dropEffect: '' })
    expect(onFilesAccepted).toHaveBeenCalledTimes(2)
    expect(onFilesAccepted.mock.calls[1]?.[0]).toEqual([])
    expect((onFilesAccepted.mock.calls[1]?.[1] as { name: string }[])[0]?.name).toBe('bad.exe')

    // Batch error (too many files).
    const many = Array.from({ length: 11 }, (_, i) => fakeFile(`m${i}.txt`, 5))
    fireDrag(zone, 'drop', { types: ['Files'], files: many, dropEffect: '' })
    expect(onFilesAccepted).toHaveBeenCalledTimes(3)
    expect(onFilesAccepted.mock.calls[2]?.[0]).toEqual([])
    expect(String(onFilesAccepted.mock.calls[2]?.[2])).toContain('单次最多添加')

    // Disabled zone ignores dragenter and file handling.
    rerender(
      <AttachmentDropzone disabled onFilesAccepted={onFilesAccepted}>
        <div data-testid="child">inner</div>
      </AttachmentDropzone>,
    )
    const disabledEnter = fireDrag(zone, 'dragenter', dt)
    expect(disabledEnter.defaultPrevented).toBe(false)
    fireDrag(zone, 'dragover', dt)
    expect(dt.dropEffect).toBe('copy')
    fireDrag(zone, 'drop', { types: ['Files'], files: [file], dropEffect: '' })
    fireDrag(zone, 'paste', {})
    expect(onFilesAccepted).toHaveBeenCalledTimes(3)
  })

  it('extracts pasted files and items without duplicating or swallowing text pastes', () => {
    const onFilesAccepted = mock((_f: File[], _r: unknown[], _e: string | null) => {})
    const { container } = render(
      <AttachmentDropzone onFilesAccepted={onFilesAccepted}>
        <div>inner</div>
      </AttachmentDropzone>,
    )
    const zone = container.firstElementChild as HTMLDivElement
    const file = fakeFile('paste.png', 20, 'image/png', 99)
    const dup = fakeFile('paste.png', 20, 'image/png', 99)
    const itemFile = fakeFile('item.webp', 30, 'image/webp', 55)

    firePaste(zone, {
      getData: () => '',
      files: [file, dup],
      items: [
        { kind: 'file', getAsFile: () => itemFile },
        { kind: 'file', getAsFile: () => itemFile },
        { kind: 'string', getAsFile: () => null },
      ],
    })
    expect(onFilesAccepted).toHaveBeenCalledTimes(1)
    expect(onFilesAccepted.mock.calls[0]?.[0]?.map((f) => f.name)).toEqual(['paste.png', 'item.webp'])

    // Rich clipboard with plain text still attaches files but does not prevent the text paste.
    const event = firePaste(zone, {
      getData: () => 'hello',
      files: [file],
      items: null,
    })
    expect(event.defaultPrevented).toBe(false)
    expect(onFilesAccepted).toHaveBeenCalledTimes(2)
    expect(onFilesAccepted.mock.calls[1]?.[0]?.length).toBe(1)

    // Paste without files does nothing.
    firePaste(zone, { getData: () => '', files: [], items: [] })
    expect(onFilesAccepted).toHaveBeenCalledTimes(2)

    // Empty clipboard data leads to preventDefault only when there are files; none here.
    const none = firePaste(zone, { getData: () => '', files: [], items: [] })
    expect(none.defaultPrevented).toBe(false)
  })
})

describe('StagedAttachmentStrip', () => {
  it('renders all attachment states, send toggles, preview/remove/cancel actions and budget row', async () => {
    const onPreview = mock((_: string) => {})
    const onToggleSend = mock((_: string, __: boolean) => {})
    const onCancelParse = mock((_: string) => {})
    const onRemove = mock((_: string) => {})
    const onOpenSendBudget = mock(() => {})
    const items: StagedAttachment[] = [
      makeStaged({
        localId: 'img',
        fileName: 'photo.png',
        kindHint: 'image',
        preview: makePreview({ imageDataUrl: 'data:image/png;base64,QQ==' }),
        selectedForSend: true,
        selectedSlice: { includeAsImage: true },
      }),
      makeStaged({
        localId: 'img-blocked',
        fileName: 'big.png',
        kindHint: 'image',
        preview: null,
        selectedForSend: false,
        selectedSlice: null,
      }),
      makeStaged({
        localId: 'parsing',
        fileName: 'parse.csv',
        kindHint: 'csv',
        status: 'parsing',
        selectedSlice: null,
      }),
      makeStaged({
        localId: 'unsupported',
        fileName: 'legacy.doc',
        kindHint: 'docx',
        status: 'unsupported',
        selectedSlice: null,
      }),
      makeStaged({
        localId: 'error-with-msg',
        fileName: 'broken.xlsx',
        kindHint: 'xlsx',
        status: 'error',
        error: '解析失败原因',
        selectedSlice: null,
      }),
      makeStaged({
        localId: 'error-no-msg',
        fileName: 'broken.pdf',
        kindHint: 'pdf',
        status: 'error',
        error: null,
        selectedSlice: null,
      }),
      makeStaged({
        localId: 'preview-only',
        fileName: 'notes.md',
        kindHint: 'markdown',
        selectedForSend: false,
        selectedSlice: { lineStart: 1, lineEnd: 3 },
      }),
      makeStaged({
        localId: 'text-ready',
        fileName: 'plain.txt',
        kindHint: 'text',
        selectedForSend: true,
        selectedSlice: { lineStart: 2, lineEnd: 5 },
      }),
    ]
    const { container } = render(
      <StagedAttachmentStrip
        items={items}
        visionBlockedReason="当前模型不支持图像输入"
        onPreview={onPreview}
        onToggleSend={onToggleSend}
        onCancelParse={onCancelParse}
        onRemove={onRemove}
        onOpenSendBudget={onOpenSendBudget}
      />,
    )
    expect(container.querySelector('img')?.getAttribute('src')).toBe('data:image/png;base64,QQ==')
    expect(screen.getByText('当前模型不支持识图')).toBeTruthy()
    expect(screen.getByText('解析中…')).toBeTruthy()
    expect(screen.getByText('需转图片或解密')).toBeTruthy()
    expect(screen.getByText('解析失败原因')).toBeTruthy()
    expect(screen.getByText('解析失败')).toBeTruthy()
    expect(screen.getAllByText('发送').length).toBeGreaterThan(0)
    expect(screen.getAllByText('仅预览').length).toBe(2)
    expect(screen.getByText(/将发送 2 \/ 4 个附件/)).toBeTruthy()

    fireEvent.click(screen.getAllByRole('button', { name: '发送' })[0]!)
    expect(onToggleSend).toHaveBeenCalledWith('img', false)
    fireEvent.click(screen.getAllByRole('button', { name: '仅预览' })[1]!)
    expect(onToggleSend).toHaveBeenCalledWith('preview-only', true)
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancelParse).toHaveBeenCalledWith('parsing')
    fireEvent.click(screen.getByRole('button', { name: '预览 photo.png（图片）' }))
    expect(onPreview).toHaveBeenCalledWith('img')
    fireEvent.click(screen.getByRole('button', { name: '移除 notes.md' }))
    expect(onRemove).toHaveBeenCalledWith('preview-only')
    fireEvent.click(screen.getByRole('button', { name: '查看发送内容' }))
    expect(onOpenSendBudget).toHaveBeenCalledTimes(1)
  })

  it('returns null when empty and hides the budget row when no ready item or no handler', () => {
    const first = render(
      <StagedAttachmentStrip
        items={[]}
        onPreview={() => {}}
        onToggleSend={() => {}}
        onCancelParse={() => {}}
        onRemove={() => {}}
      />,
    )
    expect(first.container.innerHTML).toBe('')
    first.unmount()

    const second = render(
      <StagedAttachmentStrip
        items={[makeStaged({ status: 'parsing', selectedSlice: null })]}
        onPreview={() => {}}
        onToggleSend={() => {}}
        onCancelParse={() => {}}
        onRemove={() => {}}
      />,
    )
    expect(second.queryByText(/将发送/)).toBeNull()
    second.unmount()

    const third = render(
      <StagedAttachmentStrip
        items={[makeStaged()]}
        onPreview={() => {}}
        onToggleSend={() => {}}
        onCancelParse={() => {}}
        onRemove={() => {}}
      />,
    )
    expect(third.queryByText(/将发送/)).toBeNull()
    third.rerender(
      <StagedAttachmentStrip
        items={[makeStaged()]}
        onPreview={() => {}}
        onToggleSend={() => {}}
        onCancelParse={() => {}}
        onRemove={() => {}}
        onOpenSendBudget={() => {}}
      />,
    )
    expect(third.getByText('查看发送内容')).toBeTruthy()
  })
})

describe('AttachmentPreviewModal', () => {
  it('edits PDF range, validates, requests preview and saves selection', async () => {
    const user = userEvent.setup()
    const onClose = mock(() => {})
    const onApplySelection = mock((_: string, __: unknown, ___: boolean) => {})
    const onRequestSendPreview = mock((_: string, __: unknown) => {})
    const item = makeStaged({
      asset: makeAsset({ parseError: '结构警告' }),
      error: '条目错误',
      warnings: ['warning one', 'warning two'],
      preview: makePreview({ textPreview: 'pdf text', imageDataUrl: null }),
      selectedSlice: null,
    })
    const targetModel = {
      modelId: 'm1',
      displayName: 'Test Model',
      visionState: 'supported' as const,
      authMode: 'api-key' as const,
    }
    const { rerender } = render(
      <AttachmentPreviewModal
        open
        item={item}
        targetModel={targetModel}
        sendPreview={null}
        loadingPreview={false}
        onClose={onClose}
        onApplySelection={onApplySelection}
        onRequestSendPreview={onRequestSendPreview}
      />,
    )
    expect(screen.getByRole('dialog', { name: '附件预览：file.pdf' })).toBeTruthy()
    expect(screen.getByText('结构警告')).toBeTruthy()
    expect(screen.getByText('条目错误')).toBeTruthy()
    expect(screen.getByText('• warning one')).toBeTruthy()
    expect(screen.getByText('pdf text')).toBeTruthy()

    const startInput = document.getElementById('mc-att-p-start') as HTMLInputElement
    const endInput = document.getElementById('mc-att-p-end') as HTMLInputElement
    expect(startInput.value).toBe('1')
    expect(endInput.value).toBe('3')

    fireEvent.change(startInput, { target: { value: '4' } })
    expect(screen.getByText(/PDF 页码范围无效/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: '确定' }))
    expect(onApplySelection).not.toHaveBeenCalled()

    fireEvent.change(endInput, { target: { value: '6' } })
    expect(screen.queryByText(/PDF 页码范围无效/)).toBeNull()

    // Empty / zero values fall back to 1 via parsePositiveInt.
    fireEvent.change(startInput, { target: { value: '' } })
    expect(startInput.value).toBe('1')
    fireEvent.change(endInput, { target: { value: '0' } })
    expect(endInput.value).toBe('1')

    fireEvent.click(screen.getByRole('button', { name: '查看发送内容' }))
    expect(onRequestSendPreview).toHaveBeenCalledTimes(1)
    expect((onRequestSendPreview.mock.calls[0]?.[1] as { pageStart: number }).pageStart).toBe(1)

    // Toggle the explicit "send" switch.
    const sendSwitch = screen.getByRole('switch')
    fireEvent.click(sendSwitch)
    expect(sendSwitch.getAttribute('aria-checked')).toBe('false')

    fireEvent.click(screen.getByRole('button', { name: '确定' }))
    expect(onApplySelection).toHaveBeenCalledTimes(1)
    expect(onApplySelection.mock.calls[0]?.[0]).toBe('local-1')
    expect(onApplySelection.mock.calls[0]?.[2]).toBe(false)
    expect(onClose).toHaveBeenCalled()

    // Loading preview state disables the request button and changes its label.
    rerender(
      <AttachmentPreviewModal
        open
        item={item}
        targetModel={targetModel}
        sendPreview={{
          estimatedTokens: 1200,
          budgetLimitTokens: 1000,
          totalBytes: 2048,
          overBudget: true,
          blockedReason: '预算不足',
          slices: [{ text: 'part one' }, { text: '' }, { text: 'part two' }],
        }}
        loadingPreview
        onClose={onClose}
        onApplySelection={onApplySelection}
        onRequestSendPreview={onRequestSendPreview}
      />,
    )
    expect(screen.getByText('计算预算中…')).toBeTruthy()
    expect(screen.getByText('超出预算（请缩小范围）')).toBeTruthy()
    expect(screen.getByText('预算不足')).toBeTruthy()
    expect(screen.getByText(/part one\s+part two/)).toBeTruthy()
    const confirmBtn = screen.getByRole('button', { name: '确定' }) as HTMLButtonElement
    expect(confirmBtn.disabled).toBe(true)

    // Escape closes the dialog.
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onClose).toHaveBeenCalledTimes(2)

    // Cancel button and header close button both call onClose.
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    fireEvent.click(screen.getByRole('button', { name: '关闭预览' }))
    expect(onClose).toHaveBeenCalledTimes(4)
  })

  it('shows in-budget preview without blocked reason or text slices', () => {
    const onClose = mock(() => {})
    const { rerender } = render(
      <AttachmentPreviewModal
        open
        item={makeStaged({
          status: 'parsing',
          error: null,
          warnings: [],
          selectedSlice: { pageStart: 2, pageEnd: 2 },
          preview: makePreview({ textPreview: null, pageCount: null }),
        })}
        targetModel={null}
        sendPreview={{
          estimatedTokens: 100,
          budgetLimitTokens: 4000,
          totalBytes: 100,
          overBudget: false,
          blockedReason: null,
          slices: [{ text: '' }],
        }}
        onClose={onClose}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText('在预算内')).toBeTruthy()
    expect(document.querySelector('pre')?.textContent ?? '').not.toContain('part')
    // Parsing item hides request preview and disables send switch.
    expect(screen.queryByRole('button', { name: '查看发送内容' })).toBeNull()
    expect((screen.getByRole('switch') as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByText(/起始页（共 \? 页）/)).toBeTruthy()

    rerender(
      <AttachmentPreviewModal
        open
        item={makeStaged({ status: 'ready', selectedSlice: { pageStart: 1, pageEnd: 2 } })}
        targetModel={null}
        sendPreview={null}
        onClose={onClose}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText('目标模型：未选择')).toBeTruthy()
  })

  it('handles image previews, missing target model, and vision gates', () => {
    const item = makeStaged({
      kindHint: 'image',
      fileName: 'photo.png',
      asset: makeAsset({ kind: 'image', originalName: 'photo.png' }),
      preview: makePreview({ width: 800, height: 600, imageDataUrl: 'data:image/png;base64,QQ==' }),
      selectedSlice: { includeAsImage: true },
      selectedForSend: true,
    })
    const { rerender } = render(
      <AttachmentPreviewModal
        open
        item={item}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText('800 × 600 px')).toBeTruthy()
    expect(screen.getByText('尚未选择目标模型，无法校验图像输入能力')).toBeTruthy()
    expect(screen.getByText('图像能力未验证 / 不支持')).toBeTruthy()

    rerender(
      <AttachmentPreviewModal
        open
        item={item}
        targetModel={{ modelId: 'm', displayName: 'V', visionState: 'supported', authMode: 'api-key' }}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText('已验证图像输入')).toBeTruthy()

    rerender(
      <AttachmentPreviewModal
        open
        item={{
          ...item,
          preview: makePreview({ width: null, height: null, imageDataUrl: null }),
        }}
        targetModel={{ modelId: 'm', displayName: 'V', visionState: 'unsupported', authMode: 'api-key' }}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText('图片超过 2 MiB，暂不在此处内联预览缩略图')).toBeTruthy()
    expect(screen.getByText(/发送给已验证视觉能力的模型时/)).toBeTruthy()
    expect(screen.getByText(/当前模型不支持图像输入/)).toBeTruthy()

    rerender(
      <AttachmentPreviewModal
        open
        item={item}
        targetModel={{ modelId: 'm', displayName: 'V', visionState: 'unknown', authMode: 'codex-oauth' }}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/ChatGPT \/ Codex 订阅通道/)).toBeTruthy()

    rerender(
      <AttachmentPreviewModal
        open
        item={item}
        targetModel={{ modelId: 'm', displayName: 'V', visionState: 'unknown', authMode: 'api-key' }}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/当前模型或端点未验证图像输入能力/)).toBeTruthy()

    // Image with dimensions missing in the "too large" fallback.
    rerender(
      <AttachmentPreviewModal
        open
        item={{ ...item, preview: makePreview({ width: null, height: null, imageDataUrl: null }) }}
        targetModel={{ modelId: 'm', displayName: 'V', visionState: 'supported', authMode: 'api-key' }}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/发送给已验证视觉能力的模型时/)).toBeTruthy()
  })

  it('edits xlsx, csv, docx and text slices', async () => {
    const user = userEvent.setup()
    const xlsx = makeStaged({
      localId: 'xlsx',
      kindHint: 'xlsx',
      fileName: 'book.xlsx',
      asset: makeAsset({ kind: 'xlsx', originalName: 'book.xlsx' }),
      preview: makePreview({ sheetNames: ['Data', 'Summary'], rowCount: 100, colCount: 20 }),
      selectedSlice: null,
    })
    const { rerender } = render(
      <AttachmentPreviewModal
        open
        item={xlsx}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/当前选取：工作表「Data」/)).toBeTruthy()
    const sheetTrigger = screen.getByRole('combobox')
    await user.click(sheetTrigger)
    await user.click(screen.getByRole('option', { name: 'Summary' }))
    expect(screen.getByText(/当前选取：工作表「Summary」/)).toBeTruthy()

    const xrStart = document.getElementById('mc-att-xr-s') as HTMLInputElement
    const xrEnd = document.getElementById('mc-att-xr-e') as HTMLInputElement
    const xcStart = document.getElementById('mc-att-xc-s') as HTMLInputElement
    const xcEnd = document.getElementById('mc-att-xc-e') as HTMLInputElement
    fireEvent.change(xrStart, { target: { value: '2' } })
    fireEvent.change(xrEnd, { target: { value: '5' } })
    fireEvent.change(xcStart, { target: { value: '2' } })
    fireEvent.change(xcEnd, { target: { value: '4' } })
    expect(screen.getByText(/行 2-5 · 列 2-4/)).toBeTruthy()
    fireEvent.change(xrEnd, { target: { value: '1' } })
    expect(screen.getByText(/行范围无效/)).toBeTruthy()

    const xlsxNoPreview = makeStaged({
      localId: 'xlsx-empty',
      kindHint: 'xlsx',
      fileName: 'empty.xlsx',
      asset: makeAsset({ kind: 'xlsx', originalName: 'empty.xlsx' }),
      preview: null,
      selectedSlice: null,
    })
    rerender(
      <AttachmentPreviewModal
        open
        item={xlsxNoPreview}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(document.getElementById('mc-att-xr-e')?.getAttribute('value')).toBe('30')
    expect(document.getElementById('mc-att-xc-e')?.getAttribute('value')).toBe('10')
    expect(screen.getByText('工作表 1')).toBeTruthy()

    const csv = makeStaged({
      localId: 'csv',
      kindHint: 'csv',
      fileName: 'table.csv',
      asset: makeAsset({ kind: 'csv', originalName: 'table.csv' }),
      preview: makePreview({ rowCount: 50, colCount: 8 }),
      selectedSlice: null,
    })
    rerender(
      <AttachmentPreviewModal
        open
        item={csv}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/起始行（总 50）/)).toBeTruthy()
    expect(screen.getByText(/起始列（总 8）/)).toBeTruthy()
    const crS = document.getElementById('mc-att-cr-s') as HTMLInputElement
    const crE = document.getElementById('mc-att-cr-e') as HTMLInputElement
    const ccS = document.getElementById('mc-att-cc-s') as HTMLInputElement
    const ccE = document.getElementById('mc-att-cc-e') as HTMLInputElement
    fireEvent.change(crS, { target: { value: '2' } })
    fireEvent.change(crE, { target: { value: '4' } })
    fireEvent.change(ccS, { target: { value: '2' } })
    fireEvent.change(ccE, { target: { value: '3' } })
    expect(screen.getByText(/行 2-4 · 列 2-3/)).toBeTruthy()

    const csvNullPreview = makeStaged({
      localId: 'csv-empty',
      kindHint: 'csv',
      fileName: 'raw.csv',
      asset: makeAsset({ kind: 'csv', originalName: 'raw.csv' }),
      preview: null,
      selectedSlice: null,
    })
    rerender(
      <AttachmentPreviewModal
        open
        item={csvNullPreview}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/起始行（总 \?）/)).toBeTruthy()
    expect(document.getElementById('mc-att-cr-e')?.getAttribute('value')).toBe('30')
    expect(document.getElementById('mc-att-cc-e')?.getAttribute('value')).toBe('12')

    const docx = makeStaged({
      localId: 'docx',
      kindHint: 'docx',
      fileName: 'doc.docx',
      asset: makeAsset({ kind: 'docx', originalName: 'doc.docx' }),
      preview: makePreview({ rowCount: 12 }),
      selectedSlice: null,
    })
    rerender(
      <AttachmentPreviewModal
        open
        item={docx}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/起始段落（总 12）/)).toBeTruthy()
    expect(screen.getByText('结束段落')).toBeTruthy()
    const lStart = document.getElementById('mc-att-l-start') as HTMLInputElement
    const lEnd = document.getElementById('mc-att-l-end') as HTMLInputElement
    fireEvent.change(lStart, { target: { value: '2' } })
    fireEvent.change(lEnd, { target: { value: '5' } })
    expect(screen.getByText(/第 2-5 段/)).toBeTruthy()

    const text = makeStaged({
      localId: 'text',
      kindHint: 'text',
      fileName: 'log.txt',
      asset: makeAsset({ kind: 'text', originalName: 'log.txt' }),
      preview: makePreview({ rowCount: 100 }),
      selectedSlice: null,
    })
    rerender(
      <AttachmentPreviewModal
        open
        item={text}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={() => {}}
      />,
    )
    expect(screen.getByText(/起始行（总 100）/)).toBeTruthy()
    expect(screen.getByText('结束行')).toBeTruthy()
    expect(document.getElementById('mc-att-l-end')?.getAttribute('value')).toBe('80')
    fireEvent.change(document.getElementById('mc-att-l-start') as HTMLInputElement, { target: { value: '3' } })
    fireEvent.change(document.getElementById('mc-att-l-end') as HTMLInputElement, { target: { value: '3' } })
    expect(screen.getByText(/第 3 行/)).toBeTruthy()
    fireEvent.change(document.getElementById('mc-att-l-end') as HTMLInputElement, { target: { value: '2' } })
    expect(screen.getByText(/行号范围无效/)).toBeTruthy()
  })

  it('blocks saving when an initially selected slice is already invalid', () => {
    const onApplySelection = mock((_: string, __: unknown, ___: boolean) => {})
    const onClose = mock(() => {})
    render(
      <AttachmentPreviewModal
        open
        item={makeStaged({ localId: 'invalid-initial', selectedSlice: { pageStart: 5, pageEnd: 2 } })}
        targetModel={null}
        sendPreview={null}
        onClose={onClose}
        onApplySelection={onApplySelection}
      />,
    )
    fireEvent.click(screen.getByRole('button', { name: '确定' }))
    expect(onApplySelection).not.toHaveBeenCalled()
    expect(onClose).not.toHaveBeenCalled()
  })

  it('keeps the last item while closing, resets on a new localId, and handles an empty item', () => {
    const item = makeStaged({
      localId: 'first',
      preview: makePreview({ imageDataUrl: null, textPreview: null }),
      selectedSlice: { pageStart: 1, pageEnd: 2 },
    })
    const onApplySelection = mock(() => {})
    const { rerender, unmount } = render(
      <AttachmentPreviewModal
        open
        item={item}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={onApplySelection}
      />,
    )
    // Closing while keeping item mounted retains lastItem for the exit frame.
    rerender(
      <AttachmentPreviewModal
        open={false}
        item={null}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={onApplySelection}
      />,
    )
    // Reopening with a different localId reinitializes slice state.
    const second = makeStaged({
      localId: 'second',
      preview: makePreview({ imageDataUrl: null, textPreview: null }),
      selectedSlice: null,
    })
    rerender(
      <AttachmentPreviewModal
        open
        item={second}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={onApplySelection}
      />,
    )
    expect(screen.getByRole('dialog', { name: '附件预览：file.pdf' })).toBeTruthy()
    // Rerender with same localId keeps existing slice state (does not reinitialize).
    rerender(
      <AttachmentPreviewModal
        open
        item={{ ...second, selectedSlice: { pageStart: 3, pageEnd: 4 } }}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={onApplySelection}
      />,
    )
    expect((document.getElementById('mc-att-p-start') as HTMLInputElement).value).toBe('1')

    unmount()
    // Open with null item renders no dialog content.
    const empty = render(
      <AttachmentPreviewModal
        open
        item={null}
        targetModel={null}
        sendPreview={null}
        onClose={() => {}}
        onApplySelection={onApplySelection}
      />,
    )
    expect(empty.queryByRole('dialog')).toBeNull()
  })
})

describe('ConversationAssetPicker', () => {
  function makeItem(overrides: Partial<ConversationAssetItem> = {}): ConversationAssetItem {
    const asset = overrides.asset ?? makeAsset({ id: 'a1', kind: 'csv', originalName: 'data.csv', parseStatus: 'parsed' })
    return {
      asset,
      source: 'conversation',
      displayName: asset.originalName,
      lastSlice: null,
      revoked: false,
      updatedAt: 1,
      ...overrides,
    }
  }

  it('shows loading, error, empty and populated states with reuse/revoke actions', async () => {
    const user = userEvent.setup()
    const onReuse = mock((_: ConversationAssetItem) => {})
    const onRevoke = mock((_: ConversationAssetItem) => {})
    const { rerender } = render(
      <ConversationAssetPicker items={[]} loading onReuse={onReuse} onRevoke={onRevoke} />,
    )
    expect(screen.getByText('正在加载已授权文件…')).toBeTruthy()
    expect(screen.getByText('0 个可用')).toBeTruthy()

    rerender(
      <ConversationAssetPicker
        items={[makeItem()]}
        loading={false}
        error="加载授权文件失败"
        onReuse={onReuse}
        onRevoke={onRevoke}
      />,
    )
    expect(screen.getByText('加载授权文件失败')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '复用' })).toBeNull()

    rerender(<ConversationAssetPicker items={[]} onReuse={onReuse} onRevoke={onRevoke} />)
    expect(screen.getByText(/当前会话暂无已授权文件/)).toBeTruthy()

    const kinds: AssetKind[] = ['image', 'csv', 'pdf', 'xlsx', 'docx', 'text']
    const items: ConversationAssetItem[] = [
      makeItem({
        source: 'project',
        displayName: '项目资料 A',
        asset: makeAsset({ id: 'p1', kind: 'image', originalName: 'pic.png', parseStatus: 'parsed' }),
        lastSlice: { includeAsImage: true },
        updatedAt: 2,
      }),
      ...kinds.map((kind, idx) =>
        makeItem({
          source: 'conversation',
          displayName: `会话资料 ${kind}`,
          asset: makeAsset({ id: `c${idx}`, kind, originalName: `f.${kind}`, parseStatus: 'parsed' }),
          lastSlice: idx === 0 ? { lineStart: 1, lineEnd: 2 } : null,
          updatedAt: idx,
        }),
      ),
    ]
    rerender(
      <ConversationAssetPicker
        items={items}
        busyAssetId="c1"
        onReuse={onReuse}
        onRevoke={onRevoke}
        className="extra"
      />,
    )
    expect(screen.getByText('7 个可用')).toBeTruthy()
    expect(screen.getByText('项目资料 A')).toBeTruthy()
    expect(screen.getByText('项目资料')).toBeTruthy()
    expect(screen.getAllByText('当前会话').length).toBe(6)
    expect(screen.getAllByText(/图片 · 2\.0 KiB · 完整图像/)).toHaveLength(2)

    const reuseButtons = screen.getAllByRole('button', { name: '复用' })
    const revokeButtons = screen.getAllByRole('button', { name: '撤销授权' })
    await user.click(reuseButtons[0]!)
    expect(onReuse).toHaveBeenCalledWith(items[0])
    expect(reuseButtons[2]!.hasAttribute('disabled')).toBe(true)
    expect(reuseButtons[1]!.hasAttribute('disabled')).toBe(false)
    expect(revokeButtons[0]!.hasAttribute('disabled')).toBe(true)
    expect(revokeButtons[2]!.hasAttribute('disabled')).toBe(true)
    await user.click(revokeButtons[3]!)
    expect(onRevoke).toHaveBeenCalledWith(items[3])
  })
})

describe('ProjectAssetList', () => {
  function makeBinding(
    id: string,
    overrides: Partial<ProjectAssetBinding> = {},
    assetOverrides: Partial<AssetRecord> = {},
  ): ProjectAssetBinding {
    return {
      projectId: 'proj-1',
      asset: makeAsset({ id, originalName: `${id}.pdf`, kind: 'pdf', ...assetOverrides }),
      displayName: `资料 ${id}`,
      selectedSlice: null,
      selectedForContext: false,
      addedAt: 1,
      ...overrides,
    }
  }

  it('shows loading and empty states', () => {
    const first = render(
      <ProjectAssetList bindings={[]} loading onToggleContext={() => {}} onDetach={() => {}} />,
    )
    expect(screen.getByText('正在加载项目资料…')).toBeTruthy()
    first.unmount()
    const second = render(
      <ProjectAssetList bindings={[]} onToggleContext={() => {}} onDetach={() => {}} className="extra" />,
    )
    expect(screen.getByText('暂无项目资料。')).toBeTruthy()
  })

  it('renders bindings, statuses, switches, preview and detach actions', async () => {
    const user = userEvent.setup()
    const onToggleContext = mock((_: string, __: boolean) => {})
    const onPreview = mock((_: ProjectAssetBinding) => {})
    const onDetach = mock((_: ProjectAssetBinding) => {})
    expect(canSelectProjectAssetInContext({ confirmed: true })).toBe(true)
    expect(canSelectProjectAssetInContext({ confirmed: false })).toBe(false)

    const statuses = ['pending', 'failed', 'unsupported', 'partial', 'cancelled', 'unknown-status'] as const
    const bindings: ProjectAssetBinding[] = [
      makeBinding('ready', { selectedForContext: true, selectedSlice: { pageStart: 1, pageEnd: 2 } }),
      makeBinding('unconfirmed', { selectedForContext: false }, { confirmed: false, kind: 'image', originalName: 'pic.png' }),
      ...statuses.map((status, idx) =>
        makeBinding(`s${idx}`, { selectedForContext: false }, { parseStatus: status, kind: 'text', originalName: `f${idx}.txt` }),
      ),
    ]
    render(
      <ProjectAssetList
        bindings={bindings}
        onToggleContext={onToggleContext}
        onPreview={onPreview}
        onDetach={onDetach}
      />,
    )
    expect(screen.getByText('资料 ready')).toBeTruthy()
    expect(screen.getByText(/2\.0 KiB · 第 1-2 页/)).toBeTruthy()
    expect(screen.getByText('图片')).toBeTruthy()
    expect(screen.getByText('待确认')).toBeTruthy()
    expect(screen.getByText('解析中')).toBeTruthy()
    expect(screen.getByText('解析失败')).toBeTruthy()
    expect(screen.getByText('不支持')).toBeTruthy()
    expect(screen.getByText('部分解析')).toBeTruthy()
    expect(screen.getByText('已取消')).toBeTruthy()
    expect(screen.getByText('unknown-status')).toBeTruthy()
    expect(screen.getByText('PDF 文档')).toBeTruthy()

    const switches = screen.getAllByRole('switch')
    expect(switches[0]!.getAttribute('aria-checked')).toBe('true')
    expect(switches[1]!.hasAttribute('disabled')).toBe(true)
    await user.click(switches[0]!)
    expect(onToggleContext).toHaveBeenCalledWith('ready', false)
    await user.click(switches[1]!)
    expect(onToggleContext).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('button', { name: '预览 资料 ready' }))
    expect(onPreview).toHaveBeenCalledWith(bindings[0])
    await user.click(screen.getByRole('button', { name: '移出项目 资料 ready' }))
    expect(onDetach).toHaveBeenCalledWith(bindings[0])
  })

  it('hides the preview button when onPreview is omitted', () => {
    render(
      <ProjectAssetList
        bindings={[makeBinding('only', {}, { kind: 'other', originalName: 'raw.bin' })]}
        onToggleContext={() => {}}
        onDetach={() => {}}
      />,
    )
    expect(screen.queryByRole('button', { name: /预览/ })).toBeNull()
    expect(screen.getByText('附件')).toBeTruthy()
  })
})

// Keep act import used for React state microtasks in future extensions.
void act
void within
