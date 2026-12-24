import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { createMockApi } from '@/lib/mock-api'
import type { Api } from '@/lib/backend'
import type {
  ArtifactDiff,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactExportInput,
  ArtifactExportMode,
  ArtifactExportPathSelection,
  ArtifactExportPreview,
  ArtifactExportResult,
  ArtifactSummary,
  ArtifactVersion,
  IsolatedNodeSelection,
  SourceBindingView,
} from '@/lib/contract'
import type { PreviewRecoverySnapshot } from '@/features/artifact/preview-recovery'
import type { ArtifactPanelProps, PreviewRecoveryBinding } from '@/features/artifact/artifact-panel'
import type { ExportSubmitPayload } from '@/features/artifact/export-dialog'

// Complete in-memory API base: every backend method is present and mocked; tests only swap
// individual methods through patchApi(). No Tauri invoke or real backend is reachable.
const baseMockApi = createMockApi()

function defaultOverrides(): Record<string, (...args: never[]) => unknown> {
  return {
    artifactTabsGet: async (conversationId: string) => ({
      conversationId,
      tabIds: [],
      pinned: [],
      split: false,
      activeId: null,
      expanded: false,
    }),
    artifactTabsSave: async (layout: unknown) => layout,
    customArtifactTypeList: async () => [],
    componentHistory: async () => [],
    artifactRead: async (artifactId: string, versionId: string | null = null) =>
      makeDoc({ id: artifactId, versionId: versionId ?? 'v-2' }),
    artifactExportPreview: async (
      _conversationId: string,
      artifactId: string,
      mode: ArtifactExportMode,
      versionId: string | null = null,
      pageBreaks: number[] | null = null,
    ): Promise<ArtifactExportPreview> => ({
      artifactId,
      versionId: versionId ?? 'v-2',
      mode,
      pageBreaks: pageBreaks ?? [],
      pageCount: (pageBreaks?.length ?? 0) + 1,
      manifest: [],
      digest: `digest-${artifactId}-${versionId ?? 'v-2'}-${mode}`,
      hasInlineScripts: false,
      missingImages: [],
      externalLinks: [],
    }),
    artifactPreviewMeasure: async (
      _html: string,
      viewportWidth: number,
      viewportHeight: number,
    ) => ({
      viewportWidth,
      viewportHeight,
      fullHeight: viewportHeight,
      requiresTiling: false,
      tileCount: 1,
      overflowRects: [],
    }),
    artifactApplyVisualPatch: async (
      _conversationId: string,
      artifactId: string,
      baseVersionId: string,
    ) => makeDoc({ id: artifactId, versionId: 'v-patch', versionNumber: 4, parentVersionId: baseVersionId }),
    artifactApplyNodeOps: async (
      _conversationId: string,
      artifactId: string,
      baseVersionId: string,
    ) => makeDoc({ id: artifactId, versionId: 'v-op', versionNumber: 4, parentVersionId: baseVersionId }),
    artifactRevert: async (_artifactId: string) =>
      makeDoc({ versionId: 'v-reverted', versionNumber: 5 }),
    artifactBranch: async () => makeDoc({ versionId: 'v-branch', versionNumber: 5 }),
    artifactSetVersionMeta: async () => makeVersion({ id: 'v-2', label: '命名', milestone: true }),
    artifactIsolatedInspectTree: async (): Promise<IsolatedNodeSelection[]> => [
      {
        tag: 'p',
        idAttr: 'intro',
        sourceRange: { start: 0, end: 3 },
        nodeFingerprint: 'fp-intro',
        dynamicReadonly: false,
        textPreview: '<p>Hi</p>',
      },
      {
        tag: 'span',
        sourceRange: { start: 4, end: 8 },
        nodeFingerprint: 'fp-readonly',
        dynamicReadonly: true,
        textPreview: '<span>ok</span>',
      },
    ],
    artifactIsolatedIssueNonce: async () => 'nonce-test',
    artifactIsolatedApplyEdits: async (_input: unknown) =>
      makeDoc({ versionId: 'v-iso', versionNumber: 3 }),
    artifactRegionAnnotationsBatch: async (
      _conversationId: string,
      artifactId: string,
      baseVersionId: string,
      items: Array<{ region: unknown; note: string; proposedFragment: string | null }>,
    ) =>
      items.map((item, index) => ({
        id: `region-${index}`,
        artifactId,
        baseVersionId,
        region: item.region,
        note: item.note,
        proposalId: item.proposedFragment ? `prop-${index}` : null,
        status: 'open',
      })),
    artifactProposalResolveBatch: async (input: {
      decisions: Array<{ proposalId: string; decision: 'accept' | 'reject' | 'keep' }>
    }) => ({
      appliedVersionId: input.decisions.some((d) => d.decision === 'accept') ? 'v-batch' : null,
      acceptedIds: input.decisions.filter((d) => d.decision === 'accept').map((d) => d.proposalId),
      rejectedIds: input.decisions.filter((d) => d.decision === 'reject').map((d) => d.proposalId),
      keptIds: input.decisions.filter((d) => d.decision === 'keep').map((d) => d.proposalId),
    }),
  }
}

let overrides: Record<string, (...args: never[]) => unknown> = defaultOverrides()

function resetApi() {
  overrides = defaultOverrides()
}

function patchApi(patch: Record<string, (...args: never[]) => unknown>) {
  Object.assign(overrides, patch)
}

const dynamicApi = Object.fromEntries(
  Object.keys(baseMockApi).map((key) => [
    key,
    (...args: unknown[]) => {
      if (Object.prototype.hasOwnProperty.call(overrides, key)) {
        return (overrides[key] as unknown as (...a: unknown[]) => unknown)(...args)
      }
      return (baseMockApi as unknown as Record<string, (...a: unknown[]) => unknown>)[key]!(...args)
    },
  ]),
) as unknown as Api

mock.module('@/lib/backend', () => ({ api: dynamicApi, usingMock: false }))

const { ArtifactPanel } = await import('@/features/artifact/artifact-panel')
const { ExportDialog, exportDialogSupportsMode, defaultExportModeForType, defaultExtForMode, suggestedExportFileName } =
  await import('@/features/artifact/export-dialog')
const exportClient = await import('@/features/artifact/export-client')
const {
  buildHtmlForeignObjectSvg,
  sanitizeHtmlForCapture,
  collectLocalAssetRefs,
  measureHtmlLayoutWithDom,
  renderSvgToPngBase64,
  renderChartToPngBase64,
  triggerBrowserDownload,
  base64ToBlob,
  planFullPageCaptureTiles,
  detectHorizontalOverflow,
  measureHtmlLayoutFromMarkup,
  buildHtmlLongScreenshotTiles,
  renderHtmlLongScreenshotToPngBase64,
  buildPaginatedPrintableHtml,
} = exportClient
const {
  buildDefaultPdfHtml,
  normalizePageBreaks,
  isExportPreviewFresh,
  requestFreshExportPreview,
} = await import('@/features/artifact/export-preview')
const { notifyArtifactDataChanged, subscribeArtifactDataChanged } = await import(
  '@/features/artifact/artifact-data-events'
)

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

beforeEach(() => {
  resetApi()
})

afterEach(() => {
  resetApi()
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
    const historyCalls: unknown[][] = []
    patchApi({
      componentHistory: (async (...args: unknown[]) => {
        historyCalls.push(args)
        return [{ question: '组件问题', answer: '组件回答', versionId: 'v-2' }]
      }) as never,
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
    expect(payload.pdfHtml).toContain('组件问题')
    expect(payload.pdfHtml).toContain('组件回答')
    expect(payload.pdfHtml).toContain('来源标题')
    expect(historyCalls.length).toBeGreaterThan(0)
    await screen.findByText('已导出至 C:/out/report.pdf')
    view.unmount()

    // chat history rejection is swallowed
    patchApi({
      componentHistory: (async () => {
        throw new Error('history fail')
      }) as never,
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
      await user.type(within(dialog).getByLabelText('保存位置'), 'C:/out/submit.md')
      await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
      await waitFor(() => expect(onExport).toHaveBeenCalledTimes(1))
      expect(onExport.mock.calls[0][0]).toMatchObject({
        mode: 'raw',
        targetPath: 'C:/out/submit.md',
        acknowledgeRawUntrusted: false,
        sourcesFormat: 'none',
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
      await user.type(within(dialog2).getByLabelText('保存位置'), 'C:/a.md')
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
      await user.type(within(dialog3).getByLabelText('保存位置'), 'C:/err.md')
      await user.click(within(dialog3).getByRole('button', { name: /确认导出/ }))
      await waitFor(() => expect(within(dialog3).getByRole('alert').textContent).toContain('导出写盘失败'))
      fail = false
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
      await user.type(within(dialog4).getByLabelText('保存位置'), 'C:/gone.md')
      view4.rerender(
        <ArtifactPanel
          {...makeProps({
            current: null,
            displayed: null,
            activeId: 'art-1',
            onExportArtifact: mock(async (input: ArtifactExportInput) => exportResult(input.mode)),
            onPickSavePath: mock(async () => ({ path: 'C:/x', overwriteConfirmed: false })),
          })}
        />,
      )
      await waitFor(() =>
        expect((within(dialog4).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(true),
      )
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

  it('reports missing export service, png on non-svg/chart and pdf on non-composition via dialog payloads', async () => {
    const user = userEvent.setup()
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
    await user.type(within(dialog2).getByLabelText('保存位置'), 'C:/bad.png')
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
    await user.type(within(dialog3).getByLabelText('保存位置'), 'C:/bad.pdf')
    ;(compDoc as { type: string }).type = 'image'
    await user.click(within(dialog3).getByRole('button', { name: /确认导出/ }))
    await waitFor(() =>
      expect(within(dialog3).getByRole('alert').textContent).toContain('PDF 导出仅适用于组合页面、演示文稿、Markdown 或 HTML 作品'),
    )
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


interface ExportCanvasHarnessOptions {
  imageMode?: 'load' | 'error'
  pngImageError?: boolean
  mode?: 'success' | 'no-context'
  contextNullFromCall?: number
  dataUrl?: string
  surfaceColor?: string
  bodyBackground?: string
}

function createExportCanvasHarness(options: ExportCanvasHarnessOptions = {}) {
  const originalImage = globalThis.Image
  const originalGetContext = HTMLCanvasElement.prototype.getContext
  const originalToDataURL = HTMLCanvasElement.prototype.toDataURL
  const originalCreateElement = document.createElement.bind(document)
  const originalSurface = document.documentElement.style.getPropertyValue('--color-surface')
  const originalBodyBackground = document.body.style.backgroundColor
  const images: Array<{
    decoding: string
    referrerPolicy: string
    onload: (() => void) | null
    onerror: (() => void) | null
    src: string
  }> = []
  const canvases: HTMLCanvasElement[] = []
  const drawCalls: unknown[][] = []
  const fillCalls: Array<{ style: string; args: number[] }> = []
  let contextCalls = 0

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
      images.push(this)
      queueMicrotask(() => {
        const fail =
          options.imageMode === 'error' ||
          (options.pngImageError === true && value.startsWith('data:image/png;base64,'))
        if (fail) this.onerror?.()
        else this.onload?.()
      })
    }
  }

  const ctx = {
    fillStyle: '',
    fillRect(...args: number[]) {
      fillCalls.push({ style: String(this.fillStyle), args })
    },
    drawImage(...args: unknown[]) {
      drawCalls.push(args)
    },
  }

  // @ts-expect-error test replacement for DOM Image
  globalThis.Image = MockImage
  HTMLCanvasElement.prototype.getContext = function getContext() {
    const callIndex = contextCalls
    contextCalls += 1
    if (options.mode === 'no-context') return null
    if (options.contextNullFromCall !== undefined && callIndex >= options.contextNullFromCall) return null
    return ctx as unknown as CanvasRenderingContext2D
  } as typeof HTMLCanvasElement.prototype.getContext
  HTMLCanvasElement.prototype.toDataURL = function toDataURL(this: HTMLCanvasElement) {
    canvases.push(this)
    return options.dataUrl ?? 'data:image/png;base64,aGVsbG8='
  }
  document.createElement = function patchedCreateElement(tag: string, opts?: ElementCreationOptions) {
    const el = originalCreateElement(tag, opts)
    if (tag.toLowerCase() === 'canvas') canvases.push(el as HTMLCanvasElement)
    return el
  } as typeof document.createElement

  if (options.surfaceColor) document.documentElement.style.setProperty('--color-surface', options.surfaceColor)
  else document.documentElement.style.removeProperty('--color-surface')
  document.body.style.backgroundColor = options.bodyBackground ?? ''

  return {
    images,
    canvases,
    drawCalls,
    fillCalls,
    restore: () => {
      globalThis.Image = originalImage
      HTMLCanvasElement.prototype.getContext = originalGetContext
      HTMLCanvasElement.prototype.toDataURL = originalToDataURL
      document.createElement = originalCreateElement
      if (originalSurface) document.documentElement.style.setProperty('--color-surface', originalSurface)
      else document.documentElement.style.removeProperty('--color-surface')
      document.body.style.backgroundColor = originalBodyBackground
    },
  }
}

function interceptGlobalTimeout(ms: number) {
  const original = globalThis.setTimeout
  const callbacks: Array<() => void> = []
  globalThis.setTimeout = ((
    fn: TimerHandler,
    timeout?: number,
    ...args: unknown[]
  ) => {
    if (timeout === ms && typeof fn === 'function') {
      callbacks.push(() => (fn as (...a: unknown[]) => void)(...args))
      return 424242 as unknown as ReturnType<typeof setTimeout>
    }
    return original(fn, timeout, ...args)
  }) as unknown as typeof setTimeout
  return {
    callbacks,
    run() {
      const fn = callbacks.shift()
      if (fn) fn()
    },
    restore() {
      globalThis.setTimeout = original
    },
  }
}

describe('export-client pure helpers coverage', () => {
  it('sanitizes capture HTML, builds foreignObject SVG with clamped sizes, and collects local asset refs', () => {
    const svg = buildHtmlForeignObjectSvg(
      '<div><script>alert(1)</script><p onclick="x()">ok</p></div>',
      0.2,
      99999,
    )
    expect(svg).toContain('width="1" height="4096"')
    expect(svg).not.toContain('<script')
    expect(buildHtmlForeignObjectSvg('<p>hi</p>', 390, 844)).toContain('width="390" height="844"')

    const raw =
      '<script>x</script><iframe src="e">fallback</iframe><object data="o">o</object>' +
      '<embed src="e"/><base href="/"><meta name="x"><link rel="x">' +
      '<div onload="a" onclick=\'b\' onmouseover=c>text</div>' +
      '<a href="javascript:alert(1)">a</a><img src=\'javascript:void(0)\'>'
    const clean = sanitizeHtmlForCapture(raw)
    expect(clean).not.toContain('<script')
    expect(clean).not.toContain('<iframe')
    expect(clean).not.toContain('<object')
    expect(clean).not.toContain('<embed')
    expect(clean).not.toContain('<base')
    expect(clean).not.toContain('<meta')
    expect(clean).not.toContain('<link')
    expect(clean).not.toContain('onload')
    expect(clean).not.toContain('onclick')
    expect(clean).not.toContain('onmouseover')
    expect(clean).toContain('href="about:blank"')
    expect(clean).toContain('src=\'about:blank\'')
    expect(clean).toContain('text')

    expect(collectLocalAssetRefs('')).toEqual([])
    const refs = collectLocalAssetRefs(
      '<img src=" assets/a.png "><img src="assets/a.png"><a href="#top"></a>' +
        '<img src="data:image/png;base64,AA"><img src="blob:abc">' +
        '<img src="https://example.com/a.png"><img src="//cdn.example.com/a.png">' +
        '<a href="docs/b.md">b</a>',
    )
    expect(refs).toEqual(['assets/a.png', 'docs/b.md'])
  })

  it('plans capture tiles, detects horizontal overflow and measures markup layout', () => {
    expect(planFullPageCaptureTiles({ width: 0.4, height: 844 }, 0.4, 4096)).toEqual({
      requiresTiling: false,
      totalHeight: 1,
      viewportWidth: 1,
      tiles: [{ y: 0, height: 1 }],
    })
    const tiled = planFullPageCaptureTiles({ width: 390, height: 844 }, 10000, 4096)
    expect(tiled.requiresTiling).toBe(true)
    expect(tiled.tiles).toEqual([
      { y: 0, height: 4096 },
      { y: 4096, height: 4096 },
      { y: 8192, height: 1808 },
    ])
    // maxSingleHeight smaller than viewport height is raised to viewport height.
    const maxHeightPlan = planFullPageCaptureTiles({ width: 390, height: 844 }, 2000, 100)
    expect(maxHeightPlan.tiles).toEqual([{ y: 0, height: 844 }, { y: 844, height: 844 }, { y: 1688, height: 312 }])

    expect(detectHorizontalOverflow(390, [])).toEqual([])
    expect(
      detectHorizontalOverflow(390, [
        { selector: '#ok', left: 0, right: 390, top: 0, height: 10 },
        { selector: '#over', left: 0, right: 410.126, top: 0, height: 10 },
      ]),
    ).toEqual([{ selector: '#over', left: 0, right: 410.126, top: 0, height: 10, overflowPx: 20.13 }])

    const html =
      '<div id="wide" style="min-width: 410px; height: 120px">wide</div>' +
      '<section class="card primary" style="width: 200px; min-height: 120px"></section>' +
      '<span class="zero" style="width: 30px; height: 0px"></span>' +
      '<p>plain</p>' +
      '<main style="width: 100px; height: 900px"></main>' +
      '<body style="height: 10px"></body>'
    const measured = measureHtmlLayoutFromMarkup(html, 390, 844)
    expect(measured.fullHeight).toBeGreaterThanOrEqual(900)
    expect(measured.elements.map((el) => el.selector).slice(0, 3)).toEqual([
      '#wide',
      'section.card',
      'span.zero',
    ])
    expect(measured.elements[3].selector.startsWith('main@')).toBe(true)
    expect(measured.elements[2]).toMatchObject({ right: 30, height: 40 })
    // Narrow viewport + repeated explicit heights exercises runningTop > fullHeight branch.
    const tallRunning = measureHtmlLayoutFromMarkup(
      '<div style="width: 100px; height: 120px"></div><div style="width: 100px; height: 120px"></div>',
      390,
      10,
    )
    expect(tallRunning.fullHeight).toBe(240)
    expect(measureHtmlLayoutFromMarkup('plain text', 390, 100).fullHeight).toBe(100)
  })

  it('measures HTML layout in DOM iframe success/fallback/error/timeout/removal-failure paths', async () => {
    const originalCreate = document.createElement.bind(document)
    let captured: HTMLIFrameElement | null = null
    document.createElement = function patchedCreateElement(tag: string, opts?: ElementCreationOptions) {
      const el = originalCreate(tag, opts)
      if (tag === 'iframe') captured = el as HTMLIFrameElement
      return el
    } as typeof document.createElement
    try {
      const rects: Record<string, { width: number; height: number; left: number; right: number; top: number }> = {
        a: { width: 10, height: 20, left: -1.234, right: 10.567, top: 2.2 },
        b: { width: 5, height: 5, left: 0, right: 5, top: 0 },
        c: { width: 1, height: 1, left: 0, right: 1, top: 0 },
      }
      const fakeElements = [
        { tagName: 'DIV', id: 'hero', classList: [], getBoundingClientRect: () => rects.a },
        { tagName: 'SPAN', id: '', classList: ['badge', 'x'], getBoundingClientRect: () => rects.b },
        { tagName: 'P', id: '', classList: [], getBoundingClientRect: () => rects.c },
        { tagName: 'I', id: '', classList: [], getBoundingClientRect: () => ({ width: 0, height: 0, left: 0, right: 0, top: 0 }) },
      ]
      const fakeDoc = {
        documentElement: { scrollHeight: 1000.2 },
        body: { scrollHeight: 1100.7 },
        querySelectorAll: () => fakeElements,
      }
      const promise = measureHtmlLayoutWithDom(
        '<div id="hero" style="height: 200px">x</div><script>x()</script>',
        390,
        844,
      )
      expect(captured).not.toBeNull()
      Object.defineProperty(captured!, 'contentDocument', { value: fakeDoc, configurable: true })
      captured!.remove = () => {
        throw new Error('remove failed')
      }
      captured!.onload?.(new Event('load'))
      const result = await promise
      expect(result.fullHeight).toBe(1101)
      expect(result.elements.map((el) => el.selector)).toEqual(['#hero', 'span.badge', 'p@2'])
      expect(result.elements[0]).toEqual({ selector: '#hero', left: -1.23, right: 10.57, top: 2.2, height: 20 })
      expect(captured!.isConnected).toBe(true)
      document.body.removeChild(captured!)

      // Null document / query failure / load error / timeout all fall back to markup measurement.
      const runFallbackCase = async (mode: 'nulldoc' | 'throw' | 'error' | 'timeout') => {
        captured = null
        const timers = mode === 'timeout' ? interceptGlobalTimeout(1500) : null
        const p = measureHtmlLayoutWithDom('<div style="height: 2000px">x</div>', 390, 844)
        const iframe = captured!
        try {
          if (mode === 'nulldoc') {
            Object.defineProperty(iframe, 'contentDocument', { value: null, configurable: true })
            iframe.onload?.(new Event('load'))
          } else if (mode === 'throw') {
            Object.defineProperty(iframe, 'contentDocument', {
              value: {
                documentElement: {},
                body: {},
                querySelectorAll: () => {
                  throw new Error('boom')
                },
              },
              configurable: true,
            })
            iframe.onload?.(new Event('load'))
          } else if (mode === 'error') {
            iframe.onerror?.(new Event('error'))
          } else {
            timers!.run()
          }
          const res = await p
          expect(res.fullHeight).toBe(2000)
        } finally {
          timers?.restore()
          if (iframe.isConnected) document.body.removeChild(iframe)
        }
      }
      await runFallbackCase('nulldoc')
      await runFallbackCase('throw')
      await runFallbackCase('error')
      await runFallbackCase('timeout')
    } finally {
      document.createElement = originalCreate
      if (captured?.isConnected) document.body.removeChild(captured)
    }

    // Headless branch when no document exists.
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'document')
    if (descriptor?.configurable) {
      Reflect.deleteProperty(globalThis, 'document')
      try {
        const headless = await measureHtmlLayoutWithDom('<div style="height: 1777px"></div>', 390, 844)
        expect(headless.fullHeight).toBe(1777)
      } finally {
        Object.defineProperty(globalThis, 'document', descriptor)
      }
    }
  })

  it('renders SVG to PNG with sanitization, clamping, background fallback and failures', async () => {
    const harness = createExportCanvasHarness({ surfaceColor: '#fafafa' })
    try {
      const svg =
        '<svg width="200" height="100" viewBox="0 0 200 100"><script>alert(1)</script><rect width="200" height="100"/></svg>'
      const b64 = await renderSvgToPngBase64(svg, 2)
      expect(b64).toBe('aGVsbG8=')
      expect(harness.images[0].decoding).toBe('sync')
      expect(harness.images[0].referrerPolicy).toBe('no-referrer')
      expect(harness.images[0].src.startsWith('data:image/svg+xml;base64,')).toBe(true)
      expect(harness.canvases[0].width).toBe(400)
      expect(harness.canvases[0].height).toBe(200)
      expect(harness.fillCalls[0].style).toBe('#fafafa')
      expect(harness.drawCalls.length).toBe(1)
    } finally {
      harness.restore()
    }

    const fallback = createExportCanvasHarness({ bodyBackground: 'rgb(1, 2, 3)' })
    try {
      await renderSvgToPngBase64('<svg width="4000" height="1000"><rect /></svg>', 2)
      expect(fallback.canvases[0].width).toBe(4096)
      expect(fallback.canvases[0].height).toBe(1024)
      expect(fallback.fillCalls[0].style).toBe('rgb(1, 2, 3)')
    } finally {
      fallback.restore()
    }

    const tall = createExportCanvasHarness()
    try {
      await renderSvgToPngBase64('<svg width="10" height="4000"><rect /></svg>', 2)
      expect(tall.canvases[0].width).toBe(10)
      expect(tall.canvases[0].height).toBe(4096)
      const before = tall.canvases.length
      await renderSvgToPngBase64('<svg width="1" height="100000"><rect /></svg>', 1)
      expect(tall.canvases[before].width).toBe(1)
      expect(tall.canvases[before].height).toBe(4096)
    } finally {
      tall.restore()
    }

    await expect(renderSvgToPngBase64('<div>not svg</div>')).rejects.toThrow('SVG 无法安全解析')

    const imageError = createExportCanvasHarness({ imageMode: 'error' })
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow('SVG 图像渲染失败')
    } finally {
      imageError.restore()
    }
    const noCtx = createExportCanvasHarness({ mode: 'no-context' })
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow('浏览器画布上下文不可用')
    } finally {
      noCtx.restore()
    }
    const badUrl = createExportCanvasHarness({ dataUrl: 'invalid-data' })
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow('无效的 PNG 数据')
    } finally {
      badUrl.restore()
    }

    const snapshotHarness = createExportCanvasHarness()
    const originalExec = RegExp.prototype.exec
    RegExp.prototype.exec = function patchedExec(this: RegExp, input: string) {
      if (this.source.includes('base64') && this.source.includes('svg')) return null
      return originalExec.call(this, input)
    } as typeof RegExp.prototype.exec
    try {
      await expect(renderSvgToPngBase64('<svg width="10" height="10"></svg>')).rejects.toThrow(
        'SVG 安全快照生成失败',
      )
    } finally {
      RegExp.prototype.exec = originalExec
      snapshotHarness.restore()
    }
  })

  it('renders chart spec through local ECharts and decodes PNG data URL', async () => {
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
      const spec = {
        schemaVersion: 1 as const,
        kind: 'line' as const,
        title: 'T',
        categories: ['A', 'B'],
        series: [{ name: 'S', values: [1, 2] }],
      }
      expect(await renderChartToPngBase64(spec, 300, 200, 1)).toBe('aGVsbG8=')
    } finally {
      HTMLCanvasElement.prototype.getContext = originalGetContext
      HTMLCanvasElement.prototype.toDataURL = originalToDataURL
      if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientWidth')
      if (originalClientHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalClientHeight)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
    }
  })

  it('downloads via browser anchor, revokes object URL and converts base64 to Blob', () => {
    const created: string[] = []
    const revoked: string[] = []
    const clicks: HTMLAnchorElement[] = []
    const originalCreate = URL.createObjectURL
    const originalRevoke = URL.revokeObjectURL
    const originalClick = HTMLAnchorElement.prototype.click
    URL.createObjectURL = () => {
      created.push('blob:mock-url')
      return 'blob:mock-url'
    }
    URL.revokeObjectURL = (url: string) => {
      revoked.push(url)
    }
    HTMLAnchorElement.prototype.click = function click(this: HTMLAnchorElement) {
      clicks.push(this)
    }
    const timers = interceptGlobalTimeout(1000)
    try {
      triggerBrowserDownload(new Blob(['x'], { type: 'text/plain' }), 'report.md')
      expect(created).toEqual(['blob:mock-url'])
      expect(clicks.length).toBe(1)
      expect(clicks[0].download).toBe('report.md')
      expect(clicks[0].rel).toBe('noopener noreferrer')
      expect(clicks[0].isConnected).toBe(false)
      timers.run()
      expect(revoked).toEqual(['blob:mock-url'])
    } finally {
      timers.restore()
      URL.createObjectURL = originalCreate
      URL.revokeObjectURL = originalRevoke
      HTMLAnchorElement.prototype.click = originalClick
    }

    const blob = base64ToBlob('aGVsbG8=', 'text/plain')
    expect(blob.type).toBe('text/plain')
    expect(blob.size).toBe(5)
    const empty = base64ToBlob('', 'image/png')
    expect(empty.size).toBe(0)
  })

  it('builds long screenshot tiles and renders single, stitched, tiled and failing PNG results', async () => {
    const html = '<div style="width: 390px;height: 1200px"><script>x()</script><p>tail</p></div>'
    const singleBuilt = buildHtmlLongScreenshotTiles(html, { width: 390, height: 844 }, 1200)
    expect(singleBuilt.requiresTiling).toBe(false)
    expect(singleBuilt.tileSvgs.length).toBe(1)
    expect(singleBuilt.tileSvgs[0]).not.toContain('<script')
    expect(singleBuilt.tileSvgs[0]).toContain('tail')

    expect(() =>
      buildHtmlLongScreenshotTiles(html, { width: 390, height: 844 }, 10000, { maxSingleHeight: 4096 }),
    ).toThrow(/分片|超限/)
    const tiledBuilt = buildHtmlLongScreenshotTiles(html, { width: 390, height: 844 }, 10000, {
      maxSingleHeight: 4096,
      allowTiled: true,
    })
    expect(tiledBuilt.requiresTiling).toBe(true)
    expect(tiledBuilt.tileSvgs.length).toBe(3)
    expect(tiledBuilt.tileSvgs[2]).toContain('translateY(-8192px)')

    const singleHarness = createExportCanvasHarness({ surfaceColor: '#fff' })
    try {
      const result = await renderHtmlLongScreenshotToPngBase64(html, { width: 390, height: 844 }, 1200)
      expect(result.tiled).toBe(false)
      expect(result.tiledWarning).toBeNull()
      expect(result.pngBase64).toBe('aGVsbG8=')
      expect(result.pngTilesBase64).toEqual(['aGVsbG8='])
      expect(singleHarness.fillCalls[0].style).toBe('#fff')
    } finally {
      singleHarness.restore()
    }

    const stitchHarness = createExportCanvasHarness()
    try {
      const result = await renderHtmlLongScreenshotToPngBase64(
        html,
        { width: 390, height: 844 },
        5000,
        { maxSingleHeight: 4096, allowTiled: true },
      )
      expect(result.tiled).toBe(true)
      expect(result.pngBase64).toBe('aGVsbG8=')
      expect(result.pngTilesBase64).toEqual([])
      expect(result.tiledWarning).toContain('拼接')
      expect(result.plan.tiles.length).toBe(2)
      expect(stitchHarness.images.length).toBe(4)
      expect(stitchHarness.drawCalls.length).toBe(4)
    } finally {
      stitchHarness.restore()
    }

    const tileListHarness = createExportCanvasHarness()
    try {
      const result = await renderHtmlLongScreenshotToPngBase64(
        html,
        { width: 4096, height: 4096 },
        16384,
        { maxSingleHeight: 4096, allowTiled: true },
      )
      expect(result.pngBase64).toBeNull()
      expect(result.pngTilesBase64.length).toBe(4)
      expect(result.tiledWarning).toContain('超出单画布安全上限')
    } finally {
      tileListHarness.restore()
    }

    const imageError = createExportCanvasHarness({ imageMode: 'error' })
    try {
      await expect(
        renderHtmlLongScreenshotToPngBase64(html, { width: 390, height: 844 }, 500),
      ).rejects.toThrow('HTML 离屏渲染失败')
    } finally {
      imageError.restore()
    }

    const stitchImageError = createExportCanvasHarness({ pngImageError: true })
    try {
      await expect(
        renderHtmlLongScreenshotToPngBase64(html, { width: 390, height: 844 }, 5000, {
          maxSingleHeight: 4096,
          allowTiled: true,
        }),
      ).rejects.toThrow('长图分片图像合成失败')
    } finally {
      stitchImageError.restore()
    }

    const noCtx = createExportCanvasHarness({ mode: 'no-context' })
    try {
      await expect(
        renderHtmlLongScreenshotToPngBase64(html, { width: 390, height: 844 }, 500),
      ).rejects.toThrow('浏览器画布上下文不可用')
    } finally {
      noCtx.restore()
    }

    const stitchNoCtx = createExportCanvasHarness({ contextNullFromCall: 2 })
    try {
      await expect(
        renderHtmlLongScreenshotToPngBase64(html, { width: 390, height: 844 }, 5000, {
          maxSingleHeight: 4096,
          allowTiled: true,
        }),
      ).rejects.toThrow('浏览器画布上下文不可用')
    } finally {
      stitchNoCtx.restore()
    }

    const badDataUrl = createExportCanvasHarness({ dataUrl: 'invalid-data' })
    try {
      await expect(
        renderHtmlLongScreenshotToPngBase64(html, { width: 390, height: 844 }, 500),
      ).rejects.toThrow('无效的 PNG 数据')
    } finally {
      badDataUrl.restore()
    }
  })

  it('builds paginated printable HTML for slides, markdown and HTML with comments/scripts/void tags', () => {
    const slidesDoc = {
      type: 'slides' as const,
      title: 'A&B<"题">',
      content: JSON.stringify({
        slideIds: ['p2', 'missing', 'p1'],
        pages: [
          { id: 'p1', title: '第一<页>', shapes: [{ text: '文本 & "引号"' }, { text: '' }] },
          { id: 'p2', shapes: [] },
        ],
      }),
    }
    const slides = buildPaginatedPrintableHtml(slidesDoc, [800, 0, 800, Number.NaN])
    expect(slides.pageCount).toBe(2)
    expect(slides.html).toContain('data-slide-index="1"')
    expect(slides.html).toContain('幻灯片 1')
    expect(slides.html).toContain('&lt;页&gt;')
    expect(slides.html).toContain('&amp;')
    expect(slides.html).toContain('&quot;')
    expect(slides.html).toContain('A&amp;B&lt;&quot;题&quot;&gt;')

    const slideFallback = buildPaginatedPrintableHtml(
      {
        type: 'slides',
        title: 'Deck',
        content: JSON.stringify({ slides: [{ title: 'S1', body: 'Body' }, { body: '' }] }),
      },
      [],
    )
    expect(slideFallback.pageCount).toBe(2)
    expect(slideFallback.html).toContain('<h1>S1</h1><p>Body</p>')
    expect(slideFallback.html).toContain('幻灯片 2')
    expect(slideFallback.html).toContain('break-after:page')

    const rawPages = buildPaginatedPrintableHtml(
      {
        type: 'slides',
        title: 'Deck',
        content: JSON.stringify({ pages: [{ id: 'only', title: 'Only', shapes: [] }] }),
      },
      [],
    )
    expect(rawPages.pageCount).toBe(1)
    expect(rawPages.html).toContain('<h1>Only</h1>')
    expect(rawPages.html).not.toContain('break-after:page')
    const emptyDeck = buildPaginatedPrintableHtml({ type: 'slides', title: 'Empty', content: '{}' }, [])
    expect(emptyDeck.pageCount).toBe(1)

    const markdown = buildPaginatedPrintableHtml(
      { type: 'markdown', title: 'MD', content: 'line1\nline2\nline3\nline4' },
      [24, 30, 48, 1000],
    )
    expect(markdown.pageCount).toBe(5)
    expect(markdown.html).toContain('data-page-break="24"')
    expect(markdown.html).toContain('data-page-break="30"')
    expect(markdown.html).toContain('data-page-break="1000"')
    expect(markdown.html).toContain('white-space:pre-wrap')
    const emptyMarkdown = buildPaginatedPrintableHtml(
      { type: 'markdown', title: 'EmptyMD', content: '' },
      [],
    )
    expect(emptyMarkdown.pageCount).toBe(1)

    const complexHtml =
      '<!doctype html><!-- comment --><style>.a{height:100px}</style>' +
      '<div id="a" style="height:100px"><span style="height:50px">x</span></div>' +
      '<img src="a.png"><br><div/><p>hello &amp; world</p>' +
      '<script>var a=1</script><div>tail text</div>'
    const htmlDoc = buildPaginatedPrintableHtml(
      { type: 'html', title: 'HTML', content: complexHtml },
      [50, 60, 250, 10000],
    )
    expect(htmlDoc.pageCount).toBe(5)
    expect(htmlDoc.html).toContain('data-page-break="50"')
    expect(htmlDoc.html).toContain('data-page-break="60"')
    expect(htmlDoc.html).toContain('data-page-break="10000"')
    expect(htmlDoc.html).not.toContain('<script')

    const unclosedStyle = buildPaginatedPrintableHtml(
      { type: 'html', title: 'Unclosed', content: '<style>.x{height:10px}' },
      [20],
    )
    expect(unclosedStyle.html).toContain('<style>')
    const unclosedComment = buildPaginatedPrintableHtml(
      { type: 'html', title: 'Comment', content: '<!-- never closed' },
      [20],
    )
    expect(unclosedComment.pageCount).toBe(2)
    const missingGt = buildPaginatedPrintableHtml(
      { type: 'html', title: 'NoGt', content: '<div' },
      [20],
    )
    expect(missingGt.html).toContain('<div')
    const plain = buildPaginatedPrintableHtml(
      { type: 'html', title: 'Plain', content: 'plain text no tags' },
      [],
    )
    expect(plain.html).toContain('plain text no tags')
    const emptyHtml = buildPaginatedPrintableHtml({ type: 'html', title: 'Empty', content: '' }, [])
    expect(emptyHtml.html).toContain('<body></body>')
    const voidBlocks = buildPaginatedPrintableHtml(
      { type: 'html', title: 'Void', content: '<br><div style="min-height:30px"></div>' },
      [10, 20],
    )
    expect(voidBlocks.html).toContain('data-page-break="10"')
  })
})


describe('export-preview and artifact-data-events coverage', () => {
  function makePreview(overrides: Partial<ArtifactExportPreview> = {}): ArtifactExportPreview {
    return {
      artifactId: 'art-1',
      versionId: 'v-2',
      mode: 'pdf',
      pageBreaks: [800],
      pageCount: 2,
      manifest: [],
      digest: 'digest-v2',
      hasInlineScripts: false,
      missingImages: [],
      externalLinks: [],
      ...overrides,
    }
  }

  it('builds default PDF HTML for composition, slides, html, markdown and rejects invalid/unsupported types', async () => {
    const compDoc = makeDoc({
      type: 'composition',
      title: '组合',
      content: JSON.stringify({
        schemaVersion: 1,
        root: { id: 'page', type: 'Page', title: '标题', children: [{ id: 't', type: 'Text', text: '正文' }] },
      }),
    })
    const compHtml = await buildDefaultPdfHtml({ ...compDoc, versionNumber: 3 }, [800])
    expect(compHtml).toContain('组合')
    const compDefaultVersion = await buildDefaultPdfHtml(
      { type: 'composition', title: '组合', content: compDoc.content },
      [],
    )
    expect(compDefaultVersion).toContain('组合')
    await expect(
      buildDefaultPdfHtml({ type: 'composition', title: '坏', content: '{}' }, []),
    ).rejects.toThrow('组合页面配置校验失败')

    const html = await buildDefaultPdfHtml(
      { type: 'html', title: '网页', content: '<div style="height:100px">x</div>' },
      [50],
    )
    expect(html).toContain('data-page-break="50"')
    const markdown = await buildDefaultPdfHtml(
      { type: 'markdown', title: '文档', content: 'a\nb' },
      [],
    )
    expect(markdown).toContain('white-space:pre-wrap')
    const slides = await buildDefaultPdfHtml(
      {
        type: 'slides',
        title: '幻灯片',
        content: JSON.stringify({ pages: [{ id: 'p1', title: '第一页', shapes: [] }] }),
      },
      [],
    )
    expect(slides).toContain('第一页')
    await expect(
      buildDefaultPdfHtml({ type: 'chart', title: '图表', content: '{}' }, []),
    ).rejects.toThrow('PDF 导出仅适用于组合页面、演示文稿、Markdown 或 HTML 作品')
  })

  it('normalizes, dedupes and sorts page breaks including null-ish inputs', () => {
    expect(normalizePageBreaks(null)).toEqual([])
    expect(normalizePageBreaks(undefined)).toEqual([])
    expect(normalizePageBreaks([1600, 0, 800, 1600, -1, Number.NaN, Number.POSITIVE_INFINITY])).toEqual([
      800,
      1600,
    ])
  })

  it('checks export preview freshness across artifact, mode, digest and pagination branches', () => {
    const preview = makePreview({ pageBreaks: [1600, 800, 800] })
    expect(isExportPreviewFresh(null, 'v-2')).toBe(false)
    expect(isExportPreviewFresh(preview, null)).toBe(false)
    expect(isExportPreviewFresh(preview, '')).toBe(false)
    expect(isExportPreviewFresh(preview, 'v-1')).toBe(false)
    expect(isExportPreviewFresh(makePreview({ digest: undefined as unknown as string }), 'v-2')).toBe(false)
    expect(isExportPreviewFresh(makePreview({ digest: '   ' }), 'v-2')).toBe(false)
    expect(isExportPreviewFresh(preview, 'v-2')).toBe(true)
    expect(
      isExportPreviewFresh(preview, 'v-2', { artifactId: 'other', mode: 'pdf', pageBreaks: [800, 1600] }),
    ).toBe(false)
    expect(isExportPreviewFresh(preview, 'v-2', { artifactId: 'art-1', mode: 'raw' })).toBe(false)
    expect(isExportPreviewFresh(preview, 'v-2', { artifactId: 'art-1', mode: 'pdf', pageBreaks: [800, 1200] })).toBe(false)
    expect(isExportPreviewFresh(preview, 'v-2', { artifactId: 'art-1', mode: 'pdf', pageBreaks: [1600, 800] })).toBe(true)
    expect(
      isExportPreviewFresh(makePreview({ pageBreaks: [800, 1200] }), 'v-2', { pageBreaks: [800] }),
    ).toBe(false)
  })

  it('requests fresh export previews with local paths, pdf HTML overrides/defaults and rejects bad responses', async () => {
    const calls: unknown[][] = []
    const client = {
      artifactExportPreview: async (...args: unknown[]) => {
        calls.push(args)
        return makePreview({ mode: 'raw', pageBreaks: [], digest: 'fresh-digest' })
      },
    }
    const doc = makeDoc({ type: 'markdown', title: 'Export Doc', content: '<img src="assets/logo.png">' })
    const preview = await requestFreshExportPreview(client as never, doc, 'raw', [0, 800, 800])
    expect(preview.digest).toBe('fresh-digest')
    expect(calls[0]).toEqual([
      'conv-1',
      'art-1',
      'raw',
      'v-2',
      [800],
      ['assets/logo.png'],
      null,
    ])

    const pdfCalls: unknown[][] = []
    const pdfClient = {
      artifactExportPreview: async (...args: unknown[]) => {
        pdfCalls.push(args)
        return makePreview({ mode: 'pdf', pageBreaks: [800], digest: 'pdf-digest' })
      },
    }
    const override = await requestFreshExportPreview(pdfClient as never, doc, 'pdf', null, '<html>override</html>')
    expect(override.digest).toBe('pdf-digest')
    expect(pdfCalls[0][6]).toBe('<html>override</html>')
    expect(pdfCalls[0][4]).toEqual([])

    const defaultPdfCalls: unknown[][] = []
    const defaultClient = {
      artifactExportPreview: async (...args: unknown[]) => {
        defaultPdfCalls.push(args)
        return makePreview({ mode: 'pdf', pageBreaks: [800], digest: 'default-digest' })
      },
    }
    const fallbackDoc = {
      id: 'art-1',
      conversationId: 'conv-1',
      versionId: 'v-2',
      content: '<div style="height: 200px">x</div>',
    }
    await requestFreshExportPreview(defaultClient as never, fallbackDoc as never, 'pdf', [0, 800], '   ')
    expect(String(defaultPdfCalls[0][6])).toContain('data-page-break="800"')

    const failureCases: Array<Record<string, unknown>> = [
      { preview: null },
      { preview: makePreview({ artifactId: 'other' }) },
      { preview: makePreview({ versionId: 'v-old' }) },
      { preview: makePreview({ mode: 'raw' }) },
      { preview: makePreview({ digest: '' }) },
      { preview: makePreview({ digest: '   ' }) },
    ]
    for (const failure of failureCases) {
      const badClient = {
        artifactExportPreview: async () => failure.preview,
      }
      await expect(
        requestFreshExportPreview(badClient as never, doc, 'pdf', [], '<html>x</html>'),
      ).rejects.toThrow('导出预览摘要已过期或作品版本已变化，请重新预检后再导出')
    }
    const throwingDoc = { id: 'art-1', conversationId: 'conv-1', versionId: 'v-2', type: 'composition', content: '{}' }
    await expect(
      requestFreshExportPreview(defaultClient as never, throwingDoc, 'pdf', [], null),
    ).rejects.toThrow('组合页面配置校验失败')
  })

  it('notifies artifact data listeners, isolates listener failures and unsubscribes cleanly', () => {
    const seen: string[] = []
    const unsubscribeBad = subscribeArtifactDataChanged(() => {
      throw new Error('listener crash')
    })
    const unsubscribeGood = subscribeArtifactDataChanged((detail) => {
      seen.push(`${detail.kind}:${detail.datasetArtifactId ?? detail.artifactId ?? ''}`)
    })
    try {
      notifyArtifactDataChanged({ kind: 'datasetUpdated', datasetArtifactId: 'sheet-1' })
      notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'chart-1' })
      expect(seen).toEqual(['datasetUpdated:sheet-1', 'artifactUpdated:chart-1'])
      unsubscribeGood()
      notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'chart-2' })
      expect(seen).toEqual(['datasetUpdated:sheet-1', 'artifactUpdated:chart-1'])
    } finally {
      unsubscribeBad()
      unsubscribeGood()
    }
  })
})

const dialogBaseProps = {
  open: true,
  draftDirty: false,
  exporting: false,
  error: null,
  lastResult: null,
}

async function waitDialogPreview(dialog: HTMLElement) {
  await waitFor(() => {
    expect(within(dialog).queryByText('正在生成当前版本的导出预检…')).toBeNull()
  })
}

describe('ExportDialog pure helper and component coverage', () => {
  it('supports modes, picks default modes/extensions and builds suggested export file names', () => {
    expect(exportDialogSupportsMode('composition', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('composition', 'raw')).toBe(true)
    expect(exportDialogSupportsMode('html', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('slides', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('markdown', 'pdf')).toBe(true)
    expect(exportDialogSupportsMode('code', 'pdf')).toBe(false)
    expect(exportDialogSupportsMode('svg', 'png')).toBe(true)
    expect(exportDialogSupportsMode('chart', 'png')).toBe(true)
    expect(exportDialogSupportsMode('html', 'png')).toBe(true)
    expect(exportDialogSupportsMode('image', 'png')).toBe(true)
    expect(exportDialogSupportsMode('markdown', 'png')).toBe(false)
    expect(exportDialogSupportsMode('html', 'safeStatic')).toBe(true)
    expect(exportDialogSupportsMode('svg', 'safeStatic')).toBe(true)
    expect(exportDialogSupportsMode('markdown', 'safeStatic')).toBe(false)
    expect(exportDialogSupportsMode('html', 'zip')).toBe(true)
    expect(exportDialogSupportsMode('svg', 'zip')).toBe(true)
    expect(exportDialogSupportsMode('markdown', 'zip')).toBe(true)
    expect(exportDialogSupportsMode('chart', 'zip')).toBe(false)
    expect(exportDialogSupportsMode('slides', 'pptx')).toBe(true)
    expect(exportDialogSupportsMode('html', 'pptx')).toBe(false)
    expect(exportDialogSupportsMode('chart', 'raw')).toBe(true)
    expect(exportDialogSupportsMode('chart', 'unknown' as ArtifactExportMode)).toBe(false)

    expect(defaultExportModeForType('composition')).toBe('pdf')
    expect(defaultExportModeForType('slides')).toBe('pptx')
    expect(defaultExportModeForType('image')).toBe('png')
    expect(defaultExportModeForType('html')).toBe('safeStatic')
    expect(defaultExportModeForType('svg')).toBe('safeStatic')
    expect(defaultExportModeForType('markdown')).toBe('raw')
    expect(defaultExportModeForType('code')).toBe('raw')

    expect(defaultExtForMode('markdown', 'pdf', 'md')).toBe('pdf')
    expect(defaultExtForMode('markdown', 'raw', 'md')).toBe('md')
    expect(defaultExtForMode('composition', 'raw')).toBe('json')
    expect(defaultExtForMode('slides', 'pptx')).toBe('pptx')
    expect(defaultExtForMode('svg', 'pptx')).toBe('pptx')
    expect(defaultExtForMode('markdown', 'png')).toBe('png')
    expect(defaultExtForMode('markdown', 'zip')).toBe('zip')
    expect(defaultExtForMode('html', 'raw')).toBe('html')
    expect(defaultExtForMode('svg', 'raw')).toBe('svg')
    expect(defaultExtForMode('chart', 'raw')).toBe('json')
    expect(defaultExtForMode('image', 'raw')).toBe('png')
    expect(defaultExtForMode('sheet', 'raw')).toBe('csv')
    expect(defaultExtForMode('slides', 'raw')).toBe('pptx')
    expect(defaultExtForMode('code', 'raw', 'TypeScript')).toBe('ts')
    expect(defaultExtForMode('code', 'raw', 'TSX')).toBe('tsx')
    expect(defaultExtForMode('code', 'raw', 'JavaScript')).toBe('js')
    expect(defaultExtForMode('code', 'raw', 'JSX')).toBe('jsx')
    expect(defaultExtForMode('code', 'raw', 'Python')).toBe('py')
    expect(defaultExtForMode('code', 'raw', 'Rust')).toBe('rs')
    expect(defaultExtForMode('code', 'raw', 'sql')).toBe('sql')
    expect(defaultExtForMode('code', 'raw', 'json')).toBe('json')
    expect(defaultExtForMode('code', 'raw', 'css')).toBe('css')
    expect(defaultExtForMode('code', 'raw', 'yaml')).toBe('yaml')
    expect(defaultExtForMode('code', 'raw', 'yml')).toBe('yaml')
    expect(defaultExtForMode('code', 'raw', 'toml')).toBe('toml')
    expect(defaultExtForMode('code', 'raw', 'bash')).toBe('sh')
    expect(defaultExtForMode('code', 'raw', 'ps1')).toBe('ps1')
    expect(defaultExtForMode('code', 'raw', 'go')).toBe('go')
    expect(defaultExtForMode('code', 'raw', 'java')).toBe('java')
    expect(defaultExtForMode('code', 'raw', 'c')).toBe('c')
    expect(defaultExtForMode('code', 'raw', 'cpp')).toBe('cpp')
    expect(defaultExtForMode('code', 'raw', 'unknown')).toBe('txt')
    expect(defaultExtForMode('code', 'raw', null)).toBe('txt')

    expect(suggestedExportFileName(makeDoc({ type: 'html', title: '页', versionNumber: 3 }), 'safeStatic')).toBe(
      '页-v3-safe.html',
    )
    expect(suggestedExportFileName(makeDoc({ type: 'svg', title: '图', versionNumber: 2 }), 'safeStatic')).toBe(
      '图-v2-safe.svg',
    )
    expect(
      suggestedExportFileName(makeDoc({ type: 'markdown', title: '文', versionNumber: 2 }), 'safeStatic' as ArtifactExportMode),
    ).toBe('文-v2.md')
  })

  it('renders type-specific mode options, preview manifest/page breaks and default/custom PDF HTML', async () => {
    const user = userEvent.setup()
    const calls: unknown[][] = []
    patchApi({
      artifactExportPreview: (async (...args: unknown[]) => {
        calls.push(args)
        const [conversationId, artifactId, mode, versionId, pageBreaks] = args
        void conversationId
        return {
          artifactId,
          versionId,
          mode,
          pageBreaks: pageBreaks ?? [],
          pageCount: (Array.isArray(pageBreaks) ? pageBreaks.length : 0) + 1,
          manifest: [
            { kind: 'inlineScript', detail: '包含内联脚本', severity: 'warning' },
            { kind: 'externalLink', detail: '外链资源：https://x', severity: 'warning' },
          ],
          digest: 'abcdef1234567890',
          hasInlineScripts: true,
          missingImages: [],
          externalLinks: ['https://x'],
        }
      }) as never,
    })

    const slidesView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({
          type: 'slides',
          title: '演示',
          content: JSON.stringify({ pages: [{ id: 'p1', title: 'P1', shapes: [] }] }),
        })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    let dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect((within(dialog).getByRole('radio', { name: /可编辑演示文稿/ }) as HTMLInputElement).checked).toBe(true)
    expect(within(dialog).queryByRole('radio', { name: /离线便携 ZIP/ })).toBeNull()
    expect(within(dialog).queryByRole('radio', { name: /安全静态副本/ })).toBeNull()
    expect(within(dialog).queryByRole('radio', { name: /PNG 长图/ })).toBeNull()
    await user.click(within(dialog).getByRole('radio', { name: /PDF 文档/ }))
    await waitDialogPreview(dialog)
    expect(dialog.textContent).toContain('导出预检 · 预计 1 页')
    expect(dialog.textContent).toContain('摘要 abcdef123456')
    expect(dialog.textContent).toContain('包含内联脚本')
    expect(dialog.textContent).toContain('外链资源：https://x')
    await user.click(within(dialog).getByRole('radio', { name: /原始文件/ }))
    await waitDialogPreview(dialog)
    expect(calls.some((call) => call[2] === 'raw')).toBe(true)
    slidesView.unmount()

    const mdView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({ type: 'markdown', title: '文档', content: 'a\nb' })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('导出为 Markdown 文件。')
    expect(within(dialog).getByRole('radio', { name: /离线便携 ZIP/ })).toBeTruthy()
    expect(within(dialog).getByRole('radio', { name: /PDF 文档/ })).toBeTruthy()
    expect(within(dialog).queryByRole('radio', { name: /PNG 长图/ })).toBeNull()
    await user.click(within(dialog).getByRole('radio', { name: /PDF 文档/ }))
    await waitDialogPreview(dialog)
    const pageBreakInputs = within(dialog).getAllByRole('textbox', { name: /分页位置/ })
    expect(pageBreakInputs.length).toBe(1)
    fireEvent.change(pageBreakInputs[0], { target: { value: '800, 0, bad, 1600' } })
    await waitFor(() => {
      expect(calls.some((call) => Array.isArray(call[4]) && call[4].join(',') === '800,1600')).toBe(true)
    })
    await waitDialogPreview(dialog)
    mdView.unmount()

    const customBuild = mock(async () => '<html>custom-pdf</html>')
    const customView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({ type: 'markdown', title: '文档', content: 'x' })}
        initialMode="pdf"
        buildPdfHtml={customBuild}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await waitFor(() => expect(customBuild).toHaveBeenCalled())
    await waitDialogPreview(dialog)
    customView.unmount()

    const chartView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({ type: 'chart', title: '图表', content: '{}' })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('导出为 JSON 文件。')
    expect(within(dialog).getByRole('radio', { name: /PNG 长图/ })).toBeTruthy()
    expect(within(dialog).queryByRole('radio', { name: /安全静态副本/ })).toBeNull()
    chartView.unmount()

    const imageView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({ type: 'image', title: '图片', content: '{}' })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect((within(dialog).getByRole('radio', { name: /PNG 长图/ }) as HTMLInputElement).checked).toBe(true)
    expect(within(dialog).getByRole('radio', { name: /原始文件/ })).toBeTruthy()
    imageView.unmount()

    const codeView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({ type: 'code', title: '代码', content: 'const x = 1', language: 'ts' })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('导出为源码文件。')
    codeView.unmount()

    const htmlView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({ type: 'html', title: '网页', content: '<h1>ok</h1>' })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect((within(dialog).getByRole('radio', { name: /安全静态副本/ }) as HTMLInputElement).checked).toBe(true)
    expect(dialog.textContent).toContain('保留原始代码，打开前请确认内容可信。')
    expect(within(dialog).getByRole('radio', { name: /离线便携 ZIP/ })).toBeTruthy()
    await user.click(within(dialog).getByRole('radio', { name: /原始文件/ }))
    expect(within(dialog).getByRole('checkbox', { name: /我了解原始文件未经过滤/ })).toBeTruthy()
    htmlView.unmount()

    const compView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({
          type: 'composition',
          title: '组合',
          versionNumber: 4,
          content: JSON.stringify({ schemaVersion: 1, root: { id: 'p', type: 'Page', children: [] } }),
        })}
        initialMode="raw"
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect((within(dialog).getByRole('radio', { name: /PDF 文档/ }) as HTMLInputElement).checked).toBe(true)
    expect(within(dialog).queryByRole('radio', { name: /原始文件/ })).toBeNull()
    await waitDialogPreview(dialog)
    compView.unmount()
  })

  it('shows loading/error/retry/stale/cancelled preview states and Escape/backdrop/buttons close', async () => {
    const user = userEvent.setup()
    let resolvePreview!: (value: ArtifactExportPreview) => void
    patchApi({
      artifactExportPreview: (() =>
        new Promise<ArtifactExportPreview>((resolve) => {
          resolvePreview = resolve
        })) as never,
    })
    const doc = makeDoc({ type: 'markdown', title: '文档', content: '# x' })
    const view = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={mock(() => {})}
      />,
    )
    let dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(within(dialog).getByRole('status').textContent).toContain('正在生成当前版本的导出预检')
    await act(async () => {
      resolvePreview({
        artifactId: 'art-1',
        versionId: 'v-2',
        mode: 'raw',
        pageBreaks: [],
        pageCount: 1,
        manifest: [],
        digest: 'digest-ready',
        hasInlineScripts: false,
        missingImages: [],
        externalLinks: [],
      })
    })
    await waitDialogPreview(dialog)
    expect(dialog.textContent).toContain('导出预检 · 预计 1 页')
    view.unmount()

    // Error with retry success.
    let attempts = 0
    patchApi({
      artifactExportPreview: (async (...args: unknown[]) => {
        attempts += 1
        if (attempts === 1) throw new Error('预检失败一次')
        const [, artifactId, mode, versionId, pageBreaks] = args
        return {
          artifactId,
          versionId,
          mode,
          pageBreaks: pageBreaks ?? [],
          pageCount: 1,
          manifest: [],
          digest: 'digest-retry',
          hasInlineScripts: false,
          missingImages: [],
          externalLinks: [],
        }
      }) as never,
    })
    const errorView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await waitFor(() => expect(within(dialog).getByRole('alert').textContent).toContain('预检失败一次'))
    await user.click(within(dialog).getByRole('button', { name: '重新预检' }))
    await waitDialogPreview(dialog)
    expect(dialog.textContent).toContain('摘要 digest-retry')
    expect(attempts).toBe(2)
    errorView.unmount()

    // Non-Error rejection uses fallback message; cancellation ignores late responses.
    patchApi({
      artifactExportPreview: (async () => {
        throw 'preview-string-error'
      }) as never,
    })
    const stringErrorView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await waitFor(() => expect(within(dialog).getByRole('alert').textContent).toContain('导出预检失败，请重试'))
    stringErrorView.unmount()

    let lateResolve!: (value: ArtifactExportPreview) => void
    patchApi({
      artifactExportPreview: (() =>
        new Promise<ArtifactExportPreview>((resolve) => {
          lateResolve = resolve
        })) as never,
    })
    const cancelledView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    await screen.findByRole('dialog', { name: '导出作品' })
    cancelledView.unmount()
    await act(async () => {
      lateResolve({
        artifactId: 'art-1',
        versionId: 'v-2',
        mode: 'raw',
        pageBreaks: [],
        pageCount: 1,
        manifest: [],
        digest: 'late',
        hasInlineScripts: false,
        missingImages: [],
        externalLinks: [],
      })
    })

    // Stale preview warning via mutated same-reference artifact (effect deps unchanged).
    patchApi({
      artifactExportPreview: (async (...args: unknown[]) => {
        const [, artifactId, mode, versionId, pageBreaks] = args
        return {
          artifactId,
          versionId,
          mode,
          pageBreaks: pageBreaks ?? [],
          pageCount: 1,
          manifest: [],
          digest: 'digest-fresh',
          hasInlineScripts: false,
          missingImages: [],
          externalLinks: [],
        }
      }) as never,
    })
    const staleDoc = makeDoc({ type: 'markdown', title: '旧文档', content: 'x' })
    const staleProps = {
      ...dialogBaseProps,
      artifact: staleDoc,
      onSaveDraftFirst: mock(async () => true),
      onSubmit: mock(async () => {}),
      onClose: mock(() => {}),
    }
    const staleView = render(<ExportDialog {...staleProps} />)
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await waitDialogPreview(dialog)
    staleDoc.versionId = 'v-3'
    staleView.rerender(<ExportDialog {...staleProps} error="stale-check-error" />)
    await waitFor(() =>
      expect(within(dialog).getByText(/旧导出预览摘要已失效/)).toBeTruthy(),
    )
    expect(within(dialog).getByText('stale-check-error')).toBeTruthy()
    expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(true)
    staleView.unmount()

    // Escape closes when open; closed dialog ignores Escape.
    const onClose = mock(() => {})
    const closeView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={onClose}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onClose).toHaveBeenCalledTimes(1)
    const closeButton = within(dialog).getByRole('button', { name: '关闭导出窗口' })
    await user.click(closeButton)
    expect(onClose).toHaveBeenCalledTimes(2)
    await user.click(within(dialog).getByRole('button', { name: '关闭' }))
    expect(onClose).toHaveBeenCalledTimes(3)
    const backdrop = document.querySelector('[aria-hidden="true"].absolute.inset-0')
    expect(backdrop).toBeTruthy()
    fireEvent.click(backdrop!)
    expect(onClose).toHaveBeenCalledTimes(4)
    closeView.rerender(
      <ExportDialog
        {...dialogBaseProps}
        open={false}
        artifact={doc}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={onClose}
      />,
    )
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onClose).toHaveBeenCalledTimes(4)
    closeView.unmount()
  })

  it('handles unsaved decisions, path picker, source/overwrite controls, PDF submit and result/error rendering', async () => {
    const user = userEvent.setup()
    const onSubmit = mock(async (_payload: ExportSubmitPayload) => {})
    let resolveSave!: (ok: boolean) => void
    const onSaveDraftFirst = mock(
      () =>
        new Promise<boolean>((resolve) => {
          resolveSave = resolve
        }),
    )
    const onPickSavePath = mock(
      async (_name: string, _ext: string): Promise<ArtifactExportPathSelection | null> => null,
    )
    const doc = makeDoc({ type: 'markdown', title: '文档', versionNumber: 2, content: 'x' })
    const view = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        draftDirty
        onSaveDraftFirst={onSaveDraftFirst}
        onPickSavePath={onPickSavePath}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    let dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(within(dialog).getByText('当前编辑区有尚未保存的更改')).toBeTruthy()
    await user.click(within(dialog).getByRole('button', { name: '先保存再导出' }))
    expect(within(dialog).getByRole('button', { name: '保存中…' })).toBeTruthy()
    await act(async () => {
      resolveSave(false)
    })
    await waitFor(() =>
      expect(within(dialog).getByRole('button', { name: '先保存再导出' })).toBeTruthy(),
    )
    expect(within(dialog).getByText('当前编辑区有尚未保存的更改')).toBeTruthy()
    onSaveDraftFirst.mockImplementation(async () => true)
    await user.click(within(dialog).getByRole('button', { name: '先保存再导出' }))
    await waitFor(() => expect(within(dialog).queryByText('当前编辑区有尚未保存的更改')).toBeNull())

    await user.click(within(dialog).getByRole('button', { name: '选择位置…' }))
    await waitFor(() => expect(onPickSavePath).toHaveBeenCalledWith('文档-v2.md', 'md'))
    expect((within(dialog).getByLabelText('保存位置') as HTMLInputElement).value).toBe('')
    onPickSavePath.mockResolvedValue({ path: 'C:\\picked\\doc.md', overwriteConfirmed: true })
    await user.click(within(dialog).getByRole('button', { name: '选择位置…' }))
    await waitFor(() =>
      expect((within(dialog).getByLabelText('保存位置') as HTMLInputElement).value).toBe('C:\\picked\\doc.md'),
    )
    expect(
      (within(dialog).getByRole('checkbox', { name: '允许覆盖同名已有文件' }) as HTMLInputElement).checked,
    ).toBe(true)
    await user.click(within(dialog).getByRole('combobox', { name: '附带来源说明格式' }))
    const sourceList = await screen.findByRole('listbox', { name: '附带来源说明格式' })
    await user.click(within(sourceList).getByRole('option', { name: 'JSON 清单 (.sources.json)' }))

    // Switch to PDF to exercise pageBreak input, default PDF preview and PDF payload fields.
    await user.click(within(dialog).getByRole('radio', { name: /PDF 文档/ }))
    await waitDialogPreview(dialog)
    fireEvent.change(within(dialog).getByRole('textbox', { name: /分页位置/ }), {
      target: { value: '800, 0, 1600' },
    })
    await waitFor(() =>
      expect(within(dialog).getByRole('textbox', { name: /分页位置/ }).getAttribute('value')).toBe('800,1600'),
    )
    await waitDialogPreview(dialog)
    fireEvent.change(within(dialog).getByLabelText('保存位置'), { target: { value: '  C:\\out\\doc.pdf  ' } })
    await waitFor(() =>
      expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
    )
    await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1))
    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({
        mode: 'pdf',
        targetPath: 'C:\\out\\doc.pdf',
        allowOverwrite: true,
        sourcesFormat: 'json',
        acknowledgeRawUntrusted: false,
        pageBreaks: [800, 1600],
        previewDigest: expect.stringContaining('digest-'),
        pdfHtml: expect.stringContaining('data-page-break'),
      }),
    )

    const result = {
      path: 'C:\\out\\doc.pdf',
      bytesWritten: 2 * 1024 * 1024,
      sha256: 'a'.repeat(64),
      mode: 'pdf' as const,
      sidecarPath: 'C:\\out\\doc.sources.json',
      warnings: ['提示一'],
    }
    view.rerender(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        error="导出写盘失败"
        lastResult={result}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(within(dialog).getByText('导出写盘失败')).toBeTruthy()
    expect(dialog.textContent).toContain('导出完成')
    expect(dialog.textContent).toContain('附带来源文件：C:\\out\\doc.sources.json')
    expect(dialog.textContent).toContain('大小：2.00 MiB')
    expect(dialog.textContent).toContain('提示一')
    view.rerender(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        lastResult={{ ...result, bytesWritten: 512, sidecarPath: null, warnings: [] }}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('大小：512 B')
    view.rerender(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        lastResult={{ ...result, bytesWritten: 2048, sidecarPath: null, warnings: [] }}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={onSubmit}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect(dialog.textContent).toContain('大小：2.0 KiB')
    view.unmount()

    // Secondary unsaved choose-saved-version path; no path picker hides browse; exporting label.
    const secondaryView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={doc}
        draftDirty
        exporting
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await user.click(within(dialog).getByRole('button', { name: /导出已保存版本 v2/ }))
    expect(within(dialog).queryByText('当前编辑区有尚未保存的更改')).toBeNull()
    expect(within(dialog).queryByRole('button', { name: '选择位置…' })).toBeNull()
    expect(within(dialog).getByRole('button', { name: /导出中…/ })).toBeTruthy()
    secondaryView.unmount()
  })

  it('renders HTML PNG overflow/tiling warnings, requires tiling acknowledgement and submits allowTiled', async () => {
    const user = userEvent.setup()
    const timers = interceptGlobalTimeout(1500)
    const originalCreate = document.createElement.bind(document)
    document.createElement = function patchedCreateElement(tag: string, opts?: ElementCreationOptions) {
      const el = originalCreate(tag, opts)
      if (tag === 'iframe') {
        Object.defineProperty(el, 'contentDocument', { value: null, configurable: true })
      }
      return el
    } as typeof document.createElement
    try {
      const onSubmit = mock(async (_payload: ExportSubmitPayload) => {})
      const htmlDoc = makeDoc({
        type: 'html',
        title: '长页',
        content: '<div style="width: 500px; height: 5000px">长内容</div>',
      })
      const view = render(
        <ExportDialog
          {...dialogBaseProps}
          artifact={htmlDoc}
          initialMode="png"
          onSaveDraftFirst={mock(async () => true)}
          onSubmit={onSubmit}
          onClose={() => {}}
        />,
      )
      const dialog = await screen.findByRole('dialog', { name: '导出作品' })
      expect(dialog.textContent).toContain('横向溢出：')
      expect(dialog.textContent).toContain('超出视口 +110px')
      expect(dialog.textContent).toContain('页面总高 5000px 超出单图上限')
      await waitDialogPreview(dialog)
      await user.type(within(dialog).getByLabelText('保存位置'), 'C:/out/long.png')
      const submit = within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement
      expect(submit.disabled).toBe(true)
      const tilingCheckbox = within(dialog).getByRole('checkbox', { name: /分片完整合成至末行/ })
      await user.click(tilingCheckbox)
      expect((tilingCheckbox as HTMLInputElement).checked).toBe(true)
      await waitFor(() => expect(submit.disabled).toBe(false))
      await user.click(submit)
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1))
      expect(onSubmit.mock.calls[0][0]).toMatchObject({
        mode: 'png',
        allowTiledLongScreenshot: true,
        targetPath: 'C:/out/long.png',
      })
      view.unmount()
      // Let the pending DOM layout measurement resolve after unmount to exercise cancellation path.
      await waitFor(() => expect(timers.callbacks.length).toBeGreaterThan(0))
      timers.run()
      await act(async () => {
        await Promise.resolve()
        await Promise.resolve()
      })
    } finally {
      document.createElement = originalCreate
      timers.restore()
    }
  })
})


describe('ArtifactPanel tabs, split panes, subscriptions and custom types coverage', () => {
  function installMatchMedia(initialMatches: boolean) {
    const original = window.matchMedia
    let matches = initialMatches
    const listeners: Array<(event: MediaQueryListEvent) => void> = []
    const removed: Array<(event: MediaQueryListEvent) => void> = []
    window.matchMedia = ((query: string) => ({
      get matches() {
        return matches
      },
      media: query,
      onchange: null,
      addEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
        listeners.push(listener)
      },
      removeEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
        removed.push(listener)
      },
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    })) as unknown as typeof window.matchMedia
    return {
      listeners,
      removed,
      set(next: boolean) {
        matches = next
        for (const listener of [...listeners]) {
          listener({ matches: next, media: '(max-width: 1279px)' } as MediaQueryListEvent)
        }
      },
      restore() {
        window.matchMedia = original
      },
    }
  }

  function makeSlidesDoc(id: string, versionId = 'v-sec-1'): ArtifactDocument {
    return makeDoc({
      id,
      type: 'slides',
      title: '次栏幻灯片',
      versionId,
      versionNumber: 2,
      content: JSON.stringify({
        theme: 'editorial',
        pages: [
          { id: 's1', title: '第一页', shapes: [], notes: '备注', script: '' },
          { id: 's2', title: '第二页', shapes: [], notes: '', script: '' },
        ],
      }),
    })
  }

  it('loads/saves tab layout, reorders/pins/toggles split and reacts to artifact events', async () => {
    const user = userEvent.setup()
    const layout = {
      conversationId: 'conv-1',
      tabIds: ['art-1', 'art-2'],
      pinned: ['art-2'],
      split: true,
      activeId: 'art-1',
      expanded: true,
    }
    const saves: unknown[] = []
    let readCalls = 0
    patchApi({
      artifactTabsGet: (async () => layout) as never,
      artifactTabsSave: (async (next: unknown) => {
        saves.push(next)
        return next
      }) as never,
      artifactRead: (async (id: string, versionId: string | null = null) => {
        readCalls += 1
        return makeDoc({ id, versionId: versionId ?? 'v-second' })
      }) as never,
    })
    const onSelect = mock(() => {})
    const onRetryLoad = mock(() => {})
    const doc = makeDoc()
    const artifacts = [
      makeSummary({ id: 'art-1', title: '主作品' }),
      makeSummary({ id: 'art-2', title: '次作品' }),
    ]
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          artifacts,
          activeId: 'art-1',
          current: doc,
          displayed: doc,
          onSelect,
          onRetryLoad,
        })}
      />,
    )
    const tablist = await screen.findByRole('tablist', { name: '画布标签栏' })
    const aside = await screen.findByLabelText('并排次栏作品')
    expect(within(tablist).getByText('★ 次作品')).toBeTruthy()
    expect(within(aside).getByText('次作品')).toBeTruthy()
    await waitFor(() => expect(readCalls).toBeGreaterThanOrEqual(1))

    let tabs = within(tablist).getAllByRole('tab')
    // Active tab does nothing; inactive tab selects.
    await user.click(within(tabs[0]).getAllByRole('button')[0])
    expect(onSelect).not.toHaveBeenCalled()
    await user.click(within(tabs[1]).getAllByRole('button')[0])
    expect(onSelect).toHaveBeenCalledWith('art-2')

    // Pin art-1 and unpin art-2.
    await user.click(within(tabs[0]).getByRole('button', { name: '固定标签' }))
    await waitFor(() => expect(saves.length).toBeGreaterThan(0))
    expect((saves.at(-1) as { pinned: string[] }).pinned).toEqual(['art-2', 'art-1'])
    tabs = within(tablist).getAllByRole('tab')
    await user.click(within(tabs[1]).getByRole('button', { name: '取消固定标签' }))
    await waitFor(() =>
      expect((saves.at(-1) as { pinned: string[] }).pinned).toEqual(['art-1']),
    )

    // Move second tab left.
    tabs = within(tablist).getAllByRole('tab')
    await user.click(within(tabs[1]).getByRole('button', { name: '左移标签' }))
    await waitFor(() => expect((saves.at(-1) as { tabIds: string[] }).tabIds).toEqual(['art-2', 'art-1']))

    // Drag reorder with dataTransfer.
    tabs = within(tablist).getAllByRole('tab')
    const data = new Map<string, string>()
    const dataTransfer = {
      effectAllowed: '',
      setData: (type: string, value: string) => data.set(type, value),
      getData: (type: string) => data.get(type) ?? '',
    }
    fireEvent.dragStart(tabs[0], { dataTransfer })
    fireEvent.dragOver(tabs[1], { dataTransfer })
    fireEvent.drop(tabs[1], { dataTransfer })
    fireEvent.dragEnd(tabs[0], { dataTransfer })
    await waitFor(() => expect((saves.at(-1) as { tabIds: string[] }).tabIds).toEqual(['art-1', 'art-2']))
    // Drop with dragTabId fallback (no dataTransfer payload) keeps same id as no-op.
    fireEvent.dragStart(tabs[0], { dataTransfer })
    fireEvent.drop(tabs[1], { dataTransfer: { ...dataTransfer, getData: () => '' } })
    fireEvent.dragEnd(tabs[1], { dataTransfer })

    // Toggle split off/on and banner switch-to-primary button.
    await user.click(within(tablist).getByRole('button', { name: '退出并排' }))
    await waitFor(() => expect((saves.at(-1) as { split: boolean }).split).toBe(false))
    await waitFor(() => expect(screen.queryByLabelText('并排次栏作品')).toBeNull())
    await user.click(within(tablist).getByRole('button', { name: '并排对比' }))
    await waitFor(() => expect((saves.at(-1) as { split: boolean }).split).toBe(true))
    await screen.findByLabelText('并排次栏作品')
    await screen.findByRole('button', { name: '切换至主视图' })
    await user.click(screen.getByRole('button', { name: '切换至主视图' }))
    expect(onSelect).toHaveBeenCalledWith('art-2')

    // Collapse and expand tab strip from header.
    await user.click(screen.getByRole('button', { name: '收起画布标签栏' }))
    await waitFor(() => expect(screen.queryByRole('tablist', { name: '画布标签栏' })).toBeNull())
    expect((saves.at(-1) as { expanded: boolean }).expanded).toBe(false)
    await user.click(screen.getByRole('button', { name: '展开画布标签栏' }))
    await screen.findByRole('tablist', { name: '画布标签栏' })
    expect((saves.at(-1) as { expanded: boolean }).expanded).toBe(true)

    // Event subscriptions: ignore wrong kind/id, reload secondary and primary on updates.
    const beforeRead = readCalls
    notifyArtifactDataChanged({ kind: 'datasetUpdated', artifactId: 'art-2' })
    notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'other' })
    await act(async () => {
      await Promise.resolve()
    })
    expect(readCalls).toBe(beforeRead)
    notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'art-2' })
    await waitFor(() => expect(readCalls).toBe(beforeRead + 1))
    const retryBefore = onRetryLoad.mock.calls.length
    notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'art-1' })
    expect(onRetryLoad.mock.calls.length).toBe(retryBefore + 1)
    // Primary update with split active but active id changing triggers retry too.
    notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'art-1' })
    expect(onRetryLoad.mock.calls.length).toBe(retryBefore + 2)

    view.unmount()
    // Unsubscribed listeners no longer fire after unmount.
    const afterUnmountRead = readCalls
    notifyArtifactDataChanged({ kind: 'artifactUpdated', artifactId: 'art-2' })
    await act(async () => {
      await Promise.resolve()
    })
    expect(readCalls).toBe(afterUnmountRead)
  })

  it('handles tab layout errors, missing secondary artifacts, secondary read errors and loading cancellation', async () => {
    const user = userEvent.setup()
    patchApi({
      artifactTabsGet: (async () => {
        throw new Error('layout load failed')
      }) as never,
      artifactTabsSave: (async () => {
        throw new Error('layout save failed')
      }) as never,
    })
    const doc = makeDoc()
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          artifacts: [makeSummary({ id: 'art-1', title: '主作品' })],
          activeId: 'art-1',
          current: doc,
          displayed: doc,
        })}
      />,
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    // Expand with no conversation layout (persist still works with conversationId save failure swallowed).
    await user.click(screen.getByRole('button', { name: '展开画布标签栏' }))
    const tablist = await screen.findByRole('tablist', { name: '画布标签栏' })
    await user.click(within(tablist).getByRole('button', { name: '固定标签' }))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    view.unmount()

    // Missing secondary tab artifact with split enabled.
    const missingLayout = {
      conversationId: 'conv-1',
      tabIds: ['art-1', 'missing-tab'],
      pinned: ['missing-tab', 'art-1'],
      split: true,
      activeId: 'art-1',
      expanded: true,
    }
    patchApi({
      artifactTabsGet: (async () => missingLayout) as never,
      artifactTabsSave: (async (l: unknown) => l) as never,
    })
    const missingView = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          artifacts: [makeSummary({ id: 'art-1', title: '主作品' })],
          activeId: 'art-1',
          current: doc,
          displayed: doc,
        })}
      />,
    )
    const missingTabs = await screen.findByRole('tablist', { name: '画布标签栏' })
    expect(screen.getByText('次栏作品已删除，可点击标签关闭')).toBeTruthy()
    expect(within(missingTabs).getByText(/已缺失\(missin\)/)).toBeTruthy()
    await user.click(within(missingTabs).getByRole('button', { name: '关闭缺失标签' }))
    missingView.unmount()

    // Secondary read rejections: Error message and non-Error fallback.
    const splitLayout = {
      conversationId: 'conv-1',
      tabIds: ['art-1', 'art-2'],
      pinned: [],
      split: true,
      activeId: 'art-1',
      expanded: false,
    }
    patchApi({
      artifactTabsGet: (async () => splitLayout) as never,
      artifactRead: (async () => {
        throw new Error('次栏读取失败')
      }) as never,
    })
    const errView = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          artifacts: [
            makeSummary({ id: 'art-1', title: '主作品' }),
            makeSummary({ id: 'art-2', title: '次作品' }),
          ],
          activeId: 'art-1',
          current: doc,
          displayed: doc,
        })}
      />,
    )
    expect(await screen.findByText('次栏读取失败')).toBeTruthy()
    errView.unmount()

    patchApi({
      artifactTabsGet: (async () => splitLayout) as never,
      artifactRead: (async () => {
        throw '字符串次栏错误'
      }) as never,
    })
    const strErrView = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          artifacts: [
            makeSummary({ id: 'art-1', title: '主作品' }),
            makeSummary({ id: 'art-2', title: '次作品' }),
          ],
          activeId: 'art-1',
          current: doc,
          displayed: doc,
        })}
      />,
    )
    expect(await screen.findByText('次栏作品加载失败')).toBeTruthy()
    strErrView.unmount()

    let rejectLate!: (reason?: unknown) => void
    patchApi({
      artifactTabsGet: (async () => splitLayout) as never,
      artifactRead: (() =>
        new Promise((_resolve, reject) => {
          rejectLate = reject
        })) as never,
    })
    const pendingView = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          artifacts: [
            makeSummary({ id: 'art-1', title: '主作品' }),
            makeSummary({ id: 'art-2', title: '次作品' }),
          ],
          activeId: 'art-1',
          current: doc,
          displayed: doc,
        })}
      />,
    )
    const aside = await screen.findByLabelText('并排次栏作品')
    expect(within(aside).getByText('正在加载次栏作品…')).toBeTruthy()
    pendingView.unmount()
    await act(async () => {
      rejectLate(new Error('late failure'))
      await Promise.resolve()
    })
  })

  it('renders secondary slides pane with version updates, same-version reload and narrow viewport switch', async () => {
    const user = userEvent.setup()
    const media = installMatchMedia(true)
    try {
      const splitLayout = {
        conversationId: 'conv-1',
        tabIds: ['art-1', 'art-2'],
        pinned: [],
        split: true,
        activeId: 'art-1',
        expanded: false,
      }
      const secondaryDoc = makeSlidesDoc('art-2')
      const primaryDoc = makeDoc({ id: 'art-1', title: '主作品' })
      let readCalls = 0
      patchApi({
        artifactTabsGet: (async () => splitLayout) as never,
        artifactRead: (async () => {
          readCalls += 1
          return secondaryDoc
        }) as never,
        slidesRedoSinglePage: (async (_conv: string, id: string) => {
          readCalls += 0
          return makeSlidesDoc(id, 'v-sec-2')
        }) as never,
        slidesUpdatePage: (async (
          _conv: string,
          id: string,
          _baseVersion: string,
          current: { id: string; title?: string; notes?: string; script?: string },
          theme: string,
        ) =>
          makeDoc({
            ...secondaryDoc,
            id,
            title: '次栏幻灯片',
            versionId: 'v-sec-2',
            content: JSON.stringify({
              theme,
              pages: [
                { id: current.id, title: current.title ?? '第一页', shapes: [], notes: current.notes ?? '', script: current.script ?? '' },
                { id: 's2', title: '第二页', shapes: [], notes: '', script: '' },
              ],
            }),
          })) as never,
      })
      const view = render(
        <ArtifactPanel
          {...makeProps({
            conversationId: 'conv-1',
            artifacts: [
              makeSummary({ id: 'art-1', title: '主作品' }),
              makeSummary({ id: 'art-2', title: '次作品', type: 'slides' }),
            ],
            activeId: 'art-1',
            current: primaryDoc,
            displayed: primaryDoc,
          })}
        />,
      )
      const switchGroup = await screen.findByRole('group', { name: 'Narrow single-pane switch' })
      const secondaryButton = within(switchGroup).getByRole('button', { name: 'Secondary window' })
      const primaryButton = within(switchGroup).getByRole('button', { name: 'Main window' })
      await user.click(secondaryButton)
      expect(secondaryButton.getAttribute('aria-pressed')).toBe('true')
      await user.click(primaryButton)
      expect(primaryButton.getAttribute('aria-pressed')).toBe('true')
      await waitFor(() => expect(within(screen.getByLabelText('并排次栏作品')).getByLabelText('演示文稿主题')).toBeTruthy())

      // Redo updates splitDoc when version changes.
      await user.click(screen.getByRole('button', { name: /重做当前页/ }))
      await waitFor(() => {
        expect((screen.getByLabelText('并排次栏作品') as HTMLElement).textContent).toContain('次栏幻灯片')
      })
      // Theme change returns same version -> triggers secondary reload.
      const beforeReload = readCalls
      fireEvent.change(screen.getByLabelText('演示文稿主题'), { target: { value: 'minimal' } })
      await waitFor(() => expect(readCalls).toBeGreaterThan(beforeReload))

      // Media query change removes narrow switch when desktop.
      act(() => {
        media.set(false)
      })
      await waitFor(() =>
        expect(screen.queryByRole('group', { name: 'Narrow single-pane switch' })).toBeNull(),
      )
      act(() => {
        media.set(true)
      })
      await screen.findByRole('group', { name: 'Narrow single-pane switch' })
      view.unmount()
      expect(media.removed.length).toBeGreaterThan(0)
    } finally {
      media.restore()
    }
  })

  it('resolves active and secondary custom artifact type definitions and swallows list failures', async () => {
    const user = userEvent.setup()
    let listCalls = 0
    patchApi({
      customArtifactTypeList: (async () => {
        listCalls += 1
        return [
          {
            typeKey: 'brief',
            schemaVersion: 1,
            renderer: { layout: 'card', fields: ['name'] },
            exportModes: ['raw'],
            active: true,
          },
        ]
      }) as never,
    })
    const customDoc = makeDoc({
      id: 'art-custom',
      type: 'custom:brief' as never,
      title: '简报',
      content: JSON.stringify({ name: '内容' }),
    })
    const splitLayout = {
      conversationId: 'conv-1',
      tabIds: ['art-custom', 'art-secondary'],
      pinned: [],
      split: true,
      activeId: 'art-custom',
      expanded: false,
    }
    patchApi({
      artifactTabsGet: (async () => splitLayout) as never,
      artifactRead: (async (id: string) => {
        if (id === 'art-secondary') {
          return makeDoc({ id, type: 'custom:other' as never, content: '{}' })
        }
        return customDoc
      }) as never,
    })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          artifacts: [
            makeSummary({ id: 'art-custom', type: 'custom:brief' as never, title: '简报' }),
            makeSummary({ id: 'art-secondary', type: 'custom:other' as never, title: '次要' }),
          ],
          activeId: 'art-custom',
          current: customDoc,
          displayed: customDoc,
        })}
      />,
    )
    await waitFor(() => expect(listCalls).toBeGreaterThan(0))
    expect(await screen.findByText(/custom:brief/)).toBeTruthy()
    await waitFor(() =>
      expect(screen.getByLabelText('并排次栏作品').textContent).toContain('次要'),
    )
    view.unmount()

    // Rejected custom list is swallowed.
    patchApi({
      customArtifactTypeList: (async () => {
        throw new Error('custom list failed')
      }) as never,
      artifactTabsGet: (async (conversationId: string) => ({
        conversationId,
        tabIds: [],
        pinned: [],
        split: false,
        activeId: null,
        expanded: false,
      })) as never,
    })
    const normalDoc = makeDoc()
    const failureView = render(
      <ArtifactPanel {...makeProps({ current: normalDoc, displayed: normalDoc })} />,
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(screen.getByRole('region', { name: '作品展示页' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '关闭画布' }))
    failureView.unmount()
  })

  it('selects committed image artifacts via host override or default onSelect', async () => {
    const user = userEvent.setup()
    const imageDoc = makeDoc({
      id: 'art-img',
      type: 'image',
      title: '图片',
      content: JSON.stringify({ prompt: '猫', modelId: 'gpt-image-1', pngBase64: 'AAAA', width: 2, height: 2 }),
    })
    const committed = makeDoc({ id: 'art-new', type: 'image', title: '新图' })
    patchApi({
      imageCapabilitiesGet: (async () => ({
        inpaint: false,
        outpaint: false,
        crop: true,
        upscale: true,
        matting: false,
      })) as never,
      imageGenerateCandidates: (async () => ({
        candidates: [{ id: 'c1', index: 0, status: 'ready', seed: 1, pngBase64: 'BBBB' }],
        partialFailure: false,
      })) as never,
      imageCommitCandidate: (async () => committed) as never,
    })
    const onSelect = mock(() => {})
    const onSelectArtifact = mock(() => {})
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: imageDoc,
          displayed: imageDoc,
          artifacts: [makeSummary({ id: 'art-img', type: 'image', title: '图片' })],
          onSelect,
          onSelectArtifact,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '生成多候选' }))
    await screen.findByRole('button', { name: '采用候选 #1' })
    await user.click(screen.getByRole('button', { name: '采用候选 #1' }))
    await waitFor(() => expect(onSelectArtifact).toHaveBeenCalledWith(committed))
    expect(onSelect).not.toHaveBeenCalled()
    view.unmount()

    const view2 = render(
      <ArtifactPanel
        {...makeProps({
          current: imageDoc,
          displayed: imageDoc,
          artifacts: [makeSummary({ id: 'art-img', type: 'image', title: '图片' })],
          onSelect,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '生成多候选' }))
    await screen.findByRole('button', { name: '采用候选 #1' })
    await user.click(screen.getByRole('button', { name: '采用候选 #1' }))
    await waitFor(() => expect(onSelect).toHaveBeenCalledWith('art-new'))
    view2.unmount()
  })
})


describe('ArtifactPanel history actions, branch/milestone metadata and version labels coverage', () => {
  it('branches from versions (click/keyboard), toggles milestones, names/clears labels and surfaces errors', async () => {
    const user = userEvent.setup()
    const conv = 'conv-1'
    const doc = makeDoc({ id: 'art-1', versionId: 'v-2', versionNumber: 2, source: 'user' })
    const versions = [
      makeVersion({
        id: 'v-2',
        versionNumber: 2,
        source: 'user',
        label: '初稿',
        milestone: true,
        changeSummary: '摘要',
        createdAt: Date.now(),
      }),
      makeVersion({
        id: 'v-1',
        versionNumber: 1,
        source: 'agent',
        label: null,
        milestone: false,
        title: '旧标题',
        changeSummary: null,
        createdAt: Date.now() - 60_000,
      }),
    ]
    const branchCalls: unknown[][] = []
    const metaCalls: unknown[][] = []
    const readCalls: unknown[][] = []
    let branchVersion = 5
    patchApi({
      artifactRead: (async (...args: unknown[]) => {
        readCalls.push(args)
        return makeDoc({ id: args[0] as string, content: '# 源内容' })
      }) as never,
      artifactBranch: (async (...args: unknown[]) => {
        branchCalls.push(args)
        return makeDoc({ id: 'art-1', versionNumber: branchVersion, versionId: `v-branch-${branchVersion}` })
      }) as never,
      artifactSetVersionMeta: (async (...args: unknown[]) => {
        metaCalls.push(args)
        return makeVersion({ id: 'v-2', label: '更新', milestone: true })
      }) as never,
    })
    const onRetryLoad = mock(() => {})
    const onSelectVersion = mock(() => {})
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: conv,
          current: doc,
          displayed: doc,
          versions,
          onRetryLoad,
          onSelectVersion,
        })}
      />,
    )
    const openHistory = async () => {
      if (!screen.queryByRole('menu', { name: '历史版本' })) {
        await user.click(screen.getByRole('button', { name: '版本历史' }))
      }
      return screen.getByRole('menu', { name: '历史版本' })
    }
    let menu = await openHistory()
    expect(within(menu).getByLabelText('里程碑版本')).toBeTruthy()
    expect(within(menu).getByText(/初稿/)).toBeTruthy()

    // Click branch role action.
    let branchButtons = within(menu).getAllByLabelText('从此版本派生分支')
    await user.click(branchButtons[0])
    await waitFor(() => expect(branchCalls.length).toBe(1))
    expect(readCalls[0]).toEqual(['art-1', 'v-2'])
    expect(branchCalls[0]).toEqual([conv, 'art-1', 'v-2', '# 源内容', 'v2-分支'])
    const notice = await screen.findByText('已从 v2 派生分支 v5')
    expect(onRetryLoad).toHaveBeenCalled()
    const noticeBar = notice.closest('[role="status"]') as HTMLElement
    await user.click(within(noticeBar).getByRole('button', { name: '关闭' }))
    expect(screen.queryByText('已从 v2 派生分支 v5')).toBeNull()

    // Keyboard branch (Enter and Space) also stops propagation to version selection.
    menu = await openHistory()
    branchButtons = within(menu).getAllByLabelText('从此版本派生分支')
    const branchButton = branchButtons[1]
    fireEvent.keyDown(branchButton, { key: 'Enter' })
    await waitFor(() => expect(branchCalls.length).toBe(2))
    expect(branchCalls[1]).toEqual([conv, 'art-1', 'v-1', '# 源内容', 'v1-分支'])
    branchVersion = 6
    fireEvent.keyDown(branchButton, { key: ' ' })
    await waitFor(() => expect(branchCalls.length).toBe(3))
    expect(onSelectVersion).not.toHaveBeenCalled()
    patchApi({
      artifactBranch: (async () => {
        throw new Error('键盘分支失败')
      }) as never,
    })
    fireEvent.keyDown(branchButton, { key: 'Enter' })
    expect(await screen.findByText('键盘分支失败')).toBeTruthy()

    // Branch errors: Error and non-Error fallbacks.
    menu = await openHistory()
    patchApi({
      artifactBranch: (async () => {
        throw new Error('分支失败')
      }) as never,
    })
    await user.click(within(menu).getAllByLabelText('从此版本派生分支')[0])
    expect(await screen.findByText('分支失败')).toBeTruthy()
    menu = await openHistory()
    patchApi({
      artifactBranch: (async () => {
        throw 'string-branch-fail'
      }) as never,
    })
    await user.click(within(menu).getAllByLabelText('从此版本派生分支')[0])
    expect(await screen.findByText('派生分支失败')).toBeTruthy()

    // Milestone toggle click and keyboard.
    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async (...args: unknown[]) => {
        metaCalls.push(args)
        return makeVersion({ id: 'v-2', label: '更新', milestone: true })
      }) as never,
    })
    await user.click(within(menu).getByLabelText('取消里程碑标星'))
    await waitFor(() => expect(metaCalls.length).toBe(1))
    expect(metaCalls[0]).toEqual([conv, 'art-1', 'v-2', null, false, false])
    menu = await openHistory()
    let starButtons = within(menu).getAllByLabelText('标记为里程碑')
    await user.click(starButtons[0])
    await waitFor(() => expect(metaCalls.length).toBe(2))
    expect(metaCalls[1]).toEqual([conv, 'art-1', 'v-1', null, false, true])
    menu = await openHistory()
    starButtons = within(menu).getAllByLabelText('标记为里程碑')
    fireEvent.keyDown(starButtons[0], { key: 'Enter' })
    await waitFor(() => expect(metaCalls.length).toBe(3))
    fireEvent.keyDown(starButtons[0], { key: ' ' })
    await waitFor(() => expect(metaCalls.length).toBe(4))
    expect(onSelectVersion).not.toHaveBeenCalled()
    patchApi({
      artifactSetVersionMeta: (async () => {
        throw new Error('键盘里程碑失败')
      }) as never,
    })
    fireEvent.keyDown(starButtons[0], { key: 'Enter' })
    expect(await screen.findByText('键盘里程碑失败')).toBeTruthy()

    // Milestone errors: Error and non-Error.
    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async () => {
        throw new Error('里程碑更新失败')
      }) as never,
    })
    await user.click(within(menu).getAllByLabelText('标记为里程碑')[0])
    expect(await screen.findByText('里程碑更新失败')).toBeTruthy()
    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async () => {
        throw 'string-milestone'
      }) as never,
    })
    await user.click(within(menu).getAllByLabelText('标记为里程碑')[0])
    expect(await screen.findByText('里程碑更新失败')).toBeTruthy()

    // Version naming input, disabled empty state, save, errors and clear label.
    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async (...args: unknown[]) => {
        metaCalls.push(args)
        return makeVersion({ id: 'v-2', label: '版本标签', milestone: null })
      }) as never,
    })
    const labelInput = within(menu).getByLabelText('版本命名') as HTMLInputElement
    expect(labelInput.value).toBe('初稿')
    fireEvent.change(labelInput, { target: { value: '   ' } })
    expect((within(menu).getByRole('button', { name: '保存命名' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.change(labelInput, { target: { value: '最终稿' } })
    await user.click(within(menu).getByRole('button', { name: '保存命名' }))
    await waitFor(() => expect(metaCalls.length).toBe(5))
    expect(metaCalls[4]).toEqual([conv, 'art-1', 'v-2', '最终稿', false, null])
    expect(await screen.findByText('已命名 v2')).toBeTruthy()

    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async () => {
        throw new Error('版本命名失败')
      }) as never,
    })
    await user.click(within(menu).getByRole('button', { name: '保存命名' }))
    expect(await screen.findByText('版本命名失败')).toBeTruthy()
    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async () => {
        throw 'string-name'
      }) as never,
    })
    await user.click(within(menu).getByRole('button', { name: '保存命名' }))
    await waitFor(() =>
      expect(screen.getAllByText('版本命名失败').length).toBeGreaterThan(0),
    )

    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async (...args: unknown[]) => {
        metaCalls.push(args)
        return makeVersion({ id: 'v-2', label: null, milestone: null })
      }) as never,
    })
    await user.click(within(menu).getByRole('button', { name: '清除' }))
    await waitFor(() => expect(metaCalls.length).toBe(6))
    expect(metaCalls[5]).toEqual([conv, 'art-1', 'v-2', null, true, null])

    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async () => {
        throw new Error('清除命名失败')
      }) as never,
    })
    await user.click(within(menu).getByRole('button', { name: '清除' }))
    expect(await screen.findByText('清除命名失败')).toBeTruthy()
    menu = await openHistory()
    patchApi({
      artifactSetVersionMeta: (async () => {
        throw 'string-clear'
      }) as never,
    })
    await user.click(within(menu).getByRole('button', { name: '清除' }))
    await waitFor(() =>
      expect(screen.getAllByText('清除命名失败').length).toBeGreaterThan(0),
    )
    view.unmount()
  })
})


describe('ArtifactPanel visual editing, isolated tree, region annotations and batch proposals coverage', () => {
  function compositionContent(): string {
    return JSON.stringify({
      schemaVersion: 1,
      root: {
        id: 'page-1',
        type: 'Page',
        title: '页面',
        children: [
          { id: 'text-1', type: 'Text', text: '原始文本' },
          { id: 'text-2', type: 'Text', text: '第二段' },
        ],
      },
    })
  }

  it('edits composition visual styles/nodes, undo/redo, selection callbacks and region annotations', async () => {
    const user = userEvent.setup()
    const doc = makeDoc({
      id: 'art-1',
      type: 'composition',
      title: '组合',
      content: compositionContent(),
    })
    const patchCalls: unknown[][] = []
    const opCalls: unknown[][] = []
    const revertCalls: unknown[][] = []
    const regionCalls: unknown[][] = []
    patchApi({
      artifactApplyVisualPatch: (async (...args: unknown[]) => {
        patchCalls.push(args)
        return makeDoc({ id: 'art-1', type: 'composition', versionId: 'v-patch', versionNumber: 4, content: compositionContent() })
      }) as never,
      artifactApplyNodeOps: (async (...args: unknown[]) => {
        opCalls.push(args)
        return makeDoc({ id: 'art-1', type: 'composition', versionId: 'v-op', versionNumber: 5, content: compositionContent() })
      }) as never,
      artifactRevert: (async (...args: unknown[]) => {
        revertCalls.push(args)
        return makeDoc({ id: 'art-1', type: 'composition', versionId: 'v-rev', versionNumber: 6, content: compositionContent() })
      }) as never,
      artifactRegionAnnotationsBatch: (async (...args: unknown[]) => {
        regionCalls.push(args)
        return [{ id: 'r1', artifactId: 'art-1', baseVersionId: 'v-2', region: { x: 10, y: 0, width: 16, height: 16 }, note: '区域说明', proposalId: 'p1', status: 'open' }]
      }) as never,
    })
    const onRetryLoad = mock(() => {})
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          current: doc,
          displayed: doc,
          artifacts: [makeSummary({ id: 'art-1', type: 'composition', title: '组合' })],
          onRetryLoad,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '可视化编辑与区域批注' }))
    expect(screen.getByRole('button', { name: '收起可视化编辑与批注' })).toBeTruthy()
    const nodeIdInput = screen.getByPlaceholderText('节点 ID（可点选/框选画布）') as HTMLInputElement
    const textInput = screen.getByPlaceholderText('修改文案') as HTMLInputElement
    const assetInput = screen.getByPlaceholderText('替换图片 assetId（可选）') as HTMLInputElement
    const applyPatch = screen.getByRole('button', { name: '应用属性补丁' }) as HTMLButtonElement
    expect(applyPatch.disabled).toBe(true)

    // Renderer click selects a node and exposes node ops in the toolbar.
    const textNode = document.querySelector('[data-node-id="text-1"]') as HTMLElement
    expect(textNode).toBeTruthy()
    fireEvent.click(textNode)
    expect(nodeIdInput.value).toBe('text-1')
    await waitFor(() => expect(applyPatch.disabled).toBe(false))
    await user.click(screen.getByRole('button', { name: '缩放所选节点尺寸' }))
    await waitFor(() => expect(opCalls.length).toBe(1))
    expect(opCalls[0]).toMatchObject(['conv-1', 'art-1', 'v-2', [{ op: 'resize', nodeId: 'text-1' }]])
    expect(await screen.findByText(/已执行节点操作 resize/)).toBeTruthy()

    // Apply visual patch with full and empty optional fields.
    fireEvent.change(nodeIdInput, { target: { value: 'text-1' } })
    fireEvent.change(textInput, { target: { value: '新文案' } })
    fireEvent.change(screen.getByLabelText('节点色调'), { target: { value: 'accent' } })
    fireEvent.change(screen.getByLabelText('节点尺寸'), { target: { value: 'lg' } })
    fireEvent.change(assetInput, { target: { value: 'asset-9' } })
    await user.click(applyPatch)
    await waitFor(() => expect(patchCalls.length).toBe(1))
    expect(patchCalls[0]).toEqual([
      'conv-1',
      'art-1',
      'v-2',
      { nodeIds: ['text-1'], text: '新文案', stylePatch: { tone: 'accent', size: 'lg' }, assetId: 'asset-9' },
    ])
    expect(await screen.findByText(/已应用 text-1 样式\/文案\/图片补丁 -> v4/)).toBeTruthy()
    fireEvent.change(textInput, { target: { value: '' } })
    fireEvent.change(screen.getByLabelText('节点色调'), { target: { value: '' } })
    fireEvent.change(screen.getByLabelText('节点尺寸'), { target: { value: '' } })
    fireEvent.change(assetInput, { target: { value: '' } })
    await user.click(applyPatch)
    await waitFor(() => expect(patchCalls.length).toBe(2))
    expect(patchCalls[1]).toEqual([
      'conv-1',
      'art-1',
      'v-2',
      { nodeIds: ['text-1'], text: null, stylePatch: {}, assetId: null },
    ])

    // Visual patch errors (Error and non-Error).
    patchApi({
      artifactApplyVisualPatch: (async () => {
        throw new Error('补丁错误详情')
      }) as never,
    })
    await user.click(applyPatch)
    expect(await screen.findByText('补丁错误详情')).toBeTruthy()
    patchApi({
      artifactApplyVisualPatch: (async () => {
        throw 'string-patch-fail'
      }) as never,
    })
    await user.click(applyPatch)
    expect(await screen.findByText('补丁失败')).toBeTruthy()

    // Duplicate, lock, resize and delete buttons.
    await user.click(screen.getByRole('button', { name: '复制节点' }))
    await waitFor(() => expect(opCalls.length).toBe(2))
    expect(opCalls[1]).toMatchObject(['conv-1', 'art-1', 'v-2', [{ op: 'duplicate', nodeId: 'text-1' }]])
    await user.click(screen.getByRole('button', { name: '锁定节点' }))
    await waitFor(() => expect(opCalls.length).toBe(3))
    expect(opCalls[2]).toMatchObject(['conv-1', 'art-1', 'v-2', [{ op: 'lock', nodeId: 'text-1', locked: true }]])
    await user.click(screen.getByRole('button', { name: '调整尺寸' }))
    await waitFor(() => expect(opCalls.length).toBe(4))
    expect(opCalls[3]).toMatchObject(['conv-1', 'art-1', 'v-2', [{ op: 'resize', nodeId: 'text-1' }]])
    await user.click(screen.getByRole('button', { name: '删除节点' }))
    await waitFor(() => expect(opCalls.length).toBe(5))
    expect(opCalls[4]).toMatchObject(['conv-1', 'art-1', 'v-2', [{ op: 'delete', nodeId: 'text-1' }]])

    // Node op errors (Error and non-Error).
    patchApi({
      artifactApplyNodeOps: (async () => {
        throw new Error('节点操作失败详情')
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: '复制节点' }))
    expect(await screen.findByText('节点操作失败详情')).toBeTruthy()
    patchApi({
      artifactApplyNodeOps: (async () => {
        throw 'string-node-op-error'
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: '复制节点' }))
    expect(await screen.findByText('节点操作失败')).toBeTruthy()

    // Undo/redo success plus Error/non-Error failures.
    patchApi({
      artifactRevert: (async () => {
        throw new Error('撤销失败详情')
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: /撤销 \(/ }))
    expect(await screen.findByText('撤销失败详情')).toBeTruthy()
    patchApi({
      artifactRevert: (async () => {
        throw 'string-undo-fail'
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: /撤销 \(/ }))
    expect(await screen.findByText('撤销失败')).toBeTruthy()
    patchApi({
      artifactRevert: (async (...args: unknown[]) => {
        revertCalls.push(args)
        return makeDoc({ id: 'art-1', type: 'composition', versionId: 'v-rev', versionNumber: 6, content: compositionContent() })
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: /撤销 \(/ }))
    await waitFor(() => expect(revertCalls.length).toBe(1))
    expect(await screen.findByText('已撤销至版本 v6')).toBeTruthy()
    patchApi({
      artifactRevert: (async () => {
        throw new Error('重做失败详情')
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: /重做 \(/ }))
    expect(await screen.findByText('重做失败详情')).toBeTruthy()
    patchApi({
      artifactRevert: (async () => {
        throw 'string-redo-fail'
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: /重做 \(/ }))
    expect(await screen.findByText('重做失败')).toBeTruthy()
    patchApi({
      artifactRevert: (async (...args: unknown[]) => {
        revertCalls.push(args)
        return makeDoc({ id: 'art-1', type: 'composition', versionId: 'v-rev', versionNumber: 6, content: compositionContent() })
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: /重做 \(/ }))
    await waitFor(() => expect(revertCalls.length).toBe(2))
    expect(await screen.findByText('已重做至版本 v6')).toBeTruthy()

    // Region annotation numeric/text inputs, submit success and failures.
    const xInput = screen.getByLabelText('批注区域 X') as HTMLInputElement
    const yInput = screen.getByLabelText('批注区域 Y') as HTMLInputElement
    const widthInput = screen.getByLabelText('批注区域宽') as HTMLInputElement
    const heightInput = screen.getByLabelText('批注区域高') as HTMLInputElement
    fireEvent.change(xInput, { target: { value: '10' } })
    fireEvent.change(yInput, { target: { value: '' } })
    fireEvent.change(widthInput, { target: { value: '-5' } })
    fireEvent.change(heightInput, { target: { value: '0' } })
    expect(xInput.value).toBe('10')
    expect(yInput.value).toBe('0')
    expect(widthInput.value).toBe('16')
    expect(heightInput.value).toBe('16')
    const noteInput = screen.getByPlaceholderText('输入区域批注生成批量修改提案…') as HTMLInputElement
    const fragmentInput = screen.getByPlaceholderText('建议替换片段（可选）') as HTMLInputElement
    const submitRegion = screen.getByRole('button', { name: '提交区域批注' }) as HTMLButtonElement
    expect(submitRegion.disabled).toBe(true)
    fireEvent.change(noteInput, { target: { value: ' 区域说明 ' } })
    fireEvent.change(fragmentInput, { target: { value: ' 替换片段 ' } })
    await user.click(submitRegion)
    await waitFor(() => expect(regionCalls.length).toBe(1))
    expect(regionCalls[0]).toEqual([
      'conv-1',
      'art-1',
      'v-2',
      [{ region: { x: 10, y: 0, width: 16, height: 16 }, note: '区域说明', proposedFragment: '替换片段' }],
    ])
    expect(await screen.findByText('已生成 1 条批注提案')).toBeTruthy()
    expect(noteInput.value).toBe('')
    expect(fragmentInput.value).toBe('')
    patchApi({
      artifactRegionAnnotationsBatch: (async () => {
        throw new Error('批注失败详情')
      }) as never,
    })
    fireEvent.change(noteInput, { target: { value: '再次批注' } })
    await user.click(submitRegion)
    expect(await screen.findByText('批注失败详情')).toBeTruthy()
    patchApi({
      artifactRegionAnnotationsBatch: (async () => {
        throw 'string-region-fail'
      }) as never,
    })
    await user.click(submitRegion)
    expect(await screen.findByText('创建批注提案失败')).toBeTruthy()

    // Collapse visual editing section.
    await user.click(screen.getByRole('button', { name: '收起可视化编辑与批注' }))
    expect(screen.queryByPlaceholderText('修改文案')).toBeNull()
    view.unmount()
  })

  it('shows locked node chips/disabled actions and walks top-level/nested locked nodes plus invalid JSON', async () => {
    const user = userEvent.setup()
    const lockedDoc = makeDoc({
      id: 'art-locked',
      type: 'composition',
      title: '锁定组合',
      content: JSON.stringify({
        nodes: [
          { id: 'n1', locked: true, children: [{ id: 'child-lock', locked: true }] },
        ],
        root: {
          id: 'root-lock',
          locked: true,
          nodes: [{ id: 'node-lock', locked: true }],
        },
      }),
    })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          current: lockedDoc,
          displayed: lockedDoc,
          artifacts: [makeSummary({ id: 'art-locked', type: 'composition', title: '锁定组合' })],
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '可视化编辑与区域批注' }))
    const nodeIdInput = screen.getByPlaceholderText('节点 ID（可点选/框选画布）')
    fireEvent.change(nodeIdInput, { target: { value: 'root-lock' } })
    expect(await screen.findByText(/root-lock.*已锁定/)).toBeTruthy()
    expect((screen.getByRole('button', { name: '应用属性补丁' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '调整尺寸' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '删除节点' }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByRole('button', { name: '解锁节点' })).toBeTruthy()
    fireEvent.change(nodeIdInput, { target: { value: 'node-lock' } })
    expect(await screen.findByText(/node-lock.*已锁定/)).toBeTruthy()
    fireEvent.change(nodeIdInput, { target: { value: 'child-lock' } })
    expect(await screen.findByText(/child-lock.*已锁定/)).toBeTruthy()

    // Invalid composition JSON falls back to empty locked node list.
    const invalidDoc = makeDoc({
      id: 'art-locked',
      type: 'composition',
      title: '坏组合',
      versionId: 'v-invalid',
      content: '{bad json',
    })
    view.rerender(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          current: invalidDoc,
          displayed: invalidDoc,
          artifacts: [makeSummary({ id: 'art-locked', type: 'composition', title: '坏组合' })],
        })}
      />,
    )
    const nodeInputAfter = screen.getByPlaceholderText('节点 ID（可点选/框选画布）')
    fireEvent.change(nodeInputAfter, { target: { value: 'root-lock' } })
    expect(screen.queryByText(/root-lock.*已锁定/)).toBeNull()
    view.unmount()
  })

  it('loads and edits isolated HTML nodes, detects overflows/height and surfaces errors', async () => {
    const user = userEvent.setup()
    const timers = interceptGlobalTimeout(1500)
    const originalCreate = document.createElement.bind(document)
    document.createElement = function patchedCreateElement(tag: string, opts?: ElementCreationOptions) {
      const el = originalCreate(tag, opts)
      if (tag === 'iframe') {
        Object.defineProperty(el, 'contentDocument', { value: null, configurable: true })
      }
      return el
    } as typeof document.createElement
    const inspectCalls: unknown[][] = []
    const nonceCalls: unknown[][] = []
    const applyCalls: unknown[][] = []
    const measureCalls: unknown[][] = []
    patchApi({
      artifactIsolatedInspectTree: (async (...args: unknown[]) => {
        inspectCalls.push(args)
        return [
          {
            tag: 'p',
            idAttr: 'intro',
            sourceRange: { start: 0, end: 5 },
            nodeFingerprint: 'fp-p',
            dynamicReadonly: false,
            textPreview: '<p>Hi</p>',
          },
          {
            tag: 'span',
            sourceRange: { start: 6, end: 10 },
            nodeFingerprint: 'fp-span',
            dynamicReadonly: true,
            textPreview: '<span>ro</span>',
          },
        ]
      }) as never,
      artifactIsolatedIssueNonce: (async (...args: unknown[]) => {
        nonceCalls.push(args)
        return 'nonce-123'
      }) as never,
      artifactIsolatedApplyEdits: (async (...args: unknown[]) => {
        applyCalls.push(args)
        return makeDoc({ id: 'art-html', type: 'html', versionId: 'v-iso', versionNumber: 3 })
      }) as never,
      artifactPreviewMeasure: (async (...args: unknown[]) => {
        measureCalls.push(args)
        return {
          viewportWidth: 390,
          viewportHeight: 844,
          fullHeight: 1200,
          requiresTiling: false,
          tileCount: 1,
          overflowRects: [],
        }
      }) as never,
    })
    const onRetryLoad = mock(() => {})
    const htmlDoc = makeDoc({
      id: 'art-html',
      type: 'html',
      title: '网页',
      content: '<div style="width: 500px; height: 1200px">内容</div>',
    })
    const props = makeProps({
      conversationId: 'conv-1',
      current: htmlDoc,
      displayed: htmlDoc,
      artifacts: [makeSummary({ id: 'art-html', type: 'html', title: '网页' })],
      onRetryLoad,
    })
    const view = render(<ArtifactPanel {...props} />)
    await user.click(screen.getByRole('button', { name: '可视化编辑与区域批注' }))
    await user.click(screen.getByRole('button', { name: '解析隔离节点树' }))
    await waitFor(() => expect(inspectCalls.length).toBe(1))
    expect(inspectCalls[0]).toEqual(['conv-1', 'art-2'.replace('2', 'html'), 'v-2'])
    expect(await screen.findByText('解析到 2 个隔离源码节点')).toBeTruthy()
    expect(nonceCalls.length).toBeGreaterThanOrEqual(1)
    const editP = await screen.findByRole('button', { name: '编辑 <p>' })
    const readonlySpan = screen.getByRole('button', { name: '编辑 <span> (只读)' }) as HTMLButtonElement
    expect(readonlySpan.disabled).toBe(true)
    await user.click(editP)
    await waitFor(() => expect(applyCalls.length).toBe(1))
    expect(applyCalls[0][0]).toMatchObject({
      conversationId: 'conv-1',
      artifactId: 'art-html',
      baseVersionId: 'v-2',
      nonce: 'nonce-123',
      operations: [{ op: 'setText', text: 'p' }],
    })
    expect(await screen.findByText(/已安全更新隔离节点 p（v3）/)).toBeTruthy()
    expect(onRetryLoad).toHaveBeenCalled()
    await act(async () => {
      const messageEvent = new MessageEvent('message', {
        origin: window.location.origin,
        data: {
          type: 'muse:isolated-selection',
          nonce: 'nonce-123',
          selection: {
            tag: 'p',
            idAttr: 'intro',
            sourceRange: { start: 0, end: 5 },
            nodeFingerprint: 'fp-p',
            dynamicReadonly: false,
            textPreview: '<p>Hi</p>',
          },
        },
      })
      Object.defineProperty(messageEvent, 'source', { value: window })
      window.dispatchEvent(messageEvent)
    })
    expect(await screen.findByText('已选择隔离节点 p')).toBeTruthy()

    // Apply-edit errors (Error and non-Error) and nonce rejection.
    patchApi({
      artifactIsolatedApplyEdits: (async () => {
        throw new Error('隔离编辑错误')
      }) as never,
    })
    await user.click(editP)
    expect(await screen.findByText('隔离编辑错误')).toBeTruthy()
    patchApi({
      artifactIsolatedApplyEdits: (async () => {
        throw 'string-isolated-fail'
      }) as never,
    })
    await user.click(editP)
    expect(await screen.findByText('隔离编辑失败')).toBeTruthy()
    patchApi({
      artifactIsolatedIssueNonce: (async () => {
        throw new Error('nonce 失败')
      }) as never,
    })
    await user.click(editP)
    expect(await screen.findByText('nonce 失败')).toBeTruthy()
    // Inspect tree errors after restoring issueNonce.
    patchApi({
      artifactIsolatedIssueNonce: (async () => 'nonce-ok') as never,
    })
    patchApi({
      artifactIsolatedInspectTree: (async () => {
        throw new Error('解析错误详情')
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: '解析隔离节点树' }))
    expect(await screen.findByText('解析错误详情')).toBeTruthy()
    patchApi({
      artifactIsolatedInspectTree: (async () => {
        throw 'string-inspect-fail'
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: '解析隔离节点树' }))
    expect(await screen.findByText('解析失败')).toBeTruthy()
    // Restore inspect tree and test issueNonce rejection during inspect (swallowed inner catch).
    patchApi({
      artifactIsolatedInspectTree: (async () => [
        {
          tag: 'p',
          sourceRange: { start: 0, end: 2 },
          nodeFingerprint: 'fp-one',
          dynamicReadonly: false,
          textPreview: 'x',
        },
      ]) as never,
      artifactIsolatedIssueNonce: (async () => {
        throw new Error('nonce inspect fail')
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: '解析隔离节点树' }))
    expect(await screen.findByText('解析到 1 个隔离源码节点')).toBeTruthy()
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })

    // Overlong content detection: local overflow branch.
    const runDetect = async (pattern: RegExp) => {
      const before = timers.callbacks.length
      await user.click(screen.getByRole('button', { name: '检测溢出与长图' }))
      await waitFor(() => expect(timers.callbacks.length).toBeGreaterThan(before))
      timers.run()
      await waitFor(() => expect(screen.getByText(pattern)).toBeTruthy())
    }
    await runDetect(/长图检测：总高 1200px（单图完整）· .*超出 \+110px/)
    expect(measureCalls.length).toBe(1)

    // Empty local overflow, server overflow branch.
    const narrowDoc = makeDoc({
      id: 'art-html',
      type: 'html',
      title: '网页',
      content: '<p style="width: 100px; height: 100px">小</p>',
    })
    patchApi({
      artifactPreviewMeasure: (async () => ({
        viewportWidth: 390,
        viewportHeight: 844,
        fullHeight: 5000,
        requiresTiling: true,
        tileCount: 2,
        overflowRects: [{ selector: '#server', left: 0, right: 450, top: 0, height: 30, overflowPx: 60 }],
      })) as never,
      artifactIsolatedInspectTree: (async () => []) as never,
    })
    view.rerender(<ArtifactPanel {...props} current={narrowDoc} displayed={narrowDoc} />)
    await runDetect(/长图检测：总高 5000px（需分 2 片）· #server 超出 \+60px/)

    // Empty both overflow branches.
    patchApi({
      artifactPreviewMeasure: (async () => ({
        viewportWidth: 390,
        viewportHeight: 844,
        fullHeight: 844,
        requiresTiling: false,
        tileCount: 1,
        overflowRects: [],
      })) as never,
    })
    view.rerender(<ArtifactPanel {...props} current={narrowDoc} displayed={narrowDoc} />)
    await user.click(screen.getByRole('button', { name: '检测溢出与长图' }))
    await waitFor(() => expect(timers.callbacks.length).toBeGreaterThan(0))
    timers.run()
    expect(await screen.findByText(/无横向溢出/)).toBeTruthy()

    // Overflow detection error branches.
    patchApi({
      artifactPreviewMeasure: (async () => {
        throw new Error('溢出检测错误详情')
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: '检测溢出与长图' }))
    await waitFor(() => expect(timers.callbacks.length).toBeGreaterThan(0))
    timers.run()
    expect(await screen.findByText('溢出检测错误详情')).toBeTruthy()
    patchApi({
      artifactPreviewMeasure: (async () => {
        throw 'string-overflow-fail'
      }) as never,
    })
    await user.click(screen.getByRole('button', { name: '检测溢出与长图' }))
    await waitFor(() => expect(timers.callbacks.length).toBeGreaterThan(0))
    timers.run()
    expect(await screen.findByText('溢出检测失败')).toBeTruthy()

    view.unmount()
    document.createElement = originalCreate
    timers.restore()
  })

  it('resolves pending proposal batches per item and reports success or failure', async () => {
    const user = userEvent.setup()
    const batchCalls: unknown[][] = []
    patchApi({
      artifactProposalResolveBatch: (async (input: unknown) => {
        batchCalls.push([input])
        const decisions = (input as { decisions: Array<{ proposalId: string; decision: string }> }).decisions
        return {
          appliedVersionId: 'v-batch',
          acceptedIds: decisions.filter((d) => d.decision === 'accept').map((d) => d.proposalId),
          rejectedIds: decisions.filter((d) => d.decision === 'reject').map((d) => d.proposalId),
          keptIds: decisions.filter((d) => d.decision === 'keep').map((d) => d.proposalId),
        }
      }) as never,
    })
    const onRetryLoad = mock(() => {})
    const proposals = [
      makeProposal({ id: 'p1', status: 'pending' }),
      makeProposal({ id: 'p2', status: 'stale' }),
    ]
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          proposals,
          onApplyProposal: mock(async () => makeDoc()),
          onRejectProposal: mock(async () => proposals[0]),
          onRetryLoad,
        })}
      />,
    )
    const acceptButtons = screen.getAllByRole('button', { name: '接受' })
    await user.click(acceptButtons[0])
    const submitBatchButtons = screen.getAllByRole('button', { name: '提交批量取舍' })
    await user.click(submitBatchButtons[0])
    await waitFor(() => expect(batchCalls.length).toBe(1))
    expect(batchCalls[0][0]).toMatchObject({
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'v-2',
      proposalIds: ['p1', 'p2'],
      decisions: [
        { proposalId: 'p1', decision: 'accept' },
        { proposalId: 'p2', decision: 'keep' },
      ],
    })
    expect(await screen.findByText('已完成批量提案逐项取舍（接受 1 / 拒绝 0 / 保留 1）')).toBeTruthy()
    expect(onRetryLoad).toHaveBeenCalled()

    patchApi({
      artifactProposalResolveBatch: (async () => {
        throw new Error('批量错误详情')
      }) as never,
    })
    await user.click(screen.getAllByRole('button', { name: '提交批量取舍' })[0])
    expect(await screen.findByText('批量错误详情')).toBeTruthy()
    patchApi({
      artifactProposalResolveBatch: (async () => {
        throw 'string-batch-fail'
      }) as never,
    })
    await user.click(screen.getAllByRole('button', { name: '提交批量取舍' })[0])
    expect(await screen.findByText('批量提案提交失败')).toBeTruthy()
    view.unmount()
  })
})


describe('ArtifactPanel remaining preview fallback and export execution coverage', () => {
  it('catches renderer errors, calls onError and uses fallback source/revert actions', async () => {
    const user = userEvent.setup()
    const originalError = console.error
    console.error = () => {}
    try {
      const recovery = makeRecovery({ stage: 'idle', phase: 'none' })
      const onRevert = mock(async () => {})
      const doc = makeDoc({ versionId: 'v-2', versionNumber: 2 })
      const view = render(
        <ArtifactPanel
          {...makeProps({
            current: doc,
            displayed: doc,
            versions: [makeVersion({ id: 'v-2', versionNumber: 2 }), makeVersion({ id: 'v-1', versionNumber: 1 })],
            sources: [{} as SourceBindingView],
            recovery,
            onRevert,
          })}
        />,
      )
      expect(await screen.findByText('该作品渲染失败')).toBeTruthy()
      await waitFor(() => expect(recovery.onRenderError).toHaveBeenCalled())
      const revertButton = screen.getByRole('button', { name: /回退到 v1/ })
      await user.click(revertButton)
      await waitFor(() => expect(onRevert).toHaveBeenCalledWith('v-1'))
      await user.click(screen.getByRole('button', { name: /查看源码/ }))
      await waitFor(() => expect(screen.getByLabelText('作品源码')).toBeTruthy())
      view.unmount()
    } finally {
      console.error = originalError
    }
  })

  it('switches to source mode from SVG preview dimension error View Source action', async () => {
    const user = userEvent.setup()
    const svgDoc = makeDoc({
      type: 'svg',
      title: '缺尺寸矢量',
      content: '<svg width="50%" height="100%"><rect width="10" height="10"/></svg>',
    })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: svgDoc,
          displayed: svgDoc,
          artifacts: [makeSummary({ id: 'art-1', type: 'svg', title: '缺尺寸矢量' })],
        })}
      />,
    )
    const sourceButtons = await screen.findAllByRole('button', { name: /查看源码/ })
    await user.click(sourceButtons[0])
    await waitFor(() => expect((screen.getByLabelText('作品源码') as HTMLTextAreaElement).value).toContain('<svg'))
    view.unmount()
  })

  it('submits PDF export through the panel dialog for markdown using panel buildPdfHtml', async () => {
    const user = userEvent.setup()
    const onExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode, 'C:/out/doc.pdf'))
    const doc = makeDoc({ type: 'markdown', title: '文档', content: '# 标题\n\n正文' })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          current: doc,
          displayed: doc,
          artifacts: [makeSummary({ id: 'art-1', type: 'markdown', title: '文档' })],
          onExportArtifact: onExport,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await user.click(within(dialog).getByRole('radio', { name: /PDF 文档/ }))
    await waitDialogPreview(dialog)
    await user.type(within(dialog).getByLabelText('保存位置'), 'C:/out/doc.pdf')
    await waitFor(() =>
      expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
    )
    await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
    await waitFor(() => expect(onExport).toHaveBeenCalledTimes(1))
    expect(onExport.mock.calls[0][0]).toMatchObject({
      conversationId: 'conv-1',
      mode: 'pdf',
      targetPath: 'C:/out/doc.pdf',
    })
    expect(onExport.mock.calls[0][0].pdfHtml).toContain('# 标题')
    view.unmount()
  })

  it('exports image PNG payloads and reports missing or malformed image content', async () => {
    const user = userEvent.setup()
    const openAndSubmit = async (content: string, onExport: ReturnType<typeof mock>) => {
      const imageDoc = makeDoc({ type: 'image', title: '图片', content })
      const view = render(
        <ArtifactPanel
          {...makeProps({
            conversationId: 'conv-1',
            current: imageDoc,
            displayed: imageDoc,
            artifacts: [makeSummary({ id: 'art-1', type: 'image', title: '图片' })],
            onExportArtifact: onExport,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
      const dialog = await screen.findByRole('dialog', { name: '导出作品' })
      await waitDialogPreview(dialog)
      await user.type(within(dialog).getByLabelText('保存位置'), 'C:/out/pic.png')
      await waitFor(() =>
        expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
      )
      await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
      return { view, dialog }
    }

    const okExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode, 'C:/out/pic.png'))
    const ok = await openAndSubmit(JSON.stringify({ pngBase64: 'aGVsbG8=' }), okExport)
    await waitFor(() => expect(okExport).toHaveBeenCalledTimes(1))
    expect(okExport.mock.calls[0][0]).toMatchObject({
      mode: 'png',
      pngBase64: 'aGVsbG8=',
      pngTilesBase64: [],
      conversationId: 'conv-1',
      versionId: 'v-2',
    })
    ok.view.unmount()

    const missingExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
    const missing = await openAndSubmit('{}', missingExport)
    await waitFor(() =>
      expect(within(missing.dialog).getByRole('alert').textContent).toContain('图片作品缺少 PNG 像素数据'),
    )
    expect(missingExport).not.toHaveBeenCalled()
    missing.view.unmount()

    const badExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode))
    const bad = await openAndSubmit('not-json', badExport)
    await waitFor(() => expect(within(bad.dialog).getByRole('alert').textContent).toMatch(/JSON|Unexpected/))
    expect(badExport).not.toHaveBeenCalled()
    bad.view.unmount()
  })

  it('exports HTML PNG long screenshots with tiling acknowledgement and warning status', async () => {
    const user = userEvent.setup()
    const timers = interceptGlobalTimeout(1500)
    const harness = createExportCanvasHarness()
    const createAfterHarness = document.createElement.bind(document)
    document.createElement = function patchedCreateElement(tag: string, opts?: ElementCreationOptions) {
      const el = createAfterHarness(tag, opts)
      if (tag === 'iframe') {
        Object.defineProperty(el, 'contentDocument', { value: null, configurable: true })
      }
      return el
    } as typeof document.createElement
    try {
      patchApi({
        artifactPreviewMeasure: (async (_html: string, width: number, height: number) => ({
          viewportWidth: width,
          viewportHeight: height,
          fullHeight: 5000,
          requiresTiling: true,
          tileCount: 2,
          overflowRects: [],
        })) as never,
      })
      const onExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode, 'C:/out/long.png'))
      const htmlDoc = makeDoc({
        type: 'html',
        title: '长页',
        content: '<div style="width: 500px; height: 5000px">长内容</div>',
      })
      const view = render(
        <ArtifactPanel
          {...makeProps({
            conversationId: 'conv-1',
            current: htmlDoc,
            displayed: htmlDoc,
            artifacts: [makeSummary({ id: 'art-1', type: 'html', title: '长页' })],
            onExportArtifact: onExport,
          })}
        />,
      )
      await user.click(screen.getByRole('button', { name: '导出作品' }))
      await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
      const dialog = await screen.findByRole('dialog', { name: '导出作品' })
      await user.click(within(dialog).getByRole('radio', { name: /PNG 长图/ }))
      await waitDialogPreview(dialog)
      // Resolve dialog DOM layout measurement (fallback markup keeps tall page metrics).
      await waitFor(() => expect(timers.callbacks.length).toBeGreaterThan(0))
      act(() => timers.run())
      const tilingCheckbox = within(dialog).getByRole('checkbox', { name: /分片完整合成至末行/ })
      await user.click(tilingCheckbox)
      await user.type(within(dialog).getByLabelText('保存位置'), 'C:/out/long.png')
      await waitFor(() =>
        expect((within(dialog).getByRole('button', { name: /确认导出/ }) as HTMLButtonElement).disabled).toBe(false),
      )
      await user.click(within(dialog).getByRole('button', { name: /确认导出/ }))
      // executeExportPayload awaits measureHtmlLayoutWithDom, which resolves from the fallback timer.
      await waitFor(() => expect(timers.callbacks.length).toBeGreaterThan(0))
      act(() => timers.run())
      await waitFor(() => expect(onExport).toHaveBeenCalledTimes(1))
      expect(onExport.mock.calls[0][0]).toMatchObject({
        mode: 'png',
        conversationId: 'conv-1',
        versionId: 'v-2',
        pngBase64: 'aGVsbG8=',
        previewPageBreaks: [],
      })
      expect(Array.isArray(onExport.mock.calls[0][0].pngTilesBase64)).toBe(true)
      view.unmount()
    } finally {
      harness.restore()
      timers.restore()
    }
  })
})


describe('ArtifactPanel dirty-leave, save-first and rejected background callbacks coverage', () => {
  it('invokes save-first from export dialog and dirty version-switch discard action', async () => {
    const user = userEvent.setup()
    const onSave = mock(async (baseVersionId: string, content: string, title: string) => ({
      ...makeDoc(),
      versionId: 'v-3',
      versionNumber: 3,
      parentVersionId: baseVersionId,
      content,
      title,
    }))
    const onSelectVersion = mock(() => {})
    const doc = makeDoc()
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: doc,
          displayed: doc,
          versions: [
            makeVersion({ id: 'v-2', versionNumber: 2 }),
            makeVersion({ id: 'v-1', versionNumber: 1, title: '旧标题', changeSummary: null }),
          ],
          onSave,
          onSelectVersion,
          onExportArtifact: mock(async (input: ArtifactExportInput) => exportResult(input.mode)),
          onPickSavePath: mock(async () => ({ path: 'C:/out/x.md', overwriteConfirmed: false })),
        })}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '代码' }))
    await user.type(screen.getByLabelText('作品源码'), 'X')
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: '更多导出选项…' }))
    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await user.click(within(dialog).getByRole('button', { name: '先保存再导出' }))
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(within(dialog).queryByText('当前编辑区有尚未保存的更改')).toBeNull())
    await user.click(within(dialog).getByRole('button', { name: '关闭导出窗口' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '导出作品' })).toBeNull())

    await user.type(screen.getByLabelText('作品源码'), 'Y')
    await user.click(screen.getByRole('button', { name: '版本历史' }))
    await user.click(screen.getByRole('menuitem', { name: /旧标题/ }))
    const confirm = await screen.findByRole('alertdialog', { name: '保存未完成的修改？' })
    await user.click(within(confirm).getByRole('button', { name: '丢弃更改' }))
    expect(onSelectVersion).toHaveBeenCalledWith('v-1')
    view.unmount()
  })

  it('flushes rejected tab/custom list and clipboard callbacks without breaking the panel', async () => {
    const user = userEvent.setup()
    const writeText = mock(async () => {
      throw new Error('clipboard denied')
    })
    setClipboard(writeText)
    patchApi({
      artifactTabsGet: (async () => {
        throw new Error('tabs get failed')
      }) as never,
      artifactTabsSave: (async () => {
        throw new Error('tabs save failed')
      }) as never,
      customArtifactTypeList: (async () => {
        throw new Error('custom list failed')
      }) as never,
    })
    const doc = makeDoc()
    const view = render(
      <ArtifactPanel
        {...makeProps({
          conversationId: 'conv-1',
          current: doc,
          displayed: doc,
          onExportArtifact: mock(async (input: ArtifactExportInput) => exportResult(input.mode)),
          onPickSavePath: mock(async () => null),
        })}
      />,
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    await user.click(screen.getByRole('button', { name: '展开画布标签栏' }))
    const tablist = await screen.findByRole('tablist', { name: '画布标签栏' })
    await user.click(within(tablist).getByRole('button', { name: '固定标签' }))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: /复制 Markdown 源码/ }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(doc.content))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(screen.getByRole('region', { name: '作品展示页' })).toBeTruthy()
    view.unmount()
  })
})


describe('ArtifactPanel external quick-export notice cleanup coverage', () => {
  it('opens the export dialog in raw mode from the SVG raw menu action', async () => {
    const user = userEvent.setup()
    const svgDoc = makeDoc({
      type: 'svg',
      title: '矢量',
      content: '<svg width="20" height="10"><rect width="20" height="10"/></svg>',
    })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: svgDoc,
          displayed: svgDoc,
          artifacts: [makeSummary({ id: 'art-1', type: 'svg', title: '矢量' })],
          onExportArtifact: mock(async (input: ArtifactExportInput) => exportResult(input.mode)),
          onPickSavePath: mock(async () => null),
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: /导出原始 SVG/ }))
    const dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect((within(dialog).getByRole('radio', { name: /原始文件（未过滤）/ }) as HTMLInputElement).checked).toBe(true)
    view.unmount()
  })

  it('cleans up the success notice timer on unmount', async () => {
    const user = userEvent.setup()
    const onExport = mock(async (input: ArtifactExportInput) => exportResult(input.mode, 'C:/out/note.md'))
    const onPick = mock(async () => ({ path: 'C:/out/note.md', overwriteConfirmed: false }))
    const doc = makeDoc({ type: 'markdown', content: '# 正文' })
    const view = render(
      <ArtifactPanel
        {...makeProps({
          current: doc,
          displayed: doc,
          artifacts: [makeSummary({ id: 'art-1', type: 'markdown' })],
          onExportArtifact: onExport,
          onPickSavePath: onPick,
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: '导出作品' }))
    await user.click(screen.getByRole('menuitem', { name: /导出 Markdown/ }))
    await screen.findByText('已导出至 C:/out/note.md')
    view.unmount()
    expect(screen.queryByText('已导出至 C:/out/note.md')).toBeNull()
  })
})


describe('ExportDialog radio and checkbox control coverage', () => {
  it('switches through safeStatic/raw/zip/pdf/png/pptx modes and toggles acknowledgement checkboxes', async () => {
    const user = userEvent.setup()
    const htmlDoc = makeDoc({ type: 'html', title: '网页', content: '<h1>ok</h1>' })
    const htmlView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={htmlDoc}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    let dialog = await screen.findByRole('dialog', { name: '导出作品' })
    await user.click(within(dialog).getByRole('radio', { name: /原始文件（未过滤）/ }))
    const rawAck = within(dialog).getByRole('checkbox', { name: /我了解原始文件未经过滤/ }) as HTMLInputElement
    await user.click(rawAck)
    expect(rawAck.checked).toBe(true)
    await user.click(rawAck)
    expect(rawAck.checked).toBe(false)
    await user.click(within(dialog).getByRole('radio', { name: /安全静态副本/ }))
    expect((within(dialog).getByRole('radio', { name: /安全静态副本/ }) as HTMLInputElement).checked).toBe(true)
    await user.click(within(dialog).getByRole('radio', { name: /离线便携 ZIP/ }))
    expect((within(dialog).getByRole('radio', { name: /离线便携 ZIP/ }) as HTMLInputElement).checked).toBe(true)
    await user.click(within(dialog).getByRole('radio', { name: /PDF 文档/ }))
    expect((within(dialog).getByRole('radio', { name: /PDF 文档/ }) as HTMLInputElement).checked).toBe(true)
    await user.click(within(dialog).getByRole('radio', { name: /PNG 长图/ }))
    expect((within(dialog).getByRole('radio', { name: /PNG 长图/ }) as HTMLInputElement).checked).toBe(true)
    const overwrite = within(dialog).getByRole('checkbox', { name: '允许覆盖同名已有文件' }) as HTMLInputElement
    await user.click(overwrite)
    expect(overwrite.checked).toBe(true)
    await user.click(overwrite)
    expect(overwrite.checked).toBe(false)
    htmlView.unmount()

    const slidesView = render(
      <ExportDialog
        {...dialogBaseProps}
        artifact={makeDoc({
          type: 'slides',
          title: '演示',
          content: JSON.stringify({ pages: [{ id: 'p1', title: 'P1', shapes: [] }] }),
        })}
        onSaveDraftFirst={mock(async () => true)}
        onSubmit={mock(async () => {})}
        onClose={() => {}}
      />,
    )
    dialog = await screen.findByRole('dialog', { name: '导出作品' })
    expect((within(dialog).getByRole('radio', { name: /可编辑演示文稿/ }) as HTMLInputElement).checked).toBe(true)
    await user.click(within(dialog).getByRole('radio', { name: /PDF 文档/ }))
    await user.click(within(dialog).getByRole('radio', { name: /可编辑演示文稿/ }))
    expect((within(dialog).getByRole('radio', { name: /可编辑演示文稿/ }) as HTMLInputElement).checked).toBe(true)
    slidesView.unmount()
  })
})
