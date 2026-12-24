import { afterEach, describe, expect, it } from 'bun:test'
import React from 'react'
import { act, render, screen } from '@testing-library/react'
import * as store from '@/state/store'
import type {
  Conversation,
  CustomStylePack,
  FetchOverview,
  Message,
  MessagePage,
  Model,
  ProjectSummary,
  Provider,
  RuntimePreferences,
  SearchProviderInfo,
  SourceBindingView,
} from '@/lib/contract'

let seq = 0
const uid = (prefix: string) => `w2b-${prefix}-${++seq}`

function makeConversation(id: string, overrides: Partial<Conversation> = {}): Conversation {
  return {
    id,
    title: `会话 ${id}`,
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
    updatedAt: 1000,
    ...overrides,
  }
}

function makeMessage(id: string, conversationId: string, overrides: Partial<Message> = {}): Message {
  return {
    id,
    conversationId,
    role: 'assistant',
    content: 'hello',
    reasoningContent: null,
    status: 'done',
    modelId: 'm1',
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    attachments: [],
    createdAt: 1000,
    ...overrides,
  }
}

function makeProvider(id: string, overrides: Partial<Provider> = {}): Provider {
  return {
    id,
    presetId: null,
    name: `Provider ${id}`,
    protocol: 'openai-chat',
    baseUrl: 'https://example.invalid/v1',
    authMode: 'api-key',
    accountMeta: null,
    enabled: true,
    hasKey: true,
    createdAt: 1,
    ...overrides,
  }
}

function makeModel(id: string, providerId: string): Model {
  return { id, providerId, remoteId: id, name: id }
}

function makePrefs(overrides: Partial<RuntimePreferences> = {}): RuntimePreferences {
  return {
    globalInstructions: '',
    contextBudgetTokens: null,
    defaultModelId: null,
    toolsEnabled: true,
    allowedTools: [],
    artifactEnabled: true,
    artifactPartialMigrationNotice: false,
    webSearchEnabled: true,
    webSearchMode: 'model',
    defaultSearchProviderId: null,
    reasoningSummaryMode: 'concise',
    styleProfile: {
      activePackId: null,
      config: {
        languageStyle: 'default',
        workStyle: 'default',
        responseLength: 'default',
        replyLanguage: 'auto',
        directConclusion: false,
        proactiveCritique: false,
        emojiPolicy: 'default',
        extraNote: '',
      },
    },
    ...overrides,
  }
}

function makeStylePack(id: string): CustomStylePack {
  return {
    id,
    name: `Pack ${id}`,
    description: '',
    config: makePrefs().styleProfile.config,
    createdAt: 1,
    updatedAt: 1,
  }
}

function makeProjectSummary(id: string): ProjectSummary {
  return {
    project: {
      id,
      name: `Project ${id}`,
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

function makeSearchProvider(id: string): SearchProviderInfo {
  return {
    id,
    kind: 'exa',
    name: `Search ${id}`,
    revision: 1,
    hasKey: true,
    isDefault: false,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 1,
    updatedAt: 1,
  }
}

function makeFetchOverview(): FetchOverview {
  return {
    config: { paidFallbackPolicy: 'askBeforePaid', steps: [] },
    modelCandidates: [],
    searchCandidates: [],
    fetchProviders: [],
  }
}

function makeSource(messageId: string): SourceBindingView {
  return {
    bindingId: `bind-${messageId}`,
    localLabel: 'A1',
    labelGroup: 'manual',
    position: 0,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: `snap-${messageId}`,
      kind: 'web',
      title: 'Source',
      safeUrl: 'https://example.invalid',
      canonicalUrl: null,
      domain: 'example.invalid',
      retrievedAt: 1,
      publishedAt: null,
      providerId: null,
      providerDisplayName: null,
      providerKind: null,
      batchId: null,
      runId: null,
      queryText: null,
      snippet: 'snippet',
      snippetBasis: 'searchSnippet',
      supportsFacts: true,
      assetId: null,
      assetSha256: null,
      assetName: null,
      locator: null,
      warnings: [],
      duplicateOfSourceId: null,
      republicationOfSourceId: null,
      createdAt: 1,
    },
  }
}

const EMPTY_PAGE: MessagePage = {
  messages: [],
  hasOlder: false,
  hasNewer: false,
  oldestCursor: null,
  newestCursor: null,
}

function baseApi(overrides: Parameters<typeof store.__setStoreApiForTest>[0] = {}) {
  store.__setStoreApiForTest({
    conversationList: async () => [],
    conversationCreate: async (title) => makeConversation(uid('created'), { title: title ?? '' }),
    conversationDelete: async () => {},
    conversationRename: async (id, title) => makeConversation(id, { title }),
    conversationSetArchived: async (id, archived) =>
      makeConversation(id, { archived, archivedAt: archived ? 1 : null }),
    conversationSetWebSearchEnabled: async (id, enabled) => makeConversation(id, { webSearchEnabled: enabled }),
    conversationConfigure: async (id, mode, override) =>
      makeConversation(id, { systemPromptMode: mode, systemPromptOverride: override }),
    messageListPage: async () => EMPTY_PAGE,
    memoryProposalList: async () => [],
    taskProgressList: async () => [],
    sourcesForMessages: async () => ({}),
    ...overrides,
  })
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

afterEach(() => {
  store.__setStoreApiForTest(null)
  store.setToolApprovalPolicy('ask')
  localStorage.clear()
})

describe('store pure selectors and helpers', () => {
  it('normalizes errors and local ids', () => {
    expect(store.toAppError({ kind: 'invalid', message: 'bad' })).toEqual({ kind: 'invalid', message: 'bad' })
    expect(store.toAppError(new Error('boom'))).toEqual({ kind: 'internal', message: 'boom' })
    expect(store.toAppError('text')).toEqual({ kind: 'internal', message: 'text' })
    expect(store.isLocalId('local-user-1')).toBe(true)
    expect(store.isLocalId('msg-1')).toBe(false)
    expect(store.getStableMessageKey('plain')).toBe('plain')
  })

  it('computes available models and effective model fallbacks', () => {
    const p1 = makeProvider('p1')
    const p2 = makeProvider('p2', { enabled: false })
    const p3 = makeProvider('p3')
    const m1 = makeModel('m1', 'p1')
    const m2 = makeModel('m2', 'p1')
    const statePick = {
      providers: [p1, p2, p3],
      models: { p1: [m1, m2], p2: [makeModel('m-p2', 'p2')], p3: [] },
    }
    expect(store.availableModels(statePick)).toEqual([{ provider: p1, models: [m1, m2] }])

    const base = {
      providers: [p1],
      models: { p1: [m1, m2] },
      selectedModelId: 'm1' as string | null,
      conversations: [
        makeConversation('c1', { preferredModelId: 'm2' }),
        makeConversation('c2'),
        makeConversation('c3', { preferredModelId: null }),
      ],
      messages: {
        c1: [] as Message[],
        c2: [makeMessage('a1', 'c2', { modelId: 'm2' })],
        c3: [] as Message[],
      } as Record<string, Message[]>,
      activeId: 'c1' as string | null,
    }
    localStorage.setItem('muse-model:c1', 'm2')
    expect(store.effectiveModelId(base, 'c1')).toBe('m2')
    localStorage.removeItem('muse-model:c1')
    expect(store.effectiveModelId(base, 'c1')).toBe('m2')
    expect(store.effectiveModelId(base, 'c2')).toBe('m2')
    // Empty legacy conversations without their own saved choice never inherit the global manual model.
    expect(store.effectiveModelId(base, 'c3')).toBeNull()
    expect(store.effectiveModelId(base, null)).toBe('m1')
    expect(store.effectiveModelId({ ...base, models: { p1: [m2] }, selectedModelId: 'gone' }, null)).toBeNull()
  })

  it('selects active live ids and TPS readouts', () => {
    const inflight = {
      m1: {
        conversationId: 'c1',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: 12.5,
      },
      m2: {
        conversationId: 'c2',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    }
    expect(store.selectActiveLiveId({ activeId: null, inflight })).toBeUndefined()
    expect(store.selectActiveLiveId({ activeId: 'c1', inflight })).toBe('m1')
    expect(store.selectActiveLiveId({ activeId: 'missing', inflight })).toBeUndefined()
    expect(store.selectActiveLiveTps({ activeId: 'c1', inflight })).toBe(12.5)
    expect(store.selectActiveLiveTps({ activeId: null, inflight })).toBeNull()
    expect(store.isStreaming({ inflight }, 'c2')).toBe(true)
    expect(store.isStreaming({ inflight }, null)).toBe(false)
  })

  it('migrates pending approvals between assistant message ids', () => {
    const event = {
      type: 'toolApprovalRequired' as const,
      requestId: 'req',
      callId: 'call',
      approvalId: 'ap',
      toolName: 'web.fetch',
      permission: 'network',
      summary: '',
      target: '',
      outboundFields: [],
      parameterNames: [],
      resultDestination: '',
    }
    const approvals = [
      { conversationId: 'c1', assistantMessageId: 'old', event, submitting: false },
      { conversationId: 'c1', assistantMessageId: 'other', event: { ...event, approvalId: 'ap2', callId: 'call2' }, submitting: false },
    ]
    const migrated = store.migratePendingApprovals(approvals, 'old', 'new')
    expect(migrated[0].assistantMessageId).toBe('new')
    expect(migrated[1].assistantMessageId).toBe('other')
  })

  it('merges loaded messages preserving inflight, stale local errors, and live extras', () => {
    const inflight = {
      live1: {
        conversationId: 'c1',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    }
    const existingLive = makeMessage('live1', 'c1', { content: 'existing live' })
    const loadedLive = makeMessage('live1', 'c1', { content: 'remote live' })
    const otherLoaded = makeMessage('loaded-other', 'c1')
    const mergedLive = store.mergeLoadedMessages([loadedLive], [existingLive], inflight)
    expect(mergedLive[0].content).toBe('existing live')
    const mergedAppended = store.mergeLoadedMessages([otherLoaded], [existingLive], inflight)
    expect(mergedAppended.map((m) => m.id)).toEqual(['loaded-other', 'live1'])

    const mergedMissing = store.mergeLoadedMessages([loadedLive], [], inflight)
    expect(mergedMissing[0]).toEqual(loadedLive)

    const localError = makeMessage('a1', 'c1', {
      status: 'error',
      error: { kind: 'network', message: 'local' },
      content: 'localfull',
      reasoningContent: 'reasoning-long',
      blocks: [
        { type: 'thinking', text: 'reasoning-long' },
        { type: 'text', text: 'localfull' },
      ],
      toolCalls: [
        {
          callId: 't1',
          toolName: 'web.fetch',
          status: 'failed',
          summary: '',
          sideEffectCommitted: false,
          outcomeUncertain: false,
          artifactId: null,
          artifactVersionId: null,
          artifactTitle: null,
          artifactType: null,
          artifactOperation: null,
        },
      ],
    })
    const staleCases: Message[] = [
      makeMessage('a1', 'c1', { status: 'streaming', content: 'locale' }),
      makeMessage('a1', 'c1', { status: 'pending', content: 'locale' }),
      makeMessage('a1', 'c1', { status: 'done', content: 'locale', blocks: [] }),
      makeMessage('a1', 'c1', {
        status: 'done',
        content: 'localfull',
        reasoningContent: 'r',
        blocks: [{ type: 'thinking', text: 'r' }, { type: 'text', text: 'localfull' }],
      }),
      makeMessage('a1', 'c1', {
        status: 'done',
        content: 'x',
        reasoningContent: 'reasoning-long',
        blocks: [{ type: 'thinking', text: 'reasoning-long' }, { type: 'text', text: 'x' }],
      }),
      makeMessage('a1', 'c1', {
        status: 'done',
        error: null,
        content: 'localfull',
        reasoningContent: 'reasoning-long',
        blocks: [{ type: 'thinking', text: 'reasoning-long' }, { type: 'text', text: 'localfull' }],
        toolCalls: localError.toolCalls,
      }),
    ]
    for (const remote of staleCases) {
      const out = store.mergeLoadedMessages([remote], [localError], {})
      expect(out[0].status).toBe('error')
      expect(out[0].error).not.toBeNull()
    }
    const longerRemote = makeMessage('a1', 'c1', {
      status: 'done',
      error: { kind: 'network', message: 'remote' },
      content: 'much longer remote content',
      reasoningContent: 'reasoning-longer-than-local',
      blocks: [
        { type: 'thinking', text: 'reasoning-longer-than-local' },
        { type: 'text', text: 'much longer remote content' },
        { type: 'toolCall', callId: 't1' },
      ],
      toolCalls: [...localError.toolCalls, { ...localError.toolCalls[0], callId: 't2' }],
    })
    const chosen = store.mergeLoadedMessages([longerRemote], [localError], {})[0]
    expect(chosen.reasoningContent).toBe('reasoning-longer-than-local')
    expect(chosen.toolCalls).toHaveLength(2)
    const fresh = makeMessage('a2', 'c1')
    expect(store.mergeLoadedMessages([fresh], [localError], {})[0]).toEqual(fresh)
    const userLocal = makeMessage('u1', 'c1', { role: 'user' })
    expect(store.mergeLoadedMessages([makeMessage('u1', 'c1', { role: 'user', content: 'r' })], [userLocal], {})[0].content).toBe('r')
  })

  it('merges message pages with ordering, dedupe, and local live tail', () => {
    const localLive = makeMessage('local-a-1', 'c1', { createdAt: 20 })
    const existingPersisted = makeMessage('p2', 'c1', { createdAt: 20 })
    const existingOld = makeMessage('p1', 'c1', { createdAt: 10 })
    const incoming = [
      makeMessage('p1', 'c1', { createdAt: 10, content: 'updated p1' }),
      makeMessage('live1', 'c1', { content: 'remote live', createdAt: 30 }),
      makeMessage('p3', 'c1', { createdAt: 30 }),
    ]
    const liveInflight = {
      live1: {
        conversationId: 'c1',
        requestId: null,
        cancelRequested: false,
        startedAt: 1,
        firstTokenAt: null,
        estimatedTokens: 0,
        liveTps: null,
      },
    }
    const merged = store.mergeMessagePage([localLive, existingPersisted, existingOld], incoming, liveInflight)
    expect(merged.map((m) => m.id)).toEqual(['p1', 'p2', 'live1', 'p3', 'local-a-1'])
    expect(merged.find((m) => m.id === 'p1')?.content).toBe('updated p1')
    expect(merged.find((m) => m.id === 'live1')?.content).toBe('remote live')
    const ties = store.mergeMessagePage(
      [makeMessage('b', 'c1', { createdAt: 5 }), makeMessage('a', 'c1', { createdAt: 5 })],
      [],
      {},
    )
    expect(ties.map((m) => m.id)).toEqual(['a', 'b'])
  })

  it('loads citation candidate sources and dismisses load errors', async () => {
    const cid = uid('cite')
    const failed = { ...makeMessage('a1', 'c1') }
    store.setPendingArtifactTarget(null)
    const captured: string[][] = []
    const source = makeSource('a1')
    baseApi({
      sourcesForMessages: async (_cid, ids) => {
        captured.push([...ids])
        return Object.fromEntries(ids.map((id) => [id, [source]]))
      },
      messageListPage: async () => ({
        messages: [
          makeMessage('u1', cid, { role: 'user', content: '[A1]' }),
          makeMessage('a1', cid, { content: 'has [^B2]' }),
          makeMessage('a2f', cid, {
            content: 'fetch citation',
            toolCalls: [
              {
                callId: 'tc0',
                toolName: 'web.fetch',
                status: 'completed',
                summary: '',
                sideEffectCommitted: false,
                outcomeUncertain: false,
                artifactId: null,
                artifactVersionId: null,
                artifactTitle: null,
                artifactType: null,
                artifactOperation: null,
              },
            ],
          }),
          makeMessage('a2', cid, {
            content: 'tool citation',
            toolCalls: [
              {
                callId: 'tc1',
                toolName: 'web.browse',
                status: 'completed',
                summary: '',
                sideEffectCommitted: false,
                outcomeUncertain: false,
                artifactId: null,
                artifactVersionId: null,
                artifactTitle: null,
                artifactType: null,
                artifactOperation: null,
              },
            ],
          }),
          makeMessage('a2s', cid, {
            content: 'search citation',
            toolCalls: [
              {
                callId: 'tc2',
                toolName: 'web.search',
                status: 'completed',
                summary: '',
                sideEffectCommitted: false,
                outcomeUncertain: false,
                artifactId: null,
                artifactVersionId: null,
                artifactTitle: null,
                artifactType: null,
                artifactOperation: null,
              },
            ],
          }),
          makeMessage('a3', cid, { content: 'plain' }),
          { ...failed, id: 'a1', conversationId: cid },
        ],
        hasOlder: false,
        hasNewer: false,
        oldestCursor: null,
        newestCursor: null,
      }),
    })
    await store.loadMessages(cid)
    expect(captured[0]).toEqual(['a1', 'a2f', 'a2', 'a2s'])
    expect(store.getState().messageSources.a1?.[0]?.bindingId).toBe('bind-a1')

    captured.length = 0
    await store.retryLoadMessageSources(uid('no-failures'))
    expect(captured).toHaveLength(0)

    await store.loadMessages(uid('dismiss'))
    store.dismissMessageLoadError(cid)
    expect(store.getState().messageLoadErrors[cid]).toBeNull()
    store.dismissSourceLoadError(cid)
    expect(store.getState().sourceLoadErrors[cid]).toBeNull()
  })
})

describe('store navigation, settings, drafts, providers', () => {
  it('updates settings visibility and target', () => {
    store.closeSettings()
    expect(store.getState().settingsOpen).toBe(false)
    store.openSettings('models')
    expect(store.getState().settingsOpen).toBe(true)
    expect(store.getState().settingsTarget).toBe('models')
    store.clearSettingsTarget()
    expect(store.getState().settingsTarget).toBeNull()
    store.toggleSettings()
    expect(store.getState().settingsOpen).toBe(false)
    store.toggleSettings()
    expect(store.getState().settingsOpen).toBe(true)
    store.closeSettings()
    store.setPendingArtifactTarget({
      conversationId: 'c1',
      artifactId: 'a1',
      versionId: 'v1',
      artifactTitle: 't',
      artifactType: 'markdown',
      target: { kind: 'wholeDocument' },
      originalHash: 'h',
      originalFragment: 'f',
    })
    expect(store.getState().pendingArtifactTarget?.artifactId).toBe('a1')
    store.setPendingArtifactTarget(null)
    expect(store.getState().pendingArtifactTarget).toBeNull()

    const rev = store.getState().capabilitiesRevision
    store.bumpCapabilitiesRevision()
    expect(store.getState().capabilitiesRevision).toBe(rev + 1)
  })

  it('selects models and stores per-conversation preferences', async () => {
    const cid = uid('pref')
    baseApi({
      conversationList: async () => [makeConversation(cid)],
      messageListPage: async () => EMPTY_PAGE,
    })
    await store.loadConversations()
    store.selectConversation(cid)
    store.selectModel('model-x')
    expect(store.getState().selectedModelId).toBe('model-x')
    expect(localStorage.getItem('muse-model')).toBe('model-x')
    expect(localStorage.getItem(`muse-model:${cid}`)).toBe('model-x')
  })

  it('updates tool approval policy only when changed', () => {
    store.setToolApprovalPolicy('ask')
    expect(store.getState().toolApprovalPolicy).toBe('ask')
    store.setToolApprovalPolicy('allow')
    expect(store.getState().toolApprovalPolicy).toBe('allow')
    store.setToolApprovalPolicy('allow')
    expect(store.getState().toolApprovalPolicy).toBe('allow')
    store.setToolApprovalPolicy('ask')
  })

  it('refreshes projects, handles failure, and moves conversations', async () => {
    const cid = uid('move')
    const p = makeProjectSummary(uid('proj'))
    let failList = false
    baseApi({
      conversationCreate: async () => makeConversation(cid),
      projectList: async () => {
        if (failList) throw new Error('list failed')
        return [p]
      },
      projectMoveConversation: async (id, projectId) =>
        makeConversation(id, { projectId }),
    })
    const created = await store.createConversation('移动测试')
    expect(created?.id).toBe(cid)
    const projects = await store.refreshProjects()
    expect(projects).toHaveLength(1)
    expect(store.getState().projects[0].project.id).toBe(p.project.id)
    failList = true
    const fallback = await store.refreshProjects()
    expect(fallback).toEqual(projects)

    await store.moveConversationToProject(cid, p.project.id)
    expect(store.getState().conversations.find((c) => c.id === cid)?.projectId).toBe(p.project.id)
    expect(store.getState().loadError).toBeNull()

    baseApi({
      projectMoveConversation: async () => {
        throw { kind: 'network', message: 'move failed' }
      },
    })
    await store.moveConversationToProject(cid, null)
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'move failed' })
  })

  it('loads preferences, style packs, search providers, and fetch overview', async () => {
    const prefs = makePrefs({ globalInstructions: 'be kind' })
    const tool = { name: 't1', description: '', permission: 'read', target: '' }
    const sp = makeSearchProvider('sp1')
    const overview = makeFetchOverview()
    const pack = makeStylePack('pack1')
    baseApi({
      runtimePreferencesGet: async () => prefs,
      agentToolList: async () => [tool],
      searchProviderList: async () => [sp],
      fetchOverviewGet: async () => overview,
      stylePackList: async () => [pack],
    })
    await store.loadRuntimePreferences()
    expect(store.getState().preferences.globalInstructions).toBe('be kind')
    expect(store.getState().availableTools).toEqual([tool])
    expect(store.getState().searchProviders).toEqual([sp])
    expect(store.getState().fetchOverview).toEqual(overview)
    expect(store.getState().stylePacks).toEqual([pack])
    expect(store.getState().preferencesLoaded).toBe(true)

    baseApi({
      runtimePreferencesGet: async () => prefs,
      agentToolList: async () => {
        throw new Error('no tools')
      },
      searchProviderList: async () => {
        throw new Error('no search')
      },
      fetchOverviewGet: async () => {
        throw new Error('no fetch')
      },
      stylePackList: async () => {
        throw new Error('no packs')
      },
    })
    await store.loadRuntimePreferences()
    expect(store.getState().availableTools).toEqual([])
    expect(store.getState().searchProviders).toEqual([])
    expect(store.getState().fetchOverview).toBeNull()
    expect(store.getState().stylePacks).toEqual([])

    baseApi({
      runtimePreferencesGet: async () => {
        throw { kind: 'internal', message: 'prefs failed' }
      },
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      stylePackList: async () => [],
    })
    await store.loadRuntimePreferences()
    expect(store.getState().loadError).toEqual({ kind: 'internal', message: 'prefs failed' })
    expect(store.getState().preferencesLoaded).toBe(true)
  })

  it('manages style packs through create, update, delete impact, and delete', async () => {
    const pack = makeStylePack('pack1')
    const updatedPack = { ...pack, name: 'Updated' }
    let packs = [pack]
    let failList = false
    const project = makeProjectSummary('proj-pack')
    baseApi({
      stylePackList: async () => {
        if (failList) throw new Error('pack list fail')
        return packs
      },
      stylePackCreate: async (input) => {
        const created = { ...pack, ...input, id: 'created-pack' }
        packs = [created]
        return created
      },
      stylePackUpdate: async (id, input) => {
        const updated = { ...pack, ...input, id, name: updatedPack.name }
        packs = [updated]
        return updated
      },
      stylePackDelete: async (id) => {
        packs = []
        return { deletedPackId: id, detachedGlobal: true, detachedProjectCount: 0 }
      },
      stylePackDeleteImpact: async (id) => ({
        packId: id,
        name: 'Pack',
        usedByGlobal: true,
        projectNames: ['p'],
      }),
      runtimePreferencesGet: async () => makePrefs(),
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      projectList: async () => [project],
    })
    const loaded = await store.loadStylePacks()
    expect(loaded[0].id).toBe('pack1')
    failList = true
    const fallback = await store.loadStylePacks()
    expect(fallback[0].id).toBe('pack1')
    failList = false

    const created = await store.createStylePack({
      name: 'Created',
      description: '',
      config: pack.config,
    })
    expect(created.id).toBe('created-pack')
    expect(store.getState().stylePacks[0].id).toBe('created-pack')

    const updated = await store.updateStylePack('pack1', {
      name: 'Updated',
      description: 'd',
      config: pack.config,
    })
    expect(updated.name).toBe('Updated')
    expect(store.getState().stylePacks[0].name).toBe('Updated')
    expect(store.getState().projects[0].project.id).toBe('proj-pack')

    const impact = await store.getStylePackDeleteImpact('pack1')
    expect(impact.usedByGlobal).toBe(true)
    const result = await store.deleteStylePack('pack1')
    expect(result.deletedPackId).toBe('pack1')
    expect(store.getState().stylePacks).toEqual([])
  })

  it('refreshes search providers and fetch overview with fallbacks', async () => {
    const sp = makeSearchProvider('sp-refresh')
    const overview = makeFetchOverview()
    baseApi({
      searchProviderList: async () => [sp],
      fetchOverviewGet: async () => overview,
    })
    expect(await store.refreshSearchProviders()).toEqual([sp])
    expect(await store.refreshFetchOverview()).toEqual(overview)
    store.setFetchOverview({ ...overview, fetchProviders: [] })
    expect(store.getState().fetchOverview).toEqual(overview)

    const currentProviders = store.getState().searchProviders
    const currentOverview = store.getState().fetchOverview
    baseApi({
      searchProviderList: async () => {
        throw new Error('providers fail')
      },
      fetchOverviewGet: async () => {
        throw new Error('fetch fail')
      },
    })
    expect(await store.refreshSearchProviders()).toEqual(currentProviders)
    expect(await store.refreshFetchOverview()).toEqual(currentOverview)
  })

  it('tracks per-conversation draft state and available tools', async () => {
    const key = uid('draft')
    expect(store.getDraft(key)).toEqual(store.EMPTY_DRAFT)
    store.updateDraftText(key, 'hello')
    expect(store.getDraft(key).text).toBe('hello')
    expect(store.getDraft(key).textRev).toBe(1)
    const source = {
      id: 's1',
      title: 'S',
      url: 'https://example.invalid',
      snippet: '',
      publishedAt: null,
      retrievedAt: 1,
      providerId: 'p',
      providerName: 'P',
      query: 'q',
    }
    store.updateDraftSources(key, [source])
    expect(store.getDraft(key).sources).toEqual([source])
    expect(store.getDraft(key).sourcesRev).toBe(1)
    store.updateDraftTempSearchProvider(key, 'sp-temp')
    expect(store.getDraft(key).tempSearchProviderId).toBe('sp-temp')
    expect(store.getDraft(key).tempRev).toBe(1)
    store.updateDraftWebSearchEnabled(key, false)
    expect(store.getDraft(key).webSearchEnabled).toBe(false)

    baseApi({ agentToolList: async () => [{ name: 'a', description: '', permission: '', target: '' }] })
    await store.refreshAvailableTools()
    expect(store.getState().availableTools[0].name).toBe('a')
    const kept = store.getState().availableTools
    baseApi({
      agentToolList: async () => {
        throw new Error('tools fail')
      },
    })
    await store.refreshAvailableTools()
    expect(store.getState().availableTools).toEqual(kept)
  })

  it('updates runtime preferences with success and failure', async () => {
    const prefs = makePrefs({ globalInstructions: 'updated' })
    baseApi({ runtimePreferencesUpdate: async () => prefs })
    store.openSettings()
    expect(await store.updateRuntimePreferences({ globalInstructions: 'x' })).toEqual(prefs)
    expect(store.getState().preferences).toEqual(prefs)
    expect(store.getState().preferencesLoaded).toBe(true)
    expect(store.getState().loadError).toBeNull()

    baseApi({
      runtimePreferencesUpdate: async () => {
        throw { kind: 'invalid', message: 'nope' }
      },
    })
    expect(await store.updateRuntimePreferences({ globalInstructions: 'y' })).toBeNull()
    expect(store.getState().loadError).toEqual({ kind: 'invalid', message: 'nope' })
  })

  it('handles web search toggle for conversations including stale and failure paths', async () => {
    const cid = uid('websearch')
    baseApi({
      conversationCreate: async () => makeConversation(cid),
      conversationList: async () => [],
    })
    await store.createConversation('搜索开关')
    const result = await store.setConversationWebSearchEnabled(cid, false)
    expect(result?.webSearchEnabled).toBe(false)
    expect(store.getState().conversations.find((c) => c.id === cid)?.webSearchEnabled).toBe(false)
    expect(await store.setConversationWebSearchEnabled(uid('missing'), true)).toBeNull()

    // Failure rolls back optimistic update.
    baseApi({
      conversationSetWebSearchEnabled: async () => {
        throw { kind: 'network', message: 'toggle failed' }
      },
    })
    expect(await store.setConversationWebSearchEnabled(cid, true)).toBeNull()
    expect(store.getState().conversations.find((c) => c.id === cid)?.webSearchEnabled).toBe(false)
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'toggle failed' })

    // Stale success is ignored after lifecycle invalidation.
    const staleId = uid('websearch-stale')
    const pending = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleId),
      conversationSetWebSearchEnabled: () => pending.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale')
    const stalePromise = store.setConversationWebSearchEnabled(staleId, false)
    await store.loadConversations()
    pending.resolve(makeConversation(staleId, { webSearchEnabled: false }))
    expect(await stalePromise).toBeNull()

    const staleErrId = uid('websearch-stale-err')
    const pendingErr = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleErrId),
      conversationSetWebSearchEnabled: () => pendingErr.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale err')
    const staleErrPromise = store.setConversationWebSearchEnabled(staleErrId, false)
    await store.loadConversations()
    pendingErr.reject(new Error('late'))
    expect(await staleErrPromise).toBeNull()
  })

  it('configures conversations with optimistic update, rollback, and stale responses', async () => {
    const cid = uid('configure')
    baseApi({
      conversationCreate: async () => makeConversation(cid),
      conversationList: async () => [],
    })
    await store.createConversation('配置测试')
    expect(await store.configureConversation(uid('missing'), 'append', 'x')).toBeNull()

    const ok = await store.configureConversation(cid, 'append', 'be brief')
    expect(ok?.systemPromptMode).toBe('append')
    expect(store.getState().conversations.find((c) => c.id === cid)?.systemPromptOverride).toBe('be brief')

    baseApi({
      conversationConfigure: async () => {
        throw { kind: 'invalid', message: 'configure failed' }
      },
    })
    expect(await store.configureConversation(cid, 'replace', 'nope')).toBeNull()
    expect(store.getState().conversations.find((c) => c.id === cid)?.systemPromptMode).toBe('append')
    expect(store.getState().loadError).toEqual({ kind: 'invalid', message: 'configure failed' })

    const staleId = uid('configure-stale')
    const pending = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleId),
      conversationConfigure: () => pending.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale configure')
    const stalePromise = store.configureConversation(staleId, 'replace', 'x')
    await store.loadConversations()
    pending.resolve(makeConversation(staleId, { systemPromptMode: 'replace', systemPromptOverride: 'x' }))
    expect(await stalePromise).toBeNull()

    const staleErrId = uid('configure-stale-err')
    const pendingErr = deferred<Conversation>()
    baseApi({
      conversationCreate: async () => makeConversation(staleErrId),
      conversationConfigure: () => pendingErr.promise,
      conversationList: async () => [],
    })
    await store.createConversation('stale configure err')
    const staleErrPromise = store.configureConversation(staleErrId, 'replace', 'x')
    await store.loadConversations()
    pendingErr.reject(new Error('late'))
    expect(await staleErrPromise).toBeNull()
  })

  it('rolls back only the failed rename while preserving concurrent conversations and later renames', async () => {
    const cid = uid('rename-source')
    const createdId = uid('rename-created')
    const pending = deferred<Conversation>()
    baseApi({ conversationCreate: async () => makeConversation(cid, { title: 'original' }), conversationRename: () => pending.promise })
    await store.createConversation('original')
    const rename = store.renameConversation(cid, 'optimistic')
    baseApi({ conversationCreate: async () => makeConversation(createdId) })
    await store.createConversation('concurrent')
    pending.reject(new Error('rename failed'))
    await rename
    expect(store.getState().conversations.find((c) => c.id === createdId)).toBeTruthy()
    expect(store.getState().activeId).toBe(createdId)
    expect(store.getState().conversations.find((c) => c.id === cid)?.title).toBe('original')

    const old = deferred<Conversation>()
    baseApi({ conversationRename: () => old.promise })
    const older = store.renameConversation(cid, 'older')
    baseApi({ conversationRename: async () => makeConversation(cid, { title: 'newest' }) })
    await store.renameConversation(cid, 'newest')
    old.reject(new Error('late failure'))
    await older
    expect(store.getState().conversations.find((c) => c.id === cid)?.title).toBe('newest')
  })

  it('bounds loaded history while keeping pagination cursors for evicted messages', async () => {
    const cid = uid('bounded-history')
    const initial = Array.from({ length: 200 }, (_, i) => makeMessage('bounded-' + i, cid, { createdAt: i }))
    const older = Array.from({ length: 100 }, (_, i) => makeMessage('older-' + i, cid, { createdAt: i - 100 }))
    const newer = Array.from({ length: 100 }, (_, i) => makeMessage('newer-' + i, cid, { createdAt: i + 200 }))
    baseApi({
      conversationCreate: async () => makeConversation(cid),
      messageListPage: async (_id, before, after) => {
        const messages = before ? older : after ? newer : initial
        return { messages, hasOlder: !before, hasNewer: false, oldestCursor: { id: messages[0]!.id, createdAt: messages[0]!.createdAt }, newestCursor: { id: messages.at(-1)!.id, createdAt: messages.at(-1)!.createdAt } }
      },
    })
    await store.createConversation('history')
    await store.loadMessages(cid)
    await store.loadOlderMessages(cid)
    expect(store.getState().messages[cid]).toHaveLength(240)
    expect(store.getState().messages[cid]?.[0]?.id).toBe('older-0')
    expect(store.getState().messagePagination[cid]?.hasNewer).toBe(true)
    expect(store.getState().messagePagination[cid]?.newestCursor?.id).toBe(store.getState().messages[cid]?.at(-1)?.id)
    await store.loadNewerMessages(cid)
    expect(store.getState().messages[cid]).toHaveLength(240)
    expect(store.getState().messages[cid]?.at(-1)?.id).toBe('newer-99')
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(true)
  })

  it('loads and updates providers, models, upsert, and removal', async () => {
    const p1 = makeProvider('prov-1')
    const p2 = makeProvider('prov-2')
    const m1 = makeModel('model-1', 'prov-1')
    baseApi({
      providerList: async () => [p1, p2],
      modelList: async (providerId) => {
        if (providerId === 'prov-2') throw new Error('models fail')
        return [m1]
      },
    })
    await store.loadProviders()
    expect(store.getState().providers.map((p) => p.id)).toEqual(['prov-1', 'prov-2'])
    expect(store.getState().models['prov-1']).toEqual([m1])
    expect(store.getState().models['prov-2']).toEqual([])
    expect(store.getState().providersLoaded).toBe(true)

    baseApi({
      providerList: async () => {
        throw { kind: 'network', message: 'providers failed' }
      },
    })
    await store.loadProviders()
    expect(store.getState().loadError).toEqual({ kind: 'network', message: 'providers failed' })
    expect(store.getState().providersLoaded).toBe(true)

    const p3 = makeProvider('prov-3')
    store.upsertProvider(p3)
    expect(store.getState().providers.some((p) => p.id === 'prov-3')).toBe(true)
    expect(store.getState().models['prov-3']).toEqual([])
    const p3updated = { ...p3, name: 'Renamed' }
    store.upsertProvider(p3updated)
    expect(store.getState().providers.find((p) => p.id === 'prov-3')?.name).toBe('Renamed')
    expect(store.getState().models['prov-3']).toEqual([])

    store.setProviderModels('prov-1', (list) => [...list, makeModel('model-2', 'prov-1')])
    expect(store.getState().models['prov-1']).toHaveLength(2)
    store.setProviderModels('prov-unset', (list) => [...list, makeModel('model-3', 'prov-unset')])
    expect(store.getState().models['prov-unset']).toHaveLength(1)

    baseApi({ modelList: async () => [makeModel('refreshed', 'prov-1')] })
    await store.refreshProviderModels('prov-1')
    expect(store.getState().models['prov-1'][0].id).toBe('refreshed')
    baseApi({
      modelList: async () => {
        throw { kind: 'provider', message: 'refresh failed' }
      },
    })
    await store.refreshProviderModels('prov-1')
    expect(store.getState().loadError).toEqual({ kind: 'provider', message: 'refresh failed' })

    store.removeProvider('prov-1')
    expect(store.getState().providers.some((p) => p.id === 'prov-1')).toBe(false)
    expect(store.getState().models['prov-1']).toBeUndefined()
  })

  it('exposes reactive state through useStore', async () => {
    function Probe() {
      const rev = store.useStore((s) => s.capabilitiesRevision)
      return React.createElement('span', { 'data-testid': 'rev' }, String(rev))
    }
    render(React.createElement(Probe))
    const before = Number(screen.getByTestId('rev').textContent)
    await act(async () => {
      store.bumpCapabilitiesRevision()
    })
    expect(Number(screen.getByTestId('rev').textContent)).toBe(before + 1)
  })
})
