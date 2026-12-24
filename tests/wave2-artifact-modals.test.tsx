import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { ExportDialog, type ExportSubmitPayload } from '@/features/artifact/export-dialog'
import { ProposalPreviewCard } from '@/features/artifact/proposal-preview-card'
import { VersionCompareModal } from '@/features/artifact/version-compare-modal'
import type {
  ArtifactDiff,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactExportPathSelection,
  ArtifactExportResult,
  ArtifactVersion,
} from '@/lib/contract'

const originalTauriInternals = Object.getOwnPropertyDescriptor(window, '__TAURI_INTERNALS__')

function installExportPreviewInvoke() {
  Object.defineProperty(window, '__TAURI_INTERNALS__', {
    value: {
      invoke: (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'artifact_export_preview') {
          const mode = String(args?.mode ?? 'raw')
          const pageBreaks = [...new Set(((args?.pageBreaks as number[] | null) ?? []).filter((n) => n > 0))].sort((a, b) => a - b)
          return Promise.resolve({
            artifactId: String(args?.artifactId ?? 'art-1'),
            versionId: String(args?.versionId ?? 'v-1'),
            mode,
            pageBreaks,
            pageCount: pageBreaks.length + 1,
            manifest: [],
            digest: `preview-${mode}-digest`,
            hasInlineScripts: false,
            missingImages: [],
            externalLinks: [],
          })
        }
        return Promise.resolve(undefined)
      },
      transformCallback: () => 0,
    },
    configurable: true,
    writable: true,
  })
}

function restoreTauriInternals() {
  if (originalTauriInternals) {
    Object.defineProperty(window, '__TAURI_INTERNALS__', originalTauriInternals)
  } else {
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
  }
}

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'html',
    title: '页面',
    versionId: 'v-1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'agent',
    messageId: null,
    language: null,
    content: '<!doctype html><html><body><h1>v1</h1></body></html>',
    sha256: '',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1000,
    ...overrides,
  }
}

function makeProposal(overrides: Partial<ArtifactEditProposal> = {}): ArtifactEditProposal {
  return {
    id: 'prop-1',
    conversationId: 'conv-1',
    artifactId: 'art-1',
    baseVersionId: 'v-1',
    target: { kind: 'wholeDocument' },
    originalHash: '',
    originalFragment: '旧内容',
    proposedFragment: '新内容',
    proposedTitle: null,
    changeSummary: '调整',
    requestId: null,
    callId: null,
    status: 'pending',
    resultVersionId: null,
    createdAt: 1,
    resolvedAt: null,
    ...overrides,
  }
}

function makeVersion(overrides: Partial<ArtifactVersion> = {}): ArtifactVersion {
  return {
    id: 'v-1',
    versionNumber: 1,
    parentId: null,
    source: 'agent',
    messageId: null,
    language: null,
    title: '页面',
    changeSummary: null,
    revertedFromVersionId: null,
    sha256: '',
    createdAt: 1000,
    ...overrides,
  }
}

function makeDiff(overrides: Partial<ArtifactDiff> = {}): ArtifactDiff {
  return {
    artifactId: 'art-1',
    artifactType: 'markdown',
    fromVersionId: 'v-1',
    fromVersionNumber: 1,
    toVersionId: 'v-2',
    toVersionNumber: 2,
    fromTitle: '旧标题',
    toTitle: '新标题',
    lines: [
      { kind: 'context', fromLine: 1, toLine: 1, text: '相同行' },
      { kind: 'removed', fromLine: 2, toLine: null, text: '删除行' },
      { kind: 'added', fromLine: null, toLine: 2, text: '新增行' },
      { kind: 'context', fromLine: 3, toLine: 3, text: '' },
    ],
    nodes: [],
    identical: false,
    fromContent: '相同行\n删除行',
    toContent: '相同行\n新增行',
    ...overrides,
  }
}

function compareProps(overrides: Record<string, unknown> = {}) {
  return {
    open: true,
    artifactTitle: '页面',
    versions: [
      makeVersion({ id: 'v-1', versionNumber: 1 }),
      makeVersion({ id: 'v-2', versionNumber: 2, source: 'user' }),
    ],
    fromVersionId: 'v-1',
    toVersionId: 'v-2',
    fromDoc: makeDoc({
      versionId: 'v-1',
      versionNumber: 1,
      title: '旧版',
      content: '<!doctype html><html><body><h1>before</h1></body></html>',
    }),
    toDoc: makeDoc({
      versionId: 'v-2',
      versionNumber: 2,
      title: '新版',
      content: '<!doctype html><html><body><h1>after</h1></body></html>',
    }),
    diff: makeDiff({
      artifactType: 'html',
      fromContent: '<!doctype html><html><body><h1>before</h1></body></html>',
      toContent: '<!doctype html><html><body><h1>after</h1></body></html>',
    }),
    loading: false,
    error: null,
    currentVersionId: 'v-2',
    reverting: false,
    onChangeFromVersion: mock((_: string) => {}),
    onChangeToVersion: mock((_: string) => {}),
    onRestoreVersion: mock(async (_: string) => {}),
    onClose: mock(() => {}),
    ...overrides,
  }
}

describe('VersionCompareModal', () => {
  it('renders line diff, title change, loading and error states, and closes via escape/button', async () => {
    const user = userEvent.setup()
    const props = compareProps({ diff: makeDiff(), fromDoc: null, toDoc: null })
    const view = render(<VersionCompareModal {...props} />)
    const dialog = await screen.findByRole('dialog', { name: '版本对比' })
    expect(dialog.textContent).toContain('版本对比 · 页面')
    expect(dialog.textContent).toContain('+1 / -1')
    expect(dialog.textContent).toContain('标题变化：')
    expect(dialog.textContent).toContain('旧标题')
    expect(dialog.textContent).toContain('新标题')
    expect(dialog.textContent).toContain('删除行')
    expect(dialog.textContent).toContain('新增行')
    expect(dialog.textContent).toContain('\u00a0')
    await user.click(within(dialog).getByRole('button', { name: '关闭版本对比' }))
    expect(props.onClose).toHaveBeenCalledTimes(1)
    await user.keyboard('{Escape}')
    expect(props.onClose).toHaveBeenCalledTimes(2)

    view.rerender(<VersionCompareModal {...props} loading />)
    expect(screen.getByText('正在计算差异…')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} loading={false} error="对比失败" />)
    expect(screen.getByRole('alert').textContent).toContain('对比失败')
    view.rerender(<VersionCompareModal {...props} error={null} diff={null} />)
    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.queryByText('相同行')).toBeNull()
    view.unmount()
    const closed = render(<VersionCompareModal {...props} open={false} />)
    expect(screen.queryByRole('dialog', { name: '版本对比' })).toBeNull()
    closed.unmount()
  })

  it('handles version selection, restore visibility/state and current version label', async () => {
    const user = userEvent.setup()
    const props = compareProps()
    const view = render(<VersionCompareModal {...props} />)
    expect(screen.getByRole('button', { name: /恢复 v1/ })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /恢复 v1/ }))
    expect(props.onRestoreVersion).toHaveBeenCalledWith('v-1')
    view.rerender(<VersionCompareModal {...props} reverting />)
    const restoring = screen.getByRole('button', { name: /恢复中…/ })
    expect((restoring as HTMLButtonElement).disabled).toBe(true)
    view.rerender(<VersionCompareModal {...props} fromVersionId="v-2" reverting={false} />)
    expect(screen.queryByRole('button', { name: /恢复/ })).toBeNull()
    view.rerender(<VersionCompareModal {...props} fromVersionId="v-1" currentVersionId="v-1" />)
    expect(screen.queryByRole('button', { name: /恢复/ })).toBeNull()

    // Change version selectors.
    await user.click(screen.getByRole('combobox', { name: '基准版本' }))
    const listbox = await screen.findByRole('listbox', { name: '基准版本' })
    expect(within(listbox).getByRole('option', { name: 'v1 (当前)' })).toBeTruthy()
    await user.click(within(listbox).getByRole('option', { name: 'v2' }))
    expect(props.onChangeFromVersion).toHaveBeenCalledWith('v-2')
    await user.click(screen.getByRole('combobox', { name: '目标版本' }))
    const listbox2 = await screen.findByRole('listbox', { name: '目标版本' })
    await user.click(within(listbox2).getByRole('option', { name: 'v1 (当前)' }))
    expect(props.onChangeToVersion).toHaveBeenCalledWith('v-1')
  })

  it('visual comparison supports side-by-side, toggle layout, source mode and mode options', async () => {
    const user = userEvent.setup()
    const props = compareProps()
    const view = render(<VersionCompareModal {...props} />)
    await waitFor(() => expect(screen.getByTitle('旧版')).toBeTruthy())
    expect(screen.getByTitle('新版')).toBeTruthy()
    expect(screen.getByRole('radiogroup', { name: '对比视图模式' })).toBeTruthy()
    // Visual types do not offer structure mode
    expect(within(screen.getByRole('radiogroup', { name: '对比视图模式' })).queryByRole('radio', { name: '结构变更' })).toBeNull()
    const sideBySide = screen.getByRole('button', { name: /并排/ })
    const toggle = screen.getByRole('button', { name: /切换/ })
    expect(sideBySide.getAttribute('aria-pressed')).toBe('true')
    await user.click(toggle)
    expect(toggle.getAttribute('aria-pressed')).toBe('true')
    expect(screen.getByText(/正在显示 v2 · 新版/)).toBeTruthy()
    const sideControl = screen.getByRole('radiogroup', { name: '切换显示版本' })
    await user.click(within(sideControl).getByRole('radio', { name: 'v1' }))
    expect(screen.getByText(/正在显示 v1 · 旧版/)).toBeTruthy()
    expect(screen.getByTitle('旧版')).toBeTruthy()
    expect(screen.queryByTitle('新版')).toBeNull()
    await user.click(sideBySide)
    expect(screen.getByTitle('新版')).toBeTruthy()

    await user.click(screen.getByRole('radio', { name: '源码对比' }))
    expect(screen.getByText('相同行')).toBeTruthy()
    // Switch back to visual mode
    await user.click(screen.getByRole('radio', { name: '预览对比' }))
    expect(screen.getByTitle('旧版')).toBeTruthy()

    // Visual mode with missing docs falls through to diff lines
    view.rerender(<VersionCompareModal {...props} fromDoc={null} />)
    expect(screen.getByText('相同行')).toBeTruthy()

    // Non-visual markdown has no visual mode option
    view.rerender(<VersionCompareModal {...props} diff={makeDiff()} />)
    const modes = screen.getByRole('radiogroup', { name: '对比视图模式' })
    expect(within(modes).queryByRole('radio', { name: '预览对比' })).toBeNull()
    expect(within(modes).getByRole('radio', { name: '源码对比' })).toBeTruthy()
  })

  it('composition structure mode filters unchanged nodes, toggles and renders before/after json', async () => {
    const user = userEvent.setup()
    const diff = makeDiff({
      artifactType: 'composition',
      fromTitle: '同名',
      toTitle: '同名',
      lines: [],
      identical: false,
      nodes: [
        { nodeId: 'n1', nodeType: 'Heading', kind: 'modified', beforeJson: '{"a":1}', afterJson: '{"a":2}' },
        { nodeId: 'n2', nodeType: 'Text', kind: 'added', beforeJson: null, afterJson: '{"b":1}' },
        { nodeId: 'n3', nodeType: 'Text', kind: 'removed', beforeJson: '{"c":1}', afterJson: null },
        { nodeId: 'n4', nodeType: 'Divider', kind: 'unchanged', beforeJson: null, afterJson: null },
      ],
    })
    const props = compareProps({
      diff,
      fromDoc: makeDoc({ content: JSON.stringify({}) }),
      toDoc: makeDoc({ content: JSON.stringify({}) }),
    })
    const view = render(<VersionCompareModal {...props} />)
    expect(screen.queryByText('标题变化：')).toBeNull()
    await user.click(screen.getByRole('radio', { name: '结构变更' }))
    expect(screen.getByText('显示 3 / 4 个节点')).toBeTruthy()
    expect(screen.getAllByText('修改').length).toBeGreaterThan(0)
    expect(screen.getAllByText('新增').length).toBeGreaterThan(0)
    expect(screen.getAllByText('删除').length).toBeGreaterThan(0)
    expect(screen.getByText('（无）')).toBeTruthy()
    expect(screen.getByText('（已移除）')).toBeTruthy()
    expect(screen.queryByText('未变')).toBeNull()
    await user.click(screen.getByRole('checkbox', { name: '显示未变更节点' }))
    expect(screen.getByText('显示 4 / 4 个节点')).toBeTruthy()
    expect(screen.getByText('未变')).toBeTruthy()
    expect(screen.getByText('Divider')).toBeTruthy()

    // empty nodes messaging
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, nodes: [], identical: false }} />)
    expect(screen.getByText('请切换到「预览对比」或「源码对比」查看差异。')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, nodes: [], identical: true }} />)
    expect(screen.getByText('两个版本的节点结构完全一致。')).toBeTruthy()
  })

  it('chart structure mode renders field diffs, identical fallback, unknown version labels and malformed json fallback', async () => {
    const user = userEvent.setup()
    const diff = makeDiff({
      artifactType: 'chart',
      fromContent: JSON.stringify({ kind: 'bar', title: '旧', old: true }),
      toContent: JSON.stringify({ kind: 'line', title: '新', added: 1 }),
      lines: [],
    })
    const props = compareProps({ diff, versions: [], fromVersionId: 'missing', toVersionId: 'missing' })
    const view = render(<VersionCompareModal {...props} />)
    await user.click(screen.getByRole('radio', { name: '结构变更' }))
    expect(screen.getAllByText('v?').length).toBe(2)
    expect(screen.getByText('kind')).toBeTruthy()
    expect(screen.getByText('"bar"')).toBeTruthy()
    expect(screen.getByText('"line"')).toBeTruthy()
    expect(screen.getByText('title')).toBeTruthy()

    view.rerender(
      <VersionCompareModal
        {...props}
        diff={{ ...diff, fromContent: JSON.stringify({ kind: 'bar' }), toContent: JSON.stringify({ kind: 'bar' }) }}
      />,
    )
    expect(screen.getByText('图表字段完全一致。')).toBeTruthy()

    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, fromContent: '[]', toContent: '{}' }} />)
    expect(screen.getByText('图表字段完全一致。')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, fromContent: '{bad', toContent: '{}' }} />)
    expect(screen.getByText('图表字段完全一致。')).toBeTruthy()

    // Visual preview for chart type is available and structure option present
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, identical: true }} />)
    expect(screen.getByRole('radio', { name: '预览对比' })).toBeTruthy()
    expect(screen.getByRole('radio', { name: '结构变更' })).toBeTruthy()
  })
})

describe('ExportDialog extra branches', () => {
  beforeEach(() => {
    installExportPreviewInvoke()
  })

  afterEach(() => {
    restoreTauriInternals()
  })

  const baseProps = {
    open: true,
    draftDirty: false,
    exporting: false,
    error: null,
    lastResult: null,
  }

  it('renders composition PDF with a portable JSON fallback and submits either format', async () => {
    const user = userEvent.setup()
    const onSubmit = mock(async (_payload: ExportSubmitPayload) => {})
    render(
      <ExportDialog
        {...baseProps}
        artifact={makeDoc({
          type: 'composition',
          title: '组合',
          content: JSON.stringify({ schemaVersion: 1, root: { id: 'page', type: 'Page', children: [] } }),
          versionNumber: 4,
        })}
        initialMode={null}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('PDF 文档 (.pdf)')
    expect(dialog.textContent).toContain('将组合页面排版为离线可打印')
    expect(within(dialog).queryByRole('radio', { name: /安全静态副本/ })).toBeNull()
    expect(within(dialog).queryByRole('radio', { name: /原始文件/ })).toBeNull()
    const pdfRadio = within(dialog).getByRole('radio', { name: /PDF 文档/ }) as HTMLInputElement
    expect(pdfRadio.checked).toBe(true)
    await within(dialog).findByText(/导出预检/)
    await user.type(within(dialog).getByLabelText('保存位置'), 'C:\\out\\report.pdf')
    await waitFor(() =>
      expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
    )
    await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1))
    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({
        mode: 'pdf',
        targetPath: 'C:\\out\\report.pdf',
        allowOverwrite: false,
        sourcesFormat: 'none',
        acknowledgeRawUntrusted: false,
        pageBreaks: [],
        allowTiledLongScreenshot: false,
        previewDigest: 'preview-pdf-digest',
      }),
    )
    expect(onSubmit.mock.calls[0][0].pdfHtml).toContain('组合')
  })

  it('exports composition JSON and keeps keyboard focus inside the dialog before returning to its opener', async () => {
    const user = userEvent.setup()
    const onSubmit = mock(async (_payload: ExportSubmitPayload) => {})
    const opener = document.createElement('button')
    document.body.append(opener)
    opener.focus()
    const props = { ...baseProps, artifact: makeDoc({ type: 'composition', content: JSON.stringify({ schemaVersion: 1, root: { id: 'page', type: 'Page', children: [] } }) }), onSaveDraftFirst: async () => true, onSubmit, onClose: () => {} }
    const view = render(<ExportDialog {...props} />)
    await user.click(screen.getByRole('radio', { name: /组合页面 JSON/ }))
    await user.type(screen.getByLabelText('保存位置'), '/tmp/composition.json')
    const submit = screen.getByRole('button', { name: '确认导出' })
    await waitFor(() => expect((submit as HTMLButtonElement).disabled).toBe(false))
    submit.focus()
    fireEvent.keyDown(submit, { key: 'Tab' })
    expect(document.activeElement).toBe(screen.getByRole('button', { name: '关闭导出窗口' }))
    fireEvent.keyDown(document.activeElement!, { key: 'Tab', shiftKey: true })
    expect(document.activeElement).toBe(submit)
    fireEvent.click(submit)
    await waitFor(() => expect(onSubmit).toHaveBeenCalled())
    expect(onSubmit.mock.calls[0]?.[0].mode).toBe('raw')
    expect(onSubmit.mock.calls[0]?.[0].targetPath).toBe('/tmp/composition.json')
    view.rerender(<ExportDialog {...props} open={false} />)
    expect(document.activeElement).toBe(opener)
    view.unmount()
    opener.remove()
  })

  it('shows chart descriptions, safeStatic/raw and PNG options for svg and chart and respects initialMode', async () => {
    const user = userEvent.setup()
    const onSubmit = mock(async (_payload: ExportSubmitPayload) => {})
    const chartView = render(
      <ExportDialog
        {...baseProps}
        artifact={makeDoc({ type: 'chart', title: '图表', content: '{"schemaVersion":1,"kind":"pie","data":[{"name":"A","value":1}]}' })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    const chartDialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(chartDialog.textContent).toContain('导出为 JSON 文件。')
    expect(within(chartDialog).queryByRole('radio', { name: /安全静态副本/ })).toBeNull()
    expect(within(chartDialog).getByRole('radio', { name: /PNG 图片/ })).toBeTruthy()
    chartView.unmount()

    const svgView = render(
      <ExportDialog
        {...baseProps}
        artifact={makeDoc({ type: 'svg', title: '矢量', language: 'ts', content: '<svg width="10" height="10"></svg>' })}
        initialMode="png"
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    const svgDialog = await screen.findByRole('dialog', { name: '导出作品' })
    const pngRadio = within(svgDialog).getByRole('radio', { name: /PNG 图片/ }) as HTMLInputElement
    expect(pngRadio.checked).toBe(true)
    const rawRadio = within(svgDialog).getByRole('radio', { name: /原始文件（未过滤）/ }) as HTMLInputElement
    await user.click(rawRadio)
    expect(svgDialog.textContent).toContain('保留原始代码，打开前请确认内容可信。')
    expect(within(svgDialog).getByRole('checkbox', { name: /我了解原始文件未经过滤/ })).toBeTruthy()
    await waitFor(() =>
      expect(svgDialog.querySelector('[data-export-digest="preview-raw-digest"]')).not.toBeNull(),
    )
    const ack = within(svgDialog).getByRole('checkbox', { name: /我了解原始文件未经过滤/ })
    await user.click(ack)
    await user.type(within(svgDialog).getByLabelText('保存位置'), 'C:\\out\\v.svg')
    await waitFor(() =>
      expect((within(svgDialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
    )
    await user.click(within(svgDialog).getByRole('button', { name: /确认导出/ }))
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1))
    expect(onSubmit.mock.calls[0][0]).toMatchObject({
      mode: 'raw',
      acknowledgeRawUntrusted: true,
      pageBreaks: [],
      allowTiledLongScreenshot: false,
      previewDigest: 'preview-raw-digest',
      pdfHtml: null,
    })
    svgView.unmount()

    // Composition ignores non-pdf initialMode and keeps default pdf
    render(
      <ExportDialog
        {...baseProps}
        artifact={makeDoc({
          type: 'composition',
          content: JSON.stringify({ schemaVersion: 1, root: { id: 'page', type: 'Page', children: [] } }),
        })}
        initialMode="raw"
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    const compDialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect((within(compDialog).getByRole('radio', { name: /PDF 文档/ }) as HTMLInputElement).checked).toBe(true)
  })

  it('handles folder picker null/success, unsaved save failure/secondary path, sizes and retained artifact', async () => {
    const user = userEvent.setup()
    const onSaveDraftFirst = mock(async () => false)
    const onPickSavePath = mock(
      async (_name: string, _ext: string): Promise<ArtifactExportPathSelection | null> => null,
    )
    const lastResult: ArtifactExportResult = {
      path: 'C:\\out\\big.md',
      bytesWritten: 2 * 1024 * 1024,
      sha256: 'a'.repeat(64),
      mode: 'raw',
      sidecarPath: null,
      warnings: [],
    }
    const view = render(
      <ExportDialog
        {...baseProps}
        artifact={makeDoc({ type: 'markdown', title: '文档', versionNumber: 2 })}
        draftDirty
        lastResult={lastResult}
        onSaveDraftFirst={onSaveDraftFirst}
        onPickSavePath={onPickSavePath}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('大小：2.00 MiB')
    await user.click(within(dialog).getByRole('button', { name: '先保存再导出' }))
    await waitFor(() => expect(onSaveDraftFirst).toHaveBeenCalledTimes(1))
    // returns false so unsaved alert remains
    expect(within(dialog).getByText('当前编辑区有尚未保存的更改')).toBeTruthy()
    await user.click(within(dialog).getByRole('button', { name: /导出已保存版本 v2/ }))
    expect(within(dialog).queryByText('当前编辑区有尚未保存的更改')).toBeNull()
    await user.click(within(dialog).getByRole('button', { name: '选择位置…' }))
    await waitFor(() => expect(onPickSavePath).toHaveBeenCalledWith('文档-v2.md', 'md'))
    expect((within(dialog).getByLabelText('保存位置') as HTMLInputElement).value).toBe('')

    onPickSavePath.mockImplementation(async () => ({ path: 'C:\\picked\\x.md', overwriteConfirmed: true }))
    await user.click(within(dialog).getByRole('button', { name: '选择位置…' }))
    await waitFor(() => {
      expect((within(dialog).getByLabelText('保存位置') as HTMLInputElement).value).toBe('C:\\picked\\x.md')
    })
    expect((within(dialog).getByRole('checkbox', { name: '允许覆盖同名已有文件' }) as HTMLInputElement).checked).toBe(true)

    // bytes formatting small values
    view.rerender(
      <ExportDialog
        {...baseProps}
        artifact={makeDoc({ type: 'markdown', title: '文档' })}
        lastResult={{ ...lastResult, bytesWritten: 512 }}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    expect(within(await screen.findByRole('dialog', { name: '导出作品' })).getByText('大小：512 B')).toBeTruthy()
    // retain last artifact when artifact becomes null
    view.rerender(
      <ExportDialog
        {...baseProps}
        artifact={null}
        lastResult={null}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    expect(await screen.findByRole('dialog', { name: '导出作品' })).toBeTruthy()
  })
})

describe('ProposalPreviewCard extra branches', () => {
  it('describes codeLines and markdownParagraph targets', () => {
    const cases: Array<[ArtifactEditProposal['target'], string]> = [
      [{ kind: 'codeLines', startLine: 3, endLine: 3 }, '第 3 行'],
      [{ kind: 'codeLines', startLine: 3, endLine: 5 }, '第 3–5 行'],
      [{ kind: 'markdownParagraph', startLine: 2, endLine: 2 }, '第 2 行段落'],
      [{ kind: 'markdownParagraph', startLine: 2, endLine: 4 }, '第 2–4 行段落'],
      [{ kind: 'compositionNode', nodeId: 'node-9' }, '节点 node-9'],
      [{ kind: 'markdownParagraph' }, '整个作品'],
    ]
    for (const [target, label] of cases) {
      const view = render(
        <ProposalPreviewCard
          proposal={makeProposal({ target, proposedTitle: null })}
          currentDoc={makeDoc({ type: 'markdown', content: 'a\nb' })}
          busy={false}
          onApprove={async () => {}}
          onReject={async () => {}}
        />,
      )
      const region = screen.getByRole('region', { name: '局部修改提案预览' })
      expect(region.textContent).toContain(`待确认修改 · ${label}`)
      view.unmount()
    }
  })

  it('switches between diff/before/after visual previews for visual types and forces diff when stale', async () => {
    const user = userEvent.setup()
    const proposal = makeProposal({
      proposedTitle: '新标题',
      proposedFragment: '<!doctype html><html><body><h1>after-html</h1></body></html>',
      originalFragment: '<h1>before-html</h1>',
    })
    const currentDoc = makeDoc({ content: '<!doctype html><html><body><h1>before-html</h1></body></html>' })
    const view = render(
      <ProposalPreviewCard
        proposal={proposal}
        currentDoc={currentDoc}
        busy={false}
        onApprove={async () => {}}
        onReject={async () => {}}
      />,
    )
    const region = screen.getByRole('region', { name: '局部修改提案预览' })
    expect(region.textContent).toContain('before-html')
    expect(region.textContent).toContain('after-html')
    const modeGroup = within(region).getByRole('radiogroup', { name: '提案预览模式' })
    await user.click(within(modeGroup).getByRole('radio', { name: '修改前' }))
    const iframeBefore = await within(region).findByTitle('页面')
    expect(iframeBefore.getAttribute('srcdoc')).toContain('before-html')
    await user.click(within(modeGroup).getByRole('radio', { name: '修改后' }))
    const iframeAfter = await within(region).findByTitle('新标题')
    expect(iframeAfter.getAttribute('srcdoc')).toContain('after-html')
    await user.click(within(modeGroup).getByRole('radio', { name: '差异' }))
    expect(region.textContent).toContain('修改前')
    expect(region.textContent).toContain('修改后')

    // Stale proposal disables segmented control and shows diff even if mode was visual
    view.rerender(
      <ProposalPreviewCard
        proposal={{ ...proposal, baseVersionId: 'stale-base' }}
        currentDoc={currentDoc}
        busy={false}
        onApprove={async () => {}}
        onReject={async () => {}}
      />,
    )
    expect(within(region).queryByRole('radiogroup', { name: '提案预览模式' })).toBeNull()
    expect(within(region).getByRole('alert').textContent).toContain('基准版本已过期')
    expect(region.textContent).toContain('before-html')
  })

  it('supports visual preview for composition/chart/svg and proposedTitle keeps current title when null', () => {
    for (const type of ['svg', 'chart', 'composition'] as const) {
      const content =
        type === 'svg'
          ? '<svg width="10" height="10"></svg>'
          : type === 'chart'
            ? '{"schemaVersion":1,"kind":"pie","data":[{"name":"A","value":1}]}'
            : JSON.stringify({ schemaVersion: 1, root: { id: 'p', type: 'Page', children: [] } })
      const doc = makeDoc({ type, content, title: '当前标题' })
      const view = render(
        <ProposalPreviewCard
          proposal={makeProposal({
            target: { kind: 'wholeDocument' },
            proposedFragment: content,
            proposedTitle: null,
          })}
          currentDoc={doc}
          busy={false}
          onApprove={async () => {}}
          onReject={async () => {}}
        />,
      )
      const region = screen.getByRole('region', { name: '局部修改提案预览' })
      expect(within(region).getByRole('radiogroup', { name: '提案预览模式' })).toBeTruthy()
      view.unmount()
    }
  })
})
