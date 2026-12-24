import { afterAll, afterEach, beforeEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import * as actualArtifactPanel from '@/features/artifact/artifact-panel'
import * as actualDraftPreview from '@/features/artifact/draft-preview'
import * as actualChatPane from '@/features/chat/chat-pane'
import * as actualSourcePanel from '@/features/sources/source-panel'
import * as actualLibraryView from '@/features/library/library-view'
import * as actualSearchView from '@/features/library/search-view'
import * as actualProjectsView from '@/features/projects/projects-view'
import * as actualArchivedView from '@/features/archive/archived-view'
import * as actualSettingsModal from '@/features/settings/settings-modal'
import * as actualResizeHandle from '@/components/ui/resize-handle'
import { api } from '@/lib/backend'
import type {
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactSummary,
  ArtifactVersion,
  Conversation,
  MessagePage,
  ProjectSummary,
  RuntimePreferences,
  SmartSettings,
  SourceBindingView,
} from '@/lib/contract'
import {
  __setStoreApiForTest,
  artifactChanged,
  getState,
  setPendingArtifactTarget,
} from '@/state/store'

async function waitUntil(check: () => boolean, timeout = 8000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
}

function makeDeferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeConversation(overrides: Partial<Conversation> = {}): Conversation {
  return {
    id: 'c1',
    title: '会话一',
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: null,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 2000,
    ...overrides,
  }
}

function makeProjectSummary(id: string, name: string): ProjectSummary {
  return {
    project: {
      id,
      name,
      description: '',
      icon: 'folder',
      archived: false,
      currentInstructionRevisionId: null,
      currentInstructionRevision: null,
      styleOverride: null,
      createdAt: 1,
      updatedAt: 1,
    },
    conversationCount: 0,
    artifactCount: 0,
    assetCount: 0,
  }
}

function makeArtifactSummary(overrides: Partial<ArtifactSummary> = {}): ArtifactSummary {
  return {
    id: 'a1',
    conversationId: 'c1',
    type: 'markdown',
    title: '作品一',
    currentVersionId: 'v1',
    updatedAt: 1_700_000_000_000,
    ...overrides,
  }
}

function makeArtifactDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'a1',
    conversationId: 'c1',
    type: 'markdown',
    title: '作品一',
    versionId: 'v1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'assistant',
    messageId: null,
    language: null,
    content: '# 内容',
    sha256: 'sha1',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1_700_000_000_000,
    ...overrides,
  }
}

function makeVersion(overrides: Partial<ArtifactVersion> = {}): ArtifactVersion {
  return {
    id: 'v1',
    versionNumber: 1,
    parentId: null,
    source: 'assistant',
    messageId: null,
    language: null,
    title: '作品一',
    changeSummary: null,
    revertedFromVersionId: null,
    sha256: 'sha1',
    createdAt: 1_700_000_000_000,
    ...overrides,
  }
}

function makeProposal(overrides: Partial<ArtifactEditProposal> = {}): ArtifactEditProposal {
  return {
    id: 'prop1',
    conversationId: 'c1',
    artifactId: 'a1',
    baseVersionId: 'v1',
    target: { kind: 'html', selector: 'h1' },
    originalHash: 'h',
    originalFragment: 'old',
    proposedFragment: 'new',
    proposedTitle: null,
    changeSummary: 'summary',
    requestId: null,
    callId: null,
    status: 'pending',
    resultVersionId: null,
    createdAt: 1,
    resolvedAt: null,
    ...overrides,
  }
}

function makeSource(label = 'label1'): SourceBindingView {
  return {
    bindingId: `b-${label}`,
    localLabel: label,
    labelGroup: 'manual',
    position: null,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: `s-${label}`,
      kind: 'manual',
      title: '来源',
      url: 'https://example.test',
      snippet: '内容',
      publishedAt: null,
      fetchedAt: 1,
    } as never,
  }
}

const emptyPage: MessagePage = {
  messages: [],
  hasOlder: false,
  hasNewer: false,
  oldestCursor: null,
  newestCursor: null,
}

const stubLog: unknown[][] = []
let stubsEnabled = true

function log(...entry: unknown[]) {
  stubLog.push(entry)
}

function ArtifactPanelStub(props: Parameters<typeof actualArtifactPanel.ArtifactPanel>[0]) {
  const rec = props.recovery
  return (
    <div
      data-testid="artifact-panel"
      data-loading={String(props.loading)}
      data-error={props.error ?? ''}
      data-artifacts={props.artifacts.map((a) => a.id).join(',')}
      data-active-id={props.activeId ?? ''}
      data-current={props.current?.id ?? ''}
      data-displayed={props.displayed?.versionId ?? ''}
      data-versions={props.versions.map((v) => v.id).join(',')}
      data-proposals={(props.proposals ?? []).map((p) => `${p.id}:${p.status}`).join(',')}
      data-sources={String((props.sources ?? []).length)}
      data-expanded={String(props.expanded)}
      data-agent-streaming={String(Boolean(props.agentStreaming))}
      data-conversation-id={props.conversationId ?? ''}
      data-recovery-stage={rec?.snapshot.stage ?? ''}
      data-recovery-error={rec?.snapshot.errorMessage ?? ''}
    >
      <button type="button" data-testid="ap-toggle-expand" onClick={() => props.onToggleExpand()} />
      <button type="button" data-testid="ap-retry" onClick={() => props.onRetryLoad()} />
      <button type="button" data-testid="ap-close" onClick={() => props.onClose()} />
      <button type="button" data-testid="ap-select" onClick={() => props.onSelect('a2')} />
      <button type="button" data-testid="ap-select-a3" onClick={() => props.onSelect('a3')} />
      <button type="button" data-testid="ap-select-a4" onClick={() => props.onSelect('a4')} />
      <button type="button" data-testid="ap-select-version" onClick={() => props.onSelectVersion('v2')} />
      <button type="button" data-testid="ap-select-version-unknown" onClick={() => props.onSelectVersion('vx')} />
      <button
        type="button"
        data-testid="ap-save"
        onClick={() => {
          void props
            .onSave(props.current?.versionId ?? 'v1', 'saved content', 'saved title')
            .then((res) => log('save-ok', res.id), (err: unknown) => log('save-err', err instanceof Error ? err.message : String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-revert"
        onClick={() => {
          void props
            .onRevert('v1')
            .then(() => log('revert-ok'), (err: unknown) => log('revert-err', String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-revert-same"
        onClick={() => {
          void props
            .onRevert(props.current?.versionId ?? 'v1')
            .then(() => log('revert-ok'), (err: unknown) => log('revert-err', String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-compare"
        onClick={() => {
          void props
            .onCompareVersions?.('v1', 'v2')
            .then((res) => log('compare-ok', res), (err: unknown) => log('compare-err', err instanceof Error ? err.message : String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-read-doc"
        onClick={() => {
          void props
            .onReadVersionDoc?.('v1')
            .then((res) => log('read-ok', res.id), (err: unknown) => log('read-err', err instanceof Error ? err.message : String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-apply-proposal"
        onClick={() => {
          void props
            .onApplyProposal?.('prop1')
            .then((res) => log('apply-ok', res.id), (err: unknown) => log('apply-err', err instanceof Error ? err.message : String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-reject-proposal"
        onClick={() => {
          void props
            .onRejectProposal?.('prop1')
            .then((res) => log('reject-ok', res.status), (err: unknown) => log('reject-err', err instanceof Error ? err.message : String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-export-pdf"
        onClick={() => {
          void props
            .onExportArtifact?.({
              conversationId: props.conversationId ?? 'c1',
              artifactId: props.current?.id ?? 'a1',
              versionId: props.displayed?.versionId ?? null,
              targetPath: '/tmp/out.pdf',
              mode: 'pdf',
            })
            .then((res) => log('export-ok', res.mode), (err: unknown) => log('export-err', String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-export-png"
        onClick={() => {
          void props
            .onExportArtifact?.({
              conversationId: props.conversationId ?? 'c1',
              artifactId: props.current?.id ?? 'a1',
              versionId: props.displayed?.versionId ?? null,
              targetPath: '/tmp/out.png',
              mode: 'png',
            })
            .then((res) => log('export-ok', res.mode), (err: unknown) => log('export-err', String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-export-other"
        onClick={() => {
          void props
            .onExportArtifact?.({
              conversationId: props.conversationId ?? 'c1',
              artifactId: props.current?.id ?? 'a1',
              versionId: props.displayed?.versionId ?? null,
              targetPath: '/tmp/out.md',
              mode: 'markdown',
            })
            .then((res) => log('export-ok', res.mode), (err: unknown) => log('export-err', String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-pick-path"
        onClick={() => {
          void props
            .onPickSavePath?.('name', 'pdf')
            .then((res) => log('pick-ok', res), (err: unknown) => log('pick-err', String(err)))
        }}
      />
      <button type="button" data-testid="ap-open-source" onClick={() => props.onOpenSource?.('label1')} />
      <button type="button" data-testid="ap-select-target" onClick={() => props.onSelectTarget?.({ kind: 'x' } as never)} />
      {rec && (
        <>
          <button type="button" data-testid="rec-retry" onClick={() => rec.onRequestRetry()} />
          <button type="button" data-testid="rec-confirm-html" onClick={() => rec.onConfirmHtmlReload()} />
          <button type="button" data-testid="rec-cancel-html" onClick={() => rec.onCancelHtmlReload()} />
          <button type="button" data-testid="rec-continue" onClick={() => rec.onContinueWaiting()} />
          <button type="button" data-testid="rec-ensure" onClick={() => rec.onEnsurePreview()} />
          <button
            type="button"
            data-testid="rec-iframe-load"
            onClick={() =>
              rec.onIframeLoad({ conversationId: 'c1', artifactId: 'a1', versionId: 'v1', attempt: 1 })
            }
          />
          <button type="button" data-testid="rec-render-error" onClick={() => rec.onRenderError('render boom')} />
        </>
      )}
    </div>
  )
}

function DraftPreviewStub(props: Parameters<typeof actualDraftPreview.DraftPreview>[0]) {
  return <div data-testid="draft-preview">{props.draft.title}</div>
}

function ChatPaneStub(props: Parameters<typeof actualChatPane.ChatPane>[0]) {
  return (
    <div
      data-testid="chat-pane"
      data-artifact-count={String(props.artifactCount)}
      data-panel-open={String(props.panelOpen)}
      data-unread={String(Boolean(props.hasUnreadArtifactUpdate))}
      data-context={props.activeArtifactContext ? `${props.activeArtifactContext.artifactId}:${props.activeArtifactContext.displayedVersionId ?? ''}` : ''}
      data-highlight={props.highlightMessageId ?? ''}
      data-focus-seq={String(props.focusRequestSeq ?? 0)}
    >
      <button
        type="button"
        data-testid="chat-open-sources"
        onClick={() => props.onOpenSources([makeSource('chat-src')], 'chat-src')}
      />
      <button type="button" data-testid="chat-clear-highlight" onClick={() => props.onClearHighlightMessage()} />
    </div>
  )
}

function SourcePanelStub(props: Parameters<typeof actualSourcePanel.SourcePanel>[0]) {
  return (
    <div
      data-testid="source-panel"
      data-sources={String(props.sources.length)}
      data-selected={props.selectedLabel ?? ''}
    >
      <button type="button" data-testid="source-select" onClick={() => props.onSelectLabel('label2')} />
      <button type="button" data-testid="source-open-url" onClick={() => props.onOpenUrl('https://example.test/safe')} />
      <button type="button" data-testid="source-close" onClick={props.onClose} />
    </div>
  )
}

function LibraryViewStub(props: Parameters<typeof actualLibraryView.LibraryView>[0]) {
  return (
    <div data-testid="library-view" data-active-conv={props.activeConversationId ?? ''}>
      <button type="button" data-testid="lib-open-artifact" onClick={() => props.onOpenArtifact('lib-conv', 'lib-art', 'lib-ver')} />
      <button type="button" data-testid="lib-copied" onClick={() => props.onArtifactCopied?.('copy-conv', 'copy-art')} />
    </div>
  )
}

function SearchViewStub(props: Parameters<typeof actualSearchView.SearchView>[0]) {
  return (
    <div data-testid="search-view">
      <button type="button" data-testid="search-jump-message" onClick={() => props.onJumpToMessage('jump-conv', 'msg-1')} />
      <button
        type="button"
        data-testid="search-jump-artifact"
        onClick={() => props.onJumpToArtifact('jump-conv', 'jump-art', 'jump-ver')}
      />
      <button type="button" data-testid="search-copied" onClick={() => props.onArtifactCopied?.('copy-conv', 'copy-art')} />
    </div>
  )
}

function ProjectsViewStub(props: Parameters<typeof actualProjectsView.ProjectsView>[0]) {
  return (
    <div data-testid="projects-view" data-selected-project={props.selectedProjectId ?? ''}>
      <button type="button" data-testid="projects-open-conv" onClick={() => props.onOpenConversation('proj-conv')} />
      <button
        type="button"
        data-testid="projects-open-artifact"
        onClick={() => props.onOpenArtifact('proj-conv', 'proj-art', 'proj-ver')}
      />
      <button type="button" data-testid="projects-changed" onClick={() => props.onProjectsChanged?.()} />
      <button type="button" data-testid="projects-select" onClick={() => props.onSelectProject?.('p1')} />
    </div>
  )
}

function ResizeHandleStub(props: Parameters<typeof actualResizeHandle.ResizeHandle>[0]) {
  return (
    <div data-testid="resize-handle">
      <button type="button" data-testid="resize-zero" onClick={() => props.onResize(0, 0)} />
      <button type="button" data-testid="resize-min" onClick={() => props.onResize(-100, 1000)} />
      <button type="button" data-testid="resize-drag" onClick={() => props.onResize(600, 1000)} />
      <button type="button" data-testid="resize-max" onClick={() => props.onResize(9999, 1000)} />
      <button type="button" data-testid="resize-start" onClick={() => props.onDraggingChange?.(true)} />
      <button type="button" data-testid="resize-stop" onClick={() => props.onDraggingChange?.(false)} />
    </div>
  )
}

function ArchivedViewStub(props: Parameters<typeof actualArchivedView.ArchivedView>[0]) {
  return (
    <div data-testid="archived-view">
      <button type="button" data-testid="archived-open" onClick={() => props.onOpenConversation('arch-conv')} />
      <button type="button" data-testid="archived-unarchive" onClick={() => void props.onUnarchive('arch-conv')} />
      <button type="button" data-testid="archived-delete" onClick={() => void props.onDelete('arch-conv')} />
    </div>
  )
}

function SettingsModalStub() {
  return <div data-testid="settings-modal" />
}

const ActualArtifactPanel = actualArtifactPanel.ArtifactPanel
const ActualDraftPreview = actualDraftPreview.DraftPreview
const ActualChatPane = actualChatPane.ChatPane
const ActualSourcePanel = actualSourcePanel.SourcePanel
const ActualLibraryView = actualLibraryView.LibraryView
const ActualSearchView = actualSearchView.SearchView
const ActualProjectsView = actualProjectsView.ProjectsView
const ActualArchivedView = actualArchivedView.ArchivedView
const ActualSettingsModal = actualSettingsModal.SettingsModal
const ActualResizeHandle = actualResizeHandle.ResizeHandle

mock.module('@/features/artifact/artifact-panel', () => ({
  ...actualArtifactPanel,
  ArtifactPanel: (props: Parameters<typeof actualArtifactPanel.ArtifactPanel>[0]) =>
    stubsEnabled ? <ArtifactPanelStub {...props} /> : <ActualArtifactPanel {...props} />,
}))
mock.module('@/features/artifact/draft-preview', () => ({
  ...actualDraftPreview,
  DraftPreview: (props: Parameters<typeof actualDraftPreview.DraftPreview>[0]) =>
    stubsEnabled ? <DraftPreviewStub {...props} /> : <ActualDraftPreview {...props} />,
}))
mock.module('@/features/chat/chat-pane', () => ({
  ...actualChatPane,
  ChatPane: (props: Parameters<typeof actualChatPane.ChatPane>[0]) =>
    stubsEnabled ? <ChatPaneStub {...props} /> : <ActualChatPane {...props} />,
}))
mock.module('@/features/sources/source-panel', () => ({
  ...actualSourcePanel,
  SourcePanel: (props: Parameters<typeof actualSourcePanel.SourcePanel>[0]) =>
    stubsEnabled ? <SourcePanelStub {...props} /> : <ActualSourcePanel {...props} />,
}))
mock.module('@/features/library/library-view', () => ({
  ...actualLibraryView,
  LibraryView: (props: Parameters<typeof actualLibraryView.LibraryView>[0]) =>
    stubsEnabled ? <LibraryViewStub {...props} /> : <ActualLibraryView {...props} />,
}))
mock.module('@/features/library/search-view', () => ({
  ...actualSearchView,
  SearchView: (props: Parameters<typeof actualSearchView.SearchView>[0]) =>
    stubsEnabled ? <SearchViewStub {...props} /> : <ActualSearchView {...props} />,
}))
mock.module('@/features/projects/projects-view', () => ({
  ...actualProjectsView,
  ProjectsView: (props: Parameters<typeof actualProjectsView.ProjectsView>[0]) =>
    stubsEnabled ? <ProjectsViewStub {...props} /> : <ActualProjectsView {...props} />,
}))
mock.module('@/features/archive/archived-view', () => ({
  ...actualArchivedView,
  ArchivedView: (props: Parameters<typeof actualArchivedView.ArchivedView>[0]) =>
    stubsEnabled ? <ArchivedViewStub {...props} /> : <ActualArchivedView {...props} />,
}))
mock.module('@/features/settings/settings-modal', () => ({
  ...actualSettingsModal,
  SettingsModal: () => (stubsEnabled ? <SettingsModalStub /> : <ActualSettingsModal />),
}))
mock.module('@/components/ui/resize-handle', () => ({
  ...actualResizeHandle,
  ResizeHandle: (props: Parameters<typeof actualResizeHandle.ResizeHandle>[0]) =>
    stubsEnabled ? <ResizeHandleStub {...props} /> : <ActualResizeHandle {...props} />,
}))

const { App } = await import('@/App')

const initialPreferences: RuntimePreferences = getState().preferences
const spies: Array<{ mockRestore: () => void }> = []
type ApiMock = {
  mockImplementation: (fn: (...args: unknown[]) => unknown) => ApiMock
  mockResolvedValue: (value: unknown) => ApiMock
  mockResolvedValueOnce: (value: unknown) => ApiMock
  mockRejectedValueOnce: (reason: unknown) => ApiMock
  mock: { calls: unknown[][] }
  mockRestore: () => void
}
let apiMock: Record<string, ApiMock> = {}

function stubApi(name: string, impl: (...args: unknown[]) => unknown): ApiMock {
  const spy = spyOn(api, name as keyof typeof api) as unknown as ApiMock
  spy.mockImplementation(impl)
  spies.push(spy)
  return spy
}

function setupTauri() {
  const calls: Array<{ cmd: string; args: Record<string, unknown> | undefined }> = []
  let callbackId = 0
  const internals = {
    metadata: { currentWindow: { label: 'main' } },
    invoke: mock(async (cmd: string, args?: Record<string, unknown>) => {
      calls.push({ cmd, args })
      if (cmd === 'plugin:window|is_maximized') return false
      if (cmd === 'plugin:event|listen') return 42
      return null
    }),
    transformCallback: mock(() => ++callbackId),
    unregisterCallback: mock(() => {}),
  }
  ;(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = internals
  ;(window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ ??= {
    unregisterListener: () => {},
  }
  return { calls, internals }
}

function seedConversation(conv: Conversation, extraConversations: Conversation[] = []) {
  const all = [conv, ...extraConversations]
  Object.assign(getState(), {
    conversations: all,
    conversationsLoaded: true,
    activeId: conv.id,
  })
  apiMock.conversationList?.mockResolvedValue(all)
}

beforeEach(() => {
  __setStoreApiForTest(null)
  stubLog.length = 0
  apiMock = {}
  const prefs = { ...initialPreferences }
  Object.assign(getState(), {
    conversations: [],
    conversationsLoaded: false,
    activeId: null,
    projects: [],
    preferences: prefs,
    stylePacks: [],
    messages: {},
    messagePagination: {},
    messageSources: {},
    pendingMemoryProposals: {},
    conversationTasks: {},
    researchProgress: {},
    pendingArtifactTarget: null,
    drafts: {},
    artifactDrafts: {},
    lastArtifactEvent: null,
    lastTimelineReset: null,
    inflight: {},
    loadError: null,
    settingsOpen: false,
    settingsTarget: null,
    pendingToolApprovals: [],
  })
  localStorage.clear()
  setupTauri()
  apiMock.conversationList = stubApi('conversationList', async () => [])
  apiMock.conversationCreate = stubApi('conversationCreate', async () => makeConversation({ id: 'new-conv', title: '新会话' }))
  apiMock.conversationConfigure = stubApi('conversationConfigure', async (_id, mode, override) => ({
    ...makeConversation(),
    systemPromptMode: mode,
    systemPromptOverride: override,
  }))
  apiMock.conversationSetArchived = stubApi('conversationSetArchived', async (_id, archived) => ({
    ...makeConversation(),
    archived,
    archivedAt: archived ? 9999 : null,
  }))
  apiMock.conversationDelete = stubApi('conversationDelete', async () => undefined)
  apiMock.conversationRename = stubApi('conversationRename', async (_id, title) => ({
    ...makeConversation(),
    title,
  }))
  apiMock.messageListPage = stubApi('messageListPage', async () => emptyPage)
  apiMock.messageListAround = stubApi('messageListAround', async () => emptyPage)
  apiMock.messageListFavorites = stubApi('messageListFavorites', async () => [])
  apiMock.smartFilterList = stubApi('smartFilterList', async () => [])
  apiMock.smartFilterSave = stubApi(
    'smartFilterSave',
    async (name, filterAst, projectId) => ({
      id: 'sf-1',
      name: String(name),
      filterAst: (filterAst ?? {}) as Record<string, unknown>,
      projectId: projectId == null ? null : String(projectId),
      createdAt: 1,
      updatedAt: 1,
    }),
  )
  apiMock.smartFilterDelete = stubApi('smartFilterDelete', async () => undefined)
  apiMock.conversationListTrash = stubApi('conversationListTrash', async () => [])
  apiMock.conversationTrash = stubApi('conversationTrash', async (id) =>
    makeConversation({ id: String(id) }),
  )
  apiMock.conversationRestore = stubApi('conversationRestore', async (id) =>
    makeConversation({ id: String(id) }),
  )
  apiMock.conversationPurge = stubApi('conversationPurge', async () => undefined)
  apiMock.conversationBatchAction = stubApi('conversationBatchAction', async (input) => ({
    requestId: String((input as { requestId?: unknown })?.requestId ?? ''),
    idempotentReplay: false,
    itemResults: [],
  }))
  apiMock.conversationPickExportDir = stubApi('conversationPickExportDir', async () => null)
  apiMock.shortcutBindingsGet = stubApi('shortcutBindingsGet', async () => [])
  apiMock.memoryProposalList = stubApi('memoryProposalList', async () => [])
  apiMock.taskProgressList = stubApi('taskProgressList', async () => [])
  apiMock.providerList = stubApi('providerList', async () => [])
  apiMock.runtimePreferencesGet = stubApi('runtimePreferencesGet', async () => prefs)
  apiMock.agentToolList = stubApi('agentToolList', async () => [])
  apiMock.searchProviderList = stubApi('searchProviderList', async () => [])
  apiMock.fetchOverviewGet = stubApi('fetchOverviewGet', async () => null)
  apiMock.stylePackList = stubApi('stylePackList', async () => [])
  apiMock.projectList = stubApi('projectList', async () => [])
  apiMock.settingsGet = stubApi('settingsGet', async () => null)
  apiMock.settingsSet = stubApi('settingsSet', async () => undefined)
  apiMock.smartSettings = stubApi('smartSettings', async () => ({
    enabled: true,
    privateSessions: [],
  } satisfies SmartSettings))
  apiMock.memoryChanges = stubApi('memoryChanges', async () => [])
  apiMock.openExternalUrl = stubApi('openExternalUrl', async () => undefined)
  apiMock.projectMoveConversation = stubApi('projectMoveConversation', async (id, projectId) => ({
    ...makeConversation({ id: String(id) }),
    projectId: projectId === null ? null : String(projectId),
  }))
  apiMock.artifactList = stubApi('artifactList', async () => [])
  apiMock.artifactRead = stubApi('artifactRead', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactHistory = stubApi('artifactHistory', async () => [])
  apiMock.artifactProposalList = stubApi('artifactProposalList', async () => [])
  apiMock.sourcesForArtifactVersion = stubApi('sourcesForArtifactVersion', async () => [])
  apiMock.artifactPreviewRegister = stubApi('artifactPreviewRegister', async () => ({ id: 'preview', url: 'muse://preview' }))
  apiMock.artifactPreviewRelease = stubApi('artifactPreviewRelease', async () => undefined)
  apiMock.artifactUpdate = stubApi('artifactUpdate', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactRevert = stubApi('artifactRevert', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactDiff = stubApi('artifactDiff', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactProposalApply = stubApi('artifactProposalApply', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactProposalReject = stubApi('artifactProposalReject', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactExport = stubApi('artifactExport', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactExportPng = stubApi('artifactExportPng', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactExportPdf = stubApi('artifactExportPdf', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactPickExportPath = stubApi('artifactPickExportPath', async () => {
    throw new Error('not configured')
  })
})

afterEach(async () => {
  cleanup()
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0))
  })
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
  while (spies.length > 0) spies.pop()?.mockRestore()
  __setStoreApiForTest(null)
})

afterAll(() => {
  stubsEnabled = false
})

describe('App shell', () => {
  it('restores persisted sidebar/artifact UI state and falls back for invalid storage', async () => {
    const conv = makeConversation({ id: 'c1', title: '持久化会话' })
    seedConversation(conv)
    localStorage.setItem('muse-sidebar-ui', JSON.stringify({ collapsed: true, view: 'projects', selectedProjectId: 'p1' }))
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: true }, activeArtifact: { c1: 'a1' } }))
    localStorage.setItem('muse-split', '{broken')
    const { unmount } = render(<App />)
    await waitUntil(() => screen.queryByTestId('projects-view') !== null)
    expect(screen.getByTestId('projects-view').getAttribute('data-selected-project')).toBe('p1')
    expect(screen.getByRole('button', { name: '展开边栏' })).toBeTruthy()
    await waitUntil(() => {
      const stored = localStorage.getItem('muse-sidebar-ui')
      return stored !== null && JSON.parse(stored).collapsed === true
    })
    expect(JSON.parse(localStorage.getItem('muse-split') ?? '{}')).toEqual({})
    expect(JSON.parse(localStorage.getItem('muse-artifact-ui') ?? '{}')).toEqual({
      panelOpen: { c1: true },
      activeArtifact: { c1: 'a1' },
    })
    unmount()

    // Invalid selections fall back to defaults and still render chat.
    localStorage.setItem('muse-sidebar-ui', JSON.stringify({ collapsed: 'yes', view: 'bogus', selectedProjectId: 12 }))
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: [], activeArtifact: [] }))
    const second = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(screen.getByRole('button', { name: '折叠边栏' })).toBeTruthy()
    second.unmount()

    localStorage.setItem('muse-sidebar-ui', '{not json')
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: {}, activeArtifact: [] }))
    const third = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    third.unmount()

    localStorage.setItem('muse-sidebar-ui', '42')
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: {}, activeArtifact: {} }))
    const fourth = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    fourth.unmount()

    localStorage.setItem('muse-sidebar-ui', JSON.stringify({ collapsed: false, view: 'chat', selectedProjectId: null }))
    localStorage.setItem('muse-artifact-ui', '{bad json')
    const fifth = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    fifth.unmount()
  })

  it('renders default shell, no active conversation guard callbacks and draft preview', async () => {
    const user = userEvent.setup()
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { none: true }, activeArtifact: {} }))
    const { unmount } = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(screen.getByTestId('artifact-panel')).toBeTruthy()
    expect(screen.queryByTestId('draft-preview')).toBeNull()

    const panel = screen.getByTestId('artifact-panel')
    await user.click(panel.querySelector('[data-testid="ap-save"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'save-err'))
    expect(stubLog.find((e) => e[0] === 'save-err')?.[1]).toBe('当前没有可保存的作品')
    await user.click(panel.querySelector('[data-testid="ap-revert"]')!)
    await user.click(panel.querySelector('[data-testid="ap-compare"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'compare-err'))
    expect(stubLog.find((e) => e[0] === 'compare-err')?.[1]).toBe('当前没有可比较的作品')
    await user.click(panel.querySelector('[data-testid="ap-read-doc"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'read-err'))
    expect(stubLog.find((e) => e[0] === 'read-err')?.[1]).toBe('当前没有可读取的作品')
    await user.click(panel.querySelector('[data-testid="ap-apply-proposal"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'apply-err'))
    expect(stubLog.find((e) => e[0] === 'apply-err')?.[1]).toBe('当前没有活动会话')
    await user.click(panel.querySelector('[data-testid="ap-reject-proposal"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'reject-err'))
    expect(stubLog.find((e) => e[0] === 'reject-err')?.[1]).toBe('当前没有活动会话')
    await user.click(panel.querySelector('[data-testid="ap-select"]')!)
    await user.click(panel.querySelector('[data-testid="ap-select-version"]')!)
    expect(stubLog.filter((e) => e[0] === 'save-err').length).toBe(1)

    // Export branches with API errors surface through log.
    apiMock.artifactExportPdf.mockRejectedValueOnce(new Error('pdf fail'))
    await user.click(panel.querySelector('[data-testid="ap-export-pdf"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'export-err'))
    apiMock.artifactExportPng.mockResolvedValueOnce({ path: 'p', bytesWritten: 1, sha256: 'x', mode: 'png', sidecarPath: null, warnings: [] })
    await user.click(panel.querySelector('[data-testid="ap-export-png"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'export-ok' && e[1] === 'png'))
    apiMock.artifactExport.mockResolvedValueOnce({ path: 'p', bytesWritten: 1, sha256: 'x', mode: 'markdown', sidecarPath: null, warnings: [] })
    await user.click(panel.querySelector('[data-testid="ap-export-other"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'export-ok' && e[1] === 'markdown'))

    // Pick save path success/failure.
    apiMock.artifactPickExportPath.mockResolvedValueOnce({ path: '/tmp/a.pdf', overwriteConfirmed: false })
    await user.click(panel.querySelector('[data-testid="ap-pick-path"]')!)
    await waitUntil(() => stubLog.some((e) => e[0] === 'pick-ok'))
    expect(stubLog.find((e) => e[0] === 'pick-ok')?.[1]).toEqual({ path: '/tmp/a.pdf', overwriteConfirmed: false })
    apiMock.artifactPickExportPath.mockRejectedValueOnce(new Error('cancel'))
    await user.click(panel.querySelector('[data-testid="ap-pick-path"]')!)
    await waitUntil(() => stubLog.filter((e) => e[0] === 'pick-ok').length === 2)
    expect(stubLog.filter((e) => e[0] === 'pick-ok')[1]?.[1]).toBeNull()

    // Chat sources open/close, selected label update and safe URL open.
    await user.click(screen.getByTestId('chat-open-sources'))
    await waitUntil(() => screen.queryByTestId('source-panel') !== null)
    expect(screen.getByTestId('source-panel').getAttribute('data-sources')).toBe('1')
    expect(screen.getByTestId('source-panel').getAttribute('data-selected')).toBe('chat-src')
    await user.click(screen.getByTestId('source-select'))
    expect(screen.getByTestId('source-panel').getAttribute('data-selected')).toBe('label2')
    await user.click(screen.getByTestId('source-open-url'))
    expect(apiMock.openExternalUrl.mock.calls[0]?.[0]).toBe('https://example.test/safe')
    apiMock.openExternalUrl.mockRejectedValueOnce(new Error('blocked'))
    await user.click(screen.getByTestId('source-open-url'))
    await user.click(screen.getByTestId('source-close'))
    await waitUntil(() => screen.queryByTestId('source-panel') === null)

    // Highlight message clear and selection target callback move back to chat view.
    await user.click(screen.getByTestId('chat-clear-highlight'))
    await user.click(panel.querySelector('[data-testid="ap-select-target"]')!)
    expect(getState().pendingArtifactTarget).toEqual({ kind: 'x' })

    // Draft preview renders with active conversation even without an open panel.
    unmount()
    const conv = makeConversation()
    apiMock.conversationList.mockResolvedValue([conv])
    Object.assign(getState(), {
      conversations: [conv],
      activeId: 'c1',
      artifactDrafts: {
        c1: { type: 'artifactDraft', requestId: 'r1', artifactId: 'a1', seq: 1, title: '草稿标题', content: '{}' },
      },
    })
    render(<App />)
    await waitUntil(() => screen.queryByTestId('draft-preview') !== null)
    expect(screen.getByTestId('draft-preview').textContent).toBe('草稿标题')
  })

  it('switches views, handles jumps, navigation callbacks, guards and sidebar project moves', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    apiMock.projectList.mockResolvedValue([makeProjectSummary('p1', '项目一')])
    apiMock.messageListAround.mockRejectedValueOnce(new Error('msg missing'))
    apiMock.artifactList.mockImplementation(async (convId) => {
      const c = String(convId)
      if (c === 'c1') return []
      return [makeArtifactSummary({ id: `${c}-art`, conversationId: c, currentVersionId: 'v1' })]
    })
    apiMock.artifactRead.mockImplementation(async (id, versionId) =>
      makeArtifactDoc({
        id: String(id),
        conversationId: String(id).replace(/-art$/, ''),
        versionId: versionId ? String(versionId) : 'v1',
      }),
    )
    render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(document.querySelector('header span[title="会话一"]')).not.toBeNull()

    // Collapse via titlebar, toggle via Ctrl+B, toggle settings via Ctrl+,.
    await user.click(screen.getByRole('button', { name: '折叠边栏' }))
    await waitUntil(() => screen.getByRole('button', { name: '展开边栏' }) !== null)
    await waitUntil(() => {
      const stored = localStorage.getItem('muse-sidebar-ui')
      return stored !== null && JSON.parse(stored).collapsed === true
    })
    fireEvent.keyDown(window, { key: 'b', ctrlKey: true })
    await waitUntil(() => screen.getByRole('button', { name: '折叠边栏' }) !== null)
    fireEvent.keyDown(window, { key: ',', ctrlKey: true })
    expect(getState().settingsOpen).toBe(true)
    fireEvent.keyDown(window, { key: ',', ctrlKey: true })
    expect(getState().settingsOpen).toBe(false)

    // Search view: jump to message with stale/failed lookup then found highlight clear.
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await waitUntil(() => screen.queryByTestId('search-view') !== null)
    expect(document.querySelector('header span[title="会话一"]')).toBeNull()
    await user.click(screen.getByTestId('search-jump-message'))
    await waitUntil(() => getState().activeId === 'jump-conv')
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(screen.getByTestId('chat-pane').getAttribute('data-highlight')).toBe('')
    Object.assign(getState(), { messages: { 'jump-conv': [{ id: 'msg-1' } as never] } })
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await user.click(await screen.findByTestId('search-jump-message'))
    await waitUntil(() => screen.getByTestId('chat-pane').getAttribute('data-highlight') === 'msg-1')
    await user.click(screen.getByTestId('chat-clear-highlight'))
    expect(screen.getByTestId('chat-pane').getAttribute('data-highlight')).toBe('')

    // Same-conversation jump artifact uses direct loadArtifacts branch.
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await user.click(await screen.findByTestId('search-jump-artifact'))
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    expect(screen.getByTestId('artifact-panel').getAttribute('data-conversation-id')).toBe('jump-conv')
    await waitUntil(() => apiMock.artifactRead.mock.calls.some((c) => c[1] === 'jump-ver'))

    // Switch to c1 then jump artifact across conversations via pendingJump.
    await user.click(document.querySelector('li[data-conversation-id="c1"] button')!)
    await waitUntil(() => getState().activeId === 'c1')
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await user.click(await screen.findByTestId('search-jump-artifact'))
    await waitUntil(() => getState().activeId === 'jump-conv')
    await waitUntil(() => apiMock.artifactList.mock.calls.filter((c) => c[0] === 'jump-conv').length >= 3)
    expect(screen.getByTestId('artifact-panel').getAttribute('data-conversation-id')).toBe('jump-conv')

    // Copied callback jumps with null version.
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await user.click(await screen.findByTestId('search-copied'))
    await waitUntil(() => getState().activeId === 'copy-conv')
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-conversation-id') === 'copy-conv')

    // Library view callbacks.
    await user.click(screen.getByRole('button', { name: '作品库' }))
    await waitUntil(() => screen.queryByTestId('library-view') !== null)
    await user.click(screen.getByTestId('lib-open-artifact'))
    await waitUntil(() => getState().activeId === 'lib-conv')
    await waitUntil(() => apiMock.artifactList.mock.calls.some((c) => c[0] === 'lib-conv'))
    await user.click(screen.getByRole('button', { name: '作品库' }))
    await user.click(await screen.findByTestId('lib-copied'))
    await waitUntil(() => getState().activeId === 'copy-conv')

    // Projects view callbacks: select project, open conversation, open artifact, projects changed.
    await user.click(screen.getByRole('button', { name: '项目' }))
    await waitUntil(() => screen.queryByTestId('projects-view') !== null)
    await user.click(screen.getByTestId('projects-select'))
    await waitUntil(() => screen.getByTestId('projects-view').getAttribute('data-selected-project') === 'p1')
    const convListCallsBefore = apiMock.conversationList.mock.calls.length
    const projectListCallsBefore = apiMock.projectList.mock.calls.length
    await user.click(screen.getByTestId('projects-changed'))
    await waitUntil(() => apiMock.conversationList.mock.calls.length > convListCallsBefore)
    await waitUntil(() => apiMock.projectList.mock.calls.length > projectListCallsBefore)
    await user.click(screen.getByTestId('projects-open-conv'))
    await waitUntil(() => getState().activeId === 'proj-conv')
    await waitUntil(() => Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq')) >= 1)
    await user.click(screen.getByRole('button', { name: '项目' }))
    await user.click(await screen.findByTestId('projects-open-artifact'))
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-conversation-id') === 'proj-conv')

    // Archived view callbacks.
    await user.click(screen.getByRole('button', { name: '已归档' }))
    await waitUntil(() => screen.queryByTestId('archived-view') !== null)
    await user.click(screen.getByTestId('archived-open'))
    await waitUntil(() => getState().activeId === 'arch-conv')
    await user.click(screen.getByRole('button', { name: '已归档' }))
    await user.click(await screen.findByTestId('archived-unarchive'))
    await user.click(screen.getByTestId('archived-delete'))
    await waitUntil(() => apiMock.conversationDelete.mock.calls.some((c) => c[0] === 'arch-conv'))

    // Sidebar row move-to-project callback.
    await user.click(screen.getByRole('button', { name: '更多操作「会话一」' }))
    const menu = await screen.findByRole('menu', { name: '「会话一」更多操作' })
    await user.click(within(menu).getByRole('menuitem', { name: /移入项目/ }))
    const dialog = await screen.findByRole('dialog', { name: '移入项目' })
    await user.click(within(dialog).getByRole('button', { name: '确定' }))
    await waitUntil(() => apiMock.projectMoveConversation.mock.calls.length === 1)
    expect(apiMock.projectMoveConversation.mock.calls[0]?.slice(0, 2)).toEqual(['c1', null])
  })

  it('toggles conversation archive/unarchive through titlebar menu and guards new conversation races', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    apiMock.conversationSetArchived.mockImplementation(async (_id, archived) => ({
      ...conv,
      archived,
      archivedAt: archived ? 9999 : null,
    }))
    const { unmount } = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    let menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: '归档会话' }))
    await waitUntil(() => apiMock.conversationSetArchived.mock.calls.length === 1)
    expect(apiMock.conversationSetArchived.mock.calls[0]?.slice(0, 2)).toEqual(['c1', true])
    unmount()

    // Archived active conversation shows unarchive action.
    const archivedConv = makeConversation({ id: 'c1', title: '已归档会话', archived: true, archivedAt: 5 })
    apiMock.conversationList.mockResolvedValue([archivedConv])
    Object.assign(getState(), { conversations: [archivedConv], activeId: 'c1' })
    const second = render(<App />)
    await waitUntil(() => document.querySelector('header span[title="已归档会话"]') !== null)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    menu = await screen.findByRole('menu', { name: '会话菜单' })
    expect(screen.getAllByText('已归档').length).toBeGreaterThan(0)
    await user.click(within(menu).getByRole('menuitem', { name: '取消归档' }))
    await waitUntil(() => apiMock.conversationSetArchived.mock.calls.length === 2)
    expect(apiMock.conversationSetArchived.mock.calls[1]?.slice(0, 2)).toEqual(['c1', false])
    second.unmount()

    // New conversation keyboard shortcut creates conversation and focuses composer after two frames.
    const baseConv = makeConversation({ id: 'c1', title: '已有会话' })
    apiMock.conversationList.mockResolvedValue([baseConv])
    Object.assign(getState(), { conversations: [baseConv], activeId: 'c1' })
    const third = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    const created = makeConversation({ id: 'created', title: '新会话' })
    apiMock.conversationCreate.mockResolvedValueOnce(created)
    fireEvent.keyDown(window, { key: 'n', ctrlKey: true })
    await waitUntil(() => apiMock.conversationCreate.mock.calls.length === 1)
    await waitUntil(() => Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq')) >= 1)
    third.unmount()

    // Race: second new-conversation request supersedes the first; stale op skips focus.
    const raceBase = makeConversation({ id: 'c1', title: '已有会话' })
    apiMock.conversationList.mockResolvedValue([raceBase])
    Object.assign(getState(), { conversations: [raceBase], activeId: 'c1', artifactDrafts: {} })
    const d1 = makeDeferred<Conversation>()
    const d2 = makeDeferred<Conversation>()
    let call = 0
    apiMock.conversationCreate.mockImplementation(() => {
      call += 1
      return call === 1 ? d1.promise : d2.promise
    })
    const callsBeforeRace = apiMock.conversationCreate.mock.calls.length
    const fourth = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    const newBtn = screen.getByRole('button', { name: '新建会话' })
    fireEvent.click(newBtn)
    fireEvent.click(newBtn)
    await waitUntil(() => apiMock.conversationCreate.mock.calls.length === callsBeforeRace + 2)
    await act(async () => {
      d2.resolve(makeConversation({ id: 'new-2', title: '新会话二' }))
    })
    await act(async () => {
      d1.resolve(makeConversation({ id: 'new-1', title: '新会话一' }))
    })
    await waitUntil(() => Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq')) >= 1)
    const seqAfterRace = Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq'))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 80))
    })
    expect(Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq'))).toBe(seqAfterRace)
    fourth.unmount()
  })

  it('does not apply a late save response to another artifact in the same conversation', async () => {
    const user = userEvent.setup()
    seedConversation(makeConversation({ id: 'c1' }))
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: true }, activeArtifact: { c1: 'a1' } }))
    apiMock.artifactList.mockResolvedValue([makeArtifactSummary({ id: 'a1' }), makeArtifactSummary({ id: 'a2' })])
    apiMock.artifactRead.mockImplementation(async (id) => makeArtifactDoc({ id: String(id), versionId: String(id) + '-v1' }))
    const pending = makeDeferred<ArtifactDocument>()
    apiMock.artifactUpdate.mockImplementation(() => pending.promise)
    const view = render(<App />)
    await waitUntil(() => screen.queryByTestId('artifact-panel')?.getAttribute('data-current') === 'a1')
    await user.click(screen.getByTestId('ap-save'))
    await user.click(screen.getByTestId('ap-select'))
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-current') === 'a2')
    await act(async () => pending.resolve(makeArtifactDoc({ id: 'a1', versionId: 'a1-v2', content: 'committed' })))
    await waitUntil(() => stubLog.some((e) => e[0] === 'save-ok'))
    expect(screen.getByTestId('artifact-panel').getAttribute('data-current')).toBe('a2')
    expect(screen.getByTestId('artifact-panel').getAttribute('data-displayed')).toBe('a2-v1')
    view.unmount()
  })

  it('drives artifact panel lifecycle, saves/reverts, proposals, SVG/HTML preview and resize persistence', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: true }, activeArtifact: { c1: 'a1' } }))
    Object.assign(getState(), {
      inflight: {
        live1: {
          conversationId: 'c1',
          requestId: 'r1',
          cancelRequested: false,
          startedAt: 1,
          firstTokenAt: null,
          estimatedTokens: 1,
          liveTps: null,
        },
        live2: {
          conversationId: 'c2',
          requestId: 'r2',
          cancelRequested: false,
          startedAt: 1,
          firstTokenAt: null,
          estimatedTokens: 1,
          liveTps: null,
        },
        live3: {
          conversationId: 'c2',
          requestId: 'r3',
          cancelRequested: false,
          startedAt: 1,
          firstTokenAt: null,
          estimatedTokens: 1,
          liveTps: null,
        },
      },
    })
    const summaries = [
      makeArtifactSummary({ id: 'a1', type: 'html', title: '页面' }),
      makeArtifactSummary({ id: 'a2', type: 'svg', title: '安全矢量' }),
      makeArtifactSummary({ id: 'a3', type: 'svg', title: '危险矢量' }),
      makeArtifactSummary({ id: 'a4', type: 'markdown', title: '文档' }),
    ]
    const firstList = makeDeferred<ArtifactSummary[]>()
    let listCalls = 0
    apiMock.artifactList.mockImplementation(async () => {
      listCalls += 1
      return listCalls === 1 ? firstList.promise : summaries
    })
    let allowV2 = false
    apiMock.artifactRead.mockImplementation(async (artifactId, versionId) => {
      const id = String(artifactId)
      const v = versionId ? String(versionId) : null
      if (id === 'a1') {
        if (v === 'v2') return makeArtifactDoc({ id: 'a1', type: 'html', title: '页面', versionId: 'v2', versionNumber: 2, content: '<h1>v2</h1>' })
        return makeArtifactDoc({ id: 'a1', type: 'html', title: '页面', versionId: 'v1', versionNumber: 1, content: '<h1>hi</h1>' })
      }
      if (id === 'a2') {
        return makeArtifactDoc({
          id: 'a2',
          type: 'svg',
          title: '安全矢量',
          versionId: 'sv1',
          versionNumber: 1,
          content: '<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"/></svg>',
        })
      }
      if (id === 'a3') {
        return makeArtifactDoc({
          id: 'a3',
          type: 'svg',
          title: '危险矢量',
          versionId: 'sv2',
          versionNumber: 1,
          content: '<div>not an svg</div>',
        })
      }
      if (id === 'a4') {
        if (v === 'v2') {
          if (!allowV2) throw new Error('version fail')
          return makeArtifactDoc({ id: 'a4', type: 'markdown', title: '文档', versionId: 'v2', versionNumber: 2, content: '# v2' })
        }
        if (v === 'vx') throw new Error('vx fail')
        return makeArtifactDoc({ id: 'a4', type: 'markdown', title: '文档', versionId: 'mv1', versionNumber: 1, content: '# hi' })
      }
      throw new Error('unexpected artifact')
    })
    apiMock.artifactHistory.mockResolvedValue([
      makeVersion({ id: 'v1', versionNumber: 1 }),
      makeVersion({ id: 'v2', versionNumber: 2 }),
    ])
    apiMock.artifactProposalList.mockResolvedValue([makeProposal({ id: 'prop1', status: 'pending' })])
    apiMock.sourcesForArtifactVersion.mockResolvedValue([makeSource('label1')])
    let registrationCount = 0
    apiMock.artifactPreviewRegister.mockImplementation(async () => {
      registrationCount += 1
      return { id: `reg-${registrationCount}`, url: `muse://preview/${registrationCount}` }
    })
    apiMock.artifactPreviewRelease.mockResolvedValue(undefined)
    apiMock.artifactUpdate.mockResolvedValue(
      makeArtifactDoc({ id: 'a1', type: 'html', title: '保存后', versionId: 'v3', versionNumber: 3, content: 'saved content' }),
    )
    apiMock.artifactRevert.mockResolvedValue(
      makeArtifactDoc({ id: 'a1', type: 'html', title: '页面', versionId: 'v4', versionNumber: 4, content: 'reverted' }),
    )
    apiMock.artifactDiff.mockResolvedValue({ identical: false } as never)
    apiMock.artifactProposalApply.mockResolvedValue(
      makeArtifactDoc({ id: 'a1', type: 'html', title: '应用后', versionId: 'v5', versionNumber: 5 }),
    )
    apiMock.artifactProposalReject.mockResolvedValue(makeProposal({ id: 'prop1', status: 'rejected' }))

    render(<App />)
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    const panel = () => screen.getByTestId('artifact-panel')
    expect(panel().getAttribute('data-loading')).toBe('true')
    expect(panel().getAttribute('data-recovery-stage')).toBe('loading')
    expect(screen.getByRole('status').textContent).toContain('后台生成中')
    await act(async () => {
      firstList.resolve(summaries)
    })
    await waitUntil(() => panel().getAttribute('data-current') === 'a1' && panel().getAttribute('data-loading') === 'false')
    expect(panel().getAttribute('data-displayed')).toBe('v1')
    expect(panel().getAttribute('data-versions')).toBe('v1,v2')
    expect(panel().getAttribute('data-proposals')).toBe('prop1:pending')
    expect(panel().getAttribute('data-sources')).toBe('1')
    expect(panel().getAttribute('data-conversation-id')).toBe('c1')
    expect(panel().getAttribute('data-agent-streaming')).toBe('true')
    expect(screen.getByTestId('chat-pane').getAttribute('data-context')).toBe('a1:v1')
    expect(screen.getByTestId('chat-pane').getAttribute('data-artifact-count')).toBe('4')
    expect(apiMock.artifactPreviewRegister).toHaveBeenCalled()

    // Artifact source panel.
    await user.click(screen.getByTestId('ap-open-source'))
    await waitUntil(() => screen.queryByTestId('source-panel') !== null)
    expect(screen.getByTestId('source-panel').getAttribute('data-selected')).toBe('label1')
    await user.click(screen.getByTestId('source-close'))
    await waitUntil(() => screen.queryByTestId('source-panel') === null)

    // Compare and read version doc.
    await user.click(screen.getByTestId('ap-compare'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'compare-ok'))
    expect(apiMock.artifactDiff.mock.calls[0]?.slice(0, 4)).toEqual(['c1', 'a1', 'v1', 'v2'])
    await user.click(screen.getByTestId('ap-read-doc'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'read-ok'))
    expect(apiMock.artifactRead).toHaveBeenCalledWith('a1', 'v1')

    // Save success and error.
    apiMock.artifactHistory.mockResolvedValueOnce([
      makeVersion({ id: 'v3', versionNumber: 3 }),
      makeVersion({ id: 'v2', versionNumber: 2 }),
      makeVersion({ id: 'v1', versionNumber: 1 }),
    ])
    await user.click(screen.getByTestId('ap-save'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'save-ok'))
    expect(apiMock.artifactUpdate).toHaveBeenCalledWith('a1', 'v1', 'saved content', 'saved title', null)
    await waitUntil(() => panel().getAttribute('data-displayed') === 'v3')
    expect(panel().getAttribute('data-current')).toBe('a1')
    expect(panel().getAttribute('data-versions')).toContain('v3')
    const committedSaves = stubLog.filter((e) => e[0] === 'save-ok').length
    apiMock.artifactHistory.mockRejectedValueOnce(new Error('history refresh failed'))
    await user.click(screen.getByTestId('ap-save'))
    await waitUntil(() => stubLog.filter((e) => e[0] === 'save-ok').length === committedSaves + 1)
    expect(stubLog.filter((e) => e[0] === 'save-err')).toHaveLength(0)
    await waitUntil(() => panel().getAttribute('data-error')?.includes('作品已保存') === true)
    apiMock.artifactUpdate.mockRejectedValueOnce(new Error('save fail'))
    await user.click(screen.getByTestId('ap-save'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'save-err'))
    expect(stubLog.find((e) => e[0] === 'save-err')?.[1]).toBe('save fail')

    // Revert failure, same-version guard and success.
    apiMock.artifactRevert.mockRejectedValueOnce(new Error('revert fail'))
    await user.click(screen.getByTestId('ap-revert'))
    await waitUntil(() => panel().getAttribute('data-error') === 'revert fail')
    expect(apiMock.artifactRevert).toHaveBeenCalledWith('a1', 'v3', 'v1')
    await user.click(screen.getByTestId('ap-revert-same'))
    expect(apiMock.artifactRevert.mock.calls.length).toBe(1)
    await user.click(screen.getByTestId('ap-revert'))
    await waitUntil(() => apiMock.artifactRevert.mock.calls.length === 2)
    await waitUntil(() => panel().getAttribute('data-error') === '')

    // Switch to HTML registration, release failure handled, SVG safe/unsafe sanitization.
    apiMock.artifactPreviewRelease.mockRejectedValueOnce(new Error('release fail'))
    await user.click(screen.getByTestId('ap-select'))
    await waitUntil(() => panel().getAttribute('data-current') === 'a2')
    await waitUntil(() => apiMock.artifactPreviewRelease.mock.calls.length >= 1)
    await user.click(screen.getByTestId('ap-select-a3'))
    await waitUntil(() => panel().getAttribute('data-recovery-error').includes('无法预览此 SVG'))
    expect(panel().getAttribute('data-recovery-stage')).toBe('error')
    await user.click(screen.getByTestId('ap-select-a4'))
    await waitUntil(() => panel().getAttribute('data-current') === 'a4')

    // Version read failures format version label with known/unknown version ids.
    await user.click(screen.getByTestId('ap-select-version'))
    await waitUntil(() => panel().getAttribute('data-error').includes('v2 读取失败：version fail'))
    await user.click(screen.getByTestId('ap-select-version-unknown'))
    await waitUntil(() => panel().getAttribute('data-error').includes('vx 读取失败：vx fail'))
    allowV2 = true
    await user.click(screen.getByTestId('ap-select-version'))
    await waitUntil(() => panel().getAttribute('data-displayed') === 'v2')

    // Proposals reject and apply.
    await user.click(screen.getByTestId('ap-reject-proposal'))
    await waitUntil(() => panel().getAttribute('data-proposals') === 'prop1:rejected')
    await user.click(screen.getByTestId('ap-apply-proposal'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'apply-ok'))
    expect(apiMock.artifactProposalApply).toHaveBeenCalledWith('c1', 'prop1')

    // Resize: zero width early return, drag skip while resizing, clamped values persist.
    await user.click(screen.getByTestId('resize-zero'))
    await user.click(screen.getByTestId('resize-start'))
    await user.click(screen.getByTestId('resize-drag'))
    expect(localStorage.getItem('muse-split')).not.toBe(JSON.stringify({ c1: 0.4 }))
    await user.click(screen.getByTestId('resize-stop'))
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-split') ?? '{}').c1 === 0.4)
    await user.click(screen.getByTestId('resize-min'))
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-split') ?? '{}').c1 === 0.64)
    await user.click(screen.getByTestId('resize-max'))
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-split') ?? '{}').c1 === 0.32)

    // Expand hides resize handle, collapse restores.
    await user.click(screen.getByTestId('ap-toggle-expand'))
    await waitUntil(() => panel().getAttribute('data-expanded') === 'true')
    expect(screen.queryByTestId('resize-handle')).toBeNull()
    await user.click(screen.getByTestId('ap-toggle-expand'))
    await waitUntil(() => screen.queryByTestId('resize-handle') !== null)

    // Recovery callback wiring.
    await user.click(screen.getByTestId('rec-retry'))
    await user.click(screen.getByTestId('rec-confirm-html'))
    await user.click(screen.getByTestId('rec-cancel-html'))
    await user.click(screen.getByTestId('rec-continue'))
    await user.click(screen.getByTestId('rec-ensure'))
    await user.click(screen.getByTestId('rec-iframe-load'))
    await user.click(screen.getByTestId('rec-render-error'))
    await waitUntil(() => panel().getAttribute('data-recovery-error') === 'render boom')

    // Close panel then reopen via titlebar workspace menu; opening second time is idempotent.
    await user.click(screen.getByTestId('ap-close'))
    await waitUntil(() => screen.queryByTestId('artifact-panel') === null)
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-artifact-ui') ?? '{}').panelOpen?.c1 === false)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    let menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-artifact-ui') ?? '{}').panelOpen?.c1 === true)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(screen.getByTestId('artifact-panel')).toBeTruthy()
  })

  it('cancels pending composer focus frames and cleans up on unmount', async () => {
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    const { unmount } = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    await userEvent.setup().click(screen.getByRole('button', { name: '项目' }))
    const projectButton = await screen.findByTestId('projects-open-conv')
    fireEvent.click(projectButton)
    fireEvent.click(projectButton)
    unmount()
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 40))
    })
  })

  it('reloads artifacts when opening workspace before the initial list resolves', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: false }, activeArtifact: {} }))
    let calls = 0
    const pending: Array<ReturnType<typeof makeDeferred<ArtifactSummary[]>>> = []
    apiMock.artifactList.mockImplementation(() => {
      calls += 1
      const d = makeDeferred<ArtifactSummary[]>()
      pending.push(d)
      return d.promise
    })
    render(<App />)
    await waitUntil(() => calls === 1)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    const menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await waitUntil(() => calls === 2)
    await act(async () => {
      pending[0]!.resolve([])
      pending[1]!.resolve([])
    })
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
  })

  it('shows artifact load errors and retries loading through the panel retry callback', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: true }, activeArtifact: {} }))
    apiMock.artifactList.mockRejectedValueOnce(new Error('list fail')).mockResolvedValueOnce([
      makeArtifactSummary({ id: 'retry-art', title: '重试作品' }),
    ])
    apiMock.artifactRead.mockResolvedValue(
      makeArtifactDoc({ id: 'retry-art', title: '重试作品', versionId: 'rv1' }),
    )
    render(<App />)
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-error').includes('list fail'))
    await user.click(screen.getByTestId('ap-retry'))
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-current') === 'retry-art')
    expect(apiMock.artifactList.mock.calls.length).toBe(2)
    expect(screen.getByTestId('artifact-panel').getAttribute('data-error')).toBe('')
  })

  it('reacts to artifact change events, unread badges and timeline resets', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: false }, activeArtifact: {} }))
    let currentList: ArtifactSummary[] = []
    apiMock.artifactList.mockImplementation(async () => currentList)
    apiMock.artifactRead.mockImplementation(async (id, versionId) =>
      makeArtifactDoc({
        id: String(id),
        conversationId: 'c1',
        title: '事件作品',
        versionId: versionId ? String(versionId) : 'v1',
      }),
    )
    render(<App />)
    await waitUntil(() => apiMock.artifactList.mock.calls.length === 1)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })

    // Background conversation event records unread for that conversation only.
    await act(async () => {
      artifactChanged('other-conv', 'other-art', 'ov1', 'create')
    })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })

    // First artifact created in active conversation auto-opens and loads.
    currentList = [makeArtifactSummary({ id: 'ev1', title: '事件一' })]
    await act(async () => {
      artifactChanged('c1', 'ev1', 'v1', 'create')
    })
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-current') === 'ev1')
    expect(screen.getByTestId('chat-pane').getAttribute('data-unread')).toBe('false')
    expect(JSON.parse(localStorage.getItem('muse-artifact-ui') ?? '{}').panelOpen.c1).toBe(true)

    // Second create while panel already open updates selected artifact without unread.
    currentList = [
      makeArtifactSummary({ id: 'ev1', title: '事件一' }),
      makeArtifactSummary({ id: 'ev2', title: '事件二' }),
    ]
    await act(async () => {
      artifactChanged('c1', 'ev2', 'v2', 'create')
    })
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-current') === 'ev2')
    expect(screen.getByTestId('chat-pane').getAttribute('data-unread')).toBe('false')

    // Close panel then update event marks unread and reloads through loadArtifacts.
    await user.click(screen.getByTestId('ap-close'))
    await waitUntil(() => screen.queryByTestId('artifact-panel') === null)
    const listCallsBefore = apiMock.artifactList.mock.calls.length
    await act(async () => {
      artifactChanged('c1', 'ev2', null, 'update')
    })
    await waitUntil(() => screen.getByTestId('chat-pane').getAttribute('data-unread') === 'true')
    await waitUntil(() => apiMock.artifactList.mock.calls.length > listCallsBefore)
    expect(screen.queryByTestId('artifact-panel')).toBeNull()

    // Update event for a non-selected artifact refreshes artifacts list directly.
    const callsBeforeDirect = apiMock.artifactList.mock.calls.length
    await act(async () => {
      artifactChanged('c1', 'ev1', null, 'update')
    })
    await waitUntil(() => apiMock.artifactList.mock.calls.length > callsBeforeDirect)
    // Direct refresh rejection is swallowed.
    apiMock.artifactList.mockRejectedValueOnce(new Error('direct fail'))
    const callsBeforeReject = apiMock.artifactList.mock.calls.length
    await act(async () => {
      artifactChanged('c1', 'ev1', null, 'update')
    })
    await waitUntil(() => apiMock.artifactList.mock.calls.length > callsBeforeReject)

    // Create event while panel is closed marks unread and loads with preferredId undefined.
    await act(async () => {
      artifactChanged('c1', 'ev3', 'v3', 'create')
    })
    await waitUntil(() => screen.getByTestId('chat-pane').getAttribute('data-unread') === 'true')

    // Opening workspace via titlebar clears unread and reopens panel.
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    let menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    await waitUntil(() => screen.getByTestId('chat-pane').getAttribute('data-unread') === 'false')
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-current') !== '')

    // Timeline reset syncs pending proposals for active artifact; mismatched conversation ignored.
    const currentId = screen.getByTestId('artifact-panel').getAttribute('data-current')!
    apiMock.artifactProposalList.mockResolvedValueOnce([
      makeProposal({ id: 'timeline-prop', artifactId: currentId, status: 'pending' }),
    ])
    Object.assign(getState(), { lastTimelineReset: { seq: 50, conversationId: 'c1' } })
    await act(async () => {
      setPendingArtifactTarget(null)
    })
    await waitUntil(() =>
      screen.getByTestId('artifact-panel').getAttribute('data-proposals').includes('timeline-prop:pending'),
    )
    expect(apiMock.artifactProposalList).toHaveBeenCalledWith('c1', currentId)
    const proposalCalls = apiMock.artifactProposalList.mock.calls.length
    apiMock.artifactProposalList.mockResolvedValueOnce([makeProposal({ id: 'ignored' })])
    Object.assign(getState(), { lastTimelineReset: { seq: 51, conversationId: 'other' } })
    await act(async () => {
      setPendingArtifactTarget(null)
    })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(apiMock.artifactProposalList.mock.calls.length).toBe(proposalCalls)

    // Already-open workspace click remains idempotent.
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(screen.getByTestId('artifact-panel')).toBeTruthy()
  })
})
