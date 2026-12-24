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
import * as actualSettingsModal from '@/features/settings/settings-modal'
import * as actualResizeHandle from '@/components/ui/resize-handle'
import * as actualEvent from '@tauri-apps/api/event'
import { Sidebar } from '@/features/sidebar/sidebar'
import { ArchivedView } from '@/features/archive/archived-view'
import {
  collectFavoriteConversationIds,
  createFavoritesRefreshGate,
  FAVORITES_CHANGED_EVENT,
  FAVORITES_STORAGE_KEY,
  notifyFavoritesChanged,
  runFavoritesRefresh,
  subscribeFavoritesChanged,
  type FavoritesChangedDetail,
} from '@/features/sidebar/favorites-sync'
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
  SmartFilter,
  SmartSettings,
  SourceBindingView,
} from '@/lib/contract'
import {
  __setStoreApiForTest,
  artifactChanged,
  getState,
  selectConversation,
  setPendingArtifactTarget,
} from '@/state/store'

mock.module('@tauri-apps/api/event', () => ({
  ...actualEvent,
  listen: async () => () => {},
}))

const { App } = await import('@/App')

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

function makeSmartFilter(overrides: Partial<SmartFilter> = {}): SmartFilter {
  const now = Date.now()
  return {
    id: 'sf1',
    name: '筛选一',
    projectId: null,
    filterAst: {},
    createdAt: now,
    updatedAt: now,
    ...overrides,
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
const log = (...entry: unknown[]) => {
  stubLog.push(entry)
}

function ArtifactPanelStub(props: Parameters<typeof actualArtifactPanel.ArtifactPanel>[0]) {
  const rec = props.recovery
  const exportWith = (mode: string, targetPath = `/tmp/out.${mode}`) => {
    void props
      .onExportArtifact?.({
        conversationId: props.conversationId ?? 'c1',
        artifactId: props.current?.id ?? 'a1',
        versionId: props.displayed?.versionId ?? null,
        targetPath,
        mode: mode as never,
        allowOverwrite: true,
      })
      .then((res) => log('export-ok', res.mode, res), (err: unknown) => log('export-err', String(err)))
  }
  return (
    <div
      data-testid="artifact-panel"
      data-loading={String(props.loading)}
      data-error={props.error ?? ''}
      data-artifacts={props.artifacts.map((a) => a.id).join(',')}
      data-active-id={props.activeId ?? ''}
      data-current={props.current?.id ?? ''}
      data-current-version={props.current?.versionId ?? ''}
      data-displayed={props.displayed?.versionId ?? ''}
      data-versions={props.versions.map((v) => v.id).join(',')}
      data-proposals={(props.proposals ?? []).map((p) => `${p.id}:${p.status}`).join(',')}
      data-sources={String((props.sources ?? []).length)}
      data-expanded={String(props.expanded)}
      data-agent-streaming={String(Boolean(props.agentStreaming))}
      data-conversation-id={props.conversationId ?? ''}
      data-recovery-stage={rec?.snapshot.stage ?? ''}
      data-recovery-phase={rec?.snapshot.phase ?? ''}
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
          void props.onRevert('v1').then(() => log('revert-ok'), (err: unknown) => log('revert-err', String(err)))
        }}
      />
      <button
        type="button"
        data-testid="ap-revert-same"
        onClick={() => {
          void props.onRevert(props.current?.versionId ?? 'v1').then(() => log('revert-ok'), (err: unknown) => log('revert-err', String(err)))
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
      {(['pdf', 'png', 'zip', 'pptx', 'markdown'] as const).map((mode) => (
        <button key={mode} type="button" data-testid={`ap-export-${mode}`} onClick={() => exportWith(mode)} />
      ))}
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
      <button
        type="button"
        data-testid="ap-select-target"
        onClick={() => props.onSelectTarget?.({ kind: 'x' } as never)}
      />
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
      data-context={
        props.activeArtifactContext
          ? `${props.activeArtifactContext.artifactId}:${props.activeArtifactContext.displayedVersionId ?? ''}`
          : ''
      }
      data-highlight={props.highlightMessageId ?? ''}
      data-focus-seq={String(props.focusRequestSeq ?? 0)}
    >
      <button
        type="button"
        data-testid="chat-open-sources"
        onClick={() => props.onOpenSources([makeSource('chat-src')], 'chat-src')}
      />
      <button type="button" data-testid="chat-open-sources-no-label" onClick={() => props.onOpenSources([])} />
      <button type="button" data-testid="chat-clear-highlight" onClick={() => props.onClearHighlightMessage()} />
      <button type="button" data-testid="chat-open-workspace" onClick={() => props.onOpenWorkspace()} />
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
mock.module('@/features/settings/settings-modal', () => ({
  ...actualSettingsModal,
  SettingsModal: () => (stubsEnabled ? <SettingsModalStub /> : <ActualSettingsModal />),
}))
mock.module('@/components/ui/resize-handle', () => ({
  ...actualResizeHandle,
  ResizeHandle: (props: Parameters<typeof actualResizeHandle.ResizeHandle>[0]) =>
    stubsEnabled ? <ResizeHandleStub {...props} /> : <ActualResizeHandle {...props} />,
}))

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
  apiMock[name] = spy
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
  window.history.replaceState(null, '', '/')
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
  apiMock.memoryProposalList = stubApi('memoryProposalList', async () => [])
  apiMock.taskProgressList = stubApi('taskProgressList', async () => [])
  apiMock.providerList = stubApi('providerList', async () => [])
  apiMock.runtimePreferencesGet = stubApi('runtimePreferencesGet', async () => prefs)
  apiMock.runtimePreferencesUpdate = stubApi('runtimePreferencesUpdate', async () => prefs)
  apiMock.agentToolList = stubApi('agentToolList', async () => [])
  apiMock.searchProviderList = stubApi('searchProviderList', async () => [])
  apiMock.fetchOverviewGet = stubApi('fetchOverviewGet', async () => null)
  apiMock.stylePackList = stubApi('stylePackList', async () => [])
  apiMock.projectList = stubApi('projectList', async () => [])
  apiMock.projectMoveConversation = stubApi('projectMoveConversation', async (id, projectId) => ({
    ...makeConversation({ id: String(id) }),
    projectId: projectId === null ? null : String(projectId),
  }))
  apiMock.settingsGet = stubApi('settingsGet', async () => null)
  apiMock.settingsSet = stubApi('settingsSet', async () => undefined)
  apiMock.smartSettings = stubApi('smartSettings', async () => ({
    enabled: true,
    privateSessions: [],
  } satisfies SmartSettings))
  apiMock.memoryChanges = stubApi('memoryChanges', async () => [])
  apiMock.memoryProposalConfirm = stubApi('memoryProposalConfirm', async () => undefined)
  apiMock.memoryProposalReject = stubApi('memoryProposalReject', async () => undefined)
  apiMock.openExternalUrl = stubApi('openExternalUrl', async () => undefined)
  apiMock.artifactList = stubApi('artifactList', async () => [])
  apiMock.artifactRead = stubApi('artifactRead', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactHistory = stubApi('artifactHistory', async () => [])
  apiMock.artifactProposalList = stubApi('artifactProposalList', async () => [])
  apiMock.sourcesForArtifactVersion = stubApi('sourcesForArtifactVersion', async () => [])
  apiMock.sourcesForMessages = stubApi('sourcesForMessages', async () => ({}))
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
  apiMock.artifactExportZip = stubApi('artifactExportZip', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactExportPptx = stubApi('artifactExportPptx', async () => {
    throw new Error('not configured')
  })
  apiMock.artifactPickExportPath = stubApi('artifactPickExportPath', async () => {
    throw new Error('not configured')
  })
  apiMock.shortcutBindingsGet = stubApi('shortcutBindingsGet', async () => [])
  apiMock.shortcutBindingsSet = stubApi('shortcutBindingsSet', async (bindings) => bindings)
  apiMock.smartFilterList = stubApi('smartFilterList', async () => [])
  apiMock.smartFilterSave = stubApi('smartFilterSave', async (name, ast, projectId) =>
    makeSmartFilter({ id: `sf-${String(name)}`, name: String(name), projectId: projectId as string | null, filterAst: ast as Record<string, unknown> }),
  )
  apiMock.smartFilterDelete = stubApi('smartFilterDelete', async () => undefined)
  apiMock.conversationBatchAction = stubApi('conversationBatchAction', async (input) => {
    const ids = (input as { ids: string[] }).ids
    return {
      requestId: 'r',
      idempotentReplay: false,
      itemResults: ids.map((id) => ({ id, ok: true })),
    }
  })
  apiMock.conversationPickExportDir = stubApi('conversationPickExportDir', async () => null)
  apiMock.conversationListTrash = stubApi('conversationListTrash', async () => [])
  apiMock.conversationTrash = stubApi('conversationTrash', async (id) => makeConversation({ id: String(id), deletedAt: 1 }))
  apiMock.conversationRestore = stubApi('conversationRestore', async (id) => makeConversation({ id: String(id) }))
  apiMock.conversationPurge = stubApi('conversationPurge', async () => undefined)
  apiMock.windowDetachConversation = stubApi('windowDetachConversation', async () => null)
  apiMock.windowReclaimBounds = stubApi('windowReclaimBounds', async () => null)
  apiMock.windowSummonMain = stubApi('windowSummonMain', async () => null)
})

afterEach(async () => {
  cleanup()
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0))
  })
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
  while (spies.length > 0) spies.pop()?.mockRestore()
  __setStoreApiForTest(null)
  delete (window as unknown as Record<string, unknown>).__museTestPatch
  document.documentElement.style.cssText = ''
  try {
    delete (document.documentElement as unknown as Record<string, unknown>).requestFullscreen
    delete (document.documentElement as unknown as Record<string, unknown>).exitFullscreen
    delete (document as unknown as Record<string, unknown>).fullscreenElement
  } catch {
    // ignore
  }
})

afterAll(() => {
  stubsEnabled = false
})

describe('favorites-sync behavior', () => {
  it('collects deduplicated conversation ids and gates stale/failed refresh results', async () => {
    const ids = collectFavoriteConversationIds([
      { conversationId: 'c-a' },
      { conversationId: 'c-b' },
      { conversationId: 'c-a' },
      { conversationId: '' },
      { conversationId: 123 as unknown as string },
      {} as never,
    ])
    expect([...ids]).toEqual(['c-a', 'c-b'])
    expect([...collectFavoriteConversationIds([])]).toEqual([])

    const gate = createFavoritesRefreshGate()
    const applied: string[][] = []
    const first = makeDeferred<Array<{ conversationId: string }>>()
    const second = makeDeferred<Array<{ conversationId: string }>>()
    let call = 0
    const run = () =>
      runFavoritesRefresh({
        gate,
        listFavorites: () => (++call === 1 ? first.promise : second.promise),
        apply: (set) => applied.push([...set].sort()),
      })
    const p1 = run()
    const p2 = run()
    second.resolve([{ conversationId: 'c-latest' }, { conversationId: 'c-latest' }])
    expect(await p2).toBe(true)
    expect(applied).toEqual([['c-latest']])
    first.resolve([{ conversationId: 'c-stale' }])
    expect(await p1).toBe(false)
    expect(applied).toEqual([['c-latest']])
    expect(
      await runFavoritesRefresh({
        gate,
        listFavorites: () => Promise.reject(new Error('offline')),
        apply: () => {
          throw new Error('must not apply')
        },
      }),
    ).toBe(false)
    expect(applied).toEqual([['c-latest']])
  })

  it('notifies and subscribes across custom and storage events, with unavailable window/localStorage branches', () => {
    const received: Array<FavoritesChangedDetail | undefined> = []
    const unsubscribe = subscribeFavoritesChanged((detail) => received.push(detail))
    notifyFavoritesChanged({ conversationId: 'c1', messageId: 'm1', favorite: true })
    expect(received).toEqual([{ conversationId: 'c1', messageId: 'm1', favorite: true }])
    expect(window.localStorage.getItem(FAVORITES_STORAGE_KEY)).toMatch(/^\d+$/)
    window.dispatchEvent(new StorageEvent('storage', { key: 'unrelated' }))
    expect(received).toHaveLength(1)
    window.dispatchEvent(new StorageEvent('storage', { key: FAVORITES_STORAGE_KEY }))
    expect(received).toHaveLength(2)
    expect(received[1]).toBeUndefined()
    window.dispatchEvent(new CustomEvent(FAVORITES_CHANGED_EVENT, { detail: { conversationId: 'c2', favorite: false } }))
    expect(received[2]).toEqual({ conversationId: 'c2', favorite: false })
    unsubscribe()
    notifyFavoritesChanged({ conversationId: 'c3', favorite: true })
    expect(received).toHaveLength(3)

    const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'window')
    const target = new EventTarget() as EventTarget & { localStorage?: Storage }
    target.localStorage = {
      setItem() {
        throw new Error('quota')
      },
    } as unknown as Storage
    try {
      Object.defineProperty(globalThis, 'window', { value: target, configurable: true, writable: true })
      const seen: Array<FavoritesChangedDetail | undefined> = []
      const stop = subscribeFavoritesChanged((detail) => seen.push(detail))
      notifyFavoritesChanged({ conversationId: 'c4', favorite: true })
      target.dispatchEvent(new CustomEvent(FAVORITES_CHANGED_EVENT, { detail: { conversationId: 'c4' } }))
      target.dispatchEvent(Object.assign(new Event('storage'), { key: FAVORITES_STORAGE_KEY }))
      expect(seen).toEqual([{ conversationId: 'c4', favorite: true }, { conversationId: 'c4' }, undefined])
      stop()
      target.dispatchEvent(new CustomEvent(FAVORITES_CHANGED_EVENT, { detail: { conversationId: 'c5' } }))
      expect(seen).toHaveLength(3)

      Object.defineProperty(globalThis, 'window', { value: undefined, configurable: true, writable: true })
      notifyFavoritesChanged({ conversationId: 'c6' })
      const noop = subscribeFavoritesChanged(() => {
        throw new Error('must not run')
      })
      noop()
    } finally {
      if (descriptor) Object.defineProperty(globalThis, 'window', descriptor)
      else {
        try {
          delete (globalThis as unknown as Record<string, unknown>).window
        } catch {
          // ignore
        }
      }
    }
  })
})

describe('ArchivedView behavior', () => {
  it('renders empty state, sorts, filters by title/project, opens and clears filters', async () => {
    const user = userEvent.setup()
    const onOpenConversation = mock((_id: string) => {})
    const props = {
      projects: [makeProjectSummary('p1', '研发')],
      onOpenConversation,
      onUnarchive: async () => {},
      onDelete: async () => {},
    }
    const empty = render(
      <ArchivedView conversations={[makeConversation({ archived: false })]} {...props} />,
    )
    expect(screen.getByRole('heading', { name: '已归档' })).toBeTruthy()
    expect(screen.getByText('暂无已归档会话')).toBeTruthy()
    expect(screen.queryByRole('searchbox')).toBeNull()
    empty.unmount()

    const conversations = [
      makeConversation({ id: 'active', title: '活跃会话' }),
      makeConversation({ id: 'a', title: 'Design Review', archived: true, projectId: 'p1', archivedAt: 3000, updatedAt: 1000 }),
      makeConversation({ id: 'b', title: '项目讨论', archived: true, projectId: 'p1', archivedAt: null, updatedAt: 4000 }),
      makeConversation({ id: 'c', title: '旧会话', archived: true, projectId: 'missing', archivedAt: 5000, updatedAt: 2000 }),
    ]
    render(<ArchivedView conversations={conversations} {...props} />)
    const items = screen.getAllByRole('listitem')
    expect(items.map((i) => i.textContent)).toEqual([
      expect.stringContaining('旧会话'),
      expect.stringContaining('项目讨论'),
      expect.stringContaining('Design Review'),
    ])
    expect(screen.getByText('3')).toBeTruthy()
    expect(items[1]!.textContent).toContain('研发')
    expect(items[0]!.textContent).not.toContain('研发')
    await user.click(screen.getByText('Design Review').closest('button')!)
    expect(onOpenConversation).toHaveBeenCalledWith('a')
    const search = screen.getByRole('searchbox', { name: '筛选已归档会话' })
    fireEvent.change(search, { target: { value: '  研发  ' } })
    await waitUntil(() => screen.getAllByRole('listitem').length === 2)
    fireEvent.change(search, { target: { value: 'DESIGN' } })
    await waitUntil(() => screen.getAllByRole('listitem').length === 1)
    fireEvent.change(search, { target: { value: '不存在' } })
    await waitUntil(() => screen.queryByText('没有匹配的已归档会话') !== null)
    expect(screen.getByText(/尝试换个关键词/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '清空筛选' }))
    await waitUntil(() => screen.getAllByRole('listitem').length === 3)
  })

  it('handles unarchive busy guard, status note and confirmed deletion', async () => {
    const user = userEvent.setup()
    const pending: Array<() => void> = []
    const onUnarchive = mock(
      (_id: string) =>
        new Promise<void>((resolve) => {
          pending.push(resolve)
        }),
    )
    let resolveDelete: (() => void) | undefined
    const onDelete = mock(
      (_id: string) =>
        new Promise<void>((resolve) => {
          resolveDelete = resolve
        }),
    )
    render(
      <ArchivedView
        conversations={[
          makeConversation({ id: 'a', title: '待归档A', archived: true, archivedAt: 3000 }),
          makeConversation({ id: 'b', title: '待归档B', archived: true, archivedAt: 2000 }),
        ]}
        projects={[]}
        onOpenConversation={() => {}}
        onUnarchive={onUnarchive}
        onDelete={onDelete}
      />,
    )
    const unarchive = screen.getAllByRole('button', { name: '取消归档' })
    await user.click(unarchive[0]!)
    expect(onUnarchive).toHaveBeenCalledWith('a')
    expect(unarchive[0]!.hasAttribute('disabled')).toBe(true)
    await user.click(unarchive[1]!)
    expect(onUnarchive).toHaveBeenCalledTimes(1)
    await act(async () => pending[0]!())
    await waitUntil(() => screen.queryByText('已取消归档「待归档A」') !== null)
    expect(unarchive[0]!.hasAttribute('disabled')).toBe(false)

    const deleteButton = screen.getAllByRole('button', { name: /删除已归档会话/ })[0]!
    await user.click(deleteButton)
    let dialog = await screen.findByRole('alertdialog', { name: '删除已归档会话？' })
    expect(dialog.textContent).toContain('「待归档A」及其全部消息与作品将被永久删除，无法恢复。')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(onDelete).not.toHaveBeenCalled()
    await user.click(deleteButton)
    dialog = await screen.findByRole('alertdialog', { name: '删除已归档会话？' })
    await user.click(within(dialog).getByRole('button', { name: '删除' }))
    expect(onDelete).toHaveBeenCalledWith('a')
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(deleteButton.hasAttribute('disabled')).toBe(true)
    await act(async () => resolveDelete?.())
    await waitUntil(() => !deleteButton.hasAttribute('disabled'))
  })
})

describe('Sidebar behavior', () => {
  it('renders navigation, settings, new conversation fallback, collapsed layout and error states', async () => {
    const user = userEvent.setup()
    const onChangeView = mock((_v: string) => {})
    const onNewConversation = mock(() => {})
    const { rerender } = render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="search"
        onChangeView={onChangeView}
        onNewConversation={onNewConversation}
      />,
    )
    expect(screen.getByRole('navigation', { name: '工作区导航' })).toBeTruthy()
    for (const label of ['搜索', '作品库', '项目', '已归档']) {
      expect(screen.getByRole('button', { name: label })).toBeTruthy()
    }
    await user.click(screen.getByRole('button', { name: '搜索' }))
    expect(onChangeView).toHaveBeenLastCalledWith('chat')
    await user.click(screen.getByRole('button', { name: '作品库' }))
    expect(onChangeView).toHaveBeenLastCalledWith('library')
    await user.click(screen.getByRole('button', { name: '项目' }))
    expect(onChangeView).toHaveBeenLastCalledWith('projects')
    await user.click(screen.getByRole('button', { name: '已归档' }))
    expect(onChangeView).toHaveBeenLastCalledWith('archived')
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    expect(onNewConversation).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: '设置' }))
    expect(getState().settingsOpen).toBe(true)
    expect(screen.getByRole('button', { name: '设置' }).getAttribute('aria-expanded')).toBe('true')

    rerender(
      <Sidebar
        collapsed
        onToggleCollapse={() => {}}
        activeView="projects"
        onChangeView={onChangeView}
        onNewConversation={onNewConversation}
      />,
    )
    expect(screen.getByRole('navigation', { name: '工作区导航' }).textContent).toBe('')
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    expect(onNewConversation).toHaveBeenCalledTimes(2)
    rerender(<Sidebar collapsed onToggleCollapse={() => {}} activeView="chat" onChangeView={onChangeView} />)
    await user.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => apiMock.conversationCreate!.mock.calls.length === 1)
    expect(onChangeView).toHaveBeenLastCalledWith('chat')

    Object.assign(getState(), { conversations: [], conversationsLoaded: true })
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} />)
    expect(screen.getByText('暂无会话')).toBeTruthy()
    getState().loadError = { kind: 'invalid', message: '加载失败' }
    rerender(<Sidebar collapsed onToggleCollapse={() => {}} />)
    expect(screen.queryByText('暂无会话')).toBeNull()
    expect(screen.queryByText('加载失败')).toBeNull()
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} />)
    expect(screen.getByRole('alert').textContent).toBe('加载失败')
  })

  it('groups conversations, shows hints and streaming, selects/renames rows, and scrolls on sequence', async () => {
    const user = userEvent.setup()
    const now = Date.now()
    const c1 = makeConversation({
      id: 'c1',
      title: '今天的会话',
      projectId: 'p1',
      systemPromptMode: 'append',
      systemPromptOverride: '自定义',
      updatedAt: now - 1000,
    })
    const c2 = makeConversation({ id: 'c2', title: '流式会话', updatedAt: now - 2000 })
    const c3 = makeConversation({ id: 'c3', title: '本周会话', updatedAt: now - 2 * 86_400_000, systemPromptMode: 'replace' })
    const c4 = makeConversation({ id: 'c4', title: '更早会话', updatedAt: now - 30 * 86_400_000 })
    const archived = makeConversation({ id: 'c5', title: '归档会话', archived: true, updatedAt: now })
    const renameSpy = spyOn(api, 'conversationRename').mockImplementation(async (id, title) => ({
      ...(id === 'c1' ? c1 : id === 'c4' ? c4 : c3),
      title: String(title),
    }))
    spies.push(renameSpy)
    apiMock.conversationRename = renameSpy as unknown as ApiMock
    Object.assign(getState(), {
      conversations: [c1, c2, c3, c4, archived],
      activeId: 'c2',
      conversationsLoaded: true,
      inflight: {
        mid: {
          conversationId: 'c2',
          requestId: 'r1',
          cancelRequested: false,
          startedAt: now,
          firstTokenAt: null,
          estimatedTokens: 1,
          liveTps: null,
        },
      },
      projects: [makeProjectSummary('p1', '研发')],
    })
    const onChangeView = mock((_v: string) => {})
    const { rerender } = render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={onChangeView}
        projects={[makeProjectSummary('p1', '研发')]}
      />,
    )
    expect(screen.getByText('今天')).toBeTruthy()
    expect(screen.getByText('过去 7 天')).toBeTruthy()
    expect(screen.getByText('更早')).toBeTruthy()
    expect(screen.queryByText('归档会话')).toBeNull()
    const c1Button = screen.getByText('今天的会话').closest('button')!
    expect(c1Button.getAttribute('title')).toContain('项目：研发 · 已设置会话指令')
    expect(c1Button.getAttribute('aria-current')).toBeNull()
    const c2Button = screen.getByText('流式会话').closest('button')!
    expect(c2Button.getAttribute('aria-current')).toBe('page')
    expect(screen.getByLabelText('生成中')).toBeTruthy()
    await user.click(c1Button)
    expect(onChangeView).toHaveBeenCalledWith('chat')
    await waitUntil(() => getState().activeId === 'c1')

    await user.dblClick(screen.getByText('今天的会话').closest('button')!)
    const input = await screen.findByRole('textbox', { name: '会话名称' })
    await user.clear(input)
    await user.type(input, '  新名字  ')
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitUntil(() => renameSpy.mock.calls.length === 1)
    expect(renameSpy).toHaveBeenCalledWith('c1', '新名字')
    await waitUntil(() => screen.queryByRole('textbox', { name: '会话名称' }) === null)

    await user.dblClick(screen.getByText('本周会话').closest('button')!)
    const input2 = await screen.findByRole('textbox', { name: '会话名称' })
    fireEvent.keyDown(input2, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('textbox', { name: '会话名称' }) === null)
    expect(renameSpy).toHaveBeenCalledTimes(1)

    await user.dblClick(screen.getByText('本周会话').closest('button')!)
    const input3 = await screen.findByRole('textbox', { name: '会话名称' })
    fireEvent.change(input3, { target: { value: '   ' } })
    fireEvent.blur(input3)
    expect(renameSpy).toHaveBeenCalledTimes(1)
    await user.dblClick(screen.getByText('更早会话').closest('button')!)
    const input4 = await screen.findByRole('textbox', { name: '会话名称' })
    fireEvent.change(input4, { target: { value: '模糊提交' } })
    fireEvent.blur(input4)
    await waitUntil(() => renameSpy.mock.calls.length === 2)
    expect(renameSpy).toHaveBeenLastCalledWith('c4', '模糊提交')

    // Enter followed by blur only commits once.
    await user.dblClick(screen.getByText('本周会话').closest('button')!)
    const input5 = await screen.findByRole('textbox', { name: '会话名称' })
    fireEvent.change(input5, { target: { value: '提交后失焦' } })
    fireEvent.keyDown(input5, { key: 'Enter' })
    fireEvent.blur(input5)
    await waitUntil(() => renameSpy.mock.calls.length === 3)
    expect(renameSpy).toHaveBeenCalledTimes(3)

    rerender(
      <Sidebar
        collapsed
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={onChangeView}
        projects={[makeProjectSummary('p1', '研发')]}
      />,
    )
    expect(screen.queryByLabelText('更多操作')).toBeNull()
    const collapsedRow = document.querySelector('li[data-conversation-id="c2"] button')!
    await user.click(collapsedRow)
    expect(onChangeView).toHaveBeenCalledWith('chat')
    fireEvent.doubleClick(collapsedRow)
    expect(screen.queryByRole('textbox', { name: '会话名称' })).toBeNull()

    // Scroll sequences.
    const scrollSpy = spyOn(HTMLElement.prototype, 'scrollIntoView').mockImplementation(() => {})
    spies.push(scrollSpy)
    getState().activeId = 'c2'
    const scrollRender = render(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={0} />)
    const nav = screen.getAllByRole('navigation', { name: '会话列表' }).at(-1)!
    nav.scrollTop = 50
    scrollRender.rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={1} />)
    await waitUntil(() => scrollSpy.mock.calls.length === 1)
    expect(scrollSpy).toHaveBeenCalledWith({ block: 'nearest' })
    scrollRender.rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={1} />)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(scrollSpy).toHaveBeenCalledTimes(1)
    getState().activeId = 'c1'
    scrollRender.rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={2} />)
    await waitUntil(() => nav.scrollTop === 0)
    Object.assign(getState(), { activeId: null })
    scrollRender.rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={3} />)
    getState().activeId = 'missing'
    scrollRender.rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} scrollToActiveSeq={4} />)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(scrollSpy).toHaveBeenCalledTimes(1)
    scrollRender.unmount()
  })

  it('action menu closes on pointer/Escape and invokes rename, archive, trash and delete', async () => {
    const user = userEvent.setup()
    const c1 = makeConversation({ id: 'c1', title: '会话一', updatedAt: 5000 })
    const c2 = makeConversation({ id: 'c2', title: '流式会话', updatedAt: 4000 })
    const c3 = makeConversation({ id: 'c3', title: '可回收', updatedAt: 3000 })
    apiMock.conversationList!.mockResolvedValue([c1, c2, c3])
    const archiveSpy = spyOn(api, 'conversationSetArchived').mockImplementation(async (id, archived) => ({
      ...(id === 'c1' ? c1 : c2),
      archived: Boolean(archived),
      archivedAt: archived ? 9999 : null,
    }))
    const deleteSpy = spyOn(api, 'conversationDelete').mockResolvedValue(undefined)
    apiMock.conversationSetArchived = archiveSpy as unknown as ApiMock
    apiMock.conversationDelete = deleteSpy as unknown as ApiMock
    spies.push(archiveSpy, deleteSpy)
    Object.assign(getState(), {
      conversations: [c1, c2, c3],
      activeId: null,
      conversationsLoaded: true,
      inflight: {
        mid: {
          conversationId: 'c2',
          requestId: null,
          cancelRequested: false,
          startedAt: 1,
          firstTokenAt: null,
          estimatedTokens: 0,
          liveTps: null,
        },
      },
    })
    const { rerender } = render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        onMoveConversationToProject={async () => {}}
      />,
    )
    const openMenu = async (title: string) => {
      await user.click(screen.getByRole('button', { name: `更多操作「${title}」` }))
      return screen.findByRole('menu', { name: `「${title}」更多操作` })
    }
    let menu = await openMenu('会话一')
    expect(within(menu).getByRole('menuitem', { name: '会话指令' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: /移入项目/ })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '重命名' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '归档' })).toBeTruthy()
    expect(within(menu).getByRole('menuitem', { name: '删除' })).toBeTruthy()
    fireEvent.pointerDown(menu)
    expect(screen.getByRole('menu', { name: '「会话一」更多操作' })).toBeTruthy()
    fireEvent.pointerDown(document.body)
    await waitUntil(() => screen.queryByRole('menu', { name: '「会话一」更多操作' }) === null)
    menu = await openMenu('会话一')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '「会话一」更多操作' }) === null)

    menu = await openMenu('会话一')
    await user.click(within(menu).getByRole('menuitem', { name: '重命名' }))
    expect(await screen.findByRole('textbox', { name: '会话名称' })).toBeTruthy()
    fireEvent.keyDown(screen.getByRole('textbox', { name: '会话名称' }), { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('textbox', { name: '会话名称' }) === null)

    menu = await openMenu('流式会话')
    const disabledArchive = within(menu).getByRole('menuitem', { name: '归档' })
    expect(disabledArchive.hasAttribute('disabled')).toBe(true)
    expect(disabledArchive.getAttribute('title')).toBe('正在生成回复，请先停止后再归档')
    const disabledTrash = within(menu).getByRole('menuitem', { name: '移入回收站' })
    expect(disabledTrash.hasAttribute('disabled')).toBe(true)
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('menu', { name: '「流式会话」更多操作' }) === null)

    menu = await openMenu('会话一')
    await user.click(within(menu).getByRole('menuitem', { name: '归档' }))
    await waitUntil(() => archiveSpy.mock.calls.length === 1)
    expect(archiveSpy).toHaveBeenCalledWith('c1', true)
    await waitUntil(() => screen.queryByText('会话一') === null)

    const convCallsBeforeTrash = apiMock.conversationList!.mock.calls.length
    const trashCallsBefore = apiMock.conversationListTrash!.mock.calls.length
    menu = await openMenu('可回收')
    await user.click(within(menu).getByRole('menuitem', { name: '移入回收站' }))
    await waitUntil(() => apiMock.conversationTrash!.mock.calls.length === 1)
    expect(apiMock.conversationTrash!.mock.calls[0]?.[0]).toBe('c3')
    await waitUntil(() => apiMock.conversationList!.mock.calls.length > convCallsBeforeTrash)
    await waitUntil(() => apiMock.conversationListTrash!.mock.calls.length > trashCallsBefore)

    menu = await openMenu('流式会话')
    await user.click(within(menu).getByRole('menuitem', { name: '删除' }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除会话？' })
    expect(dialog.textContent).toContain('「流式会话」及其全部消息将被永久删除，无法恢复。')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(deleteSpy).not.toHaveBeenCalled()
    menu = await openMenu('流式会话')
    await user.click(within(menu).getByRole('menuitem', { name: '删除' }))
    dialog = await screen.findByRole('alertdialog', { name: '删除会话？' })
    await user.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitUntil(() => deleteSpy.mock.calls.length === 1)
    expect(deleteSpy).toHaveBeenCalledWith('c2')
    await waitUntil(() => screen.queryByText('流式会话') === null)

    // Without move callback the menu hides the move option.
    getState().conversations = [makeConversation({ id: 'c3', title: '无移入' })]
    rerender(<Sidebar collapsed={false} onToggleCollapse={() => {}} activeView="chat" />)
    await user.click(screen.getByRole('button', { name: '更多操作「无移入」' }))
    const noMoveMenu = await screen.findByRole('menu', { name: '「无移入」更多操作' })
    expect(within(noMoveMenu).queryByRole('menuitem', { name: /移入项目/ })).toBeNull()
  })

  it('session instruction dialog supports modes, dirty guard, saves, failures and Escape', async () => {
    const user = userEvent.setup()
    const c1 = makeConversation({
      id: 'c1',
      title: '会话一',
      systemPromptMode: 'append',
      systemPromptOverride: '原指令',
      updatedAt: 5000,
    })
    const c2 = makeConversation({ id: 'c2', title: '会话二', updatedAt: 4000 })
    const configureSpy = spyOn(api, 'conversationConfigure').mockImplementation(async (id, mode, override) => ({
      ...(id === 'c1' ? c1 : c2),
      systemPromptMode: mode as Conversation['systemPromptMode'],
      systemPromptOverride: override as string | null,
    }))
    apiMock.conversationConfigure = configureSpy as unknown as ApiMock
    spies.push(configureSpy)
    Object.assign(getState(), { conversations: [c1, c2], conversationsLoaded: true })
    render(<Sidebar collapsed={false} onToggleCollapse={() => {}} activeView="chat" onChangeView={() => {}} />)
    const openInstructions = async (title: string) => {
      await user.click(screen.getByRole('button', { name: `更多操作「${title}」` }))
      const menu = await screen.findByRole('menu', { name: `「${title}」更多操作` })
      await user.click(within(menu).getByRole('menuitem', { name: '会话指令' }))
      return screen.findByRole('dialog', { name: '会话指令' })
    }
    let dialog = await openInstructions('会话一')
    expect(within(dialog).getByText('会话一')).toBeTruthy()
    let modeCombo = within(dialog).getByRole('combobox')
    expect(modeCombo.textContent).toContain('补充到默认指令之后')
    let textarea = within(dialog).getByLabelText('本会话补充指令') as HTMLTextAreaElement
    expect(textarea.value).toBe('原指令')
    await user.click(modeCombo)
    let listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('自定义指令'))
    textarea = within(dialog).getByLabelText('本会话指令') as HTMLTextAreaElement
    await user.clear(textarea)
    await user.type(textarea, '替换文本')

    // Escape while listbox open must not close dialog.
    await user.click(within(dialog).getByRole('combobox'))
    await screen.findByRole('listbox')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('listbox') === null)
    expect(screen.getByRole('dialog', { name: '会话指令' })).toBeTruthy()
    // Non-Escape key ignored by dialog handler.
    fireEvent.keyDown(window, { key: 'a' })

    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    let confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(screen.getByRole('dialog', { name: '会话指令' })).toBeTruthy()
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    // Escape while alertdialog open must not re-trigger requestClose path.
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(screen.getByRole('dialog', { name: '会话指令' })).toBeTruthy()
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '放弃并关闭' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    let resolveConfigure: ((value: Conversation) => void) | undefined
    configureSpy.mockImplementationOnce(
      () =>
        new Promise<Conversation>((resolve) => {
          resolveConfigure = resolve
        }),
    )
    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('自定义指令'))
    textarea = within(dialog).getByLabelText('本会话指令') as HTMLTextAreaElement
    fireEvent.change(textarea, { target: { value: '保存文本' } })
    fireEvent.submit(dialog)
    expect(within(dialog).getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    // Second submit while saving is ignored.
    fireEvent.submit(dialog)
    expect(configureSpy).toHaveBeenCalledWith('c1', 'replace', '保存文本')
    expect(configureSpy.mock.calls.length).toBe(1)
    await act(async () => {
      resolveConfigure?.({ ...c1, systemPromptMode: 'replace', systemPromptOverride: '保存文本' })
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('不使用指令'))
    expect(within(dialog).queryByRole('textbox')).toBeNull()
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => configureSpy.mock.calls.length === 2)
    expect(configureSpy).toHaveBeenLastCalledWith('c1', 'empty', '')
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('跟随默认设置'))
    fireEvent.keyDown(window, { key: 'Escape' })
    confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => configureSpy.mock.calls.length === 3)
    expect(configureSpy).toHaveBeenLastCalledWith('c1', 'inherit', null)
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    configureSpy.mockRejectedValueOnce(new Error('保存失败'))
    dialog = await openInstructions('会话一')
    modeCombo = within(dialog).getByRole('combobox')
    await user.click(modeCombo)
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('不使用指令'))
    await user.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitUntil(() => configureSpy.mock.calls.length === 4)
    await waitUntil(() => !within(dialog).getByRole('button', { name: '保存' }).hasAttribute('disabled'))
    expect(screen.getByRole('dialog', { name: '会话指令' })).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    confirm = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(confirm).getByRole('button', { name: '放弃并关闭' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    dialog = await openInstructions('会话二')
    expect(within(dialog).getByRole('combobox').textContent).toContain('跟随默认设置')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)
  })

  it('move-to-project dialog handles selection, submit busy guard, cancel, Escape and listbox guard', async () => {
    const user = userEvent.setup()
    const c1 = makeConversation({ id: 'c1', title: '会话一', updatedAt: 5000 })
    Object.assign(getState(), { conversations: [c1], conversationsLoaded: true })
    let resolveMove: (() => void) | undefined
    const onMove = mock(
      (_cid: string, _pid: string | null) =>
        new Promise<void>((resolve) => {
          resolveMove = resolve
        }),
    )
    render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        projects={[
          makeProjectSummary('p1', '研发'),
          {
            ...makeProjectSummary('p2', '归档项目'),
            project: { ...makeProjectSummary('p2', '归档项目').project, archived: true },
          },
        ]}
        onMoveConversationToProject={onMove}
      />,
    )
    const openMove = async () => {
      await user.click(screen.getByRole('button', { name: '更多操作「会话一」' }))
      const menu = await screen.findByRole('menu', { name: '「会话一」更多操作' })
      await user.click(within(menu).getByRole('menuitem', { name: /移入项目/ }))
      return screen.findByRole('dialog', { name: '移入项目' })
    }
    let dialog = await openMove()
    expect(within(dialog).getByRole('combobox').textContent).toContain('不归属项目')
    await user.click(within(dialog).getByRole('combobox'))
    let listbox = await screen.findByRole('listbox')
    expect(within(listbox).getByText('已归档')).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('listbox') === null)
    expect(screen.getByRole('dialog', { name: '移入项目' })).toBeTruthy()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)

    resolveMove = undefined
    dialog = await openMove()
    await user.click(within(dialog).getByRole('combobox'))
    listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('研发'))
    fireEvent.submit(dialog)
    await waitUntil(() => onMove.mock.calls.length === 1)
    expect(onMove).toHaveBeenLastCalledWith('c1', 'p1')
    expect(within(dialog).getByText('保存中…').hasAttribute('disabled')).toBe(true)
    fireEvent.submit(dialog)
    expect(onMove).toHaveBeenCalledTimes(1)
    await act(async () => resolveMove?.())
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)

    dialog = await openMove()
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)

    resolveMove = undefined
    dialog = await openMove()
    await user.click(within(dialog).getByRole('button', { name: '确定' }))
    expect(onMove).toHaveBeenLastCalledWith('c1', null)
    await act(async () => resolveMove?.())
    await waitUntil(() => screen.queryByRole('dialog', { name: '移入项目' }) === null)
  })

  it('saves/deletes smart filters, filters rows and refreshes favorites from events/focus', async () => {
    const user = userEvent.setup()
    const now = Date.now()
    const c1 = makeConversation({ id: 'c1', title: 'Alpha 设计', projectId: 'p1', tags: ['work'], updatedAt: now })
    const c2 = makeConversation({ id: 'c2', title: 'Beta 开发', projectId: 'p2', tags: ['home'], updatedAt: now })
    const c3 = makeConversation({ id: 'c3', title: 'Gamma 文档', projectId: 'p1', tags: [], updatedAt: now })
    Object.assign(getState(), { conversations: [c1, c2, c3], conversationsLoaded: true })
    const filters = [
      makeSmartFilter({ id: 'sf-project', name: '项目筛选', filterAst: { projectId: 'p1' } }),
      makeSmartFilter({ id: 'sf-tag', name: '标签筛选', filterAst: { tag: 'work' } }),
      makeSmartFilter({ id: 'sf-query', name: '搜索筛选', filterAst: { query: 'beta' } }),
      makeSmartFilter({ id: 'sf-fav', name: '收藏筛选', filterAst: { favoriteOnly: true } }),
    ]
    apiMock.smartFilterList!.mockResolvedValue(filters)
    apiMock.messageListFavorites!.mockResolvedValue([{ conversationId: 'c1' }])
    const deleteSpy = apiMock.smartFilterDelete!
    const { rerender, unmount } = render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        projects={[makeProjectSummary('p1', '研发'), makeProjectSummary('p2', '市场')]}
      />,
    )
    await waitUntil(() => screen.queryByRole('button', { name: '项目筛选' }) !== null)
    const visibleTitles = () =>
      [...document.querySelectorAll('li[data-conversation-id]')].map((el) => el.getAttribute('data-conversation-id'))
    expect(visibleTitles()).toEqual(['c1', 'c2', 'c3'])
    await user.click(screen.getByRole('button', { name: '项目筛选' }))
    expect(visibleTitles()).toEqual(['c1', 'c3'])
    await user.click(screen.getByRole('button', { name: '标签筛选' }))
    expect(visibleTitles()).toEqual(['c1'])
    // Toggle active filter off.
    await user.click(screen.getByRole('button', { name: '标签筛选' }))
    expect(visibleTitles()).toEqual(['c1', 'c2', 'c3'])
    await user.click(screen.getByRole('button', { name: '搜索筛选' }))
    expect(visibleTitles()).toEqual(['c2'])
    await user.click(screen.getByRole('button', { name: '收藏筛选' }))
    expect(visibleTitles()).toEqual(['c1'])
    await user.click(screen.getByRole('button', { name: '全部' }))
    expect(visibleTitles()).toEqual(['c1', 'c2', 'c3'])

    // Favorites refresh via event, storage, focus and cleanup after unmount.
    const favCalls = () => apiMock.messageListFavorites!.mock.calls.length
    const beforeFav = favCalls()
    apiMock.messageListFavorites!.mockResolvedValue([{ conversationId: 'c2' }])
    await act(async () => {
      window.dispatchEvent(new CustomEvent(FAVORITES_CHANGED_EVENT, { detail: { conversationId: 'c1', favorite: false } }))
    })
    await waitUntil(() => favCalls() > beforeFav)
    await act(async () => {
      window.dispatchEvent(new StorageEvent('storage', { key: FAVORITES_STORAGE_KEY }))
      window.dispatchEvent(new Event('focus'))
    })
    await waitUntil(() => favCalls() >= beforeFav + 3)
    await user.click(screen.getByRole('button', { name: '收藏筛选' }))
    await waitUntil(() => visibleTitles().join(',') === 'c2')

    // Empty-name save is ignored.
    const saveSpy = apiMock.smartFilterSave!
    const saveCallsBefore = saveSpy.mock.calls.length
    await user.click(screen.getByRole('button', { name: '智能筛选' }))
    await user.click(screen.getByRole('button', { name: '存筛选' }))
    expect(saveSpy.mock.calls.length).toBe(saveCallsBefore)

    const nameInput = screen.getByLabelText('智能筛选名称') as HTMLInputElement
    const tagInput = screen.getByLabelText('智能筛选标签') as HTMLInputElement
    const projectSelect = screen.getByLabelText('筛选所属项目') as HTMLSelectElement
    const favoriteCheck = screen.getByRole('checkbox') as HTMLInputElement
    fireEvent.change(nameInput, { target: { value: ' 新筛选 ' } })
    fireEvent.change(projectSelect, { target: { value: 'p2' } })
    fireEvent.change(tagInput, { target: { value: ' urgent ' } })
    fireEvent.click(favoriteCheck)
    await user.click(screen.getByRole('button', { name: '存筛选' }))
    await waitUntil(() => saveSpy.mock.calls.length === saveCallsBefore + 1)
    expect(saveSpy.mock.calls.at(-1)?.slice(0, 3)).toEqual([
      '新筛选',
      { favoriteOnly: true, projectId: 'p2', tag: 'urgent' },
      'p2',
    ])
    await waitUntil(() => screen.queryByRole('button', { name: '新筛选' }) !== null)
    expect((screen.getByLabelText('智能筛选名称') as HTMLInputElement).value).toBe('')
    expect((screen.getByLabelText('智能筛选标签') as HTMLInputElement).value).toBe('')
    expect((screen.getByLabelText('筛选所属项目') as HTMLSelectElement).value).toBe('')
    expect((screen.getByRole('checkbox') as HTMLInputElement).checked).toBe(false)
    // Saved filter becomes active and filters rows (favoriteOnly + project p2 + tag urgent => none).
    expect(screen.getByText('暂无会话')).toBeTruthy()

    await user.click(screen.getByRole('button', { name: '删除筛选 新筛选' }))
    await waitUntil(() => deleteSpy.mock.calls.length === 1)
    expect(deleteSpy.mock.calls[0]?.[0]).toBe('sf-新筛选')
    await waitUntil(() => screen.queryByRole('button', { name: '新筛选' }) === null)

    // Selected project takes precedence over the per-filter project select.
    apiMock.smartFilterList!.mockResolvedValue(filters)
    rerender(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        selectedProjectId="p1"
        projects={[makeProjectSummary('p1', '研发'), makeProjectSummary('p2', '市场')]}
      />,
    )
    await waitUntil(() => apiMock.smartFilterList!.mock.calls.some((c) => c[0] === 'p1'))
    await user.click(screen.getByRole('button', { name: '全部' }))
    fireEvent.change(screen.getByLabelText('智能筛选名称'), { target: { value: '项目内筛选' } })
    fireEvent.change(screen.getByLabelText('筛选所属项目'), { target: { value: 'p2' } })
    const saveBefore = saveSpy.mock.calls.length
    await user.click(screen.getByRole('button', { name: '存筛选' }))
    await waitUntil(() => saveSpy.mock.calls.length === saveBefore + 1)
    expect(saveSpy.mock.calls.at(-1)?.slice(0, 3)).toEqual(['项目内筛选', { projectId: 'p1' }, 'p1'])

    const afterUnmount = favCalls()
    unmount()
    await act(async () => {
      window.dispatchEvent(new CustomEvent(FAVORITES_CHANGED_EVENT, { detail: { conversationId: 'c2' } }))
      window.dispatchEvent(new Event('focus'))
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(favCalls()).toBe(afterUnmount)
  })

  it('lists trash, restores to original/chosen target, purges and hides when closed', async () => {
    const user = userEvent.setup()
    const active = makeConversation({ id: 'c1', title: '活跃' })
    Object.assign(getState(), { conversations: [active], conversationsLoaded: true })
    const t1 = makeConversation({ id: 't1', title: '回收一', originalProjectId: 'gone' })
    const t2 = makeConversation({ id: 't2', title: '回收二', originalProjectId: null })
    apiMock.smartFilterList!.mockRejectedValueOnce(new Error('filter fail'))
    apiMock.conversationListTrash!.mockRejectedValueOnce(new Error('trash fail')).mockResolvedValue([])
    render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        projects={[makeProjectSummary('p1', '研发')]}
      />,
    )
    const trashButton = await screen.findByRole('button', { name: /回收站/ })
    await user.click(trashButton)
    await waitUntil(() => screen.queryByText('回收站为空') !== null)
    expect(screen.getByLabelText('回收站列表')).toBeTruthy()
    await waitUntil(() => apiMock.conversationListTrash!.mock.calls.length >= 2)
    await user.click(trashButton)
    await waitUntil(() => screen.queryByText('回收站为空') === null)
    apiMock.conversationListTrash!.mockResolvedValue([t1, t2])
    await user.click(trashButton)
    await waitUntil(() => screen.queryByText('回收一') !== null)
    const restoreSelect = screen.getByLabelText('原项目已删除，选择恢复目标项目') as HTMLSelectElement
    fireEvent.change(restoreSelect, { target: { value: 'p1' } })
    expect(restoreSelect.value).toBe('p1')
    const convCalls = apiMock.conversationList!.mock.calls.length
    const trashCalls = apiMock.conversationListTrash!.mock.calls.length
    await user.click(screen.getAllByRole('button', { name: '恢复' })[0]!)
    await waitUntil(() => apiMock.conversationRestore!.mock.calls.length === 1)
    expect(apiMock.conversationRestore!.mock.calls[0]?.slice(0, 2)).toEqual(['t1', 'p1'])
    await waitUntil(() => apiMock.conversationList!.mock.calls.length > convCalls)
    await waitUntil(() => apiMock.conversationListTrash!.mock.calls.length > trashCalls)
    await user.click(screen.getAllByRole('button', { name: '恢复' })[1]!)
    await waitUntil(() => apiMock.conversationRestore!.mock.calls.length === 2)
    expect(apiMock.conversationRestore!.mock.calls[1]?.slice(0, 2)).toEqual(['t2', null])

    await user.click(screen.getAllByRole('button', { name: '彻底删除' })[1]!)
    let dialog = await screen.findByRole('alertdialog', { name: '彻底清除回收站会话？' })
    expect(dialog.textContent).toContain('「回收二」及关联记录')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getAllByRole('button', { name: '彻底删除' })[1]!)
    dialog = await screen.findByRole('alertdialog', { name: '彻底清除回收站会话？' })
    await user.click(within(dialog).getByRole('button', { name: '确认永久清除' }))
    await waitUntil(() => apiMock.conversationPurge!.mock.calls.length === 1)
    expect(apiMock.conversationPurge!.mock.calls[0]?.[0]).toEqual({ conversationId: 't2', purgeConfirmed: true })
    await user.click(trashButton)
    await waitUntil(() => screen.queryByLabelText('回收站列表') === null)
  })

  it('batch mode selects rows, confirms cross-project moves, handles tags/export/directory errors and API failures', async () => {
    const user = userEvent.setup()
    const now = Date.now()
    const c1 = makeConversation({ id: 'c1', title: '批量一', projectId: 'p1', updatedAt: now })
    const c2 = makeConversation({ id: 'c2', title: '批量二', projectId: 'p2', updatedAt: now - 1 })
    apiMock.conversationList!.mockResolvedValue([c1, c2])
    Object.assign(getState(), { conversations: [c1, c2], conversationsLoaded: true })
    const projects = [makeProjectSummary('p1', '研发'), makeProjectSummary('p2', '市场')]
    const confirmSpy = spyOn(window, 'confirm').mockReturnValue(false)
    spies.push(confirmSpy)
    render(
      <Sidebar
        collapsed={false}
        onToggleCollapse={() => {}}
        activeView="chat"
        onChangeView={() => {}}
        projects={projects}
      />,
    )
    await user.click(screen.getByRole('button', { name: '批量管理' }))
    expect(screen.getByRole('button', { name: '完成批量管理' })).toBeTruthy()
    expect(screen.getByText('已选 0 项')).toBeTruthy()
    expect(screen.queryByRole('toolbar', { name: '批量操作' })).toBeNull()
    const checkbox1 = screen.getByLabelText('选择会话 批量一') as HTMLInputElement
    const checkbox2 = screen.getByLabelText('选择会话 批量二') as HTMLInputElement
    await user.click(checkbox1)
    await user.click(checkbox2)
    expect(screen.getByText('已选 2 项')).toBeTruthy()
    await user.click(checkbox2)
    expect(screen.getByText('已选 1 项')).toBeTruthy()
    await user.click(checkbox1)
    expect(screen.getByText('已选 0 项')).toBeTruthy()
    await user.click(checkbox1)
    await user.click(checkbox2)

    const batchApi = apiMock.conversationBatchAction!
    // Archive success.
    batchApi.mockResolvedValueOnce({
      requestId: 'r',
      idempotentReplay: false,
      itemResults: [{ id: 'c1', ok: true }, { id: 'c2', ok: true }],
    })
    await user.click(screen.getByRole('button', { name: '批量归档' }))
    await waitUntil(() => screen.queryByText(/批量操作完成：成功 2 项/) !== null)
    expect(batchApi.mock.calls.at(-1)?.[0]).toMatchObject({ ids: ['c1', 'c2'], action: 'archive' })

    // Unarchive mixed failure surfaces rejected errors.
    await user.click(checkbox1)
    await user.click(checkbox2)
    batchApi.mockResolvedValueOnce({
      requestId: 'r',
      idempotentReplay: false,
      itemResults: [
        { id: 'c1', ok: true },
        { id: 'c2', ok: false, error: '拒绝原因二' },
        { id: 'c3', ok: false, error: '拒绝原因三' },
      ],
    })
    await user.click(screen.getByRole('button', { name: '取消归档' }))
    await waitUntil(() => screen.queryByText(/拒绝 2 项（拒绝原因二；拒绝原因三）/) !== null)
    expect(batchApi.mock.calls.at(-1)?.[0]).toMatchObject({ action: 'unarchive' })

    // Tag with trimmed value.
    await user.click(checkbox1)
    await user.click(screen.getByRole('button', { name: '打标签' }))
    let dialog = await screen.findByRole('dialog', { name: '批量标签' })
    fireEvent.change(within(dialog).getByLabelText('批量标签名称'), { target: { value: '  标签A  ' } })
    await user.click(within(dialog).getByRole('button', { name: '应用标签' }))
    await waitUntil(() => batchApi.mock.calls.at(-1)?.[0] && (batchApi.mock.calls.at(-1)?.[0] as { action: string }).action === 'tag')
    expect(batchApi.mock.calls.at(-1)?.[0]).toMatchObject({ action: 'tag', target: '标签A' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '批量标签' }) === null)

    // Cross-project move: cancelled confirm does not call API; confirmed proceeds with suffix.
    await user.click(checkbox1)
    await user.click(checkbox2)
    await user.click(screen.getByRole('button', { name: '批量移动' }))
    dialog = await screen.findByRole('dialog', { name: '批量移动' })
    expect(within(dialog).getByRole('button', { name: '确认移动' }).hasAttribute('disabled')).toBe(true)
    fireEvent.change(within(dialog).getByLabelText('批量移动目标项目'), { target: { value: 'p2' } })
    const callsBeforeMove = batchApi.mock.calls.length
    await user.click(within(dialog).getByRole('button', { name: '确认移动' }))
    expect(confirmSpy).toHaveBeenCalled()
    expect(batchApi.mock.calls.length).toBe(callsBeforeMove)
    confirmSpy.mockReturnValue(true)
    await user.click(within(dialog).getByRole('button', { name: '确认移动' }))
    await waitUntil(() => batchApi.mock.calls.length === callsBeforeMove + 1)
    expect(batchApi.mock.calls.at(-1)?.[0]).toMatchObject({ action: 'move', target: 'p2' })
    await waitUntil(() => screen.queryByText(/目标项目已预检/) !== null)
    await waitUntil(() => screen.queryByRole('dialog', { name: '批量移动' }) === null)

    // Export without directory: picker null, then picker rejection, then success.
    await user.click(checkbox1)
    apiMock.conversationPickExportDir!.mockResolvedValueOnce(null)
    const callsBeforeExport = batchApi.mock.calls.length
    await user.click(screen.getByRole('button', { name: '批量导出' }))
    dialog = await screen.findByRole('dialog', { name: '批量导出' })
    await user.click(within(dialog).getByRole('button', { name: '导出', exact: true }))
    await waitUntil(() => apiMock.conversationPickExportDir!.mock.calls.length >= 1)
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
    expect(batchApi.mock.calls.length).toBe(callsBeforeExport)
    apiMock.conversationPickExportDir!.mockRejectedValueOnce(new Error('选择失败'))
    await user.click(within(dialog).getByRole('button', { name: '导出', exact: true }))
    await waitUntil(() => screen.queryByText('选择失败') !== null)
    apiMock.conversationPickExportDir!.mockResolvedValueOnce('/tmp/exported')
    await user.click(within(dialog).getByRole('button', { name: '导出', exact: true }))
    await waitUntil(() => batchApi.mock.calls.length === callsBeforeExport + 1)
    expect(batchApi.mock.calls.at(-1)?.[0]).toMatchObject({ action: 'export', target: '/tmp/exported' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '批量导出' }) === null)

    // Choose directory button success and failure, then export uses stored dir.
    await user.click(checkbox1)
    await user.click(screen.getByRole('button', { name: '批量导出' }))
    dialog = await screen.findByRole('dialog', { name: '批量导出' })
    expect((within(dialog).getByLabelText('批量导出目录') as HTMLInputElement).value).toBe('/tmp/exported')
    apiMock.conversationPickExportDir!.mockResolvedValueOnce('/tmp/chosen')
    await user.click(within(dialog).getByRole('button', { name: '选目录' }))
    await waitUntil(() => (screen.getByLabelText('批量导出目录') as HTMLInputElement).value === '/tmp/chosen')
    await user.click(within(dialog).getByRole('button', { name: '导出', exact: true }))
    await waitUntil(() => batchApi.mock.calls.at(-1)?.[0] && (batchApi.mock.calls.at(-1)?.[0] as { target?: string }).target === '/tmp/chosen')
    await waitUntil(() => screen.queryByRole('dialog', { name: '批量导出' }) === null)
    await user.click(checkbox1)
    await user.click(screen.getByRole('button', { name: '批量导出' }))
    dialog = await screen.findByRole('dialog', { name: '批量导出' })
    apiMock.conversationPickExportDir!.mockRejectedValueOnce(new Error('目录失败'))
    await user.click(within(dialog).getByRole('button', { name: '选目录' }))
    await waitUntil(() => screen.queryByText('目录失败') !== null)
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '批量导出' }) === null)

    // Batch API failures: Error, object message, and unknown.
    batchApi.mockRejectedValueOnce(new Error('接口故障'))
    await user.click(screen.getByRole('button', { name: '批量归档' }))
    await waitUntil(() => screen.queryByText('批量操作失败：接口故障') !== null)
    // Request id is released after failure; next failure uses a fresh key.
    batchApi.mockRejectedValueOnce({ message: '对象错误' })
    await user.click(screen.getByRole('button', { name: '批量归档' }))
    await waitUntil(() => screen.queryByText('批量操作失败：对象错误') !== null)
    batchApi.mockRejectedValueOnce('未知')
    await user.click(screen.getByRole('button', { name: '批量归档' }))
    await waitUntil(() => screen.queryByText('批量操作失败：未知错误') !== null)

    // crypto.randomUUID unavailable fallback.
    const cryptoObj = globalThis.crypto as Crypto & { randomUUID?: () => string }
    const originalRandomUUID = cryptoObj.randomUUID
    let patched = false
    try {
      Object.defineProperty(cryptoObj, 'randomUUID', { value: undefined, configurable: true })
      patched = true
    } catch {
      patched = false
    }
    try {
      batchApi.mockResolvedValueOnce({
        requestId: 'r',
        idempotentReplay: false,
        itemResults: [{ id: 'c1', ok: true }],
      })
      await user.click(screen.getByRole('button', { name: '批量归档' }))
      await waitUntil(() => batchApi.mock.calls.length >= 10)
      const lastInput = batchApi.mock.calls.at(-1)?.[0] as { requestId: string }
      expect(lastInput.requestId).toMatch(/^batch-/)
    } finally {
      if (patched) {
        Object.defineProperty(cryptoObj, 'randomUUID', { value: originalRandomUUID, configurable: true })
      }
    }

    await user.click(screen.getByRole('button', { name: '完成批量管理' }))
    await waitUntil(() => screen.queryByRole('button', { name: '批量归档' }) === null)
  })
})

async function openCommandPalette(user: ReturnType<typeof userEvent.setup>) {
  fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const dialog = await screen.findByRole('dialog', { name: '命令面板' })
  return { user, dialog }
}

async function runPaletteAction(user: ReturnType<typeof userEvent.setup>, label: string) {
  const { dialog } = await openCommandPalette(user)
  const button = within(dialog).getByText(label).closest('button') as HTMLElement
  await user.click(button)
  await waitUntil(() => screen.queryByRole('dialog', { name: '命令面板' }) === null)
}

describe('App shell behavior', () => {
  it('loads persisted UI with fallbacks, handles detached query, offscreen resize cleanup and URLSearchParams errors', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '持久化会话' })
    seedConversation(conv)
    apiMock.projectList!.mockResolvedValue([makeProjectSummary('p1', '项目一')])
    localStorage.setItem('muse-sidebar-ui', JSON.stringify({ collapsed: 'yes', view: 'bogus', selectedProjectId: 12 }))
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: [], activeArtifact: [] }))
    localStorage.setItem('muse-split', '{broken')
    const first = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(screen.getByRole('button', { name: '折叠边栏' })).toBeTruthy()
    await waitUntil(() => {
      const stored = localStorage.getItem('muse-sidebar-ui')
      return stored !== null && JSON.parse(stored).collapsed === false
    })
    expect(JSON.parse(localStorage.getItem('muse-split') ?? '{}')).toEqual({})
    expect(JSON.parse(localStorage.getItem('muse-artifact-ui') ?? '{}')).toEqual({ panelOpen: {}, activeArtifact: {} })
    // Main window reclaim triggered from resize listener and no-op after unmount.
    const originalScreenX = Object.getOwnPropertyDescriptor(window, 'screenX')
    Object.defineProperty(window, 'screenX', { value: 0, configurable: true })
    window.dispatchEvent(new Event('resize'))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
    const reclaimBefore = apiMock.windowReclaimBounds!.mock.calls.length
    apiMock.windowReclaimBounds!.mockRejectedValueOnce(new Error('reclaim denied'))
    Object.defineProperty(window, 'screenX', { value: -5000, configurable: true })
    window.dispatchEvent(new Event('resize'))
    await waitUntil(() => apiMock.windowReclaimBounds!.mock.calls.length === reclaimBefore + 1)
    expect(apiMock.windowReclaimBounds!.mock.calls.at(-1)?.[0]).toBe('main')
    first.unmount()
    const reclaimAfterUnmount = apiMock.windowReclaimBounds!.mock.calls.length
    window.dispatchEvent(new Event('resize'))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(apiMock.windowReclaimBounds!.mock.calls.length).toBe(reclaimAfterUnmount)
    if (originalScreenX) Object.defineProperty(window, 'screenX', originalScreenX)
    else delete (window as unknown as Record<string, unknown>).screenX
    cleanup()

    // Malformed JSON falls back to default sidebar and artifact UI.
    localStorage.setItem('muse-sidebar-ui', '{bad json')
    localStorage.setItem('muse-artifact-ui', '{bad json')
    apiMock.shortcutBindingsGet!.mockRejectedValueOnce(new Error('bindings fail'))
    const malformed = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(screen.getByRole('button', { name: '折叠边栏' })).toBeTruthy()
    expect(screen.queryByTestId('artifact-panel')).toBeNull()
    malformed.unmount()
    cleanup()

    localStorage.setItem('muse-sidebar-ui', JSON.stringify({ collapsed: true, view: 'projects', selectedProjectId: 'p1' }))
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: true }, activeArtifact: { c1: 'a1' } }))
    const second = render(<App />)
    await waitUntil(() => screen.queryByTestId('projects-view') !== null)
    expect(screen.getByTestId('projects-view').getAttribute('data-selected-project')).toBe('p1')
    expect(screen.getByRole('button', { name: '展开边栏' })).toBeTruthy()
    await waitUntil(() => {
      const stored = localStorage.getItem('muse-sidebar-ui')
      return stored !== null && JSON.parse(stored).collapsed === true
    })
    second.unmount()
    cleanup()

    // Detached window query selects conversation, hides sidebar, uses detached window id, and shows detach badges.
    localStorage.clear()
    apiMock.conversationList!.mockResolvedValue([conv])
    Object.assign(getState(), { conversations: [], activeId: null, conversationsLoaded: false })
    window.history.replaceState(null, '', '/?detachedConversationId=c1')
    const originalScreenX2 = Object.getOwnPropertyDescriptor(window, 'screenX')
    Object.defineProperty(window, 'screenX', { value: -6000, configurable: true })
    const third = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    await waitUntil(() => getState().activeId === 'c1')
    expect(document.querySelector('[data-detached-window="true"]')).not.toBeNull()
    expect(screen.getByText('独立窗口')).toBeTruthy()
    expect(screen.queryByRole('navigation', { name: '工作区导航' })).toBeNull()
    await waitUntil(() => apiMock.windowReclaimBounds!.mock.calls.some((c) => c[0] === 'detached-c1'))
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    const detachedMenu = await screen.findByRole('menu', { name: '会话菜单' })
    apiMock.windowSummonMain!.mockRejectedValueOnce(new Error('summon failed'))
    await user.click(within(detachedMenu).getByRole('menuitem', { name: '回到主窗口' }))
    await waitUntil(() => apiMock.windowSummonMain!.mock.calls.length === 1)
    // Malformed detached id (whitespace) falls back to normal window.
    window.history.replaceState(null, '', '/?detachedConversationId=%20%20')
    third.unmount()
    cleanup()
    if (originalScreenX2) Object.defineProperty(window, 'screenX', originalScreenX2)
    else delete (window as unknown as Record<string, unknown>).screenX

    const fourth = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(document.querySelector('[data-detached-window="false"]')).not.toBeNull()
    fourth.unmount()
    cleanup()

    // URLSearchParams throwing is caught and defaults to non-detached.
    window.history.replaceState(null, '', '/')
    const OriginalURLSearchParams = globalThis.URLSearchParams
    globalThis.URLSearchParams = class ThrowingURLSearchParams {
      constructor() {
        throw new Error('params failed')
      }
    } as unknown as typeof URLSearchParams
    let fifth: ReturnType<typeof render> | undefined
    try {
      fifth = render(<App />)
    } finally {
      globalThis.URLSearchParams = OriginalURLSearchParams
    }
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(document.querySelector('[data-detached-window="false"]')).not.toBeNull()
    fifth.unmount()
  }, 20000)

  it('syncs fullscreen to Tauri and browser APIs with failure handling', async () => {
    const conv = makeConversation({ id: 'c1', title: '会话' })
    seedConversation(conv)
    const tauri = setupTauri()
    tauri.internals.invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      tauri.calls.push({ cmd, args })
      if (cmd.includes('set_fullscreen')) throw new Error('fullscreen denied')
      if (cmd === 'plugin:window|is_maximized') return false
      if (cmd === 'plugin:event|listen') return 42
      return null
    })
    const first = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => document.querySelector('[data-view-mode="fullscreen"]') !== null)
    await waitUntil(() => tauri.calls.some((c) => c.cmd.includes('set_fullscreen')))
    first.unmount()
    cleanup()

    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
    let resolveRequest: (() => void) | undefined
    const requestFullscreen = mock(
      () =>
        new Promise<void>((resolve) => {
          resolveRequest = resolve
        }),
    )
    const exitFullscreen = mock(() => Promise.reject(new Error('exit denied')))
    ;(document.documentElement as unknown as Record<string, unknown>).requestFullscreen = requestFullscreen
    document.exitFullscreen = exitFullscreen as unknown as typeof document.exitFullscreen
    const second = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => requestFullscreen.mock.calls.length === 1)
    await act(async () => resolveRequest?.())
    // Without fullscreenElement, exiting does not call exitFullscreen.
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => document.querySelector('[data-view-mode="normal"]') !== null)
    expect(exitFullscreen).not.toHaveBeenCalled()
    Object.defineProperty(document, 'fullscreenElement', { value: document.documentElement, configurable: true })
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => requestFullscreen.mock.calls.length === 2)
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => exitFullscreen.mock.calls.length === 1)
    Object.defineProperty(document, 'fullscreenElement', { value: null, configurable: true })
    // Rejecting request also caught.
    requestFullscreen.mockImplementationOnce(() => Promise.reject(new Error('deny')))
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => requestFullscreen.mock.calls.length === 3)
    second.unmount()
  }, 20000)

  it('runs keyboard shortcuts, command palette actions, escape layers and listener cleanup', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '快捷键会话' })
    seedConversation(conv)
    const created = makeConversation({ id: 'created', title: '新会话' })
    apiMock.conversationCreate!.mockResolvedValue(created)
    const tauri = setupTauri()
    const renderResult = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    await waitUntil(() => apiMock.artifactList!.mock.calls.length >= 1)

    // Composing keydown is ignored.
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true, isComposing: true })
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true, keyCode: 229 })
    expect(screen.queryByRole('dialog', { name: '命令面板' })).toBeNull()
    // Modifier-only key yields null chord.
    fireEvent.keyDown(window, { key: 'Control', ctrlKey: true })

    // Palette opens, filters, and closes via close button/Escape.
    let { dialog } = await openCommandPalette(user)
    const searchInput = within(dialog).getByLabelText('搜索命令或作品')
    await user.type(searchInput, '全屏')
    expect(within(dialog).getByText('进入全屏')).toBeTruthy()
    expect(within(dialog).queryByText('新建会话')).toBeNull()
    await user.clear(searchInput)
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '命令面板' }) === null)
    ;({ dialog } = await openCommandPalette(user))
    await user.click(within(dialog).getByRole('button', { name: '关闭命令面板' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '命令面板' }) === null)

    // Titlebar collapse toggle invokes its inline callback/updater.
    await user.click(screen.getByRole('button', { name: '折叠边栏' }))
    await waitUntil(() => screen.getByRole('button', { name: '展开边栏' }) !== null)
    await user.click(screen.getByRole('button', { name: '展开边栏' }))
    await waitUntil(() => screen.getByRole('button', { name: '折叠边栏' }) !== null)

    // Shortcut update event with invalid detail is ignored; valid bindings update custom chord.
    window.dispatchEvent(new CustomEvent('muse:shortcuts-updated', { detail: 'invalid' }))
    window.dispatchEvent(
      new CustomEvent('muse:shortcuts-updated', {
        detail: [
          { commandId: 'command.palette', scope: 'global', chord: 'Alt+Shift+P' },
          { commandId: 'sidebar.toggle', scope: 'global', chord: 'Mod+Shift+B' },
          { commandId: 'window.summonMain', scope: 'global', chord: 'Mod+Alt+M' },
        ],
      }),
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    expect(screen.queryByRole('dialog', { name: '命令面板' })).toBeNull()
    fireEvent.keyDown(window, { key: 'p', altKey: true, shiftKey: true })
    await screen.findByRole('dialog', { name: '命令面板' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '命令面板' }) === null)
    // Desktop guard honors saved sidebar chord.
    fireEvent.keyDown(window, { key: 'b', ctrlKey: true, shiftKey: true })
    await waitUntil(() => screen.getByRole('button', { name: '展开边栏' }) !== null)
    fireEvent.keyDown(window, { key: 'b', ctrlKey: true, shiftKey: true })
    await waitUntil(() => screen.getByRole('button', { name: '折叠边栏' }) !== null)
    // Restore default bindings for remaining tests.
    window.dispatchEvent(
      new CustomEvent('muse:shortcuts-updated', {
        detail: [
          { commandId: 'command.palette', scope: 'global', chord: 'Mod+K' },
          { commandId: 'window.summonMain', scope: 'global', chord: 'Mod+Alt+M' },
        ],
      }),
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })

    // Palette actions: chat.new, sidebar.toggle, focus, fullscreen, detach, reclaim, summonMain, settings.
    await runPaletteAction(user, '新建会话')
    await waitUntil(() => apiMock.conversationCreate!.mock.calls.length === 1)
    await waitUntil(() => Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq')) >= 1)
    await runPaletteAction(user, '切换侧栏显示')
    await waitUntil(() => screen.getByRole('button', { name: '展开边栏' }) !== null)
    await runPaletteAction(user, '切换侧栏显示')
    await waitUntil(() => screen.getByRole('button', { name: '折叠边栏' }) !== null)
    await runPaletteAction(user, '进入专注模式')
    await waitUntil(() => document.querySelector('[data-focus-mode="true"]') !== null)
    await runPaletteAction(user, '退出专注模式')
    await waitUntil(() => document.querySelector('[data-focus-mode="false"]') !== null)
    await runPaletteAction(user, '进入全屏')
    await waitUntil(() => document.querySelector('[data-view-mode="fullscreen"]') !== null)
    await runPaletteAction(user, '退出全屏')
    await waitUntil(() => document.querySelector('[data-view-mode="normal"]') !== null)

    apiMock.windowDetachConversation!.mockRejectedValueOnce(new Error('detach fail'))
    const detachCalls = apiMock.windowDetachConversation!.mock.calls.length
    await runPaletteAction(user, '在独立窗口打开当前会话')
    await waitUntil(() => apiMock.windowDetachConversation!.mock.calls.length === detachCalls + 1)
    apiMock.windowDetachConversation!.mockResolvedValue(null)
    await runPaletteAction(user, '在独立窗口打开当前会话')
    await waitUntil(() => apiMock.windowDetachConversation!.mock.calls.length === detachCalls + 2)
    const reclaimCalls = apiMock.windowReclaimBounds!.mock.calls.length
    await runPaletteAction(user, '找回窗口可见位置（多屏复位）')
    await waitUntil(() => apiMock.windowReclaimBounds!.mock.calls.length === reclaimCalls + 1)
    apiMock.windowSummonMain!.mockRejectedValueOnce(new Error('summon fail'))
    await runPaletteAction(user, '唤起并聚焦主窗口')
    await waitUntil(() => apiMock.windowSummonMain!.mock.calls.length === 1)
    await runPaletteAction(user, '唤起并聚焦主窗口')
    await waitUntil(() => apiMock.windowSummonMain!.mock.calls.length === 2)
    await runPaletteAction(user, '打开设置')
    expect(getState().settingsOpen).toBe(true)
    getState().settingsOpen = false

    // Keyboard commands handled by App: focus, fullscreen layering, detach, reclaim, summon main.
    fireEvent.keyDown(window, { key: 'f', ctrlKey: true, shiftKey: true })
    await waitUntil(() => document.querySelector('[data-focus-mode="true"]') !== null)
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => document.querySelector('[data-view-mode="fullscreen"]') !== null)
    // Escape leaves fullscreen back to focus first.
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => document.querySelector('[data-view-mode="focus"]') !== null)
    expect(document.querySelector('[data-focus-mode="true"]') !== null)
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => document.querySelector('[data-focus-mode="false"]') !== null)
    // Fullscreen without focus leaves to normal.
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => document.querySelector('[data-view-mode="fullscreen"]') !== null)
    fireEvent.keyDown(window, { key: 'F11' })
    await waitUntil(() => document.querySelector('[data-view-mode="normal"]') !== null)
    apiMock.windowDetachConversation!.mockRejectedValueOnce(new Error('keyboard detach fail'))
    const detachCalls2 = apiMock.windowDetachConversation!.mock.calls.length
    fireEvent.keyDown(window, { key: 'd', ctrlKey: true, shiftKey: true })
    await waitUntil(() => apiMock.windowDetachConversation!.mock.calls.length === detachCalls2 + 1)
    apiMock.windowDetachConversation!.mockResolvedValue(null)
    fireEvent.keyDown(window, { key: 'r', ctrlKey: true, shiftKey: true })
    await waitUntil(() => apiMock.windowReclaimBounds!.mock.calls.length === reclaimCalls + 2)
    // Custom bound summon main chord is dispatched by App handler; failure is swallowed.
    const summonCalls = apiMock.windowSummonMain!.mock.calls.length
    apiMock.windowSummonMain!.mockRejectedValueOnce(new Error('summon key failed'))
    fireEvent.keyDown(window, { key: 'm', ctrlKey: true, altKey: true })
    await waitUntil(() => apiMock.windowSummonMain!.mock.calls.length === summonCalls + 1)

    // Chat.new shortcut uses race guard and schedules composer focus.
    act(() => selectConversation('c1'))
    const created2 = makeConversation({ id: 'created-2', title: '新会话二' })
    apiMock.conversationCreate!.mockResolvedValueOnce(created2)
    fireEvent.keyDown(window, { key: 'n', ctrlKey: true })
    await waitUntil(() => apiMock.conversationCreate!.mock.calls.length === 2)

    // Open a dialog and ensure Escape is owned by the dialog, and expanded panel Escape isn't handled by App.
    await user.click(screen.getByTestId('chat-open-workspace'))
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    fireEvent.keyDown(window, { key: 'Escape' })
    // Expanded panel: App escape transition is a no-op (handled by panel itself).
    await user.click(screen.getByTestId('ap-toggle-expand'))
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-expanded') === 'true')
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(screen.getByTestId('artifact-panel').getAttribute('data-expanded')).toBe('true')
    // Dialog open: create one via Sidebar session instruction dialog.
    await user.click(screen.getByRole('button', { name: `更多操作「快捷键会话」` }))
    const menu = await screen.findByRole('menu', { name: `「快捷键会话」更多操作` })
    await user.click(within(menu).getByRole('menuitem', { name: '会话指令' }))
    await screen.findByRole('dialog', { name: '会话指令' })
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '会话指令' }) === null)

    // Unmount cleans up keydown/storage/resize listeners.
    renderResult.unmount()
    cleanup()
    const summonAfter = apiMock.windowSummonMain!.mock.calls.length
    fireEvent.keyDown(window, { key: 'm', ctrlKey: true, altKey: true })
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    window.dispatchEvent(new Event('resize'))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(apiMock.windowSummonMain!.mock.calls.length).toBe(summonAfter)
    expect(screen.queryByRole('dialog', { name: '命令面板' })).toBeNull()
    // Tauri fake recorded window calls without crashing.
    expect(tauri.calls.length).toBeGreaterThan(0)
  }, 20000)

  it('races new conversation requests and cancels pending focus frames on overlap/unmount', async () => {
    const conv = makeConversation({ id: 'c1', title: '已有会话' })
    seedConversation(conv)
    const d1 = makeDeferred<Conversation>()
    const d2 = makeDeferred<Conversation>()
    const d3 = makeDeferred<Conversation>()
    let call = 0
    apiMock.conversationCreate!.mockImplementation(() => {
      call += 1
      return call === 1 ? d1.promise : call === 2 ? d2.promise : d3.promise
    })
    const { unmount } = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    const rafSpy = spyOn(globalThis, 'requestAnimationFrame').mockReturnValue(77)
    const cafSpy = spyOn(globalThis, 'cancelAnimationFrame').mockImplementation(() => {})
    spies.push(rafSpy, cafSpy)
    const rafBefore = rafSpy.mock.calls.length
    const newBtn = screen.getByRole('button', { name: '新建会话' })
    fireEvent.click(newBtn)
    await waitUntil(() => apiMock.conversationCreate!.mock.calls.length === 1)
    await act(async () => {
      d1.resolve(makeConversation({ id: 'new-1', title: '新会话一' }))
    })
    await waitUntil(() => rafSpy.mock.calls.length > rafBefore)
    expect(cafSpy).not.toHaveBeenCalled()
    act(() => selectConversation('c1'))
    fireEvent.click(newBtn)
    fireEvent.click(newBtn)
    await waitUntil(() => apiMock.conversationCreate!.mock.calls.length === 3)
    await act(async () => {
      d3.resolve(makeConversation({ id: 'new-3', title: '新会话三' }))
    })
    await waitUntil(() => cafSpy.mock.calls.length >= 1)
    expect(cafSpy).toHaveBeenCalledWith(77)
    await act(async () => {
      d2.resolve(makeConversation({ id: 'new-2', title: '新会话二' }))
    })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    const cancelsBeforeUnmount = cafSpy.mock.calls.length
    unmount()
    expect(cafSpy.mock.calls.length).toBeGreaterThan(cancelsBeforeUnmount)

    // Real rAF path increments focus sequence after two frames.
    rafSpy.mockRestore()
    cafSpy.mockRestore()
    spies.splice(spies.indexOf(rafSpy), 1)
    spies.splice(spies.indexOf(cafSpy), 1)
    apiMock.conversationCreate!.mockImplementation(async () => makeConversation({ id: 'new-real', title: '新会话' }))
    const second = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    fireEvent.click(screen.getByRole('button', { name: '新建会话' }))
    await waitUntil(() => Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq')) >= 1)
    second.unmount()
  }, 20000)
})

describe('App navigation and jump behavior', () => {
  it('navigates projects/search/library/archive, jumps messages/artifacts, edits sidebar/project and titlebar actions', async () => {
    const user = userEvent.setup()
    const c1 = makeConversation({ id: 'c1', title: '会话一', updatedAt: 9000 })
    const c3 = makeConversation({ id: 'c3', title: '可归档会话', updatedAt: 8000 })
    const arc1 = makeConversation({ id: 'arc1', title: '归档一', archived: true, archivedAt: 5000, updatedAt: 1000 })
    const arc2 = makeConversation({ id: 'arc2', title: '归档二', archived: true, archivedAt: 6000, updatedAt: 1000 })
    const arc3 = makeConversation({ id: 'arc3', title: '归档三', archived: true, archivedAt: 7000, updatedAt: 1000 })
    seedConversation(c1, [c3, arc1, arc2, arc3])
    apiMock.projectList!.mockResolvedValue([makeProjectSummary('p1', '项目一')])
    apiMock.artifactList!.mockImplementation(async (conversationId) => {
      const cid = String(conversationId)
      if (cid === 'c1' || cid === 'arc1' || cid === 'arc2' || cid === 'arc3') return []
      return [makeArtifactSummary({ id: `${cid}-art`, conversationId: cid, currentVersionId: 'v1' })]
    })
    apiMock.artifactRead!.mockImplementation(async (artifactId, versionId) =>
      makeArtifactDoc({
        id: String(artifactId),
        conversationId: String(artifactId).replace(/-art$/, ''),
        versionId: versionId ? String(versionId) : 'v1',
      }),
    )
    apiMock.projectMoveConversation!.mockImplementation(async (id, projectId) => ({
      ...c1,
      id: String(id),
      projectId: projectId === null ? null : String(projectId),
    }))
    apiMock.conversationSetArchived!.mockImplementation(async (id, archived) => ({
      ...([c1, c3, arc1, arc2, arc3].find((c) => c.id === id) ?? c1),
      archived: Boolean(archived),
      archivedAt: archived ? 9999 : null,
    }))
    apiMock.messageListAround!.mockRejectedValueOnce(new Error('message not found'))
    render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    await waitUntil(() => apiMock.projectList!.mock.calls.length >= 1)

    // Titlebar focus mode menu toggles focus and hides sidebar.
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    let titleMenu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(titleMenu).getByRole('menuitem', { name: '进入专注模式' }))
    await waitUntil(() => document.querySelector('[data-focus-mode="true"]') !== null)
    expect(screen.queryByRole('navigation', { name: '工作区导航' })).toBeNull()
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    titleMenu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(titleMenu).getByRole('menuitem', { name: '退出专注模式' }))
    await waitUntil(() => document.querySelector('[data-focus-mode="false"]') !== null)

    // Search: jump to message missing then found, clear highlight.
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await waitUntil(() => screen.queryByTestId('search-view') !== null)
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

    // Search jump artifact in same conversation uses direct load.
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await user.click(await screen.findByTestId('search-jump-artifact'))
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    expect(screen.getByTestId('artifact-panel').getAttribute('data-conversation-id')).toBe('jump-conv')
    await waitUntil(() => apiMock.artifactRead!.mock.calls.some((c) => c[1] === 'jump-ver'))

    // Switch to c1, then cross-conversation jump uses pendingJump path.
    await user.click(document.querySelector('li[data-conversation-id="c1"] button')!)
    await waitUntil(() => getState().activeId === 'c1')
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await user.click(await screen.findByTestId('search-jump-artifact'))
    await waitUntil(() => getState().activeId === 'jump-conv')
    await waitUntil(() => apiMock.artifactList!.mock.calls.filter((c) => c[0] === 'jump-conv').length >= 2)
    expect(screen.getByTestId('artifact-panel').getAttribute('data-conversation-id')).toBe('jump-conv')

    // Copied search artifact jumps with null version.
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await user.click(await screen.findByTestId('search-copied'))
    await waitUntil(() => getState().activeId === 'copy-conv')
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-conversation-id') === 'copy-conv')

    // Library callbacks.
    await user.click(screen.getByRole('button', { name: '作品库' }))
    await waitUntil(() => screen.queryByTestId('library-view') !== null)
    await user.click(screen.getByTestId('lib-open-artifact'))
    await waitUntil(() => getState().activeId === 'lib-conv')
    await waitUntil(() => apiMock.artifactList!.mock.calls.some((c) => c[0] === 'lib-conv'))
    await user.click(screen.getByRole('button', { name: '作品库' }))
    await user.click(await screen.findByTestId('lib-copied'))
    await waitUntil(() => getState().activeId === 'copy-conv')

    // Projects callbacks.
    await user.click(screen.getByRole('button', { name: '项目' }))
    await waitUntil(() => screen.queryByTestId('projects-view') !== null)
    await user.click(screen.getByTestId('projects-select'))
    await waitUntil(() => screen.getByTestId('projects-view').getAttribute('data-selected-project') === 'p1')
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-sidebar-ui') ?? '{}').selectedProjectId === 'p1')
    const convCallsBefore = apiMock.conversationList!.mock.calls.length
    const projectCallsBefore = apiMock.projectList!.mock.calls.length
    await user.click(screen.getByTestId('projects-changed'))
    await waitUntil(() => apiMock.conversationList!.mock.calls.length > convCallsBefore)
    await waitUntil(() => apiMock.projectList!.mock.calls.length > projectCallsBefore)
    await user.click(screen.getByTestId('projects-open-conv'))
    await waitUntil(() => getState().activeId === 'proj-conv')
    await waitUntil(() => Number(screen.getByTestId('chat-pane').getAttribute('data-focus-seq')) >= 1)
    await user.click(screen.getByRole('button', { name: '项目' }))
    await user.click(await screen.findByTestId('projects-open-artifact'))
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-conversation-id') === 'proj-conv')

    // Archived view callbacks: open, unarchive, delete.
    await user.click(screen.getByRole('button', { name: '已归档' }))
    await waitUntil(() => screen.getByRole('heading', { name: '已归档' }) !== null)
    await user.click(screen.getByText('归档一').closest('button')!)
    await waitUntil(() => getState().activeId === 'arc1')
    await user.click(screen.getByRole('button', { name: '已归档' }))
    await waitUntil(() => screen.getByText('归档一') !== null)
    await user.click(within(screen.getByText('归档一').closest('li')!).getByRole('button', { name: '取消归档' }))
    await waitUntil(() => apiMock.conversationSetArchived!.mock.calls.some((c) => c[0] === 'arc1' && c[1] === false))
    await waitUntil(() => ![...document.querySelectorAll('section[aria-label="已归档会话"] li')].some((li) => li.textContent?.includes('归档一')))
    await user.click(within(screen.getByText('归档二').closest('li')!).getByRole('button', { name: /删除已归档会话/ }))
    const deleteDialog = await screen.findByRole('alertdialog', { name: '删除已归档会话？' })
    await user.click(within(deleteDialog).getByRole('button', { name: '删除' }))
    await waitUntil(() => apiMock.conversationDelete!.mock.calls.some((c) => c[0] === 'arc2'))
    // Open the remaining archived conversation and unarchive it from the titlebar menu.
    await user.click(screen.getByText('归档三').closest('button')!)
    await waitUntil(() => getState().activeId === 'arc3')
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    titleMenu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(titleMenu).getByRole('menuitem', { name: '取消归档' }))
    await waitUntil(() => apiMock.conversationSetArchived!.mock.calls.some((c) => c[0] === 'arc3' && c[1] === false))

    // Sidebar move to project callback through App.
    await user.click(screen.getByRole('button', { name: '会话一' }))
    await waitUntil(() => getState().activeId === 'c1')
    await user.click(screen.getByRole('button', { name: '更多操作「会话一」' }))
    const actionMenu = await screen.findByRole('menu', { name: '「会话一」更多操作' })
    await user.click(within(actionMenu).getByRole('menuitem', { name: /移入项目/ }))
    const moveDialog = await screen.findByRole('dialog', { name: '移入项目' })
    await user.click(within(moveDialog).getByRole('combobox'))
    const listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('项目一'))
    await user.click(within(moveDialog).getByRole('button', { name: '确定' }))
    await waitUntil(() => apiMock.projectMoveConversation!.mock.calls.length === 1)
    expect(apiMock.projectMoveConversation!.mock.calls[0]?.slice(0, 2)).toEqual(['c1', 'p1'])

    // Titlebar detach failure/success and archive action on c3.
    await user.click(document.querySelector('li[data-conversation-id="c3"] button')!)
    await waitUntil(() => getState().activeId === 'c3')
    apiMock.windowDetachConversation!.mockRejectedValueOnce(new Error('detach failed'))
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    titleMenu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(titleMenu).getByRole('menuitem', { name: '独立窗口打开' }))
    await waitUntil(() => apiMock.windowDetachConversation!.mock.calls.length === 1)
    apiMock.windowDetachConversation!.mockResolvedValue(null)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    titleMenu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(titleMenu).getByRole('menuitem', { name: '独立窗口打开' }))
    await waitUntil(() => apiMock.windowDetachConversation!.mock.calls.length === 2)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    titleMenu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(titleMenu).getByRole('menuitem', { name: '归档会话' }))
    await waitUntil(() => apiMock.conversationSetArchived!.mock.calls.some((c) => c[0] === 'c3' && c[1] === true))
  }, 25000)
})

describe('App artifact lifecycle and events', () => {
  it('drives panel loading, preview, sources, edits, versions, proposals, exports, recovery, resize and conflict flows', async () => {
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
    apiMock.artifactList!.mockImplementation(async () => {
      listCalls += 1
      return listCalls === 1 ? firstList.promise : summaries
    })
    let allowV2 = false
    apiMock.artifactRead!.mockImplementation(async (artifactId, versionId) => {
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
        return makeArtifactDoc({ id: 'a3', type: 'svg', title: '危险矢量', versionId: 'sv2', versionNumber: 1, content: '<div>not an svg</div>' })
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
    apiMock.artifactHistory!.mockResolvedValue([
      makeVersion({ id: 'v1', versionNumber: 1 }),
      makeVersion({ id: 'v2', versionNumber: 2 }),
    ])
    apiMock.artifactProposalList!.mockResolvedValue([makeProposal({ id: 'prop1', status: 'pending' })])
    apiMock.sourcesForArtifactVersion!.mockResolvedValue([makeSource('label1')])
    let registrationCount = 0
    apiMock.artifactPreviewRegister!.mockImplementation(async () => {
      registrationCount += 1
      return { id: `reg-${registrationCount}`, url: `muse://preview/${registrationCount}` }
    })
    apiMock.artifactPreviewRelease!.mockResolvedValue(undefined)
    apiMock.artifactUpdate!.mockResolvedValue(
      makeArtifactDoc({ id: 'a1', type: 'html', title: '保存后', versionId: 'v3', versionNumber: 3, content: 'saved content' }),
    )
    apiMock.artifactRevert!.mockResolvedValue(
      makeArtifactDoc({ id: 'a1', type: 'html', title: '页面', versionId: 'v4', versionNumber: 4, content: 'reverted' }),
    )
    apiMock.artifactDiff!.mockResolvedValue({ identical: false } as never)
    apiMock.artifactProposalApply!.mockResolvedValue(
      makeArtifactDoc({ id: 'a1', type: 'html', title: '应用后', versionId: 'v5', versionNumber: 5 }),
    )
    apiMock.artifactProposalReject!.mockResolvedValue(makeProposal({ id: 'prop1', status: 'rejected' }))
    apiMock.artifactExportPdf!.mockResolvedValue({ path: '/tmp/out.pdf', bytesWritten: 1, sha256: 'p', mode: 'pdf', sidecarPath: null, warnings: [] } as never)
    apiMock.artifactExportPng!.mockResolvedValue({ path: '/tmp/out.png', bytesWritten: 2, sha256: 'png', mode: 'png', sidecarPath: null, warnings: [] } as never)
    apiMock.artifactExportZip!.mockResolvedValue({
      writtenPath: '/tmp/out.zip',
      entries: [
        { relativePath: 'a', sha256: 'x', bytes: 2 },
        { relativePath: 'b', sha256: 'y', bytes: 3 },
      ],
      blocked: ['https://blocked.test/x'],
      sha256: 'zipsha',
    } as never)
    apiMock.artifactExportPptx!.mockResolvedValue({ path: '/tmp/out.pptx', bytesWritten: 9, sha256: 'ppt', mode: 'pptx', sidecarPath: null, warnings: [] } as never)
    apiMock.artifactExport!.mockResolvedValue({ path: '/tmp/out.md', bytesWritten: 4, sha256: 'md', mode: 'markdown', sidecarPath: null, warnings: [] } as never)

    const view = render(<App />)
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
    expect(apiMock.artifactPreviewRegister!.mock.calls.length).toBeGreaterThan(0)

    // Sources panel open/select/open URL success+failure/close; no-label open.
    await user.click(screen.getByTestId('ap-open-source'))
    await waitUntil(() => screen.queryByTestId('source-panel') !== null)
    expect(screen.getByTestId('source-panel').getAttribute('data-selected')).toBe('label1')
    await user.click(screen.getByTestId('source-select'))
    expect(screen.getByTestId('source-panel').getAttribute('data-selected')).toBe('label2')
    await user.click(screen.getByTestId('source-open-url'))
    expect(apiMock.openExternalUrl!.mock.calls[0]?.[0]).toBe('https://example.test/safe')
    apiMock.openExternalUrl!.mockRejectedValueOnce(new Error('blocked'))
    await user.click(screen.getByTestId('source-open-url'))
    await user.click(screen.getByTestId('source-close'))
    await waitUntil(() => screen.queryByTestId('source-panel') === null)
    await user.click(screen.getByTestId('chat-open-sources-no-label'))
    await waitUntil(() => screen.queryByTestId('source-panel') !== null)
    expect(screen.getByTestId('source-panel').getAttribute('data-selected')).toBe('')
    await user.click(screen.getByTestId('source-close'))
    await waitUntil(() => screen.queryByTestId('source-panel') === null)

    // Compare/read version doc.
    await user.click(screen.getByTestId('ap-compare'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'compare-ok'))
    expect(apiMock.artifactDiff!.mock.calls[0]?.slice(0, 4)).toEqual(['c1', 'a1', 'v1', 'v2'])
    await user.click(screen.getByTestId('ap-read-doc'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'read-ok'))
    expect(apiMock.artifactRead).toHaveBeenCalledWith('a1', 'v1')

    // Save success updates document and writes window sync key.
    apiMock.artifactHistory!.mockResolvedValueOnce([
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
    expect(localStorage.getItem('muse-window-artifact-sync')).toContain('v3')

    // Cross-window storage sync conflict: wrong key, empty value, malformed JSON, non-matching, matching.
    window.dispatchEvent(new StorageEvent('storage', { key: 'other-key', newValue: '{}' }))
    window.dispatchEvent(new StorageEvent('storage', { key: 'muse-window-artifact-sync' }))
    window.dispatchEvent(new StorageEvent('storage', { key: 'muse-window-artifact-sync', newValue: '{bad json' }))
    window.dispatchEvent(
      new StorageEvent('storage', {
        key: 'muse-window-artifact-sync',
        newValue: JSON.stringify({ conversationId: 'other', artifactId: 'a1', versionId: 'zzz' }),
      }),
    )
    expect(screen.queryByRole('alert')).toBeNull()
    window.dispatchEvent(
      new StorageEvent('storage', {
        key: 'muse-window-artifact-sync',
        newValue: JSON.stringify({ conversationId: 'c1', artifactId: 'a1', versionId: 'stale-v' }),
      }),
    )
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByRole('alert').textContent).toContain('检测到另一窗口已更新当前作品')
    await user.click(screen.getByRole('button', { name: '重新加载最新' }))
    await waitUntil(() => screen.queryByRole('alert') === null)
    window.dispatchEvent(
      new StorageEvent('storage', {
        key: 'muse-window-artifact-sync',
        newValue: JSON.stringify({ conversationId: 'c1', artifactId: 'a1', versionId: 'stale-v2' }),
      }),
    )
    await waitUntil(() => screen.queryByRole('alert') !== null)
    await user.click(screen.getByRole('button', { name: '忽略' }))
    await waitUntil(() => screen.queryByRole('alert') === null)

    // Save non-conflict error and version conflict error.
    apiMock.artifactUpdate!.mockRejectedValueOnce(new Error('save fail'))
    await user.click(screen.getByTestId('ap-save'))
    await waitUntil(() => stubLog.filter((e) => e[0] === 'save-err').length === 1)
    expect(stubLog.find((e) => e[0] === 'save-err')?.[1]).toBe('save fail')
    expect(screen.queryByRole('alert')).toBeNull()
    apiMock.artifactUpdate!.mockRejectedValueOnce({ kind: 'invalid', message: '版本已过期' })
    await user.click(screen.getByTestId('ap-save'))
    await waitUntil(() => stubLog.filter((e) => e[0] === 'save-err').length === 2)
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByRole('alert').textContent).toContain('保存发生并发冲突')
    await user.click(screen.getByRole('button', { name: '忽略' }))
    await waitUntil(() => screen.queryByRole('alert') === null)

    // Save success while localStorage write throws is still applied.
    const originalLocalStorage = globalThis.localStorage
    const originalSetItem = originalLocalStorage.setItem.bind(originalLocalStorage)
    const failingStorage = new Proxy(originalLocalStorage, {
      get(target, prop) {
        if (prop === 'setItem') {
          return (key: string, value: string) => {
            if (key === 'muse-window-artifact-sync') throw new Error('quota')
            return originalSetItem(key, value)
          }
        }
        const value = Reflect.get(target, prop, target)
        return typeof value === 'function' ? value.bind(target) : value
      },
    })
    globalThis.localStorage = failingStorage
    try {
      await waitUntil(() => panel().getAttribute('data-current') === 'a1')
      await user.click(screen.getByTestId('ap-save'))
      await waitUntil(() => stubLog.filter((e) => e[0] === 'save-ok').length === 2)
    } finally {
      globalThis.localStorage = originalLocalStorage
    }

    // Revert failure, same-version guard, success.
    apiMock.artifactRevert!.mockRejectedValueOnce(new Error('revert fail'))
    await user.click(screen.getByTestId('ap-revert'))
    await waitUntil(() => panel().getAttribute('data-error') === 'revert fail')
    const revertCallsAfterFail = apiMock.artifactRevert!.mock.calls.length
    await user.click(screen.getByTestId('ap-revert-same'))
    expect(apiMock.artifactRevert!.mock.calls.length).toBe(revertCallsAfterFail)
    await user.click(screen.getByTestId('ap-revert'))
    await waitUntil(() => apiMock.artifactRevert!.mock.calls.length === revertCallsAfterFail + 1)
    await waitUntil(() => panel().getAttribute('data-error') === '')

    // Select safe SVG, unsafe SVG, then markdown; release and metadata failures swallowed.
    apiMock.artifactPreviewRelease!.mockRejectedValueOnce(new Error('release fail'))
    apiMock.artifactHistory!.mockRejectedValueOnce(new Error('history fail'))
    apiMock.artifactProposalList!.mockRejectedValueOnce(new Error('proposal fail'))
    apiMock.sourcesForArtifactVersion!.mockRejectedValueOnce(new Error('sources fail'))
    await user.click(screen.getByTestId('ap-select'))
    await waitUntil(() => apiMock.sourcesForArtifactVersion!.mock.calls.length >= 2)
    await waitUntil(() => panel().getAttribute('data-current') === 'a2')
    await waitUntil(() => apiMock.artifactPreviewRelease!.mock.calls.length >= 1)
    await user.click(screen.getByTestId('ap-select-a3'))
    await waitUntil(() => panel().getAttribute('data-recovery-error').includes('无法预览此 SVG'))
    expect(panel().getAttribute('data-recovery-stage')).toBe('error')
    await user.click(screen.getByTestId('ap-select-a4'))
    await waitUntil(() => panel().getAttribute('data-current') === 'a4')

    // Version failures use known/unknown labels and later succeed.
    await user.click(screen.getByTestId('ap-select-version'))
    await waitUntil(() => panel().getAttribute('data-error').includes('v2 读取失败：version fail'))
    const readCallsBeforeVx = apiMock.artifactRead!.mock.calls.length
    await user.click(screen.getByTestId('ap-select-version-unknown'))
    await waitUntil(() => apiMock.artifactRead!.mock.calls.length > readCallsBeforeVx)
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

    // Export modes.
    await user.click(screen.getByTestId('ap-export-pdf'))
    await user.click(screen.getByTestId('ap-export-png'))
    await user.click(screen.getByTestId('ap-export-zip'))
    await user.click(screen.getByTestId('ap-export-pptx'))
    await user.click(screen.getByTestId('ap-export-markdown'))
    await waitUntil(() => stubLog.filter((e) => e[0] === 'export-ok').length === 5)
    const zipResult = stubLog.find((e) => e[0] === 'export-ok' && e[1] === 'zip')?.[2] as { bytesWritten: number; warnings: string[] }
    expect(zipResult.bytesWritten).toBe(5)
    expect(zipResult.warnings).toEqual(['已拦截外链：https://blocked.test/x'])
    expect(apiMock.artifactExportPptx!.mock.calls[0]?.slice(0, 3)).toEqual(['c1', 'a1', '/tmp/out.pptx'])
    apiMock.artifactExport!.mockRejectedValueOnce(new Error('export fail'))
    await user.click(screen.getByTestId('ap-export-markdown'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'export-err' && e[1] === 'Error: export fail'))

    // Pick save path success and failure (null).
    apiMock.artifactPickExportPath!.mockResolvedValueOnce({ path: '/tmp/a.pdf', overwriteConfirmed: false })
    await user.click(screen.getByTestId('ap-pick-path'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'pick-ok'))
    expect(stubLog.find((e) => e[0] === 'pick-ok')?.[1]).toEqual({ path: '/tmp/a.pdf', overwriteConfirmed: false })
    apiMock.artifactPickExportPath!.mockRejectedValueOnce(new Error('cancel'))
    await user.click(screen.getByTestId('ap-pick-path'))
    await waitUntil(() => stubLog.filter((e) => e[0] === 'pick-ok').length === 2)
    expect(stubLog.filter((e) => e[0] === 'pick-ok')[1]?.[1]).toBeNull()

    // Resize handle clamped persistence and dragging skip.
    await user.click(screen.getByTestId('resize-zero'))
    await user.click(screen.getByTestId('resize-start'))
    await user.click(screen.getByTestId('resize-drag'))
    expect(JSON.parse(localStorage.getItem('muse-split') ?? '{}').c1).toBeUndefined()
    await user.click(screen.getByTestId('resize-stop'))
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-split') ?? '{}').c1 === 0.4)
    await user.click(screen.getByTestId('resize-min'))
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-split') ?? '{}').c1 === 0.64)
    await user.click(screen.getByTestId('resize-max'))
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-split') ?? '{}').c1 === 0.32)

    // Expand hides resize handle and select-target resets pending target/view.
    await user.click(screen.getByTestId('ap-toggle-expand'))
    await waitUntil(() => panel().getAttribute('data-expanded') === 'true')
    expect(screen.queryByTestId('resize-handle')).toBeNull()
    await user.click(screen.getByTestId('ap-select-target'))
    expect(getState().pendingArtifactTarget).toEqual({ kind: 'x' })
    await waitUntil(() => panel().getAttribute('data-expanded') === 'false')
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

    // Close panel, reopen via titlebar workspace menu, and idempotent open via chat button.
    await user.click(screen.getByTestId('ap-close'))
    await waitUntil(() => screen.queryByTestId('artifact-panel') === null)
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-artifact-ui') ?? '{}').panelOpen?.c1 === false)
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    let menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    await waitUntil(() => JSON.parse(localStorage.getItem('muse-artifact-ui') ?? '{}').panelOpen?.c1 === true)
    // Command palette lists the active conversation artifacts; clicking one selects it.
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    const paletteDialog = await screen.findByRole('dialog', { name: '命令面板' })
    expect(within(paletteDialog).getByText('页面')).toBeTruthy()
    await user.click(within(paletteDialog).getByText('页面').closest('button')!)
    await waitUntil(() => screen.queryByRole('dialog', { name: '命令面板' }) === null)
    await user.click(screen.getByTestId('chat-open-workspace'))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(screen.getByTestId('artifact-panel')).toBeTruthy()

    // Unmount disposes preview controller and releases preview.
    view.unmount()
  }, 30000)

  it('shows load errors, retries data loading, renders drafts and reports action errors', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: true }, activeArtifact: {} }))
    apiMock.artifactList!.mockRejectedValueOnce(new Error('list fail')).mockResolvedValueOnce([
      makeArtifactSummary({ id: 'retry-art', title: '重试作品' }),
    ])
    apiMock.artifactRead!.mockResolvedValue(
      makeArtifactDoc({ id: 'retry-art', title: '重试作品', versionId: 'rv1' }),
    )
    render(<App />)
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-error').includes('list fail'))
    await user.click(screen.getByTestId('ap-retry'))
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-current') === 'retry-art')
    expect(apiMock.artifactList!.mock.calls.length).toBe(2)
    expect(screen.getByTestId('artifact-panel').getAttribute('data-error')).toBe('')

    // Action error from detach failure is surfaced through panel error prop.
    apiMock.windowDetachConversation!.mockRejectedValueOnce(new Error('detach panel error'))
    fireEvent.keyDown(window, { key: 'd', ctrlKey: true, shiftKey: true })
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-error') === 'detach panel error')
    cleanup()

    // Draft preview renders with active conversation even without an open panel.
    localStorage.clear()
    apiMock.conversationList!.mockResolvedValue([conv])
    Object.assign(getState(), {
      conversations: [conv],
      activeId: 'c1',
      conversationsLoaded: true,
      artifactDrafts: {
        c1: { type: 'artifactDraft', requestId: 'r1', artifactId: 'a1', seq: 1, title: '草稿标题', content: '{}' },
      },
    })
    render(<App />)
    await waitUntil(() => screen.queryByTestId('draft-preview') !== null)
    expect(screen.getByTestId('draft-preview').textContent).toBe('草稿标题')
  }, 25000)

  it('handles no active conversation guard callbacks and idempotent workspace click', async () => {
    const user = userEvent.setup()
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { none: true }, activeArtifact: {} }))
    const { unmount } = render(<App />)
    await waitUntil(() => screen.queryByTestId('chat-pane') !== null)
    expect(screen.getByTestId('artifact-panel')).toBeTruthy()
    expect(screen.queryByTestId('draft-preview')).toBeNull()
    await user.click(screen.getByTestId('chat-open-workspace'))
    const panel = screen.getByTestId('artifact-panel')
    await user.click(within(panel).getByTestId('ap-save'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'save-err'))
    expect(stubLog.find((e) => e[0] === 'save-err')?.[1]).toBe('当前没有可保存的作品')
    await user.click(within(panel).getByTestId('ap-revert'))
    await user.click(within(panel).getByTestId('ap-compare'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'compare-err'))
    expect(stubLog.find((e) => e[0] === 'compare-err')?.[1]).toBe('当前没有可比较的作品')
    await user.click(within(panel).getByTestId('ap-read-doc'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'read-err'))
    expect(stubLog.find((e) => e[0] === 'read-err')?.[1]).toBe('当前没有可读取的作品')
    await user.click(within(panel).getByTestId('ap-apply-proposal'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'apply-err'))
    expect(stubLog.find((e) => e[0] === 'apply-err')?.[1]).toBe('当前没有活动会话')
    await user.click(within(panel).getByTestId('ap-reject-proposal'))
    await waitUntil(() => stubLog.some((e) => e[0] === 'reject-err'))
    expect(stubLog.find((e) => e[0] === 'reject-err')?.[1]).toBe('当前没有活动会话')
    await user.click(within(panel).getByTestId('ap-select'))
    await user.click(within(panel).getByTestId('ap-select-version'))
    await user.click(within(panel).getByTestId('rec-ensure'))
    expect(stubLog.filter((e) => e[0] === 'save-err').length).toBe(1)
    unmount()
  }, 25000)

  it('reacts to artifact change events, unread badges, direct list refresh and timeline resets', async () => {
    const user = userEvent.setup()
    const conv = makeConversation({ id: 'c1', title: '会话一' })
    seedConversation(conv)
    localStorage.setItem('muse-artifact-ui', JSON.stringify({ panelOpen: { c1: false }, activeArtifact: {} }))
    let currentList: ArtifactSummary[] = []
    apiMock.artifactList!.mockImplementation(async () => currentList)
    apiMock.artifactRead!.mockImplementation(async (id, versionId) =>
      makeArtifactDoc({
        id: String(id),
        conversationId: 'c1',
        title: '事件作品',
        versionId: versionId ? String(versionId) : 'v1',
      }),
    )
    render(<App />)
    await waitUntil(() => apiMock.artifactList!.mock.calls.length === 1)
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

    // Second create while panel already open selects new artifact without unread.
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
    const listCallsBefore = apiMock.artifactList!.mock.calls.length
    await act(async () => {
      artifactChanged('c1', 'ev2', null, 'update')
    })
    await waitUntil(() => screen.getByTestId('chat-pane').getAttribute('data-unread') === 'true')
    await waitUntil(() => apiMock.artifactList!.mock.calls.length > listCallsBefore)
    expect(screen.queryByTestId('artifact-panel')).toBeNull()

    // Update event for a non-selected artifact refreshes artifacts list directly, swallowing rejection.
    const callsBeforeDirect = apiMock.artifactList!.mock.calls.length
    await act(async () => {
      artifactChanged('c1', 'ev1', null, 'update')
    })
    await waitUntil(() => apiMock.artifactList!.mock.calls.length > callsBeforeDirect)
    apiMock.artifactList!.mockRejectedValueOnce(new Error('direct fail'))
    const callsBeforeReject = apiMock.artifactList!.mock.calls.length
    await act(async () => {
      artifactChanged('c1', 'ev1', null, 'update')
    })
    await waitUntil(() => apiMock.artifactList!.mock.calls.length > callsBeforeReject)

    // Create event while panel is closed marks unread and loads with preferredId undefined.
    await act(async () => {
      artifactChanged('c1', 'ev3', 'v3', 'create')
    })
    await waitUntil(() => screen.getByTestId('chat-pane').getAttribute('data-unread') === 'true')

    // Opening workspace via titlebar clears unread and reopens panel; second click idempotent.
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    let menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await waitUntil(() => screen.queryByTestId('artifact-panel') !== null)
    await waitUntil(() => screen.getByTestId('chat-pane').getAttribute('data-unread') === 'false')
    await waitUntil(() => screen.getByTestId('artifact-panel').getAttribute('data-current') !== '')
    await user.click(screen.getByRole('button', { name: '会话菜单' }))
    menu = await screen.findByRole('menu', { name: '会话菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: /作品/ }))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(screen.getByTestId('artifact-panel')).toBeTruthy()

    // Timeline reset syncs pending proposals, ignores mismatches/duplicates, and swallows errors.
    const currentId = screen.getByTestId('artifact-panel').getAttribute('data-current')!
    apiMock.artifactProposalList!.mockResolvedValueOnce([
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
    const proposalCalls = apiMock.artifactProposalList!.mock.calls.length
    apiMock.artifactProposalList!.mockResolvedValueOnce([makeProposal({ id: 'ignored' })])
    Object.assign(getState(), { lastTimelineReset: { seq: 51, conversationId: 'other' } })
    await act(async () => {
      setPendingArtifactTarget(null)
    })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    expect(apiMock.artifactProposalList!.mock.calls.length).toBe(proposalCalls)
    // Duplicate sequence ignored.
    Object.assign(getState(), { lastTimelineReset: { seq: 51, conversationId: 'c1' } })
    await act(async () => {
      setPendingArtifactTarget(null)
    })
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(apiMock.artifactProposalList!.mock.calls.length).toBe(proposalCalls)
    // Matching conversation error swallowed.
    apiMock.artifactProposalList!.mockRejectedValueOnce(new Error('timeline fail'))
    Object.assign(getState(), { lastTimelineReset: { seq: 52, conversationId: 'c1' } })
    await act(async () => {
      setPendingArtifactTarget(null)
    })
    await waitUntil(() => apiMock.artifactProposalList!.mock.calls.length === proposalCalls + 1)

    // Active conversation switch cancels stale proposal update.
    const deferredProposals = makeDeferred<ArtifactEditProposal[]>()
    apiMock.artifactProposalList!.mockImplementationOnce(() => deferredProposals.promise)
    Object.assign(getState(), { lastTimelineReset: { seq: 53, conversationId: 'c1' } })
    await act(async () => {
      setPendingArtifactTarget(null)
    })
    await waitUntil(() => apiMock.artifactProposalList!.mock.calls.length === proposalCalls + 2)
    await act(async () => {
      selectConversation('c1')
    })
    await act(async () => {
      deferredProposals.resolve([makeProposal({ id: 'stale-prop' })])
    })
  }, 30000)
})
