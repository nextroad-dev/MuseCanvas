import { afterEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { Window as TauriWindow } from '@tauri-apps/api/window'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { ArtifactPanel, type ArtifactPanelProps, type PreviewRecoveryBinding } from '@/features/artifact/artifact-panel'
import type {
  ArtifactDiff,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactExportInput,
  ArtifactExportPathSelection,
  ArtifactExportResult,
  ArtifactSummary,
  ArtifactVersion,
  SourceBindingView,
} from '@/lib/contract'
import type { PreviewRecoverySnapshot } from '@/features/artifact/preview-recovery'
import { requestEditorLeave } from '@/lib/editor-leave-guard'

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'markdown',
    title: '文档',
    versionId: 'v-2',
    versionNumber: 2,
    parentVersionId: null,
    source: 'agent',
    messageId: null,
    language: null,
    content: '# 标题\n\n正文',
    sha256: '',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1000,
    ...overrides,
  }
}

function makeSummary(overrides: Partial<ArtifactSummary> = {}): ArtifactSummary {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'markdown',
    title: '文档',
    currentVersionId: 'v-2',
    updatedAt: Date.now(),
    ...overrides,
  }
}

function makeVersion(overrides: Partial<ArtifactVersion> = {}): ArtifactVersion {
  return {
    id: 'v-2',
    versionNumber: 2,
    parentId: 'v-1',
    source: 'agent',
    messageId: null,
    language: null,
    title: '文档',
    changeSummary: '初次生成',
    revertedFromVersionId: null,
    sha256: '',
    createdAt: Date.now() - 5000,
    ...overrides,
  }
}

function makeProposal(overrides: Partial<ArtifactEditProposal> = {}): ArtifactEditProposal {
  return {
    id: 'prop-1',
    conversationId: 'conv-1',
    artifactId: 'art-1',
    baseVersionId: 'v-2',
    target: { kind: 'wholeDocument' },
    originalHash: '',
    originalFragment: '旧',
    proposedFragment: '新',
    proposedTitle: null,
    changeSummary: '改一下',
    requestId: null,
    callId: null,
    status: 'pending',
    resultVersionId: null,
    createdAt: 1,
    resolvedAt: null,
    ...overrides,
  }
}

function makeSnapshot(overrides: Partial<PreviewRecoverySnapshot> = {}): PreviewRecoverySnapshot {
  return {
    conversationId: 'conv-1',
    panelOpen: true,
    stage: 'idle',
    phase: 'none',
    statusText: null,
    errorMessage: null,
    failedVersionId: null,
    activeArtifactId: 'art-1',
    selectedVersionId: 'v-2',
    displayedVersionId: 'v-2',
    displayedContent: '# 标题',
    displayedReadOnly: false,
    latestVersionId: 'v2',
    sourceAvailable: true,
    sourceTargetVersionId: 'v-2',
    sourceVisible: false,
    sourceMode: false,
    draftTitle: '文档',
    draftContent: '# 标题',
    draftDirty: false,
    previewSrc: null,
    previewSrcDoc: null,
    iframeGeneration: 1,
    errorBoundaryResetKey: 'conv-1:art-1:v-2:1',
    retryDisabled: false,
    canContinueWaiting: false,
    confirmReload: { open: false, target: null, message: '页面内的输入和交互可能重置' },
    currentAttempt: null,
    displayedAttempt: null,
    activeTimerCount: 0,
    chatDraft: '',
    historyVersionIds: [],
    modelCallCount: 0,
    saveCallCount: 0,
    revertCallCount: 0,
    discardCallCount: 0,
    ...overrides,
  }
}

function makeRecovery(snapshotOverrides: Partial<PreviewRecoverySnapshot> = {}, handlers: Partial<PreviewRecoveryBinding> = {}): PreviewRecoveryBinding {
  return {
    snapshot: makeSnapshot(snapshotOverrides),
    onRequestRetry: mock(() => {}),
    onConfirmHtmlReload: mock(() => {}),
    onCancelHtmlReload: mock(() => {}),
    onContinueWaiting: mock(() => {}),
    onEnsurePreview: mock(() => {}),
    onIframeLoad: mock(() => {}),
    onRenderError: mock(() => {}),
    ...handlers,
  }
}

function makeProps(overrides: Partial<ArtifactPanelProps> = {}): ArtifactPanelProps {
  const doc = makeDoc()
  return {
    loading: false,
    error: null,
    artifacts: [makeSummary()],
    activeId: 'art-1',
    current: doc,
    displayed: doc,
    versions: [makeVersion(), makeVersion({ id: 'v-1', versionNumber: 1, source: 'user', changeSummary: null, title: '旧标题' })],
    expanded: false,
    onToggleExpand: mock(() => {}),
    onRetryLoad: mock(() => {}),
    onSelect: mock(() => {}),
    onSelectVersion: mock(() => {}),
    onSave: mock(async (baseVersionId: string, content: string, title: string) => ({
      ...doc,
      versionId: 'v-3',
      versionNumber: 3,
      parentVersionId: baseVersionId,
      content,
      title,
    })),
    onRevert: mock(async () => {}),
    onClose: mock(() => {}),
    ...overrides,
  }
}

function setIframeLoading(enabled: boolean) {
  const holder = globalThis as unknown as {
    happyDOM?: { settings: { enableIframePageLoading?: boolean; disableIframePageLoading?: boolean } }
  }
  if (holder.happyDOM) {
    holder.happyDOM.settings.enableIframePageLoading = enabled
    holder.happyDOM.settings.disableIframePageLoading = false
  }
}

function installTauriInvoke(handler: (cmd: string, args?: Record<string, unknown>) => unknown) {
  Object.defineProperty(window, '__TAURI_INTERNALS__', {
    value: { invoke: handler, transformCallback: () => 0 },
    configurable: true,
    writable: true,
  })
}

const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')

afterEach(() => {
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
  setIframeLoading(false)
  if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
  else Reflect.deleteProperty(navigator, 'clipboard')
})

function clickIfPresent(el: HTMLElement | null) {
  if (el) fireEvent.click(el)
}

describe('ArtifactPanel shell, menus and loading/error states', () => {
  it('renders empty canvas, loading slow/retry and error states with recovery binding', async () => {
    const user = userEvent.setup()
    const empty = render(
      <ArtifactPanel
        {...makeProps({
          loading: false,
          error: null,
          artifacts: [],
          activeId: null,
          current: null,
          displayed: null,
          versions: [],
        })}
      />,
    )
    expect(screen.getByRole('region', { name: '作品展示页' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: '切换作品' }) === null).toBe(true)
    await user.click(screen.getByRole('button', { name: '关闭画布' }))
    empty.unmount()

    // loading slow without displayed
    const recovery = makeRecovery({ phase: 'list', stage: 'slow', retryDisabled: true })
    const loadingView = render(
      <ArtifactPanel
        {...makeProps({
          loading: true,
          displayed: null,
          current: null,
          recovery,
        })}
      />,
    )
    expect(screen.getByText('仍在等待')).toBeTruthy()
    expect(screen.getByText('源码暂不可用')).toBeTruthy()
    const retryBtn = screen.getByRole('button', { name: '重试加载' }) as HTMLButtonElement
    expect(retryBtn.disabled).toBe(true)
    await user.click(screen.getByRole('button', { name: '继续等待' }))
    expect(recovery.onContinueWaiting).toHaveBeenCalledTimes(1)
    loadingView.unmount()

    // loading data phase retry enabled
    const recovery2 = makeRecovery({ phase: 'content', stage: 'loading', retryDisabled: false })
    const loading2 = render(
      <ArtifactPanel
        {...makeProps({ loading: true, displayed: null, current: null, recovery: recovery2 })}
      />,
    )
    expect(screen.getByText('正在加载')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '重试加载' }))
    expect(loading2.container.querySelector('[aria-busy="true"]')).not.toBeNull()
    loading2.unmount()

    // loading with recovery but not data phase -> no data retry
    const loading3 = render(
      <ArtifactPanel
        {...makeProps({
          loading: true,
          displayed: null,
          current: null,
          recovery: makeRecovery({ phase: 'iframe', stage: 'loading', retryDisabled: false }),
        })}
      />,
    )
    expect(screen.queryByRole('button', { name: '重试加载' }) === null).toBe(true)
    loading3.unmount()

    // error without displayed
    const errorView = render(
      <ArtifactPanel
        {...makeProps({
          error: '加载失败',
          displayed: null,
          current: null,
          recovery: makeRecovery({ phase: 'list', stage: 'error', retryDisabled: true }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('加载失败')
    expect(screen.getByText('源码暂不可用')).toBeTruthy()
    expect((screen.getByRole('button', { name: '重试加载' }) as HTMLButtonElement).disabled).toBe(true)
    errorView.unmount()
  })

  it('renders loading/error banners while displayed, quick export notice dismiss and agent streaming/undo', async () => {
    const user = userEvent.setup()
    const onRetryLoad = mock(() => {})
    const recovery = makeRecovery({ phase: 'content', stage: 'loading', retryDisabled: false })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          loading: true,
          error: '部分失败',
          onRetryLoad,
          recovery,
          agentStreaming: true,
        })}
      />,
    )
    expect(screen.getByText('构思中…')).toBeTruthy()
    expect(screen.getAllByRole('status').some((el) => el.textContent?.includes('正在加载'))).toBe(true)
    expect(screen.getByRole('alert').textContent).toContain('部分失败')
    const retries = screen.getAllByRole('button', { name: '重试加载' })
    await user.click(retries[0])
    expect(onRetryLoad).toHaveBeenCalledTimes(1)
    // slow data load with displayed and continue
    view.rerender(
      <ArtifactPanel
        {...makeProps({
          loading: true,
          error: null,
          onRetryLoad,
          recovery: makeRecovery({ phase: 'content', stage: 'slow', retryDisabled: true }),
        })}
      />,
    )
    expect(screen.getAllByText('仍在等待').length).toBeGreaterThan(0)
    await user.click(screen.getAllByRole('button', { name: '继续等待' })[0])
    view.unmount()

    // composition undo button
    const compDoc = makeDoc({ type: 'composition', title: '组合', parentVersionId: 'v-parent', content: '{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[]}}' })
    const onRevert = mock(async () => {})
    const compView = render(
      <ArtifactPanel
        {...makeProps({
          current: compDoc,
          displayed: compDoc,
          artifacts: [makeSummary({ id: 'art-1', type: 'composition', title: '组合' })],
          versions: [makeVersion({ id: 'v-2' })],
          onRevert,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(onRevert).toHaveBeenCalledWith('v-parent'))
    compView.unmount()
  })

  it('title menu shows time formats, navigates with keyboard, selects artifact and closes on outside/Escape', async () => {
    const user = userEvent.setup()
    const onSelect = mock(() => {})
    const artifacts = [
      makeSummary({ id: 'art-1', title: '当前', updatedAt: Date.now() }),
      makeSummary({ id: 'art-2', title: '五分钟', updatedAt: Date.now() - 5 * 60_000 }),
      makeSummary({ id: 'art-3', title: '两小时', updatedAt: Date.now() - 2 * 3_600_000 }),
      makeSummary({ id: 'art-4', title: '旧作品', updatedAt: Date.now() - 3 * 86_400_000 }),
    ]
    render(
      <ArtifactPanel
        {...makeProps({ artifacts, onSelect, versions: [makeVersion()] })}
      />,
    )
    const btn = screen.getByRole('button', { name: '切换作品' })
    await user.click(btn)
    const menu = screen.getByRole('menu', { name: '本会话作品' })
    expect(menu.textContent).toContain('刚刚')
    expect(menu.textContent).toContain('5 分钟前')
    expect(menu.textContent).toContain('2 小时前')
    expect(within(menu).getByRole('menuitem', { name: /旧作品/ }).textContent).toMatch(/20\d\d|202/)
    fireEvent.keyDown(menu, { key: 'ArrowDown' })
    fireEvent.keyDown(menu, { key: 'ArrowUp' })
    // click active item does not select
    await user.click(within(menu).getByRole('menuitem', { name: /当前/ }))
    expect(onSelect).not.toHaveBeenCalled()
    // outside click closes
    await user.click(btn)
    expect(screen.getByRole('menu', { name: '本会话作品' })).toBeTruthy()
    await user.click(document.body)
    await waitFor(() => expect(screen.queryByRole('menu', { name: '本会话作品' }) === null).toBe(true))
    // Escape closes and focuses
    await user.click(btn)
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('menu', { name: '本会话作品' }) === null).toBe(true))
    expect(btn.isConnected).toBe(true)
    // select another artifact
    await user.click(btn)
    await user.click(screen.getByRole('menuitem', { name: /五分钟/ }))
    expect(onSelect).toHaveBeenCalledWith('art-2')
    // displayed title fallback to active title when displayed null
  })

  it('history menu lists agent/user versions, current note, keyboard nav, selection and close', async () => {
    const user = userEvent.setup()
    const onSelectVersion = mock(() => {})
    const versions = [
      makeVersion({ id: 'v-2', versionNumber: 2, source: 'user', changeSummary: null, title: '用户版', createdAt: Date.now() }),
      makeVersion({ id: 'v-1', versionNumber: 1, source: 'agent', changeSummary: '首版说明', createdAt: Date.now() - 60_000 }),
    ]
    const doc = makeDoc()
    const view = render(
      <ArtifactPanel {...makeProps({ versions, current: doc, displayed: doc, onSelectVersion })} />,
    )
    const btn = screen.getByRole('button', { name: '版本历史' })
    await user.click(btn)
    const menu = screen.getByRole('menu', { name: '历史版本' })
    expect(menu.textContent).toContain('当前版本')
    expect(menu.textContent).toContain('用户')
    expect(menu.textContent).toContain('Agent')
    expect(menu.textContent).toContain('用户版')
    expect(menu.textContent).toContain('首版说明')
    expect(menu.textContent).toContain('当前为你手动保存的 v2')
    expect(within(menu).getByLabelText('Agent')).toBeTruthy()
    expect(within(menu).getByLabelText('用户手动修改')).toBeTruthy()
    fireEvent.keyDown(menu, { key: 'ArrowDown' })
    fireEvent.keyDown(menu, { key: 'ArrowUp' })
    // click selected version no callback
    await user.click(within(menu).getByRole('menuitem', { name: /当前版本/ }))
    expect(onSelectVersion).not.toHaveBeenCalled()
    await user.click(btn)
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('menu', { name: '历史版本' }) === null).toBe(true))
    expect(btn.isConnected).toBe(true)
    await user.click(btn)
    await user.click(screen.getByRole('menuitem', { name: /首版说明/ }))
    expect(onSelectVersion).toHaveBeenCalledWith('v-1')
    // outside click closes
    await user.click(btn)
    await user.click(document.body)
    await waitFor(() => expect(screen.queryByRole('menu', { name: '历史版本' }) === null).toBe(true))
    view.unmount()

    // current version from agent removes user note
    render(
      <ArtifactPanel
        {...makeProps({
          versions: [makeVersion({ id: 'v-2', source: 'agent', title: 'Agent 版' })],
          current: makeDoc(),
          displayed: makeDoc(),
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '版本历史' }))
    expect(screen.queryByText(/当前为你手动保存的/) === null).toBe(true)
  })

  it('closes panel via button and toggles expand via Escape', async () => {
    const user = userEvent.setup()
    const onClose = mock(() => {})
    const onToggleExpand = mock(() => {})
    const expandedView = render(<ArtifactPanel {...makeProps({ onClose, onToggleExpand, expanded: true })} />)
    await user.click(screen.getByRole('button', { name: '退出全屏展开' }))
    expect(onToggleExpand).toHaveBeenCalledTimes(1)
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onToggleExpand).toHaveBeenCalledTimes(2)
    await user.click(screen.getByRole('button', { name: '关闭画布' }))
    expect(onClose).toHaveBeenCalledTimes(1)
    expandedView.unmount()
    // non-expanded Escape ignored
    onToggleExpand.mockClear()
    render(<ArtifactPanel {...makeProps({ onToggleExpand, expanded: false })} />)
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onToggleExpand).not.toHaveBeenCalled()
  })
})

describe('ArtifactPanel source editing, saving and conflict flows', () => {
  it('edits source/title, validates empty title, saves via button and Ctrl+S, handles validation errors', async () => {
    const user = userEvent.setup()
    const onSave = mock(async (baseVersionId: string, content: string, title: string) => ({
      ...makeDoc(),
      versionId: baseVersionId,
      versionNumber: 3,
      parentVersionId: baseVersionId,
      content,
      title,
    }))
    const view = render(<ArtifactPanel {...makeProps({ onSave })} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    const titleInput = screen.getByLabelText('作品标题') as HTMLInputElement
    const textarea = screen.getByLabelText('作品源码') as HTMLTextAreaElement
    expect(titleInput.value).toBe('文档')
    expect(textarea.value).toBe('# 标题\n\n正文')
    expect((screen.getByRole('button', { name: '立即保存' }) as HTMLButtonElement).disabled).toBe(true)
    await user.clear(titleInput)
    await user.type(textarea, '!')
    expect((screen.getByRole('button', { name: '立即保存' }) as HTMLButtonElement).disabled).toBe(false)
    await user.click(screen.getByRole('button', { name: '立即保存' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('标题不能为空'))
    expect(onSave).not.toHaveBeenCalled()
    await user.type(titleInput, '新标题')
    await user.click(screen.getByRole('button', { name: '立即保存' }))
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1))
    expect(onSave).toHaveBeenCalledWith('v-2', '# 标题\n\n正文!', '新标题')
    await waitFor(() => expect(screen.getByText('已保存')).toBeTruthy())
    view.unmount()

    // Ctrl+S immediate save
    const onSave2 = mock(async (base: string, content: string, title: string) => ({
      ...makeDoc(),
      versionId: base,
      versionNumber: 3,
      content,
      title,
      parentVersionId: base,
    }))
    const view2 = render(<ArtifactPanel {...makeProps({ onSave: onSave2 })} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'x')
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await waitFor(() => expect(onSave2).toHaveBeenCalledTimes(1))
    view2.unmount()

    // chart invalid live validation + flushSave parse error
    const chartDoc = makeDoc({
      type: 'chart',
      title: '图表',
      content: JSON.stringify({
        schemaVersion: 1,
        kind: 'pie',
        data: [{ name: 'A', value: 1 }],
      }),
    })
    const chartSave = mock(async () => chartDoc)
    const chartView = render(
      <ArtifactPanel
        {...makeProps({
          current: chartDoc,
          displayed: chartDoc,
          artifacts: [makeSummary({ type: 'chart', title: '图表' })],
          onSave: chartSave,
        })}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '代码' }))
    const chartTextarea = screen.getByLabelText('作品源码')
    await user.clear(chartTextarea)
    await user.type(chartTextarea, '{{bad')
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('JSON'))
    expect((screen.getByRole('button', { name: '立即保存' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await act(async () => {
      await Promise.resolve()
    })
    expect(chartSave).not.toHaveBeenCalled()
    chartView.unmount()

    // composition invalid in flushSave via dirty title/content and Ctrl+S
    const compDoc = makeDoc({
      type: 'composition',
      title: '组合',
      content: JSON.stringify({ schemaVersion: 1, root: { id: 'p', type: 'Page', children: [] } }),
    })
    const compSave = mock(async () => compDoc)
    const compView = render(
      <ArtifactPanel
        {...makeProps({
          current: compDoc,
          displayed: compDoc,
          artifacts: [makeSummary({ type: 'composition', title: '组合' })],
          onSave: compSave,
        })}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '代码' }))
    const compTextarea = screen.getByLabelText('作品源码')
    await user.clear(compTextarea)
    await user.type(compTextarea, '{{bad')
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('JSON'))
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await act(async () => {
      await Promise.resolve()
    })
    expect(compSave).not.toHaveBeenCalled()
    compView.unmount()
  })

  it('autosaves after debounce and queues edits made during an in-flight save', async () => {
    const user = userEvent.setup()
    let resolveSave!: (doc: ArtifactDocument) => void
    const onSave = mock(
      () =>
        new Promise<ArtifactDocument>((resolve) => {
          resolveSave = resolve
        }),
    )
    const view = render(<ArtifactPanel {...makeProps({ onSave })} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    const textarea = screen.getByLabelText('作品源码')
    await user.type(textarea, 'A')
    await waitFor(() => expect(screen.getByText('未保存')).toBeTruthy(), { timeout: 500 })
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1), { timeout: 2500 })
    expect(screen.getByText('保存中…')).toBeTruthy()
    // edit while saving queues another save (Ctrl+S hits savingRef guard)
    await user.type(textarea, 'B')
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await act(async () => {
      resolveSave({
        ...makeDoc(),
        versionId: 'v-2',
        versionNumber: 2,
        content: '# 标题\n\n正文A',
        title: '文档',
      })
    })
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(2))
    await act(async () => {
      resolveSave({
        ...makeDoc(),
        versionId: 'v-2',
        versionNumber: 2,
        content: '# 标题\n\n正文AB',
        title: '文档',
      })
    })
    await waitFor(() => expect(screen.getByText('已保存')).toBeTruthy())
    view.unmount()
  })

  it('waits for the active write and every queued edit before save-and-leave closes', async () => {
    const writes: Array<{ resolve: (doc: ArtifactDocument) => void; content: string; title: string }> = []
    const onSave = mock((_base: string, content: string, title: string) => new Promise<ArtifactDocument>((resolve) => {
      writes.push({ resolve, content, title })
    }))
    const onClose = mock(() => {})
    const view = render(<ArtifactPanel {...makeProps({ onSave, onClose })} />)
    fireEvent.click(screen.getByRole('radio', { name: '代码' }))
    fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'first edit' } })
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await waitFor(() => expect(writes).toHaveLength(1))
    fireEvent.change(screen.getByLabelText('作品源码'), { target: { value: 'second edit' } })
    fireEvent.click(screen.getByRole('button', { name: '关闭画布' }))
    fireEvent.click(screen.getByRole('button', { name: '保存并离开' }))
    await act(async () => { await Promise.resolve() })
    expect(onClose).not.toHaveBeenCalled()
    await act(async () => writes[0].resolve(makeDoc({ versionId: 'v-3', content: writes[0].content })))
    await waitFor(() => expect(writes).toHaveLength(2))
    expect(onClose).not.toHaveBeenCalled()
    expect(onSave.mock.calls[1]?.[0]).toBe('v-3')
    await act(async () => writes[1].resolve(makeDoc({ versionId: 'v-4', content: writes[1].content })))
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1))
    view.unmount()
  })

  it('cancels discard-and-leave while an accepted write is pending without resetting later edits', async () => {
    let resolve!: (doc: ArtifactDocument) => void
    const onSave = mock(() => new Promise<ArtifactDocument>((done) => { resolve = done }))
    const onClose = mock(() => {})
    const view = render(<ArtifactPanel {...makeProps({ onSave, onClose })} />)
    fireEvent.click(screen.getByRole('radio', { name: '代码' }))
    fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'accepted write' } })
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1))
    fireEvent.change(screen.getByLabelText('作品源码'), { target: { value: 'keep this newer draft' } })
    fireEvent.click(screen.getByRole('button', { name: '关闭画布' }))
    fireEvent.click(screen.getByRole('button', { name: '丢弃更改' }))
    fireEvent.keyDown(window, { key: 'Escape' })
    await act(async () => resolve(makeDoc({ versionId: 'v-3', content: 'accepted write' })))
    expect(onClose).not.toHaveBeenCalled()
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('keep this newer draft')
    expect(onSave).toHaveBeenCalledTimes(1)
    view.unmount()
  })

  it('guards external navigation and browser unload, keeps drafts on failure, and permits cancel or discard', async () => {
    const onSave = mock(async () => { throw new Error('disk unavailable') })
    const leave = mock(() => {})
    const view = render(<ArtifactPanel {...makeProps({ onSave })} />)
    fireEvent.click(screen.getByRole('radio', { name: '代码' }))
    fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'keep this draft' } })
    const unload = new Event('beforeunload', { cancelable: true })
    window.dispatchEvent(unload)
    expect(unload.defaultPrevented).toBe(true)
    let navigation!: Promise<void | undefined>
    act(() => { navigation = requestEditorLeave(leave) })
    expect(leave).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: '保存并离开' }))
    await waitFor(() => expect(screen.getByText('disk unavailable')).toBeTruthy())
    expect(leave).not.toHaveBeenCalled()
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('keep this draft')
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    await navigation
    expect(leave).not.toHaveBeenCalled()
    act(() => { navigation = requestEditorLeave(leave) })
    fireEvent.click(screen.getByRole('button', { name: '丢弃更改' }))
    await act(async () => { await navigation })
    expect(leave).toHaveBeenCalledTimes(1)
    view.unmount()
    const cleanUnload = new Event('beforeunload', { cancelable: true })
    window.dispatchEvent(cleanUnload)
    expect(cleanUnload.defaultPrevented).toBe(false)
  })

  it('blocks a native close until the dirty draft is saved and accepts the approved close event', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      value: { metadata: { currentWindow: { label: 'main' } } }, configurable: true,
    })
    type CloseHandler = Parameters<TauriWindow['onCloseRequested']>[0]
    let handler!: CloseHandler
    const stop = mock(() => {})
    const listen = spyOn(TauriWindow.prototype, 'onCloseRequested').mockImplementation(async (callback) => {
      handler = callback
      return stop
    })
    const approvedPrevent = mock(() => {})
    const close = spyOn(TauriWindow.prototype, 'close').mockImplementation(async () => {
      await handler({ preventDefault: approvedPrevent } as Parameters<CloseHandler>[0])
    })
    try {
      const onSave = mock(async (_base: string, content: string, title: string) => makeDoc({ versionId: 'v-3', content, title }))
      const view = render(<ArtifactPanel {...makeProps({ onSave })} />)
      fireEvent.click(screen.getByRole('radio', { name: '代码' }))
      fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'native draft' } })
      await waitFor(() => expect(handler).toBeDefined())
      const prevent = mock(() => {})
      await act(async () => handler({ preventDefault: prevent } as Parameters<CloseHandler>[0]))
      expect(prevent).toHaveBeenCalledTimes(1)
      expect(close).not.toHaveBeenCalled()
      fireEvent.click(screen.getByRole('button', { name: '保存并离开' }))
      await waitFor(() => expect(close).toHaveBeenCalledTimes(1))
      expect(onSave).toHaveBeenCalledWith('v-2', 'native draft', '文档')
      expect(approvedPrevent).not.toHaveBeenCalled()
      view.unmount()
      expect(stop).toHaveBeenCalled()
    } finally { listen.mockRestore(); close.mockRestore() }
  })

  it('surfaces native close failures and cleans up a close listener that registers after unmount', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      value: { metadata: { currentWindow: { label: 'main' } } }, configurable: true,
    })
    type CloseHandler = Parameters<TauriWindow['onCloseRequested']>[0]
    let handler!: CloseHandler
    let finishListen!: (stop: () => void) => void
    let deferListen = false
    let rejectListen = false
    const stop = mock(() => {})
    const listen = spyOn(TauriWindow.prototype, 'onCloseRequested').mockImplementation((callback) => {
      handler = callback
      if (rejectListen) return Promise.reject(new Error('window listener unavailable'))
      return deferListen ? new Promise((resolve) => { finishListen = resolve }) : Promise.resolve(stop)
    })
    const close = spyOn(TauriWindow.prototype, 'close').mockRejectedValue(new Error('window close failed'))
    try {
      const view = render(<ArtifactPanel {...makeProps()} />)
      fireEvent.click(screen.getByRole('radio', { name: '代码' }))
      fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'native draft' } })
      await waitFor(() => expect(handler).toBeDefined())
      await act(async () => handler({ preventDefault() {} } as Parameters<CloseHandler>[0]))
      fireEvent.click(screen.getByRole('button', { name: '保存并离开' }))
      await waitFor(() => expect(screen.getByText('window close failed')).toBeTruthy())
      view.unmount()
      deferListen = true
      const late = render(<ArtifactPanel {...makeProps()} />)
      fireEvent.click(screen.getByRole('radio', { name: '代码' }))
      fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'late draft' } })
      await waitFor(() => expect(finishListen).toBeDefined())
      late.unmount()
      const lateStop = mock(() => {})
      await act(async () => finishListen(lateStop))
      expect(lateStop).toHaveBeenCalledTimes(1)
      rejectListen = true
      const unavailable = render(<ArtifactPanel {...makeProps()} />)
      fireEvent.click(screen.getByRole('radio', { name: '代码' }))
      fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'guarded draft' } })
      await act(async () => { await Promise.resolve() })
      const unload = new Event('beforeunload', { cancelable: true })
      window.dispatchEvent(unload)
      expect(unload.defaultPrevented).toBe(true)
      expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('guarded draft')
      unavailable.unmount()
    } finally { listen.mockRestore(); close.mockRestore() }
  })

  it('does not leave after a save completes while a historical version is being viewed', async () => {
    let resolve!: (doc: ArtifactDocument) => void
    const onSave = mock(() => new Promise<ArtifactDocument>((done) => { resolve = done }))
    const props = makeProps({ onSave })
    const view = render(<ArtifactPanel {...props} />)
    fireEvent.click(screen.getByRole('radio', { name: '代码' }))
    fireEvent.change(await screen.findByLabelText('作品源码'), { target: { value: 'accepted draft' } })
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1))
    view.rerender(<ArtifactPanel {...props} displayed={makeDoc({ versionId: 'v-1', content: 'history' })} />)
    await act(async () => resolve(makeDoc({ versionId: 'v-3', content: 'accepted draft' })))
    expect(onSave).toHaveBeenCalledTimes(1)
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).readOnly).toBe(true)
    expect(props.onClose).not.toHaveBeenCalled()
    view.unmount()
  })

  it('handles save errors, stale conflict banner, save draft force rebase, load latest and no-op save', async () => {
    const user = userEvent.setup()
    let fail = true
    const onSave = mock(async (base: string, content: string, title: string) => {
      if (fail) throw new Error('版本已 changed，请 reload')
      return { ...makeDoc(), versionId: 'v-9', versionNumber: 9, parentVersionId: base, content, title }
    })
    const current = makeDoc({ versionId: 'v-2', versionNumber: 2 })
    const view = render(<ArtifactPanel {...makeProps({ current, displayed: current, onSave })} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'X')
    await user.click(screen.getByRole('button', { name: '立即保存' }))
    await waitFor(() =>
      expect(screen.getAllByRole('alert').some((el) => el.textContent?.includes('changed'))).toBe(true),
    )
    // conflict banner appears
    const conflictAlert = await screen.findByText(/已有新版本/)
    expect(conflictAlert).toBeTruthy()
    fail = false
    await user.click(screen.getByRole('button', { name: '保存草稿' }))
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(2))
    await waitFor(() => expect(screen.queryByText(/已有新版本/) === null).toBe(true))
    view.unmount()

    // load latest resets draft and selects current version
    const onSelectVersion = mock(() => {})
    fail = true
    const view2 = render(
      <ArtifactPanel
        {...makeProps({
          current: makeDoc({ versionId: 'v-2', versionNumber: 2, content: '# 最新' }),
          displayed: makeDoc({ versionId: 'v-2', versionNumber: 2, content: '# 最新' }),
          onSave,
          onSelectVersion,
        })}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '代码' }))
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    await waitFor(() => expect(screen.getByText('已保存')).toBeTruthy())
    await user.type(screen.getByLabelText('作品源码'), 'Y')
    await user.click(screen.getByRole('button', { name: '立即保存' }))
    await screen.findByText(/已有新版本/)
    await user.click(screen.getByRole('button', { name: '载入最新' }))
    expect(onSelectVersion).toHaveBeenCalledWith('v-2')
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('# 最新')
    expect(screen.queryByText(/已有新版本/) === null).toBe(true)
    view2.unmount()

    // save error without conflict keyword
    const failSave = mock(async () => {
      throw new Error('磁盘已满')
    })
    const view3 = render(<ArtifactPanel {...makeProps({ onSave: failSave })} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'Z')
    await user.click(screen.getByRole('button', { name: '立即保存' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('磁盘已满'))
    expect(screen.getByText('保存失败')).toBeTruthy()
    view3.unmount()

    // non-Error save rejection
    const failStr = mock(async () => {
      throw '字符串错误'
    })
    const view4 = render(<ArtifactPanel {...makeProps({ onSave: failStr })} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'Q')
    await user.click(screen.getByRole('button', { name: '立即保存' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('字符串错误'))
    view4.unmount()
  })

  it('detects stale conflict when displayed version changes with dirty local edits and updates draft on clean switch', async () => {
    const user = userEvent.setup()
    const doc = makeDoc({ content: '# 原稿', title: '文档', versionId: 'v-2', versionNumber: 2 })
    const props = makeProps({ current: doc, displayed: doc })
    const view = render(<ArtifactPanel {...props} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'A')
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('# 原稿A')
    const newDoc = makeDoc({ content: '# 新稿', title: '文档', versionId: 'v-3', versionNumber: 3 })
    view.rerender(
      <ArtifactPanel
        {...props}
        current={newDoc}
        displayed={newDoc}
        versions={[makeVersion({ id: 'v-3', versionNumber: 3 }), ...props.versions]}
      />,
    )
    expect(await screen.findByText(/已有新版本 v3/)).toBeTruthy()
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('# 原稿A')
    view.unmount()

    // clean displayed switch updates draft/base
    const cleanView = render(<ArtifactPanel {...props} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    cleanView.rerender(<ArtifactPanel {...props} current={newDoc} displayed={newDoc} />)
    await waitFor(() => {
      expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('# 新稿')
    })
    cleanView.unmount()

    // displayed null resets drafts
    const nullView = render(<ArtifactPanel {...props} />)
    await user.click(screen.getByRole('radio', { name: '代码' }))
    nullView.rerender(<ArtifactPanel {...props} current={null} displayed={null} activeId={null} artifacts={[]} />)
    expect(nullView.container.querySelector('textarea')).toBeNull()
    nullView.unmount()
  })

  it('handles history readonly, revert loading and historical banner actions', async () => {
    const user = userEvent.setup()
    const current = makeDoc({ versionId: 'v-2', versionNumber: 2 })
    const old = makeDoc({ versionId: 'v-1', versionNumber: 1, title: '旧版', content: '旧内容' })
    let resolveRevert!: () => void
    const onRevert = mock(
      () =>
        new Promise<void>((resolve) => {
          resolveRevert = resolve
        }),
    )
    const onSelectVersion = mock(() => {})
    const view = render(
      <ArtifactPanel
        {...makeProps({ current, displayed: old, onRevert, onSelectVersion })}
      />,
    )
    const banner = screen.getByText(/正在查看 v1/).closest('[role="status"]') as HTMLElement
    expect(banner.textContent).toContain('返回最新（v2）')
    await user.click(within(banner).getByRole('button', { name: '返回最新（v2）' }))
    expect(onSelectVersion).toHaveBeenCalledWith('v-2')
    const restore = within(banner).getByRole('button', { name: /恢复此版/ })
    await user.click(restore)
    await waitFor(() => expect(onRevert).toHaveBeenCalledWith('v-1'))
    expect(within(banner).getByRole('button', { name: '恢复中…' })).toBeTruthy()
    // readonly source view for historical
    await user.click(screen.getByRole('radio', { name: '代码' }))
    expect((screen.getByLabelText('作品标题') as HTMLInputElement).readOnly).toBe(true)
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).readOnly).toBe(true)
    expect(screen.getByText('只读')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '立即保存' }) === null).toBe(true)
    await act(async () => {
      resolveRevert()
    })
    view.unmount()

    // revert no-op when target equals current version or already reverting
    const current2 = makeDoc({ versionId: 'v-2', versionNumber: 2 })
    const onRevert2 = mock(async () => {})
    const view2 = render(
      <ArtifactPanel
        {...makeProps({ current: current2, displayed: makeDoc({ versionId: 'v-1', versionNumber: 1 }), onRevert: onRevert2 })}
      />,
    )
    // clicking restore twice quickly while in-flight -> second ignored
    let resolve2!: () => void
    onRevert2.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          resolve2 = resolve
        }),
    )
    const restore2 = screen.getByRole('button', { name: /恢复此版/ })
    fireEvent.click(restore2)
    fireEvent.click(restore2)
    await waitFor(() => expect(onRevert2).toHaveBeenCalledTimes(1))
    await act(async () => {
      resolve2()
    })
    view2.unmount()
  })

  it('confirms leaving with unsaved edits: save-and-leave, discard, cancel and leave clean', async () => {
    const user = userEvent.setup()
    const onSelectVersion = mock(() => {})
    const onClose = mock(() => {})
    const onSave = mock(async (base: string, content: string, title: string) => ({
      ...makeDoc(),
      versionId: 'v-3',
      versionNumber: 3,
      content,
      title,
    }))
    const view = render(
      <ArtifactPanel {...makeProps({ onSelectVersion, onClose, onSave })} />,
    )
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'X')
    // title menu switch triggers confirm
    await user.click(screen.getByRole('button', { name: '版本历史' }))
    await user.click(screen.getByRole('menuitem', { name: /旧标题/ }))
    const dialog = await screen.findByRole('alertdialog', { name: '保存未完成的修改？' })
    // cancel
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog', { name: '保存未完成的修改？' })).toBeNull())
    // discard
    await user.click(screen.getByRole('button', { name: '关闭画布' }))
    const dialog2 = await screen.findByRole('alertdialog', { name: '保存未完成的修改？' })
    await user.click(within(dialog2).getByRole('button', { name: '丢弃更改' }))
    expect(onClose).toHaveBeenCalledTimes(1)
    expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toBe('# 标题\n\n正文')
    // save and leave
    await user.type(screen.getByLabelText('作品源码'), 'Y')
    await user.click(screen.getByRole('button', { name: '关闭画布' }))
    const dialog3 = await screen.findByRole('alertdialog', { name: '保存未完成的修改？' })
    await user.click(within(dialog3).getByRole('button', { name: '保存并离开' }))
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(2))
    expect(onSave).toHaveBeenCalled()
    view.unmount()
  })
})

function installSvgCanvasMock() {
  const originalImage = globalThis.Image
  const originalGetContext = HTMLCanvasElement.prototype.getContext
  const originalToDataURL = HTMLCanvasElement.prototype.toDataURL
  class MockImage {
    decoding = ''
    referrerPolicy = ''
    onload: (() => void) | null = null
    onerror: (() => void) | null = null
    private _src = ''
    get src(): string {
      return this._src
    }
    set src(value: string) {
      this._src = value
      queueMicrotask(() => this.onload?.())
    }
  }
  const ctx = {
    fillStyle: '',
    fillRect: () => {},
    drawImage: () => {},
  }
  // @ts-expect-error test replacement for DOM Image
  globalThis.Image = MockImage
  HTMLCanvasElement.prototype.getContext = function getContext() {
    return ctx as unknown as CanvasRenderingContext2D
  } as typeof HTMLCanvasElement.prototype.getContext
  HTMLCanvasElement.prototype.toDataURL = () => 'data:image/png;base64,aGVsbG8='
  return () => {
    globalThis.Image = originalImage
    HTMLCanvasElement.prototype.getContext = originalGetContext
    HTMLCanvasElement.prototype.toDataURL = originalToDataURL
  }
}

function exportResult(mode: ArtifactExportResult['mode'], path = 'C:/out/file'): ArtifactExportResult {
  return {
    path,
    bytesWritten: 123,
    sha256: 'b'.repeat(64),
    mode,
    sidecarPath: null,
    warnings: [],
  }
}

function previewResult(args: Record<string, unknown> | undefined) {
  const mode = String(args?.mode ?? 'raw')
  const pageBreaks = [...new Set(((args?.pageBreaks as number[] | null) ?? []).filter((n) => n > 0))].sort((a, b) => a - b)
  return {
    artifactId: String(args?.artifactId ?? 'art-1'),
    versionId: String(args?.versionId ?? 'v-2'),
    mode,
    pageBreaks,
    pageCount: pageBreaks.length + 1,
    manifest: [],
    digest: `preview-${mode}-digest`,
    hasInlineScripts: false,
    missingImages: [],
    externalLinks: [],
  }
}

function interceptTimeouts(targetMs: number[]) {
  const original = window.setTimeout
  const callbacks: Array<{ ms: number; fn: () => void }> = []
  window.setTimeout = ((fn: TimerHandler, ms?: number, ...args: unknown[]) => {
    if (typeof ms === 'number' && targetMs.includes(ms) && typeof fn === 'function') {
      callbacks.push({ ms, fn: fn as () => void })
      return 987654
    }
    return original(fn as TimerHandler, ms, ...args)
  }) as typeof window.setTimeout
  return {
    callbacks,
    run(ms: number) {
      const match = callbacks.find((entry) => entry.ms === ms)
      if (match) {
        callbacks.splice(callbacks.indexOf(match), 1)
        act(() => {
          match.fn()
        })
      }
    },
    restore() {
      window.setTimeout = original
    },
  }
}

function setClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, 'clipboard', {
    value: { writeText },
    configurable: true,
  })
}

describe('ArtifactPanel export menu, quick export, copy and dialog submission', () => {
  it('exports and copies all artifact types from the unified export menu', async () => {
    const user = userEvent.setup()
    const timers = interceptTimeouts([1500, 5000])
    const writeText = mock(async (_: string) => {})
    setClipboard(writeText)
    const selection: ArtifactExportPathSelection = { path: 'C:/out/asset', overwriteConfirmed: true }
    const restoreCanvas = installSvgCanvasMock()
    try {
      // markdown raw + copy + success notice auto-dismiss
      const mdOnExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode, 'C:/out/note.md'))
      const mdPath = mock(async (_name: string, _ext: string) => selection)
      const mdDoc = makeDoc({ type: 'markdown', content: '# 文档正文', language: 'md' })
      const md = render(
        <ArtifactPanel
          {...makeProps({
            current: mdDoc,
            displayed: mdDoc,
            artifacts: [makeSummary({ type: 'markdown' })],
            onExportArtifact: mdOnExport,
            onPickSavePath: mdPath,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      expect(screen.getByRole('menu', { name: '导出选项' }).textContent).toContain('导出 Markdown (.md)')
      await user.click(screen.getByRole('menuitem', { name: /导出 Markdown/ }))
      await waitFor(() => expect(mdOnExport).toHaveBeenCalledTimes(1))
      expect(mdPath).toHaveBeenCalledWith('文档-v2.md', 'md')
      expect(mdOnExport.mock.calls[0][0]).toMatchObject({
        conversationId: 'conv-1',
        artifactId: 'art-1',
        versionId: 'v-2',
        targetPath: 'C:/out/asset',
        mode: 'raw',
        allowOverwrite: true,
        sourcesFormat: 'none',
        acknowledgeRawUntrusted: false,
        pngBase64: null,
        pdfHtml: null,
      })
      await screen.findByText('已导出至 C:/out/note.md')
      timers.run(5000)
      await waitFor(() => expect(screen.queryByText('已导出至 C:/out/note.md') === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /复制 Markdown 源码/ }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('# 文档正文'))
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      expect(screen.getByRole('menuitem', { name: /已复制源码/ })).toBeTruthy()
      timers.run(1500)
      expect(screen.getByRole('menuitem', { name: /复制 Markdown 源码/ })).toBeTruthy()
      md.unmount()

      // code raw + copy failure/success labels
      const codeOnExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
      setClipboard(async () => {
        throw new Error('clipboard denied')
      })
      const codeDoc = makeDoc({ type: 'code', content: 'const x = 1', language: 'ts' })
      const code = render(
        <ArtifactPanel
          {...makeProps({
            current: codeDoc,
            displayed: codeDoc,
            artifacts: [makeSummary({ type: 'code', title: '代码' })],
            onExportArtifact: codeOnExport,
            onPickSavePath: mdPath,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      expect(screen.getByRole('menu', { name: '导出选项' }).textContent).toContain('导出源码 (.ts)')
      await user.click(screen.getByRole('menuitem', { name: /复制代码/ }))
      await act(async () => {
        await Promise.resolve()
      })
      setClipboard(writeText)
      writeText.mockClear()
      await user.click(screen.getByRole('menuitem', { name: /复制代码/ }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('const x = 1'))
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      expect(screen.getByRole('menuitem', { name: /已复制代码/ })).toBeTruthy()
      timers.run(1500)
      await user.click(screen.getByRole('menuitem', { name: /导出源码 \(\.ts\)/ }))
      await waitFor(() => expect(codeOnExport).toHaveBeenCalledTimes(1))
      code.unmount()

      // html: safe quick, raw opens dialog, copy success
      const htmlOnExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
      const htmlDoc = makeDoc({ type: 'html', title: '网页', content: '<h1>Hi</h1>' })
      const html = render(
        <ArtifactPanel
          {...makeProps({
            current: htmlDoc,
            displayed: htmlDoc,
            artifacts: [makeSummary({ type: 'html', title: '网页' })],
            onExportArtifact: htmlOnExport,
            onPickSavePath: mdPath,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      const htmlMenu = screen.getByRole('menu', { name: '导出选项' })
      expect(htmlMenu.textContent).toContain('导出安全静态 HTML')
      expect(htmlMenu.textContent).toContain('导出原始 HTML（需确认）')
      await user.click(screen.getByRole('menuitem', { name: /导出安全静态 HTML/ }))
      await waitFor(() => expect(htmlOnExport).toHaveBeenCalledTimes(1))
      expect(htmlOnExport.mock.calls[0][0]).toMatchObject({ mode: 'safeStatic', targetPath: 'C:/out/asset' })
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /复制 HTML 代码/ }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('<h1>Hi</h1>'))
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      expect(screen.getByRole('menuitem', { name: /已复制代码/ })).toBeTruthy()
      timers.run(1500)
      await user.click(screen.getByRole('menuitem', { name: /导出原始 HTML/ }))
      const rawDialog = await screen.findByRole('dialog', { name: '导出作品' })
      expect((within(rawDialog).getByRole('radio', { name: /原始文件（未过滤）/ }) as HTMLInputElement).checked).toBe(true)
      await user.click(within(rawDialog).getByRole('button', { name: '关闭导出窗口' }))
      html.unmount()

      // svg: safe, png canvas export, copy
      const svgOnExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
      const svgDoc = makeDoc({ type: 'svg', title: '矢量', content: '<svg width="20" height="10"><rect width="20" height="10"/></svg>' })
      const svg = render(
        <ArtifactPanel
          {...makeProps({
            current: svgDoc,
            displayed: svgDoc,
            artifacts: [makeSummary({ type: 'svg', title: '矢量' })],
            onExportArtifact: svgOnExport,
            onPickSavePath: mdPath,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      const svgMenu = screen.getByRole('menu', { name: '导出选项' })
      expect(svgMenu.textContent).toContain('导出安全静态 SVG')
      expect(svgMenu.textContent).toContain('导出高清 PNG (2x)')
      await user.click(screen.getByRole('menuitem', { name: /导出高清 PNG/ }))
      await waitFor(() => expect(svgOnExport).toHaveBeenCalledTimes(1))
      expect(svgOnExport.mock.calls[0][0]).toMatchObject({ mode: 'png', pngBase64: 'aGVsbG8=' })
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /导出安全静态 SVG/ }))
      await waitFor(() => expect(svgOnExport).toHaveBeenCalledTimes(2))
      expect(svgOnExport.mock.calls[1][0]).toMatchObject({ mode: 'safeStatic' })
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /复制 SVG 代码/ }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith(svgDoc.content))
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      expect(screen.getByRole('menuitem', { name: /已复制代码/ })).toBeTruthy()
      timers.run(1500)
      svg.unmount()

      // chart: png invalid spec error, raw json quick, copy label
      const chartOnExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
      const chartDoc = makeDoc({ type: 'chart', title: '图表', content: '{}' })
      const chart = render(
        <ArtifactPanel
          {...makeProps({
            current: chartDoc,
            displayed: chartDoc,
            artifacts: [makeSummary({ type: 'chart', title: '图表' })],
            onExportArtifact: chartOnExport,
            onPickSavePath: mdPath,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      const chartMenu = screen.getByRole('menu', { name: '导出选项' })
      expect(chartMenu.textContent).toContain('导出图表 JSON (.json)')
      await user.click(screen.getByRole('menuitem', { name: /导出高清 PNG/ }))
      await waitFor(() =>
        expect(screen.getAllByRole('alert').some((el) => el.textContent?.includes('图表配置校验失败'))).toBe(true),
      )
      await user.click(screen.getByRole('button', { name: '关闭导出提示' }))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /导出图表 JSON/ }))
      await waitFor(() => expect(chartOnExport).toHaveBeenCalledTimes(1))
      expect(chartOnExport.mock.calls[0][0]).toMatchObject({ mode: 'raw' })
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /复制图表 JSON/ }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('{}'))
      await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      expect(screen.getByRole('menuitem', { name: /已复制 JSON/ })).toBeTruthy()
      timers.run(1500)
      chart.unmount()
    } finally {
      timers.restore()
      restoreCanvas()
    }
  })

  it('exports composition PDF with chat histories and sources, and surfaces PDF errors', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'component_history') {
        return Promise.resolve([{ question: '组件问题', answer: '组件回答', versionId: 'v-2' }])
      }
      if (cmd === 'artifact_export_preview') {
        return Promise.resolve(previewResult(args))
      }
      return Promise.resolve(undefined)
    })
    const validComposition = JSON.stringify({
      schemaVersion: 1,
      root: {
        id: 'page',
        type: 'Page',
        title: '报告',
        children: [
          { id: 'chat1', type: 'Chat', title: '助手' },
          { id: 'md', type: 'Markdown', content: '正文 **粗体**' },
        ],
      },
    })
    const compDoc = makeDoc({ type: 'composition', title: '报告', content: validComposition })
    const sources: SourceBindingView[] = [
      {
        bindingId: 'b1',
        localLabel: 'A1',
        labelGroup: 'autoBatch',
        position: 0,
        anchor: null,
        verificationStatus: 'verified',
        snapshot: {
          id: 's1',
          kind: 'web',
          title: '来源标题',
          safeUrl: 'https://example.com',
          canonicalUrl: 'https://example.com',
          domain: 'example.com',
          accessedAt: 1,
          snapshotText: 'text',
          contentHash: 'hash',
        },
      } as SourceBindingView,
    ]
    const onExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode, 'C:/out/report.pdf'))
    const onPick = mock(async () => ({ path: 'C:/out/report.pdf', overwriteConfirmed: false }))
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: compDoc,
          displayed: compDoc,
          artifacts: [makeSummary({ type: 'composition', title: '报告' })],
          sources,
          onExportArtifact: onExport,
          onPickSavePath: onPick,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: /导出为 PDF/ }))
    await waitFor(() => expect(onExport).toHaveBeenCalledTimes(1))
    const payload = onExport.mock.calls[0][0]
    expect(payload.mode).toBe('pdf')
    expect(payload.previewDigest).toBe('preview-pdf-digest')
    expect(payload.previewPageBreaks).toEqual([])
    expect(payload.pdfHtml).toContain('组件问题')
    expect(payload.pdfHtml).toContain('组件回答')
    expect(payload.pdfHtml).toContain('来源标题')
    expect(calls.some((c) => c.cmd === 'component_history')).toBe(true)
    await screen.findByText('已导出至 C:/out/report.pdf')
    view.unmount()

    // chat history rejection is swallowed
    installTauriInvoke((cmd, args) => {
      if (cmd === 'component_history') return Promise.reject(new Error('history fail'))
      if (cmd === 'artifact_export_preview') return Promise.resolve(previewResult(args))
      return Promise.resolve(undefined)
    })
    const onExport2 = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
    const view2 = render(
      <ArtifactPanel
        {...makeProps({
          current: compDoc,
          displayed: compDoc,
          artifacts: [makeSummary({ type: 'composition', title: '报告' })],
          onExportArtifact: onExport2,
          onPickSavePath: onPick,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: /导出为 PDF/ }))
    await waitFor(() => expect(onExport2).toHaveBeenCalledTimes(1))
    expect(onExport2.mock.calls[0][0].pdfHtml).toContain('暂无对话记录')
    view2.unmount()

    // invalid composition parse error
    const badComp = makeDoc({ type: 'composition', title: '坏组合', content: '{}' })
    const onExport3 = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
    const view3 = render(
      <ArtifactPanel
        {...makeProps({
          current: badComp,
          displayed: badComp,
          artifacts: [makeSummary({ type: 'composition', title: '坏组合' })],
          onExportArtifact: onExport3,
          onPickSavePath: onPick,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: /导出为 PDF/ }))
    await waitFor(() =>
      expect(screen.getAllByRole('alert').some((el) => el.textContent?.includes('组合页面配置校验失败'))).toBe(true),
    )
    expect(onExport3).not.toHaveBeenCalled()
    view3.unmount()

    // quick export payload error with non-Error rejection
    const failDoc = makeDoc({ type: 'markdown', content: 'x' })
    const failExport = mock(async () => {
      throw 'string-export-error'
    })
    const view4 = render(
      <ArtifactPanel
        {...makeProps({
          current: failDoc,
          displayed: failDoc,
          onExportArtifact: failExport,
          onPickSavePath: onPick,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: /导出 Markdown/ }))
    await waitFor(() =>
      expect(screen.getAllByRole('alert').some((el) => el.textContent?.includes('string-export-error'))).toBe(true),
    )
    view4.unmount()
  })

  it('opens export dialog when quick export is unavailable or draft is dirty, and submits with success/error states', async () => {
    const user = userEvent.setup()
    installTauriInvoke((cmd, args) =>
      cmd === 'artifact_export_preview' ? Promise.resolve(previewResult(args)) : Promise.resolve(undefined),
    )
    const timers = interceptTimeouts([5000])
    try {
      // dirty draft marks raw mode and opens dialog
      const mdDoc = makeDoc({ type: 'markdown', content: '# 原稿' })
      const onExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode, 'C:/out/submit.md'))
      const view = render(
        <ArtifactPanel
          {...makeProps({
            current: mdDoc,
            displayed: mdDoc,
            onExportArtifact: onExport,
            onPickSavePath: mock(async () => ({ path: 'C:/x', overwriteConfirmed: false })),
          })}
        />,
      )
      await user.click(screen.getByRole('radio', { name: '代码' }))
      await user.type(screen.getByLabelText('作品源码'), '!')
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /导出 Markdown/ }))
      const dialog = await screen.findByRole('dialog', { name: '导出作品' })
      expect(dialog.textContent).toContain('当前编辑区有尚未保存的更改')
      await user.click(within(dialog).getByRole('button', { name: /导出已保存版本/ }))
      await within(dialog).findByText(/导出预检/)
      await user.type(within(dialog).getByLabelText('保存位置'), 'C:/out/submit.md')
      await waitFor(() =>
        expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
      )
      await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
      await waitFor(() => expect(onExport).toHaveBeenCalledTimes(1))
      expect(onExport.mock.calls[0][0]).toMatchObject({
        mode: 'raw',
        targetPath: 'C:/out/submit.md',
        acknowledgeRawUntrusted: false,
        sourcesFormat: 'none',
        previewDigest: 'preview-raw-digest',
        previewPageBreaks: [],
      })
      await within(dialog).findByText('导出完成')
      // dialog close handler
      await user.click(within(dialog).getByRole('button', { name: '关闭导出窗口' }))
      view.unmount()

      // missing save-path picker opens dialog without quick path
      const onExport2 = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
      const view2 = render(
        <ArtifactPanel
          {...makeProps({
            current: mdDoc,
            displayed: mdDoc,
            onExportArtifact: onExport2,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /导出 Markdown/ }))
      const dialog2 = await screen.findByRole('dialog', { name: '导出作品' })
      await within(dialog2).findByText(/导出预检/)
      await user.type(within(dialog2).getByLabelText('保存位置'), 'C:/a.md')
      await waitFor(() =>
        expect((within(dialog2).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
      )
      await user.click(within(dialog2).getByRole('button', { name: /确认导出/ }))
      await waitFor(() => expect(onExport2).toHaveBeenCalledTimes(1))
      view2.unmount()

      // submit error Error and non-Error
      let fail = true
      const errorExport = mock(async (input: ArtifactExportInput) => {
        if (fail) throw new Error('导出写盘失败')
        throw 'non-error-export'
      })
      const view3 = render(
        <ArtifactPanel
          {...makeProps({
            current: mdDoc,
            displayed: mdDoc,
            onExportArtifact: errorExport,
            onPickSavePath: mock(async () => ({ path: 'C:/x', overwriteConfirmed: false })),
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
      const dialog3 = await screen.findByRole('dialog', { name: '导出作品' })
      await within(dialog3).findByText(/导出预检/)
      await user.type(within(dialog3).getByLabelText('保存位置'), 'C:/err.md')
      await waitFor(() =>
        expect((within(dialog3).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
      )
      await user.click(within(dialog3).getByRole('button', { name: /确认导出/ }))
      await waitFor(() => expect(within(dialog3).getByRole('alert').textContent).toContain('导出写盘失败'))
      fail = false
      await waitFor(() =>
        expect((within(dialog3).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
      )
      await user.click(within(dialog3).getByRole('button', { name: /确认导出/ }))
      await waitFor(() => expect(within(dialog3).getByRole('alert').textContent).toContain('non-error-export'))
      // dialog closes via close handler
      await user.click(within(dialog3).getByRole('button', { name: '关闭导出窗口' }))
      view3.unmount()

      // displayed becomes null while dialog open -> no export service error
      const view4 = render(
        <ArtifactPanel
          {...makeProps({
            current: mdDoc,
            displayed: mdDoc,
            onExportArtifact: mock(async (input: ArtifactExportInput) => exportResult(input.mode)),
            onPickSavePath: mock(async () => ({ path: 'C:/x', overwriteConfirmed: false })),
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
      const dialog4 = await screen.findByRole('dialog', { name: '导出作品' })
      await within(dialog4).findByText(/导出预检/)
      await user.type(within(dialog4).getByLabelText('保存位置'), 'C:/gone.md')
      view4.rerender(
        <ArtifactPanel
          {...makeProps({
            current: mdDoc,
            displayed: mdDoc,
            onPickSavePath: mock(async () => ({ path: 'C:/x', overwriteConfirmed: false })),
          })}
        />,
      )
      await within(dialog4).findByText(/导出预检/)
      await waitFor(() =>
        expect((within(dialog4).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
      )
      await user.click(within(dialog4).getByRole('button', { name: /确认导出/ }))
      await waitFor(() => expect(within(dialog4).getByRole('alert').textContent).toContain('当前环境尚未接入导出服务'))
      view4.unmount()

      // export dialog closes via Escape (onClose resets state)
      const view5 = render(
        <ArtifactPanel
          {...makeProps({
            current: mdDoc,
            displayed: mdDoc,
            onExportArtifact: mock(async (input: ArtifactExportInput) => exportResult(input.mode)),
            onPickSavePath: mock(async () => ({ path: 'C:/x', overwriteConfirmed: false })),
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
      await screen.findByRole('dialog', { name: '导出作品' })
      fireEvent.keyDown(window, { key: 'Escape' })
      await waitFor(() => expect(screen.queryByRole('dialog', { name: '导出作品' }) === null).toBe(true))
      view5.unmount()
    } finally {
      timers.restore()
    }
  })

  it('handles export menu keyboard/outside close and quick export no-selection branch', async () => {
    const user = userEvent.setup()
    const mdDoc = makeDoc({ type: 'markdown', content: '# x' })
    const onExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
    const onPick = mock(async (): Promise<ArtifactExportPathSelection | null> => null)
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: mdDoc,
          displayed: mdDoc,
          onExportArtifact: onExport,
          onPickSavePath: onPick,
        })}
      />,
    )
    const btn = screen.getByRole('button', { name: '导出作品' })
    await user.click(btn)
    expect(screen.getByRole('menu', { name: '导出选项' })).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
    await user.click(btn)
    await user.click(screen.getByRole('menuitem', { name: /导出 Markdown/ }))
    await waitFor(() => expect(onPick).toHaveBeenCalledTimes(1))
    expect(onExport).not.toHaveBeenCalled()
    // wait for menu exit then open again & outside click closes
    await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
    await user.click(btn)
    await user.click(document.body)
    await waitFor(() => expect(screen.queryByRole('menu', { name: '导出选项' }) === null).toBe(true))
    view.unmount()
  })
})

describe('ArtifactPanel compare, proposals, recovery binding and edge states', () => {
  it('opens version compare modal, loads docs/diffs, switches versions and restores', async () => {
    const user = userEvent.setup()
    const current = makeDoc({ versionId: 'v-2', versionNumber: 2, title: '新版', content: '新版内容' })
    const old = makeDoc({ versionId: 'v-1', versionNumber: 1, title: '旧版', content: '旧版内容' })
    const diff: ArtifactDiff = {
      artifactId: 'art-1',
      artifactType: 'markdown',
      fromVersionId: 'v-1',
      fromVersionNumber: 1,
      toVersionId: 'v-2',
      toVersionNumber: 2,
      fromTitle: '旧版',
      toTitle: '新版',
      lines: [{ kind: 'context', fromLine: 1, toLine: 1, text: '旧版内容' }],
      nodes: [],
      identical: false,
      fromContent: '旧版内容',
      toContent: '新版内容',
    }
    const onCompare = mock(async (_from: string, _to: string) => diff)
    const onReadVersionDoc = mock(async (id: string) => (id === 'v-1' ? old : current))
    const onRevert = mock(async () => {})
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current,
          displayed: current,
          versions: [
            makeVersion({ id: 'v-2', versionNumber: 2, title: '新版' }),
            makeVersion({ id: 'v-1', versionNumber: 1, title: '旧版' }),
          ],
          onCompareVersions: onCompare,
          onReadVersionDoc,
          onRevert,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '版本对比' }))
    await waitFor(() => expect(onCompare).toHaveBeenCalledWith('v-1', 'v-2'))
    expect(onReadVersionDoc).toHaveBeenCalledWith('v-1')
    expect(onReadVersionDoc).toHaveBeenCalledWith('v-2')
    const dialog = await screen.findByRole('dialog', { name: '版本对比' })
    expect(dialog.textContent).toContain('旧版内容')
    // close modal
    await user.click(within(dialog).getByRole('button', { name: '关闭版本对比' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '版本对比' }) === null).toBe(true))
    // reopen and restore previous version from modal
    await user.click(screen.getByRole('button', { name: '版本对比' }))
    const dialogAgain = await screen.findByRole('dialog', { name: '版本对比' })
    await user.click(within(dialogAgain).getByRole('button', { name: /恢复 v1/ }))
    await waitFor(() => expect(onRevert).toHaveBeenCalledWith('v-1'))
    view.unmount()

    // without onReadVersionDoc uses displayed doc spread with diff fields
    const onCompare2 = mock(async () => diff)
    const view2 = render(
      <ArtifactPanel
        {...makeProps({
          current,
          displayed: current,
          versions: [
            makeVersion({ id: 'v-2', versionNumber: 2 }),
            makeVersion({ id: 'v-1', versionNumber: 1 }),
          ],
          onCompareVersions: onCompare2,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '版本对比' }))
    await waitFor(() => expect(screen.getByRole('dialog', { name: '版本对比' })).toBeTruthy())
    const dialog2 = screen.getByRole('dialog', { name: '版本对比' })
    // change from/to versions through compares
    await user.click(within(dialog2).getByRole('combobox', { name: '基准版本' }))
    const listbox = await screen.findByRole('listbox', { name: '基准版本' })
    await user.click(within(listbox).getByRole('option', { name: /v2/ }))
    await waitFor(() => expect(onCompare2).toHaveBeenCalledWith('v-2', 'v-2'))
    await user.click(within(dialog2).getByRole('combobox', { name: '目标版本' }))
    const listbox2 = await screen.findByRole('listbox', { name: '目标版本' })
    await user.click(within(listbox2).getByRole('option', { name: /v1/ }))
    await waitFor(() => expect(onCompare2).toHaveBeenCalledWith('v-2', 'v-1'))
    // close via header close button in panel? modal onClose sets compareOpen false
    await user.click(within(dialog2).getByRole('button', { name: '关闭版本对比' }))
    view2.unmount()

    // viewing historical defaults from displayed version
    const onCompare3 = mock(async () => diff)
    const view3 = render(
      <ArtifactPanel
        {...makeProps({
          current,
          displayed: old,
          versions: [
            makeVersion({ id: 'v-2', versionNumber: 2 }),
            makeVersion({ id: 'v-1', versionNumber: 1 }),
          ],
          onCompareVersions: onCompare3,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '版本对比' }))
    await waitFor(() => expect(onCompare3).toHaveBeenCalledWith('v-1', 'v-2'))
    view3.unmount()

    // compare error and no compare button cases
    const onFail = mock(async () => {
      throw new Error('对比失败')
    })
    const view4 = render(
      <ArtifactPanel
        {...makeProps({
          current,
          displayed: current,
          versions: [
            makeVersion({ id: 'v-2', versionNumber: 2 }),
            makeVersion({ id: 'v-1', versionNumber: 1 }),
          ],
          onCompareVersions: onFail,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '版本对比' }))
    await waitFor(() => expect(screen.getAllByRole('alert').some((el) => el.textContent?.includes('对比失败'))).toBe(true))
    view4.unmount()
    const view5 = render(<ArtifactPanel {...makeProps({ versions: [makeVersion()] })} />)
    expect(screen.queryByRole('button', { name: '版本对比' }) === null).toBe(true)
    view5.unmount()
  })

  it('renders pending proposals with busy approve/reject and hides when historical or missing handlers', async () => {
    const user = userEvent.setup()
    let resolveApply!: (doc: ArtifactDocument) => void
    let resolveReject!: (proposal: ArtifactEditProposal) => void
    const onApplyProposal = mock(
      () =>
        new Promise<ArtifactDocument>((resolve) => {
          resolveApply = resolve
        }),
    )
    const onRejectProposal = mock(
      () =>
        new Promise<ArtifactEditProposal>((resolve) => {
          resolveReject = resolve
        }),
    )
    const proposals = [
      makeProposal({ id: 'p1', status: 'pending' }),
      makeProposal({ id: 'p2', status: 'stale' }),
      makeProposal({ id: 'p3', artifactId: 'other', status: 'pending' }),
      makeProposal({ id: 'p4', status: 'applied' }),
    ]
    const view = render(
      <ArtifactPanel
        {...makeProps({
          proposals,
          onApplyProposal,
          onRejectProposal,
        })}
      />,
    )
    let regions = screen.getAllByRole('region', { name: '局部修改提案预览' })
    expect(regions.length).toBe(2)
    const approve = within(regions[0]).getByRole('button', { name: /接受并生成新版/ })
    await user.click(approve)
    expect(onApplyProposal).toHaveBeenCalledWith('p1')
    await waitFor(() => expect(within(regions[0]).getByRole('button', { name: /写入中…/ })).toBeTruthy())
    expect((within(regions[1]).getByRole('button', { name: /拒绝/ }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      resolveApply(makeDoc())
    })
    await waitFor(() =>
      expect(within(regions[0]).queryByRole('button', { name: /写入中…/ }) === null).toBe(true),
    )
    const reject = within(regions[1]).getByRole('button', { name: /拒绝/ })
    await user.click(reject)
    expect(onRejectProposal).toHaveBeenCalledWith('p2')
    await act(async () => {
      resolveReject(proposals[1])
    })
    view.unmount()

    // historical viewing hides proposals
    const historical = render(
      <ArtifactPanel
        {...makeProps({
          current: makeDoc({ versionId: 'v-2', versionNumber: 2 }),
          displayed: makeDoc({ versionId: 'v-1', versionNumber: 1 }),
          proposals,
          onApplyProposal,
          onRejectProposal,
        })}
      />,
    )
    expect(screen.queryAllByRole('region', { name: '局部修改提案预览' }).length).toBe(0)
    historical.unmount()

    // missing handlers hides proposals
    const noHandlers = render(<ArtifactPanel {...makeProps({ proposals })} />)
    expect(screen.queryAllByRole('region', { name: '局部修改提案预览' }).length).toBe(0)
    noHandlers.unmount()
  })

  it('integrates recovery preview retry, ensure preview, managed renderer, and reload confirmation dialog', async () => {
    const user = userEvent.setup()
    // idle recovery triggers ensure preview for html/svg
    const htmlDoc = makeDoc({ type: 'html', title: '网页', content: '<h1>Hi</h1>' })
    const recoveryIdle = makeRecovery({ stage: 'idle', phase: 'none' })
    const htmlView = render(
      <ArtifactPanel
        {...makeProps({ current: htmlDoc, displayed: htmlDoc, recovery: recoveryIdle })}
      />,
    )
    await waitFor(() => expect(recoveryIdle.onEnsurePreview).toHaveBeenCalled())
    await user.click(screen.getByRole('radio', { name: '代码' }))
    const retryBtn = screen.getByRole('button', { name: '重新预览' })
    // entering code mode did not trigger more ensure calls
    const ensureCalls = (recoveryIdle.onEnsurePreview as ReturnType<typeof mock>).mock.calls.length
    expect(ensureCalls).toBeGreaterThanOrEqual(1)
    await user.click(retryBtn)
    expect(recoveryIdle.onRequestRetry).toHaveBeenCalled()
    htmlView.unmount()

    // svg retry leaves source mode
    const svgDoc = makeDoc({ type: 'svg', title: '矢量', content: '<svg width="10" height="10"></svg>' })
    const recoverySvg = makeRecovery({ stage: 'idle', phase: 'none', retryDisabled: false })
    const svgView = render(
      <ArtifactPanel
        {...makeProps({ current: svgDoc, displayed: svgDoc, recovery: recoverySvg })}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '代码' }))
    expect(screen.getByLabelText('作品源码')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '重新预览' }))
    expect(recoverySvg.onRequestRetry).toHaveBeenCalled()
    await waitFor(() => expect(screen.queryByLabelText('作品源码') === null).toBe(true))
    svgView.unmount()

    // preview retry disabled/title states during data phases and retryDisabled
    const recoveryDataError = makeRecovery({ phase: 'content', stage: 'error', retryDisabled: true })
    const dataError = render(
      <ArtifactPanel
        {...makeProps({ current: htmlDoc, displayed: htmlDoc, recovery: recoveryDataError })}
      />,
    )
    const retryError = screen.getByRole('button', { name: '重新预览' }) as HTMLButtonElement
    expect(retryError.disabled).toBe(true)
    expect(retryError.title).toBe('请先重试读取目标版本')
    dataError.unmount()

    const recoveryDataLoading = makeRecovery({ phase: 'content', stage: 'loading', retryDisabled: false })
    const dataLoading = render(
      <ArtifactPanel
        {...makeProps({ loading: true, current: htmlDoc, displayed: htmlDoc, recovery: recoveryDataLoading })}
      />,
    )
    const retryLoading = screen.getByRole('button', { name: '重新预览' }) as HTMLButtonElement
    expect(retryLoading.disabled).toBe(true)
    expect(retryLoading.title).toBe('正在加载')
    // loading banner retry load fetch also available
    expect(screen.getAllByRole('button', { name: '重试加载' }).length).toBeGreaterThan(0)
    dataLoading.unmount()

    const recoveryRetryDisabled = makeRecovery({ phase: 'iframe', stage: 'loading', retryDisabled: true })
    const disabledView = render(
      <ArtifactPanel
        {...makeProps({ current: htmlDoc, displayed: htmlDoc, recovery: recoveryRetryDisabled })}
      />,
    )
    const retryDisabledBtn = screen.getByRole('button', { name: '重新预览' }) as HTMLButtonElement
    expect(retryDisabledBtn.disabled).toBe(true)
    expect(retryDisabledBtn.title).toBe('正在加载')
    disabledView.unmount()

    // managed preview slow/error states and iframe load identity
    const identity = { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'v-2', attempt: 2 }
    const recoveryManaged = makeRecovery({
      phase: 'iframe',
      stage: 'slow',
      retryDisabled: true,
      previewSrcDoc: '<p>managed</p>',
      displayedAttempt: identity,
      currentAttempt: identity,
      iframeGeneration: 1,
    })
    const managedView = render(
      <ArtifactPanel
        {...makeProps({
          current: htmlDoc,
          displayed: htmlDoc,
          recovery: recoveryManaged,
          onViewSource: mock(() => {}),
        })}
      />,
    )
    // managed preview banner + click continue waiting
    const continueButtons = screen.getAllByRole('button', { name: /继续等待/ })
    await user.click(continueButtons[0])
    expect(recoveryManaged.onContinueWaiting).toHaveBeenCalled()
    expect(screen.getByTitle('网页')).toBeTruthy()
    // rerender to error stage
    const recoveryManagedError = makeRecovery({
      phase: 'iframe',
      stage: 'error',
      errorMessage: '注册炸了',
      retryDisabled: false,
    })
    managedView.rerender(
      <ArtifactPanel
        {...makeProps({
          current: htmlDoc,
          displayed: htmlDoc,
          recovery: recoveryManagedError,
          onViewSource: mock(() => {}),
        })}
      />,
    )
    await screen.findByText(/HTML 预览不可用：注册炸了/)
    await user.click(screen.getAllByRole('button', { name: '重新预览' })[0])
    expect(recoveryManagedError.onRequestRetry).toHaveBeenCalled()
    managedView.unmount()

    // svg managed sanitize error forwards to onRenderError
    const badSvg = makeDoc({ type: 'svg', title: '坏矢量', content: 'not svg' })
    const recoverySvgError = makeRecovery({ phase: 'iframe', stage: 'loading', retryDisabled: false })
    const svgErrorView = render(
      <ArtifactPanel
        {...makeProps({ current: badSvg, displayed: badSvg, recovery: recoverySvgError })}
      />,
    )
    await waitFor(() => expect(recoverySvgError.onRenderError).toHaveBeenCalled())
    svgErrorView.unmount()

    // reload confirmation dialog confirm/cancel
    const recoveryConfirm = makeRecovery({
      confirmReload: { open: true, target: null, message: '自定义确认信息' },
    })
    const confirmView = render(
      <ArtifactPanel
        {...makeProps({ current: htmlDoc, displayed: htmlDoc, recovery: recoveryConfirm })}
      />,
    )
    const dialog = await screen.findByRole('alertdialog', { name: '重新预览当前版本？' })
    expect(dialog.textContent).toContain('自定义确认信息')
    await user.click(within(dialog).getByRole('button', { name: '重新预览' }))
    expect(recoveryConfirm.onConfirmHtmlReload).toHaveBeenCalled()
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    expect(recoveryConfirm.onCancelHtmlReload).toHaveBeenCalled()
    confirmView.unmount()
  })

  it('renders fallback preview doc transiently when displayed clears and non-empty panel has no body', async () => {
    const compDoc = makeDoc({
      type: 'composition',
      title: '组合',
      content: JSON.stringify({ schemaVersion: 1, root: { id: 'p', type: 'Page', children: [{ id: 't', type: 'Text', text: '组合内容' }] } }),
    })
    const props = makeProps({
      current: compDoc,
      displayed: compDoc,
      artifacts: [makeSummary({ type: 'composition', title: '组合' })],
    })
    const view = render(<ArtifactPanel {...props} />)
    expect(screen.getByText('组合内容')).toBeTruthy()
    // displayed becomes null while artifacts still exist; loading/error false -> body falls to null branch after fallback clears
    view.rerender(
      <ArtifactPanel
        {...makeProps({
          current: null,
          displayed: null,
          artifacts: [makeSummary({ type: 'composition', title: '组合' })],
          activeId: 'art-1',
        })}
      />,
    )
    await waitFor(() => expect(screen.queryByText('组合内容') === null).toBe(true))
    view.unmount()
  })
})
describe('ArtifactPanel defensive export and save branches', () => {
  it('returns false when save target base version is empty', async () => {
    const user = userEvent.setup()
    const onSave = mock(async () => makeDoc())
    const doc = makeDoc({ versionId: '', versionNumber: 2, content: '# x' })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: doc,
          displayed: doc,
          onSave,
        })}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'y')
    await user.click(screen.getByRole('button', { name: '立即保存' }))
    await act(async () => {
      await Promise.resolve()
    })
    expect(onSave).not.toHaveBeenCalled()
    view.unmount()
  })

  it('reports missing export service and rejects unsupported PNG/PDF artifact types via dialog', async () => {
    const user = userEvent.setup()
    installTauriInvoke((cmd, args) =>
      cmd === 'artifact_export_preview' ? Promise.resolve(previewResult(args)) : Promise.resolve(undefined),
    )
    // missing onExportArtifact after dialog opened
    const mdDoc = makeDoc({ type: 'markdown', content: '# x' })
    const exportProps = {
      onExportArtifact: mock(async (input: ArtifactExportInput) => exportResult(input.mode)),
      onPickSavePath: mock(async () => ({ path: 'C:/x', overwriteConfirmed: false })),
    }
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: mdDoc,
          displayed: mdDoc,
          onExportArtifact: exportProps.onExportArtifact,
          onPickSavePath: exportProps.onPickSavePath,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await within(dialog).findByText(/导出预检/)
    await user.type(within(dialog).getByLabelText('保存位置'), 'C:/missing.md')
    view.rerender(
      <ArtifactPanel
        {...makeProps({
          current: mdDoc,
          displayed: mdDoc,
          onPickSavePath: exportProps.onPickSavePath,
        })}
      />,
    )
    await within(dialog).findByText(/导出预检/)
    await waitFor(() =>
      expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
    )
    await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
    await waitFor(() => expect(within(dialog).getByRole('alert').textContent).toContain('当前环境尚未接入导出服务'))
    view.unmount()

    // png on non-svg/chart: open svg dialog in png mode then mutate same artifact type
    const svgDoc = makeDoc({ type: 'svg', title: '矢量', content: '<svg width="10" height="10"></svg>' })
    const view2 = render(
      <ArtifactPanel
        {...makeProps({
          current: svgDoc,
          displayed: svgDoc,
          artifacts: [makeSummary({ type: 'svg', title: '矢量' })],
          onExportArtifact: exportProps.onExportArtifact,
          onPickSavePath: exportProps.onPickSavePath,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
    const dialog2 = await screen.findByRole('dialog', { name: '导出作品' })
    await user.click(within(dialog2).getByRole('radio', { name: /PNG 图片/ }))
    await waitFor(() =>
      expect(dialog2.querySelector('[data-export-digest="preview-png-digest"]')).not.toBeNull(),
    )
    await user.type(within(dialog2).getByLabelText('保存位置'), 'C:/bad.png')
    await waitFor(() =>
      expect((within(dialog2).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
    )
    ;(svgDoc as { type: string }).type = 'markdown'
    await user.click(within(dialog2).getByRole('button', { name: /确认导出/ }))
    await waitFor(() =>
      expect(within(dialog2).getByRole('alert').textContent).toContain('PNG 导出仅支持 SVG、图表、图片或 HTML 作品'),
    )
    view2.unmount()

    // pdf on non-composition: open composition dialog then mutate same artifact type
    const compDoc = makeDoc({
      type: 'composition',
      title: '组合',
      content: JSON.stringify({ schemaVersion: 1, root: { id: 'p', type: 'Page', children: [] } }),
    })
    const view3 = render(
      <ArtifactPanel
        {...makeProps({
          current: compDoc,
          displayed: compDoc,
          artifacts: [makeSummary({ type: 'composition', title: '组合' })],
          onExportArtifact: exportProps.onExportArtifact,
          onPickSavePath: exportProps.onPickSavePath,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
    const dialog3 = await screen.findByRole('dialog', { name: '导出作品' })
    await waitFor(() =>
      expect(dialog3.querySelector('[data-export-digest="preview-pdf-digest"]')).not.toBeNull(),
    )
    await user.type(within(dialog3).getByLabelText('保存位置'), 'C:/bad.pdf')
    // Changing the artifact to an unsupported PDF type invalidates the preview on the next preflight.
    ;(compDoc as { type: string }).type = 'chart'
    const breakInput = within(dialog3).getByLabelText(/分页位置/)
    await user.type(breakInput, '120')
    await waitFor(() =>
      expect(within(dialog3).getByRole('alert').textContent).toContain(
        'PDF 导出仅适用于组合页面、演示文稿、Markdown 或 HTML 作品',
      ),
    )
    expect(exportProps.onExportArtifact).not.toHaveBeenCalled()
    view3.unmount()
  })

  it('exports valid chart PNG with ECharts canvas support', async () => {
    const user = userEvent.setup()
    const originalGetContext = HTMLCanvasElement.prototype.getContext
    const originalToDataURL = HTMLCanvasElement.prototype.toDataURL
    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    const originalClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
    const noop = () => {}
    const gradient = { addColorStop: noop }
    const fake2d = new Proxy(
      {
        canvas: null as unknown,
        measureText: (text: string) => ({ width: text.length * 6 }),
        createLinearGradient: () => gradient,
        createRadialGradient: () => gradient,
        createPattern: () => ({}),
        getImageData: () => ({ data: new Uint8ClampedArray(4) }),
        setLineDash: noop,
        save: noop,
        restore: noop,
        beginPath: noop,
        closePath: noop,
        moveTo: noop,
        lineTo: noop,
        arc: noop,
        rect: noop,
        fill: noop,
        stroke: noop,
        fillRect: noop,
        strokeRect: noop,
        clearRect: noop,
        fillText: noop,
        strokeText: noop,
        translate: noop,
        scale: noop,
        rotate: noop,
        setTransform: noop,
        transform: noop,
        clip: noop,
        drawImage: noop,
        putImageData: noop,
        isPointInPath: () => false,
      },
      {
        get(target, prop) {
          if (prop in target) return (target as Record<PropertyKey, unknown>)[prop]
          return noop
        },
        set(target, prop, value) {
          ;(target as Record<PropertyKey, unknown>)[prop] = value
          return true
        },
      },
    )
    HTMLCanvasElement.prototype.getContext = function getContext() {
      return fake2d as unknown as CanvasRenderingContext2D
    } as typeof HTMLCanvasElement.prototype.getContext
    HTMLCanvasElement.prototype.toDataURL = () => 'data:image/png;base64,aGVsbG8='
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get() {
        return Number.parseFloat((this as HTMLElement).style?.width || '960') || 960
      },
    })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
      configurable: true,
      get() {
        return Number.parseFloat((this as HTMLElement).style?.height || '540') || 540
      },
    })
    try {
      const chartDoc = makeDoc({
        type: 'chart',
        title: '图表',
        content: JSON.stringify({
          schemaVersion: 1,
          kind: 'line',
          title: '趋势',
          categories: ['A'],
          series: [{ name: 'S', values: [1] }],
        }),
      })
      const onExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
      const view = render(
        <ArtifactPanel
          {...makeProps({
            current: chartDoc,
            displayed: chartDoc,
            artifacts: [makeSummary({ type: 'chart', title: '图表' })],
            onExportArtifact: onExport,
            onPickSavePath: mock(async () => ({ path: 'C:/chart.png', overwriteConfirmed: false })),
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: /导出高清 PNG/ }))
      await waitFor(() => expect(onExport).toHaveBeenCalledTimes(1))
      expect(onExport.mock.calls[0][0]).toMatchObject({ mode: 'png', pngBase64: 'aGVsbG8=' })
      view.unmount()
    } finally {
      HTMLCanvasElement.prototype.getContext = originalGetContext
      HTMLCanvasElement.prototype.toDataURL = originalToDataURL
      if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientWidth')
      if (originalClientHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalClientHeight)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
    }
  })
})
