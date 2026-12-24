import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { fireEvent, render, screen, within, act } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { TaskProgressCard } from '@/features/chat/task-progress-card'
import { MarkdownView } from '@/features/chat/markdown'
import { PythonResultCard } from '@/features/chat/python-result-card'
import { MemoryProposalCard } from '@/features/chat/memory-proposal-card'
import { SvgPreview } from '@/features/artifact/svg-preview'
import { ExportDialog, type ExportSubmitPayload } from '@/features/artifact/export-dialog'
import { ProposalPreviewCard } from '@/features/artifact/proposal-preview-card'
import type {
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactExportPathSelection,
  ArtifactExportResult,
  ComputeResultDetail,
  ConversationTask,
  MemoryProposal,
  SourceBindingView,
  TaskProgressStep,
} from '@/lib/contract'

async function waitUntil(check: () => boolean, timeout = 3000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
}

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

beforeEach(() => {
  installExportPreviewInvoke()
})

afterEach(() => {
  if (originalTauriInternals) {
    Object.defineProperty(window, '__TAURI_INTERNALS__', originalTauriInternals)
  } else {
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
  }
})

function makeStep(overrides: Partial<TaskProgressStep> = {}): TaskProgressStep {
  return {
    id: 'step-1',
    seq: 1,
    title: '收集资料',
    status: 'completed',
    detail: null,
    toolCallId: null,
    sideEffectCommitted: false,
    updatedAt: 1000,
    ...overrides,
  }
}

function makeTask(overrides: Partial<ConversationTask> = {}): ConversationTask {
  return {
    id: 'task-1',
    conversationId: 'conv-1',
    title: '整理报告',
    status: 'running',
    requestId: null,
    assistantMessageId: null,
    completedCount: 1,
    totalCount: 2,
    steps: [],
    createdAt: 1000,
    updatedAt: 1000,
    ...overrides,
  }
}

describe('TaskProgressCard', () => {
  it('shows collapsed progress hint, expands steps, and invokes cancel with busy handling', async () => {
    const user = userEvent.setup()
    const onCancel = mock((_: string) => {})
    const task = makeTask({
      steps: [
        makeStep({ sideEffectCommitted: true, detail: '已找到 3 份来源' }),
        makeStep({ id: 'step-2', seq: 2, title: '撰写摘要', status: 'running', detail: '正在生成' }),
      ],
    })

    const { rerender } = render(<TaskProgressCard task={task} onCancel={onCancel} />)
    const region = screen.getByRole('region', { name: '任务进度：整理报告' })
    const toggle = within(region).getByRole('button', { name: /整理报告/ })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    expect(region.textContent).toContain('1 / 2')
    expect(region.textContent).toContain('执行中')
    expect(region.textContent).toContain('2. 撰写摘要')
    expect(region.textContent).toContain('正在生成')

    await user.click(toggle)
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    expect(within(region).getByText('1. 收集资料')).toBeTruthy()
    expect(within(region).getByText('已找到 3 份来源')).toBeTruthy()
    expect(within(region).getByText('已执行')).toBeTruthy()
    expect(within(region).getByText('2. 撰写摘要')).toBeTruthy()

    const cancelButton = within(region).getByRole('button', { name: '取消' })
    await user.click(cancelButton)
    expect(onCancel).toHaveBeenCalledTimes(1)
    expect(onCancel).toHaveBeenCalledWith('task-1')

    rerender(<TaskProgressCard task={task} onCancel={onCancel} busy />)
    const busyCancel = within(screen.getByRole('region', { name: '任务进度：整理报告' })).getByRole('button', { name: '取消' })
    expect(busyCancel.hasAttribute('disabled')).toBe(true)
    await user.click(busyCancel)
    expect(onCancel).toHaveBeenCalledTimes(1)
  })

  it('offers resume and dismiss for failed tasks and shows the failed step hint', async () => {
    const user = userEvent.setup()
    const onResume = mock((_: string) => {})
    const onDismiss = mock((_: string) => {})
    const onCancel = mock((_: string) => {})
    const task = makeTask({
      id: 'task-2',
      title: '生成图表',
      status: 'failed',
      completedCount: 1,
      totalCount: 2,
      steps: [
        makeStep({ status: 'completed' }),
        makeStep({ id: 'step-2', seq: 2, title: '请求接口', status: 'failed', detail: '网络错误' }),
      ],
    })

    render(
      <TaskProgressCard task={task} onCancel={onCancel} onResume={onResume} onDismiss={onDismiss} />,
    )
    const region = screen.getByRole('region', { name: '任务进度：生成图表' })
    expect(region.textContent).toContain('已失败')
    expect(region.textContent).toContain('2. 请求接口 · 网络错误')
    expect(within(region).queryByRole('button', { name: '取消' }) === null).toBe(true)

    await user.click(within(region).getByRole('button', { name: '继续任务' }))
    expect(onResume).toHaveBeenCalledWith('task-2')
    await user.click(within(region).getByRole('button', { name: '关闭' }))
    expect(onDismiss).toHaveBeenCalledWith('task-2')
  })
})

function makeSourceBinding(overrides: Partial<SourceBindingView> = {}): SourceBindingView {
  return {
    bindingId: 'binding-1',
    localLabel: 'A1',
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: 'source-1',
      kind: 'web',
      title: '研究来源',
      safeUrl: 'https://example.com/report',
      canonicalUrl: 'https://example.com/report',
      domain: 'example.com',
      retrievedAt: 1000,
      publishedAt: null,
      providerId: null,
      providerDisplayName: null,
      providerKind: null,
      batchId: null,
      runId: null,
      queryText: null,
      snippet: '摘录内容',
      snippetBasis: 'webPageBody',
      supportsFacts: true,
      assetId: null,
      assetSha256: null,
      assetName: null,
      locator: null,
      warnings: [],
      duplicateOfSourceId: null,
      republicationOfSourceId: null,
      createdAt: 1000,
    },
    ...overrides,
  }
}

describe('MarkdownView', () => {
  it('renders GFM semantics, skips raw HTML, and copies fenced code to the clipboard', async () => {
    const user = userEvent.setup()
    const writes: string[] = []
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        writeText: mock(async (text: string) => {
          writes.push(text)
        }),
      },
      configurable: true,
    })
    const markdown = [
      '## 标题',
      '',
      '段落含 **加粗** 与 [链接](https://example.com)。',
      '',
      '- 列表一',
      '- [x] 完成项',
      '',
      '| 列A | 列B |',
      '| --- | --- |',
      '| 1 | 2 |',
      '',
      '```ts',
      'const answer = 42',
      '```',
      '',
      '<script>alert("xss")</script>',
      '<img src="x" onerror="alert(1)">',
      '',
      '![示意图](https://example.com/a.png)',
    ].join('\n')

    try {
      render(<MarkdownView text={markdown} />)

      expect(screen.getByRole('heading', { level: 2, name: '标题' })).toBeTruthy()
      expect(screen.getByText('加粗')).toBeTruthy()
      const link = screen.getByRole('link', { name: '链接' })
      expect(link.getAttribute('href')).toBe('https://example.com')
      expect(link.getAttribute('target')).toBe('_blank')
      expect(link.getAttribute('rel')).toContain('noopener')
      expect(link.getAttribute('rel')).toContain('noreferrer')
      expect(screen.getByRole('table')).toBeTruthy()
      expect(screen.getByRole('columnheader', { name: '列A' })).toBeTruthy()
      expect(screen.getByRole('cell', { name: '2' })).toBeTruthy()

      const checkbox = screen.getByRole('checkbox') as HTMLInputElement
      expect(checkbox.checked).toBe(true)
      expect(checkbox.hasAttribute('disabled')).toBe(true)

      expect(document.querySelector('script') === null).toBe(true)
      expect(document.querySelector('img') === null).toBe(true)
      expect(screen.queryByText('<script>alert("xss")</script>') === null).toBe(true)
      expect(screen.getByText('[图片：示意图]')).toBeTruthy()
      expect(screen.getByText('ts')).toBeTruthy()
      expect(screen.getByText('const answer = 42')).toBeTruthy()

      const copyButton = screen.getByRole('button', { name: '复制代码' })
      await user.click(copyButton)
      await waitUntil(() => screen.queryByRole('button', { name: '已复制' }) !== null)
      expect(writes).toEqual(['const answer = 42'])
    } finally {
      if (originalClipboard) {
        Object.defineProperty(navigator, 'clipboard', originalClipboard)
      } else {
        Reflect.deleteProperty(navigator, 'clipboard')
      }
    }
  })

  it('renders bound and unverified inline citations and reports selection labels', async () => {
    const user = userEvent.setup()
    const onOpenSource = mock((_: string) => {})
    const binding = makeSourceBinding()
    render(
      <MarkdownView
        text="结论来自[A1]，另一处待核实[B2]。"
        sources={[binding]}
        onOpenSource={onOpenSource}
      />,
    )

    const boundButton = screen.getByRole('button', { name: /A1 · 研究来源 \(example\.com\)/ })
    expect(boundButton.textContent).toContain('A1')
    await user.click(boundButton)
    expect(onOpenSource).toHaveBeenCalledWith('A1')

    const unverifiedButton = screen.getByRole('button', { name: /B2 · 来源待核实（未找到对应来源）/ })
    expect(unverifiedButton.textContent).toContain('来源待核实')
    await user.click(unverifiedButton)
    expect(onOpenSource).toHaveBeenCalledWith('B2')
  })
})

function makeComputeResult(overrides: Partial<ComputeResultDetail> = {}): ComputeResultDetail {
  return {
    code: 'print(sum([1, 2, 3]))',
    inputLabel: '销售数据.csv',
    inputSha256: 'abcdef1234567890abcdef1234567890abcdef1234567890abcdef1234567890',
    status: 'ok',
    stdout: '6\n',
    stderr: '',
    structuredResult: { total: 6 },
    durationMs: 128,
    runtimeVersion: 'Pyodide 0.27',
    truncated: false,
    verified: true,
    ...overrides,
  }
}

describe('PythonResultCard', () => {
  it('keeps verified results collapsed until expanded and reveals outputs and code', async () => {
    const user = userEvent.setup()
    render(<PythonResultCard result={makeComputeResult()} />)

    const header = screen.getByRole('button', { name: /Python 隔离计算/ })
    expect(header.getAttribute('aria-expanded')).toBe('false')
    expect(screen.getByText('已通过代码验证')).toBeTruthy()
    expect(screen.getByText('128 ms')).toBeTruthy()
    expect(screen.getByText('销售数据.csv')).toBeTruthy()
    expect(screen.queryByText('标准输出') === null).toBe(true)

    await user.click(header)
    expect(header.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText('Pyodide 0.27')).toBeTruthy()
    expect(screen.getByText('输入 #abcdef12')).toBeTruthy()
    expect(screen.getByText('结构化结果 (JSON)')).toBeTruthy()
    expect(screen.getByText(/"total": 6/)).toBeTruthy()
    expect(screen.getByText('标准输出')).toBeTruthy()
    expect(screen.getByText('print(sum([1, 2, 3]))')).toBeTruthy()
  })

  it('auto-expands unverified failures with error output and truncation badge', async () => {
    const user = userEvent.setup()
    const result = makeComputeResult({
      status: 'timeout',
      verified: false,
      structuredResult: null,
      inputLabel: null,
      inputSha256: null,
      stdout: '',
      stderr: 'Timed out after 5s',
      truncated: true,
      runtimeVersion: 'Pyodide 0.27',
    })
    render(<PythonResultCard result={result} />)

    const header = screen.getByRole('button', { name: /Python 隔离计算/ })
    expect(header.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText('超时已终止')).toBeTruthy()
    expect(screen.getByText('输出已截断')).toBeTruthy()
    expect(screen.getByText('错误输出')).toBeTruthy()
    expect(screen.getByText('Timed out after 5s')).toBeTruthy()
    expect(screen.queryByText('结构化结果 (JSON)') === null).toBe(true)

    await user.click(header)
    expect(header.getAttribute('aria-expanded')).toBe('false')
    expect(screen.queryByText('错误输出') === null).toBe(true)
  })
})

function makeMemoryProposal(overrides: Partial<MemoryProposal> = {}): MemoryProposal {
  return {
    id: 'mp-1',
    conversationId: 'conv-1',
    messageId: null,
    category: 'creative_style',
    proposedContent: '偏好水彩风格',
    existingMemoryId: 'mem-1',
    existingContent: '偏好油画风格',
    status: 'pending',
    createdAt: 1000,
    resolvedAt: null,
    ...overrides,
  }
}

describe('MemoryProposalCard', () => {
  it('edits content and category, confirms with trimmed values, and rejects', async () => {
    const user = userEvent.setup()
    const onConfirm = mock((_: string, __: string, ___: string) => {})
    const onReject = mock((_: string) => {})
    render(
      <MemoryProposalCard proposal={makeMemoryProposal()} onConfirm={onConfirm} onReject={onReject} />,
    )

    const region = screen.getByRole('region', { name: '记忆保存提议' })
    expect(region.textContent).toContain('更新已有记忆？')
    expect(region.textContent).toContain('当前已有：偏好油画风格')

    const input = screen.getByLabelText('提议记忆内容')
    expect((input as HTMLInputElement).value).toBe('偏好水彩风格')
    await user.clear(input)
    await user.type(input, '  偏好版画风格  ')
    expect(screen.getByRole('combobox', { name: '提议记忆分类' }).textContent).toContain('创作与审美')
    await user.click(screen.getByRole('combobox', { name: '提议记忆分类' }))
    const listbox = await screen.findByRole('listbox', { name: '提议记忆分类' })
    await user.click(within(listbox).getByRole('option', { name: '禁忌与约束' }))

    await user.click(screen.getByRole('button', { name: /确认保存/ }))
    expect(onConfirm).toHaveBeenCalledTimes(1)
    expect(onConfirm).toHaveBeenCalledWith('mp-1', '偏好版画风格', 'constraints')

    await user.click(screen.getByRole('button', { name: /拒绝/ }))
    expect(onReject).toHaveBeenCalledWith('mp-1')
  })

  it('disables actions when busy or empty, renders errors, and hides resolved proposals', async () => {
    const user = userEvent.setup()
    const onConfirm = mock((_: string, __: string, ___: string) => {})
    const onReject = mock((_: string) => {})
    const proposal = makeMemoryProposal({
      existingMemoryId: null,
      existingContent: null,
      proposedContent: '',
    })

    const { rerender } = render(
      <MemoryProposalCard proposal={proposal} busy error="保存失败" onConfirm={onConfirm} onReject={onReject} />,
    )
    expect(screen.getByText('保存这条记忆？')).toBeTruthy()
    expect(screen.queryByText(/当前已有/) === null).toBe(true)
    expect(screen.getByRole('alert').textContent).toBe('保存失败')
    expect(screen.getByText('保存中…')).toBeTruthy()
    const input = screen.getByLabelText('提议记忆内容')
    expect(input.hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('combobox', { name: '提议记忆分类' }).hasAttribute('disabled')).toBe(true)
    const confirmButton = screen.getByRole('button', { name: /保存中…/ })
    expect(confirmButton.hasAttribute('disabled')).toBe(true)
    await user.click(confirmButton)
    expect(onConfirm).not.toHaveBeenCalled()

    rerender(
      <MemoryProposalCard proposal={proposal} onConfirm={onConfirm} onReject={onReject} />,
    )
    expect(screen.getByRole('button', { name: /确认保存/ }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: /拒绝/ }).hasAttribute('disabled')).toBe(false)

    rerender(
      <MemoryProposalCard
        proposal={{ ...proposal, status: 'confirmed' }}
        onConfirm={onConfirm}
        onReject={onReject}
      />,
    )
    expect(screen.queryByRole('region', { name: '记忆保存提议' }) === null).toBe(true)
  })
})

describe('SvgPreview', () => {
  const validSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100">' +
    '<rect width="200" height="100" fill="#eee"/><script>alert(1)</script></svg>'

  it('renders a sandboxed static iframe and drives backdrop and zoom toolbar controls', async () => {
    const user = userEvent.setup()
    const onLoad = mock(() => {})
    render(<SvgPreview title="测试图表" content={validSvg} height={300} onLoad={onLoad} />)

    const frame = screen.getByTitle('测试图表') as HTMLIFrameElement
    expect(frame.getAttribute('sandbox')).toBe('')
    expect(frame.referrerPolicy).toBe('no-referrer')
    const srcDoc = frame.getAttribute('srcdoc') ?? ''
    expect(srcDoc).toContain('Content-Security-Policy')
    expect(srcDoc).toContain('data:image/svg+xml;base64,')
    expect(srcDoc).not.toContain('<script')
    fireEvent.load(frame)
    expect(onLoad).toHaveBeenCalledTimes(1)

    const toolbar = screen.getByRole('toolbar', { name: '画布视图控制' })
    const plain = within(toolbar).getByRole('button', { name: '纯白画布' })
    expect(plain.getAttribute('aria-pressed')).toBe('true')
    await user.click(within(toolbar).getByRole('button', { name: '点阵网格' }))
    expect(within(toolbar).getByRole('button', { name: '点阵网格' }).getAttribute('aria-pressed')).toBe('true')
    expect(plain.getAttribute('aria-pressed')).toBe('false')

    expect(within(toolbar).getByRole('button', { name: '适应画布' }).getAttribute('aria-pressed')).toBe('true')
    await user.click(within(toolbar).getByRole('button', { name: '放大画布' }))
    expect(within(toolbar).getByRole('button', { name: '重置为 100%' }).textContent).toBe('125%')
    expect(within(toolbar).getByRole('button', { name: '适应画布' }).getAttribute('aria-pressed')).toBe('false')
    await user.click(within(toolbar).getByRole('button', { name: '适应画布' }))
    expect(within(toolbar).getByRole('button', { name: '当前适应，点击重置为 100%' })).toBeTruthy()
  })

  it('warns on missing dimensions and offers source/retry actions', async () => {
    const user = userEvent.setup()
    const onViewSource = mock(() => {})
    const onRetry = mock(() => {})
    render(
      <SvgPreview
        title="缺尺寸"
        content={'<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>'}
        onViewSource={onViewSource}
        onRetry={onRetry}
      />,
    )

    const alert = screen.getByRole('alert')
    expect(alert.textContent).toContain('无法确定 SVG 画布尺寸，请查看源码')
    await user.click(screen.getByRole('button', { name: /查看源码/ }))
    expect(onViewSource).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    expect(onRetry).toHaveBeenCalledTimes(1)
  })

  it('falls back to source with an alert when sanitization cannot produce an SVG preview', async () => {
    const user = userEvent.setup()
    const onSanitizeError = mock((_: string) => {})
    const onRetry = mock(() => {})
    render(
      <SvgPreview
        title="非 SVG"
        content="<div>not an svg</div>"
        onSanitizeError={onSanitizeError}
        onRetry={onRetry}
      />,
    )

    const alert = screen.getByRole('alert')
    expect(alert.textContent).toContain('无法预览此 SVG，已切换为源码显示。')
    expect(screen.getByText('<div>not an svg</div>')).toBeTruthy()
    expect(onSanitizeError).toHaveBeenCalledWith('无法预览此 SVG，已切换为源码显示。')
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    expect(onRetry).toHaveBeenCalledTimes(1)
  })
})

function makeArtifact(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'markdown',
    title: '周报',
    versionId: 'v-1',
    versionNumber: 2,
    parentVersionId: null,
    source: 'agent',
    messageId: null,
    language: null,
    content: '# 周报',
    sha256: '',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1000,
    ...overrides,
  }
}

describe('ExportDialog', () => {
  const baseProps = {
    draftDirty: false,
    exporting: false,
    error: null,
    lastResult: null,
  } as const

  it('exports markdown with the entered path and closes via button or Escape', async () => {
    const user = userEvent.setup()
    const onSubmit = mock(async (_payload: ExportSubmitPayload) => {})
    const onClose = mock(() => {})
    render(
      <ExportDialog
        open
        artifact={makeArtifact()}
        {...baseProps}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={onClose}
      />,
    )

    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('导出作品 · 周报（v2）')
    expect(within(dialog).getByText('Markdown')).toBeTruthy()
    const rawRadio = within(dialog).getByRole('radio', { name: /原始文件/ }) as HTMLInputElement
    expect(rawRadio.checked).toBe(true)
    expect(within(dialog).queryByRole('radio', { name: /安全静态副本/ }) === null).toBe(true)

    const exportButton = within(dialog).getByRole('button', { name: /确认导出/ })
    expect(exportButton.hasAttribute('disabled')).toBe(true)
    const pathInput = within(dialog).getByLabelText('保存位置')
    await user.type(pathInput, '/tmp/report.md')
    await waitUntil(() => !exportButton.hasAttribute('disabled'))
    expect(within(dialog).getByText(/导出预检/)).toBeTruthy()
    await user.click(exportButton)
    await waitUntil(() => onSubmit.mock.calls.length === 1)
    expect(onSubmit).toHaveBeenCalledWith({
      mode: 'raw',
      targetPath: '/tmp/report.md',
      allowOverwrite: false,
      sourcesFormat: 'none',
      acknowledgeRawUntrusted: false,
      pageBreaks: [],
      allowTiledLongScreenshot: false,
      previewDigest: 'preview-raw-digest',
      pdfHtml: null,
    })

    await user.click(within(dialog).getByRole('button', { name: '关闭导出窗口' }))
    expect(onClose).toHaveBeenCalledTimes(1)
    await user.keyboard('{Escape}')
    expect(onClose).toHaveBeenCalledTimes(2)
  })

  it('requires raw-content acknowledgement for HTML, supports browse/overwrite/sources, and submits the full payload', async () => {
    const user = userEvent.setup()
    const onSubmit = mock(async (_payload: ExportSubmitPayload) => {})
    const onPickSavePath = mock(
      async (_defaultName: string, _extension: string): Promise<ArtifactExportPathSelection | null> => ({
        path: 'C:\\导出\\页面.html',
        overwriteConfirmed: true,
      }),
    )
    render(
      <ExportDialog
        open
        artifact={makeArtifact({ type: 'html', title: '页面', content: '<h1>Hi</h1>' })}
        {...baseProps}
        onSaveDraftFirst={mock(async () => true)}
        onPickSavePath={onPickSavePath}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )

    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    const safeRadio = within(dialog).getByRole('radio', { name: /安全静态副本（推荐）/ }) as HTMLInputElement
    const rawRadio = within(dialog).getByRole('radio', { name: /原始文件（未过滤）/ }) as HTMLInputElement
    expect(safeRadio.checked).toBe(true)
    expect(rawRadio.checked).toBe(false)
    expect(within(dialog).queryByRole('checkbox', { name: /我了解原始文件未经过滤/ }) === null).toBe(true)

    await user.click(rawRadio)
    expect(rawRadio.checked).toBe(true)
    await waitUntil(() => dialog.querySelector('[data-export-digest="preview-raw-digest"]') !== null)
    const ack = within(dialog).getByRole('checkbox', { name: /我了解原始文件未经过滤/ })
    expect(ack.hasAttribute('checked')).toBe(false)

    await user.click(within(dialog).getByRole('button', { name: '选择位置…' }))
    await waitUntil(() => onPickSavePath.mock.calls.length === 1)
    expect(onPickSavePath).toHaveBeenCalledWith('页面-v2.html', 'html')
    const targetInput = within(dialog).getByLabelText('保存位置') as HTMLInputElement
    expect(targetInput.value).toBe('C:\\导出\\页面.html')
    const overwrite = within(dialog).getByRole('checkbox', { name: '允许覆盖同名已有文件' }) as HTMLInputElement
    expect(overwrite.checked).toBe(true)

    const exportButton = within(dialog).getByRole('button', { name: /确认导出/ })
    expect(exportButton.hasAttribute('disabled')).toBe(true)
    await user.click(ack)
    await waitUntil(() => !exportButton.hasAttribute('disabled'))

    await user.click(within(dialog).getByRole('combobox', { name: '附带来源说明格式' }))
    const listbox = await screen.findByRole('listbox', { name: '附带来源说明格式' })
    await user.click(within(listbox).getByRole('option', { name: 'Markdown (.sources.md)' }))
    await user.click(exportButton)
    await waitUntil(() => onSubmit.mock.calls.length === 1)
    expect(onSubmit).toHaveBeenCalledWith({
      mode: 'raw',
      targetPath: 'C:\\导出\\页面.html',
      allowOverwrite: true,
      sourcesFormat: 'markdown',
      acknowledgeRawUntrusted: true,
      pageBreaks: [],
      allowTiledLongScreenshot: false,
      previewDigest: 'preview-raw-digest',
      pdfHtml: null,
    })
  })

  it('shows unsaved-edit choices, error and last result states', async () => {
    const user = userEvent.setup()
    const onSaveDraftFirst = mock(async () => true)
    const lastResult: ArtifactExportResult = {
      path: 'C:\\导出\\周报-v2.md',
      bytesWritten: 2048,
      sha256: 'c'.repeat(64),
      mode: 'raw',
      sidecarPath: 'C:\\导出\\周报-v2.sources.md',
      warnings: ['测试警告'],
    }
    render(
      <ExportDialog
        open
        artifact={makeArtifact()}
        draftDirty
        exporting={false}
        error="导出失败"
        lastResult={lastResult}
        onSaveDraftFirst={onSaveDraftFirst}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )

    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    const unsavedAlert = within(dialog).getByText('当前编辑区有尚未保存的更改').closest('[role="alert"]')
    expect(unsavedAlert !== null).toBe(true)
    expect(dialog.textContent).toContain('导出已保存版本 v2')
    await user.click(within(dialog).getByRole('button', { name: '先保存再导出' }))
    await waitUntil(() => onSaveDraftFirst.mock.calls.length === 1)
    await waitUntil(() => within(dialog).queryByText('当前编辑区有尚未保存的更改') === null)

    expect(within(dialog).getByText('导出失败')).toBeTruthy()
    const resultStatus = within(dialog).getByRole('status')
    expect(resultStatus.textContent).toContain('导出完成')
    expect(resultStatus.textContent).toContain('C:\\导出\\周报-v2.md')
    expect(resultStatus.textContent).toContain('附带来源文件：C:\\导出\\周报-v2.sources.md')
    expect(resultStatus.textContent).toContain('大小：2.0 KiB')
    expect(resultStatus.textContent).toContain('测试警告')
  })
})

function makeProposal(overrides: Partial<ArtifactEditProposal> = {}): ArtifactEditProposal {
  return {
    id: 'prop-1',
    conversationId: 'conv-1',
    artifactId: 'art-1',
    baseVersionId: 'v-1',
    target: { kind: 'wholeDocument' },
    originalHash: '',
    originalFragment: '旧正文',
    proposedFragment: '新正文',
    proposedTitle: '新标题',
    changeSummary: '重写摘要',
    requestId: null,
    callId: null,
    status: 'pending',
    resultVersionId: null,
    createdAt: 1000,
    resolvedAt: null,
    ...overrides,
  }
}

describe('ProposalPreviewCard', () => {
  it('shows diff fallback for markdown proposals and invokes approve/reject', async () => {
    const user = userEvent.setup()
    const onApprove = mock(async (_id: string) => {})
    const onReject = mock(async (_id: string) => {})
    render(
      <ProposalPreviewCard
        proposal={makeProposal()}
        currentDoc={makeArtifact({ content: '旧正文' })}
        busy={false}
        onApprove={onApprove}
        onReject={onReject}
      />,
    )

    const region = screen.getByRole('region', { name: '局部修改提案预览' })
    expect(region.textContent).toContain('待确认修改 · 整个作品')
    expect(region.textContent).toContain('重写摘要')
    expect(within(region).queryByRole('radiogroup', { name: '提案预览模式' }) === null).toBe(true)
    expect(region.textContent).toContain('修改前')
    expect(region.textContent).toContain('旧正文')
    expect(region.textContent).toContain('修改后')
    expect(region.textContent).toContain('新正文')

    await user.click(within(region).getByRole('button', { name: /接受并生成新版/ }))
    expect(onApprove).toHaveBeenCalledWith('prop-1')
    await user.click(within(region).getByRole('button', { name: /拒绝/ }))
    expect(onReject).toHaveBeenCalledWith('prop-1')
  })

  it('disables approval for stale proposals and while busy', async () => {
    const user = userEvent.setup()
    const onApprove = mock(async (_id: string) => {})
    const onReject = mock(async (_id: string) => {})
    const staleProposal = makeProposal({ baseVersionId: 'v-old' })
    const { rerender } = render(
      <ProposalPreviewCard
        proposal={staleProposal}
        currentDoc={makeArtifact()}
        busy={false}
        onApprove={onApprove}
        onReject={onReject}
      />,
    )

    const alert = screen.getByRole('alert')
    expect(alert.textContent).toContain('基准版本已过期')
    const approve = screen.getByRole('button', { name: /接受并生成新版/ })
    expect(approve.hasAttribute('disabled')).toBe(true)
    await user.click(approve)
    expect(onApprove).not.toHaveBeenCalled()

    rerender(
      <ProposalPreviewCard
        proposal={makeProposal()}
        currentDoc={makeArtifact()}
        busy
        onApprove={onApprove}
        onReject={onReject}
      />,
    )
    const busyApprove = screen.getByRole('button', { name: /写入中…/ })
    expect(busyApprove.hasAttribute('disabled')).toBe(true)
    const busyReject = screen.getByRole('button', { name: /拒绝/ })
    expect(busyReject.hasAttribute('disabled')).toBe(true)
    await user.click(busyReject)
    expect(onReject).not.toHaveBeenCalled()
  })
})
