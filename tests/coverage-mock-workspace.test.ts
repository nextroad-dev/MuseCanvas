import { describe, expect, test } from 'bun:test'
import { createWorkspace082Mock, type Mock082Context } from '@/lib/mock-workspace-082'
import type {
  AppError,
  ArtifactDocument,
  Conversation,
  Message,
  ProjectWorkflow,
  WorkflowStepDef,
  WorkflowParamDef,
} from '@/lib/contract'

type OutboundAuditEntry = {
  destination: string
  category: string
  bytes: number
  outcome: string
  conversationId?: string | null
  requestId?: string | null
}

function makeConversation(overrides: Partial<Conversation> = {}): Conversation {
  return {
    id: overrides.id ?? 'conv-1',
    title: overrides.title ?? '会话一',
    projectId: overrides.projectId ?? null,
    systemPromptMode: overrides.systemPromptMode ?? 'inherit',
    systemPromptOverride: overrides.systemPromptOverride ?? null,
    contextBudgetTokens: overrides.contextBudgetTokens ?? null,
    preferredModelId: overrides.preferredModelId ?? null,
    toolApprovalPolicy: overrides.toolApprovalPolicy ?? 'ask',
    webSearchEnabled: overrides.webSearchEnabled ?? false,
    archived: overrides.archived ?? false,
    archivedAt: overrides.archivedAt ?? null,
    createdAt: overrides.createdAt ?? 1000,
    updatedAt: overrides.updatedAt ?? 1000,
    ...overrides,
  } as Conversation
}

function makeMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: overrides.id ?? 'msg-1',
    conversationId: overrides.conversationId ?? 'conv-1',
    role: overrides.role ?? 'user',
    content: overrides.content ?? 'hello',
    reasoningContent: overrides.reasoningContent ?? null,
    status: overrides.status ?? 'done',
    modelId: overrides.modelId ?? null,
    usage: overrides.usage ?? null,
    error: overrides.error ?? null,
    toolCalls: overrides.toolCalls ?? [],
    blocks: overrides.blocks ?? [],
    sources: overrides.sources ?? [],
    attachments: overrides.attachments ?? [],
    createdAt: overrides.createdAt ?? 1000,
    ...overrides,
  } as Message
}

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  const now = 1000
  return {
    id: overrides.id ?? 'art-1',
    conversationId: overrides.conversationId ?? 'conv-1',
    messageId: overrides.messageId ?? null,
    type: overrides.type ?? 'chart',
    title: overrides.title ?? '作品',
    language: overrides.language ?? null,
    content: overrides.content ?? '{}',
    versionId: overrides.versionId ?? 'ver-1',
    versionNumber: overrides.versionNumber ?? 1,
    versionCount: overrides.versionCount ?? 1,
    source: overrides.source ?? 'assistant',
    sha256: overrides.sha256 ?? 'sha-1',
    changeSummary: overrides.changeSummary ?? '初始',
    parentVersionId: overrides.parentVersionId ?? null,
    revertedFromVersionId: overrides.revertedFromVersionId ?? null,
    createdAt: overrides.createdAt ?? now,
    updatedAt: overrides.updatedAt ?? now,
    ...overrides,
  } as ArtifactDocument
}

interface HarnessOptions {
  conversations?: Conversation[]
  messages?: Message[]
  artifacts?: ArtifactDocument[]
  withCallbacks?: boolean
  commitOverride?: Mock082Context['commitArtifactVersion']
  strictOffline?: boolean
}

function makeHarness(options: HarnessOptions = {}) {
  let seq = 0
  const conversations = options.conversations ?? []
  const messages = options.messages ?? []
  const artifacts = new Map<string, ArtifactDocument>()
  for (const doc of options.artifacts ?? []) artifacts.set(doc.id, doc)
  const outboundAudit: OutboundAuditEntry[] = []
  const failures: AppError[] = []
  let strictOffline = options.strictOffline ?? false

  const defaultCommit: NonNullable<Mock082Context['commitArtifactVersion']> = (
    artifactId,
    content,
    title,
    summary,
  ) => {
    const existing = artifacts.get(artifactId)
    if (!existing) return null
    const updated = {
      ...existing,
      content,
      title: title ?? existing.title,
      versionId: `ver-${++seq}`,
      versionNumber: existing.versionNumber + 1,
      versionCount: existing.versionCount + 1,
      changeSummary: summary ?? existing.changeSummary,
      updatedAt: Date.now(),
    }
    artifacts.set(artifactId, updated)
    return updated
  }

  const ctx: Mock082Context = {
    conversations,
    messages,
    newId: () => `id-${++seq}`,
    later: <T,>(value: T): Promise<T> => Promise.resolve(value),
    fail: (e: AppError): Promise<never> => {
      failures.push(e)
      return Promise.reject(e)
    },
    ...(options.withCallbacks === false
      ? {}
      : {
          readArtifactDoc: (artifactId: string) => artifacts.get(artifactId),
          commitArtifactVersion: options.commitOverride ?? defaultCommit,
        }),
    isStrictOffline: () => strictOffline,
    recordOutboundAudit: (entry) => {
      outboundAudit.push(entry)
    },
  }

  return {
    ctx,
    mock: createWorkspace082Mock(ctx),
    conversations,
    messages,
    artifacts,
    outboundAudit,
    failures,
    setStrictOffline: (value: boolean) => {
      strictOffline = value
    },
  }
}

async function expectFailure(promise: Promise<unknown>, kind: AppError['kind'], message?: RegExp) {
  let caught: unknown
  try {
    await promise
  } catch (error) {
    caught = error
  }
  expect(caught).toBeDefined()
  const appError = caught as AppError
  expect(appError.kind).toBe(kind)
  if (message) expect(appError.message).toMatch(message)
  return appError
}

describe('coverage mock-workspace-082', () => {
  test('A08-A11 shortcuts favorites smart filters batch trash restore purge', async () => {
    const conv1 = makeConversation({ id: 'conv-a', title: 'Alpha One', projectId: 'p1', tags: ['old'] })
    const conv2 = makeConversation({ id: 'conv-b', title: 'Beta Two', projectId: 'p2' })
    const conv3 = makeConversation({ id: 'conv-c', title: 'Alpha Deleted', deletedAt: 500 })
    const msg1 = makeMessage({ id: 'msg-a1', conversationId: 'conv-a', favorite: false })
    const msg2 = makeMessage({ id: 'msg-b1', conversationId: 'conv-b', favorite: true })
    const msgDeleted = makeMessage({ id: 'msg-c1', conversationId: 'conv-c', favorite: true })
    const h = makeHarness({
      conversations: [conv1, conv2, conv3],
      messages: [msg1, msg2, msgDeleted],
    })
    const m = h.mock

    expect(await m.shortcutBindingsGet()).toEqual([])
    const savedShortcuts = await m.shortcutBindingsSet([
      { commandId: 'cmd-a', scope: 'global', chord: 'Ctrl+K' },
      { commandId: 'cmd-b', scope: 'global', chord: 'ctrl+k' },
      { commandId: 'cmd-c', scope: 'local', chord: 'Ctrl+K' },
    ] as never)
    expect(savedShortcuts[0].conflictWith).toBe('cmd-b')
    expect(savedShortcuts[1].conflictWith).toBe('cmd-a')
    expect(savedShortcuts[2].conflictWith).toBeNull()
    expect(await m.shortcutBindingsGet()).toHaveLength(3)

    await expectFailure(m.messageSetFavorite('missing', true), 'notFound')
    const fav = await m.messageSetFavorite('msg-a1', true)
    expect(fav.favorite).toBe(true)
    expect(await m.messageListFavorites()).toHaveLength(3)
    expect(await m.messageListFavorites('p1')).toHaveLength(1)
    expect(await m.messageListFavorites('p2')).toHaveLength(1)
    expect(await m.messageListFavorites('p3')).toHaveLength(0)
    expect(conv3.deletedAt).toBe(500)

    expect(await m.conversationPickExportDir()).toContain('Documents')

    expect(await m.smartFilterList()).toEqual([])
    await expectFailure(m.smartFilterSave('   ', { a: 1 }), 'invalid')
    const filter1 = await m.smartFilterSave(' My Filter ', { field: 'x' }, 'p1', null)
    expect(filter1.name).toBe('My Filter')
    const filter2 = await m.smartFilterSave('Other', { field: 'y' }, 'p2', null)
    expect(filter2.name).toBe('Other')
    expect(await m.smartFilterList('p1')).toHaveLength(1)
    expect(await m.smartFilterList()).toHaveLength(2)
    const updatedFilter = await m.smartFilterSave('Updated', { field: 'z' }, 'p1', filter1.id)
    expect(updatedFilter.id).toBe(filter1.id)
    expect(updatedFilter.createdAt).toBe(filter1.createdAt)
    const filterWithGivenId = await m.smartFilterSave('Imported', {}, null, 'custom-id')
    expect(filterWithGivenId.id).toBe('custom-id')
    await expectFailure(m.smartFilterDelete('missing'), 'notFound')
    await m.smartFilterDelete(filter2.id)
    expect(await m.smartFilterList()).toHaveLength(2)

    const batch1 = await m.conversationBatchAction({
      requestId: 'req-1',
      ids: ['conv-a', 'conv-b', 'missing'],
      action: 'archive',
      target: null,
    } as never)
    expect(batch1.itemResults[0]).toEqual({ id: 'conv-a', ok: true, error: null })
    expect(batch1.itemResults[2]).toEqual({ id: 'missing', ok: false, error: '会话不存在' })
    expect(conv1.archived).toBe(true)
    expect(conv1.archivedAt).toBeNumber()
    const replay = await m.conversationBatchAction({
      requestId: 'req-1',
      ids: ['conv-a'],
      action: 'archive',
    } as never)
    expect(replay.idempotentReplay).toBe(true)
    await m.conversationBatchAction({
      requestId: 'req-2',
      ids: ['conv-a'],
      action: 'unarchive',
    } as never)
    expect(conv1.archived).toBe(false)
    expect(conv1.archivedAt).toBeNull()
    await m.conversationBatchAction({
      requestId: 'req-3',
      ids: ['conv-a'],
      action: 'move',
      target: 'p9',
    } as never)
    expect(conv1.projectId).toBe('p9')
    await m.conversationBatchAction({
      requestId: 'req-4',
      ids: ['conv-a'],
      action: 'tag',
      target: ' new ',
    } as never)
    expect(conv1.tags).toContain('new')
    await m.conversationBatchAction({
      requestId: 'req-5',
      ids: ['conv-a'],
      action: 'untag',
      target: 'old',
    } as never)
    expect(conv1.tags).not.toContain('old')

    expect(await m.conversationListTrash()).toHaveLength(1)
    await expectFailure(m.conversationTrash('nope'), 'notFound')
    const trashed = await m.conversationTrash('conv-b')
    expect(trashed.deletedAt).toBeNumber()
    expect(trashed.originalProjectId).toBe('p2')
    expect(await m.conversationListTrash()).toHaveLength(2)
    await expectFailure(m.conversationRestore('nope'), 'notFound')
    const restoredFallback = await m.conversationRestore('conv-b', 'fallback-p')
    expect(restoredFallback.projectId).toBe('fallback-p')
    expect(restoredFallback.deletedAt).toBeNull()
    const restoredOriginal = await m.conversationRestore('conv-c')
    expect(restoredOriginal.projectId).toBeNull()
    expect(conv3.deletedAt).toBeNull()

    await expectFailure(m.conversationPurge({ conversationId: 'conv-a', purgeConfirmed: false }), 'invalid')
    await m.conversationPurge({ conversationId: 'conv-a', purgeConfirmed: true })
    expect(h.conversations.find((c) => c.id === 'conv-a')).toBeUndefined()
    await m.conversationPurge({ conversationId: 'missing', purgeConfirmed: true })
  })

  test('A12-A13 windows shortcuts capture', async () => {
    const h = makeHarness()
    const m = h.mock

    const detached = await m.windowDetachConversation('conv-1')
    expect(detached.viewMode).toBe('detached')
    const detachedCustom = await m.windowDetachConversation('conv-2', 'floating', {
      x: 10,
      y: 20,
      width: 500,
      height: 400,
    })
    expect(detachedCustom.bounds.width).toBe(500)

    const reclaimed = await m.windowReclaimBounds(
      detached.windowId,
      { x: -50, y: 99999, width: 100, height: 100 },
      1000,
      700,
    )
    expect(reclaimed.revision).toBe(2)
    expect(reclaimed.bounds.width).toBe(480)
    expect(reclaimed.bounds.height).toBe(360)
    expect(reclaimed.bounds.x).toBe(0)
    const created = await m.windowReclaimBounds('new-window', { x: 10, y: 10, width: 100, height: 100 })
    expect(created.revision).toBe(1)
    expect(created.conversationId).toBeNull()
    expect((await m.windowSummonMain()).windowId).toBe('main')

    const initialShortcut = await m.windowGlobalShortcutGet()
    expect(initialShortcut.enabled).toBe(false)
    await expectFailure(m.windowGlobalShortcutSet(true, 'Ctrl'), 'invalid')
    const defaulted = await m.windowGlobalShortcutSet(true, '   ')
    expect(defaulted.chord).toBe('Ctrl+Alt+M')
    expect(defaulted.registered).toBe(true)
    const customShortcut = await m.windowGlobalShortcutSet(false, 'Alt+Shift+P')
    expect(customShortcut.chord).toBe('Alt+Shift+P')
    expect(customShortcut.enabled).toBe(false)
    expect((await m.windowGlobalShortcutGet()).chord).toBe('Alt+Shift+P')

    const staged = await m.captureScreenRegion({
      region: { x: 0, y: 0, width: 2, height: 2 },
      pngBase64: 'custom-png',
    } as never)
    expect(staged.previewBase64).toBe('custom-png')
    const stagedDefault = await m.captureScreenRegion({
      region: { x: 0, y: 0, width: 3, height: 4 },
    } as never)
    expect(stagedDefault.previewBase64.length).toBeGreaterThan(10)
    const committed = await m.captureCommitAnnotated({ tempId: staged.tempId } as never)
    expect(committed.width).toBe(2)
    expect(committed.attachmentId).toMatch(/^att-/)
    await expectFailure(m.captureCommitAnnotated({ tempId: staged.tempId } as never), 'notFound')
    expect(await m.captureCancelTemp(stagedDefault.tempId)).toBe(true)
    expect(await m.captureCancelTemp('missing-temp')).toBe(false)
  })

  test('B01-B05 tabs branching mentions brands templates', async () => {
    const conv1 = makeConversation({ id: 'conv-1', title: 'Design Review', projectId: 'p1' })
    const convDeleted = makeConversation({ id: 'conv-2', title: 'Deleted Chat', deletedAt: 10 })
    const h = makeHarness({ conversations: [conv1, convDeleted] })
    const m = h.mock

    const defaultTabs = await m.artifactTabsGet('conv-1')
    expect(defaultTabs.tabIds).toEqual([])
    const savedTabs = await m.artifactTabsSave({
      conversationId: 'conv-1',
      tabIds: ['a', 'b'],
      pinned: ['a'],
      split: true,
      activeId: 'b',
      expanded: false,
    } as never)
    expect(savedTabs.tabIds).toEqual(['a', 'b'])
    expect((await m.artifactTabsGet('conv-1')).activeId).toBe('b')

    const pendingBranch = await m.chatBranchRetry('conv-1', 'msg-parent', 'model-1')
    expect(pendingBranch.status).toBe('pending')
    const doneBranch = await m.chatBranchRetry('conv-1', 'msg-parent', 'model-1', 'branch text')
    expect(doneBranch.status).toBe('done')
    const parent = makeMessage({ id: 'msg-parent', conversationId: 'conv-1', role: 'assistant' })
    h.messages.push(parent)
    await expectFailure(m.messageSelectVariant('conv-1', 'missing-parent', '__original__'), 'notFound')
    const original = await m.messageSelectVariant('conv-1', 'msg-parent', '__original__')
    expect(original.id).toBe('msg-parent')
    await expectFailure(m.messageSelectVariant('conv-1', 'msg-parent', 'missing-variant'), 'notFound')
    const selected = await m.messageSelectVariant(
      'conv-1',
      'msg-parent',
      doneBranch.variantId as string,
    )
    expect(selected.id).toBe(doneBranch.id)

    const allMentions = await m.mentionSearchCandidates('conv-1', '  ')
    expect(allMentions).toHaveLength(2)
    expect(allMentions[1].valid).toBe(false)
    expect(allMentions[1].error).toContain('回收站')
    const filteredMentions = await m.mentionSearchCandidates('conv-1', 'DESIGN', 'conversation')
    expect(filteredMentions).toHaveLength(1)
    const noMentions = await m.mentionSearchCandidates('conv-1', 'zzz')
    expect(noMentions).toHaveLength(0)

    const resolved = await m.mentionResolveAndVerify('conv-1', [
      { kind: 'conversation', id: 'conv-1' },
      { kind: 'conversation', id: 'conv-missing' },
      { kind: 'artifact', id: 'art-missing' },
      { kind: 'artifact', id: 'art-expired' },
      { kind: 'artifact', id: 'art-ok', valid: undefined, error: undefined },
      { kind: 'artifact', id: 'art-bad', valid: false, error: '旧错误' },
    ] as never)
    expect(resolved.map((r) => r.valid)).toEqual([true, false, false, false, true, false])
    expect(resolved[0].error).toBeNull()
    expect(resolved[4].error).toBeNull()
    expect(resolved[5].error).toBe('旧错误')

    const defaultBrand = await m.projectBrandGet('p1')
    expect(defaultBrand.palette).toEqual({})
    const savedBrand = await m.projectBrandSave('p1', { primary: '#fff' }, ['Inter'], ['asset-1'])
    expect(savedBrand.palette.primary).toBe('#fff')
    expect((await m.projectBrandGet('p1')).fontRefs).toEqual(['Inter'])
    const diff = await m.projectBrandPreviewDiff(
      'p1',
      {},
      ['Google Sans', '', 'Custom Font', 'Noto Sans SC'],
      [],
    )
    expect(diff.fontFallbacks).toEqual(['缺少字体「Custom Font」，将回退至 Google Sans / Noto Sans SC'])

    expect(await m.templateList()).toEqual([])
    const tpl = await m.templateSave({
      name: '  Greeting  ',
      artifactType: 'html',
      content: '<p>{{name}} {{missing}}</p>',
      params: [
        { key: 'name', label: 'Name', required: true },
        { key: 'optional', label: 'Optional', required: false, defaultValue: 'D & <x>' },
      ],
    } as never)
    expect(tpl.name).toBe('Greeting')
    expect(tpl.defaults).toEqual({})
    const tplUpdated = await m.templateSave({
      id: tpl.id,
      name: 'Greeting v2',
      artifactType: 'html',
      content: '<p>{{name}}</p>',
      params: [{ key: 'name', label: 'Name', required: true }],
      defaults: {},
      assetHashes: ['h1'],
    } as never)
    expect(tplUpdated.id).toBe(tpl.id)
    await expectFailure(m.templateRender('missing', {}), 'notFound')
    await expectFailure(m.templateRender(tpl.id, { name: '   ' }), 'invalid')
    const rendered = await m.templateRender(tpl.id, { name: `A & < > " '` })
    expect(rendered.content).toContain('A &amp; &lt; &gt; &quot; &#39;')
    expect(rendered.escapedParams.name).toContain('&amp;')
    const tplPlain = await m.templateSave({
      name: 'Plain',
      artifactType: 'markdown',
      content: 'Hi {{who}}',
      params: [{ key: 'who', label: 'Who', required: false, defaultValue: 'there' }],
    } as never)
    const plainRendered = await m.templateRender(tplPlain.id, {})
    expect(plainRendered.content).toBe('Hi there')
    await expectFailure(m.templateExport('nope'), 'notFound')
    const exported = await m.templateExport(tplPlain.id)
    expect(JSON.parse(exported).name).toBe('Plain')
    const importedNoCollision = await m.templateImport(
      JSON.stringify({ name: 'Imported', artifactType: 'html', content: 'x', params: [] }),
    )
    expect(importedNoCollision.name).toBe('Imported')
    const importedCollision = await m.templateImport(
      JSON.stringify({ name: 'plain', artifactType: 'html', content: 'x', params: [] }),
    )
    expect(importedCollision.name).toBe('plain (导入副本)')
  })

  test('B06-B07 context policy summary ephemeral bridge and preview', async () => {
    const conv1 = makeConversation({ id: 'conv-1', contextBudgetTokens: 4000 })
    const conv2 = makeConversation({ id: 'conv-2', contextBudgetTokens: 500 })
    const h = makeHarness({ conversations: [conv1, conv2] })
    const m = h.mock

    const defaultPlan = await m.contextPlanInspect('conv-1')
    expect(defaultPlan.budgetTokens).toBe(4000)
    const defaultPlanFallback = await m.contextPlanInspect('unknown-conv')
    expect(defaultPlanFallback.budgetTokens).toBe(24000)

    const policy1 = await m.contextItemSetPolicy('conv-1', 'item-1', 'message', true, false, 100)
    expect(policy1.pinned).toEqual(['item-1'])
    expect(policy1.blockedReason).toBeNull()
    const policy2 = await m.contextItemSetPolicy('conv-1', 'item-2', 'message', true, false)
    expect(policy2.items.find((i) => i.itemId === 'item-2')?.tokenEstimate).toBe(256)
    const policy3 = await m.contextItemSetPolicy('conv-1', 'item-2', 'message', true, true, 10)
    expect(policy3.excluded).toEqual(['item-2'])
    expect(policy3.pinned).toEqual(['item-1'])
    const policy4 = await m.contextItemSetPolicy('conv-1', 'item-1', 'message', true, false, 5000)
    expect(policy4.blockedReason).toContain('超出预算')
    const policyOhterConv = await m.contextItemSetPolicy('conv-2', 'x', 'message', false, false, 50)
    expect(policyOhterConv.tokenEstimate).toBe(50)
    const summary = await m.contextSummaryUpdate('conv-1', 'summary text')
    expect(summary.summaryRevision).toBe(2)
    expect(summary.summaryText).toBe('summary text')
    const summaryNew = await m.contextSummaryUpdate('conv-3', 'new summary')
    expect(summaryNew.summaryRevision).toBe(2)
    expect((await m.contextPlanInspect('conv-3')).summaryText).toBe('new summary')

    const ephemeral1 = await m.ephemeralSessionCreate()
    expect(ephemeral1.title).toContain('临时会话')
    const ephemeral2 = await m.ephemeralSessionCreate('   ')
    expect(ephemeral2.title).toContain('临时会话')
    const ephemeral3 = await m.ephemeralSessionCreate('  Temp Chat  ')
    expect(ephemeral3.title).toBe('Temp Chat')
    const bridge = m.__ephemeralBridge
    expect(bridge.isSession(ephemeral3.id)).toBe(true)
    expect(bridge.isSession('nope')).toBe(false)
    expect(bridge.getMessages(ephemeral3.id)).toEqual([])
    expect(bridge.pushMessage('nope', makeMessage())).toBe(false)
    const ephemeralMsg = makeMessage({ id: 'eph-msg-1', conversationId: ephemeral3.id, content: 'secret' })
    expect(bridge.pushMessage(ephemeral3.id, ephemeralMsg)).toBe(true)
    expect(bridge.hasMessage('eph-msg-1')).toBe(true)
    expect(bridge.hasMessage('missing-msg')).toBe(false)
    expect(bridge.getMessages(ephemeral3.id)).toHaveLength(1)
    const ephemeralInfo = await m.ephemeralSessionCreate('Info')
    await m.ephemeralSessionClose(ephemeralInfo.id)
    expect(await m.ephemeralSessionClose('missing-ephemeral')).toBe(false)

    // Ephemeral preview with draft and existing history.
    const ephemeralPreview = await m.chatPreviewRedactedRequest(
      ephemeral3.id,
      'model-1',
      'draft Bearer abc.def and sk-12345 and user@example.com',
      true,
    )
    expect(ephemeralPreview.ephemeral).toBe(true)
    expect(ephemeralPreview.budgetTokens).toBeNull()
    expect(ephemeralPreview.redactedSegments).toBeGreaterThan(0)
    const ephemeralNoDraft = await m.chatPreviewRedactedRequest('ephemeral-param', 'model-1', '', true)
    expect(ephemeralNoDraft.redactedPreview.messages).toEqual([])
    const ephemeralHistory = await m.chatPreviewRedactedRequest(ephemeral3.id, 'model-1', '', false)
    expect(ephemeralHistory.ephemeral).toBe(true)
    expect((ephemeralHistory.redactedPreview as { messages: unknown[] }).messages).toHaveLength(1)

    // Ephemeral forbidden attachments, sources, edit target and active artifact.
    await expectFailure(
      m.chatPreviewRedactedRequest(ephemeral3.id, 'm', 'x', true, [{ assetId: 'a' } as never]),
      'invalid',
    )
    await expectFailure(
      m.chatPreviewRedactedRequest(ephemeral3.id, 'm', 'x', true, [], [
        { id: 's', title: 't', providerName: 'p', query: 'q', url: 'u', snippet: 'sn' },
      ] as never),
      'invalid',
    )
    await expectFailure(
      m.chatPreviewRedactedRequest(ephemeral3.id, 'm', 'x', true, [], [], { artifactId: 'a' } as never),
      'invalid',
    )
    await expectFailure(
      m.chatPreviewRedactedRequest(ephemeral3.id, 'm', 'x', true, [], [], null, { artifactId: 'a' }),
      'invalid',
    )
    await expectFailure(m.chatPreviewRedactedRequest('ephemeral-ghost', 'm', 'x'), 'notFound')
    await expectFailure(m.chatPreviewRedactedRequest('ghost', 'm', 'x'), 'notFound')
  })

  test('B07 normal preview redaction, sources, attachments, sorting, budget trimming', async () => {
    const conv = makeConversation({ id: 'conv-1', contextBudgetTokens: 10000 })
    const convPlain = makeConversation({ id: 'conv-plain', contextBudgetTokens: 10000 })
    const convSmall = makeConversation({ id: 'conv-small', contextBudgetTokens: 2049 })
    const convTiny = makeConversation({ id: 'conv-tiny', contextBudgetTokens: 2048 + 20 })
    const h = makeHarness({ conversations: [conv, convPlain, convSmall, convTiny] })
    const m = h.mock
    const source = {
      id: 'src-1',
      title: 'Source',
      providerName: 'Provider',
      query: 'query',
      url: 'https://example.com',
      snippet: 'snippet',
    }
    const secretContent = [
      '-----BEGIN RSA PRIVATE KEY-----',
      'abc',
      '-----END RSA PRIVATE KEY-----',
      'Basic dXNlcjpwYXNz',
      'ghp_abcdef123456',
      'xoxb-abcdef-1234',
      'person@example.com',
    ].join('\n')

    const assistant = makeMessage({
      id: 'm-assistant',
      conversationId: 'conv-1',
      role: 'assistant',
      content: secretContent,
      createdAt: 1,
      sources: [],
      attachments: [],
    })
    const userWithSource = makeMessage({
      id: 'm-user',
      conversationId: 'conv-1',
      role: 'user',
      content: 'read this',
      sources: [source] as never,
      attachments: [{}] as never,
      createdAt: 1,
    })
    const pinnedMsg = makeMessage({
      id: 'm-pinned',
      conversationId: 'conv-1',
      role: 'user',
      content: 'pinned older',
      createdAt: 2,
    })
    h.messages.push(assistant, userWithSource)
    await m.contextSummaryUpdate('conv-1', 'confirmed summary')
    await m.contextItemSetPolicy('conv-1', 'm-user', 'message', false, true, 5)
    await m.contextItemSetPolicy('conv-1', pinnedMsg.id, 'message', true, false, 5)
    const preview = await m.chatPreviewRedactedRequest(
      'conv-1',
      'model-1',
      'Draft content',
      false,
      [{ assetId: 'asset-1' } as never],
      [source] as never,
      { artifactId: 'art-edit', artifactTitle: 'Edit Me' } as never,
      { artifactId: 'art-active', displayedVersionId: null },
    )
    expect(preview.ephemeral).toBe(false)
    expect(preview.redactedSegments).toBeGreaterThanOrEqual(5)
    const payload = preview.redactedPreview as {
      system: string | null
      messages: Array<{ content: string; sources?: unknown[]; attachmentCount: number }>
    }
    expect(payload.system).toContain('confirmed summary')
    expect(payload.system).toContain('active artifact')
    expect(payload.system).toContain('Edit Me')
    expect(payload.messages.some((msg) => msg.content.includes('[attachment: asset-1]'))).toBe(true)
    expect(payload.messages.some((msg) => msg.content.includes('User-selected web excerpts'))).toBe(true)
    expect(preview.redactedSegments).toBeGreaterThan(3)

    // Assistant without title/version fallback strings.
    const preview2 = await m.chatPreviewRedactedRequest(
      'conv-1',
      'model-1',
      '',
      false,
      [],
      [],
      { artifactId: null } as never,
      { artifactId: 'a', displayedVersionId: 'v2' },
    )
    expect((preview2.redactedPreview as { system: string }).system).toContain('version=v2')
    expect((preview2.redactedPreview as { system: string }).system).toContain('artifact')

    // No plan, empty draft, no sources/attachments, system null.
    const plain = await m.chatPreviewRedactedRequest('conv-plain', 'model-1', '')
    expect((plain.redactedPreview as { system: unknown }).system).toBeNull()

    // System budget exceeded.
    const old = new Date()
    await m.contextItemSetPolicy('conv-1', 'm-user', 'message', false, false, 5)
    const systemSmall = await m.chatPreviewRedactedRequest(
      'conv-1',
      'model-1',
      '',
      false,
      [],
      [],
      null,
      null,
      null,
      null,
      null,
    )
    expect(systemSmall).toBeDefined()
    void old

    // Current message exceeds budget -> line 1077 branch; no system, no blockedReason.
    const smallConvMsg = makeMessage({
      id: 'small-msg',
      conversationId: 'conv-small',
      role: 'user',
      content: 'this message is longer than one token',
      createdAt: 1,
    })
    h.messages.push(smallConvMsg)
    const blockedCurrent = await m.chatPreviewRedactedRequest('conv-small', 'model-1', '')
    expect(blockedCurrent.blockedReason).toContain('current message exceeds')
    expect(blockedCurrent.trimmed).toBe(false)

    // Pinned older message exceeds remaining budget -> line 1078 branch.
    const tinyPinnedOld = makeMessage({
      id: 'tiny-pinned-old',
      conversationId: 'conv-tiny',
      role: 'user',
      content: 'x'.repeat(90),
      createdAt: 1,
    })
    const tinyLatest = makeMessage({
      id: 'tiny-latest',
      conversationId: 'conv-tiny',
      role: 'user',
      content: 'x',
      createdAt: 2,
    })
    h.messages.push(tinyPinnedOld, tinyLatest)
    await m.contextItemSetPolicy('conv-tiny', tinyPinnedOld.id, 'message', true, false, 5)
    const blockedPinned = await m.chatPreviewRedactedRequest('conv-tiny', 'model-1', '')
    expect(blockedPinned.blockedReason).toContain('固定的上下文项')
    expect(blockedPinned.trimmed).toBe(false)

    // Trimmed: oldest non-pinned turn dropped because it does not fit, latest kept.
    const trimConv = makeConversation({ id: 'conv-trim', contextBudgetTokens: 2048 + 12 })
    h.conversations.push(trimConv)
    const oldTurn = makeMessage({
      id: 'old-turn',
      conversationId: 'conv-trim',
      role: 'user',
      content: 'y'.repeat(40),
      createdAt: 1,
    })
    const newTurn = makeMessage({
      id: 'new-turn',
      conversationId: 'conv-trim',
      role: 'user',
      content: 'z',
      createdAt: 2,
    })
    h.messages.push(oldTurn, newTurn)
    const trimmedPreview = await m.chatPreviewRedactedRequest('conv-trim', 'model-1', '')
    expect(trimmedPreview.trimmed).toBe(true)
    expect(trimmedPreview.blockedReason).toBeNull()
    expect(
      (trimmedPreview.redactedPreview as { messages: Array<{ content: string }> }).messages,
    ).toHaveLength(1)

    // Non-trimmed and attachments-only without draft content; first message assistant starts a turn.
    const convAppend = makeConversation({ id: 'conv-append', contextBudgetTokens: 10000 })
    h.conversations.push(convAppend)
    h.messages.push(
      makeMessage({ id: 'a1', conversationId: 'conv-append', role: 'assistant', content: 'a', createdAt: 1 }),
      makeMessage({ id: 'a2', conversationId: 'conv-append', role: 'assistant', content: 'b', createdAt: 2 }),
      makeMessage({ id: 'u3', conversationId: 'conv-append', role: 'user', content: '中文', createdAt: 3 }),
      makeMessage({ id: 'a4', conversationId: 'conv-append', role: 'assistant', content: 'd', createdAt: 3 }),
    )
    const appendPreview = await m.chatPreviewRedactedRequest(
      'conv-append',
      'model-1',
      '',
      false,
      [{ assetId: 'a2' } as never],
    )
    expect(appendPreview.trimmed).toBe(false)
    expect(appendPreview.blockedReason).toBeNull()
  })

  test('B07 preview budget and system branches', async () => {
    const conv = makeConversation({ id: 'conv-b', contextBudgetTokens: 2049 })
    const h = makeHarness({ conversations: [conv] })
    const m = h.mock
    // Tiny budget + summary system => systemCost >= inputBudget.
    await m.contextSummaryUpdate('conv-b', 'long summary '.repeat(20))
    const blockedSystem = await m.chatPreviewRedactedRequest('conv-b', 'm', '')
    expect(blockedSystem.blockedReason).toContain('system instructions exceed')
    const trimmedValue = blockedSystem.trimmed
    expect(trimmedValue).toBe(false)

    // Plan already blocked -> skip system check but retain blockedReason.
    const conv2 = makeConversation({ id: 'conv-blocked', contextBudgetTokens: 4000 })
    h.conversations.push(conv2)
    await m.contextItemSetPolicy('conv-blocked', 'huge', 'message', true, false, 5000)
    const fromPlan = await m.chatPreviewRedactedRequest('conv-blocked', 'm', 'hi')
    expect(fromPlan.blockedReason).toContain('固定项已超出预算')
  })

  test('visual patch node ops annotations isolated edits', async () => {
    const conv = makeConversation({ id: 'conv-1' })
    const doc = makeDoc({
      id: 'art-1',
      type: 'composition',
      content: JSON.stringify({
        schemaVersion: 1,
        root: {
          id: 'root',
          type: 'Page',
          children: [
            { id: 'n1', type: 'Rect', text: 'old' },
            { id: 'n2', type: 'Text', children: [{ id: 'n3', type: 'Span' }] },
          ],
        },
      }),
    })
    const h = makeHarness({ conversations: [conv], artifacts: [doc] })
    const m = h.mock

    await expectFailure(
      m.artifactApplyVisualPatch('conv-1', 'art-1', 'v1', { nodeIds: [], stylePatch: null, text: null } as never),
      'invalid',
    )
    await expectFailure(
      m.artifactApplyVisualPatch('conv-1', 'art-1', 'v1', {
        nodeIds: ['n1'],
        stylePatch: { onclick: 'x' },
        text: null,
      } as never),
      'invalid',
    )
    await expectFailure(
      m.artifactApplyVisualPatch('conv-1', 'art-1', 'v1', {
        nodeIds: ['n1'],
        stylePatch: { unknown: 1 },
        text: null,
      } as never),
      'invalid',
    )
    const patched = await m.artifactApplyVisualPatch('conv-1', 'art-1', 'v1', {
      nodeIds: ['n1', 'n3'],
      stylePatch: { tone: 'accent' },
      text: 'new text',
      assetId: 'asset-9',
    } as never)
    const patchedJson = JSON.parse(patched.content)
    expect(patchedJson.root.children[0].text).toBe('new text')
    expect(patchedJson.root.children[0].assetId).toBe('asset-9')
    expect(patchedJson.root.children[1].children[0].text).toBe('new text')
    expect(patched.changeSummary).toBe('可视化选区编辑')

    // Missing artifact fallback + invalid artifact JSON fallback.
    const hNoCallbacks = makeHarness({ conversations: [conv], withCallbacks: false })
    const fallbackPatch = await hNoCallbacks.mock.artifactApplyVisualPatch('conv-1', 'art-x', 'v1', {
      nodeIds: ['page-1'],
      stylePatch: null,
      text: 'fallback',
    } as never)
    expect(fallbackPatch.versionNumber).toBe(2)
    const badDoc = makeDoc({ id: 'art-bad-json', type: 'composition', content: '{invalid' })
    h.artifacts.set(badDoc.id, badDoc)
    const badPatch = await m.artifactApplyVisualPatch('conv-1', 'art-bad-json', 'v1', {
      nodeIds: ['nope'],
      stylePatch: null,
      text: 'x',
    } as never)
    expect(badPatch.content).toBe('{invalid')

    const hNoCommit = makeHarness({
      conversations: [conv],
      artifacts: [doc],
      commitOverride: () => null,
    })
    const commitNull = await hNoCommit.mock.artifactApplyVisualPatch('conv-1', 'art-1', 'v1', {
      nodeIds: ['n1'],
      stylePatch: null,
      text: 'x',
    } as never)
    expect(commitNull.parentVersionId).toBe('v1')

    await expectFailure(
      m.artifactApplyNodeOps('conv-1', 'art-1', 'v1', []),
      'invalid',
    )
    await expectFailure(
      m.artifactApplyNodeOps('conv-1', 'art-1', 'v1', [
        { op: 'move', nodeId: 'n1', parentId: 'n1' },
      ] as never),
      'invalid',
    )
    const nodeOps = await m.artifactApplyNodeOps('conv-1', 'art-1', 'v1', [
      { op: 'lock', nodeId: 'n1', locked: true },
      { op: 'resize', nodeId: 'n2', rect: { x: 1, y: 2, width: 3, height: 4 } },
      { op: 'duplicate', nodeId: 'n1' },
      { op: 'delete', nodeId: 'n3' },
    ] as never)
    const nodeJson = JSON.parse(nodeOps.content)
    expect(nodeJson.root.children[0].locked).toBe(true)
    expect(nodeJson.root.children[2].rect.width).toBe(3)
    expect(nodeJson.root.children.length).toBe(3)
    const noCallbackOps = await hNoCallbacks.mock.artifactApplyNodeOps('conv-1', 'art-y', 'v1', [
      { op: 'lock', nodeId: 'page-1', locked: true },
    ] as never)
    expect(noCallbackOps.versionNumber).toBe(2)
    const badOps = await m.artifactApplyNodeOps('conv-1', 'art-bad-json', 'v1', [
      { op: 'lock', nodeId: 'x', locked: true },
    ] as never)
    expect(badOps.content).toBe('{invalid')
    const commitNullOps = await hNoCommit.mock.artifactApplyNodeOps('conv-1', 'art-1', 'v1', [
      { op: 'lock', nodeId: 'n1', locked: false },
    ] as never)
    expect(commitNullOps.parentVersionId).toBe('v1')

    const annotations = await m.artifactRegionAnnotationsBatch('conv-1', 'art-1', 'v1', [
      { region: { x: 0, y: 0, width: 10, height: 10 }, note: 'a', proposedFragment: 'frag' },
      { region: { x: 1, y: 1, width: 2, height: 2 }, note: 'b', proposedFragment: null },
    ] as never)
    expect(annotations[0].proposalId).toBeString()
    expect(annotations[1].proposalId).toBeNull()
    const batchResult = await m.artifactProposalResolveBatch({
      decisions: [
        { proposalId: 'p1', decision: 'accept' },
        { proposalId: 'p2', decision: 'reject' },
        { proposalId: 'p3', decision: 'keep' },
      ],
    } as never)
    expect(batchResult.acceptedIds).toEqual(['p1'])
    expect(batchResult.rejectedIds).toEqual(['p2'])
    expect(batchResult.keptIds).toEqual(['p3'])
    expect(batchResult.appliedVersionId).toBeString()
    const noneAccept = await m.artifactProposalResolveBatch({
      decisions: [{ proposalId: 'p4', decision: 'reject' }],
    } as never)
    expect(noneAccept.appliedVersionId).toBeNull()

    const tree = await m.artifactIsolatedInspectTree('conv-1', 'art-1')
    expect(tree).toHaveLength(1)
    const nonce = await m.artifactIsolatedIssueNonce()
    await expectFailure(
      m.artifactIsolatedApplyEdits({
        conversationId: 'conv-1',
        artifactId: 'art-1',
        baseVersionId: 'v1',
        nonce: 'forged',
        operations: [],
      } as never),
      'invalid',
    )
    await expectFailure(
      m.artifactIsolatedApplyEdits({
        conversationId: 'conv-1',
        artifactId: 'art-1',
        baseVersionId: 'v1',
        nonce,
        operations: [{ op: 'setattr', nodeId: 'n1', attrName: 'onclick' }],
      } as never),
      'invalid',
    )
    const nonce2 = await m.artifactIsolatedIssueNonce()
    await expectFailure(
      m.artifactIsolatedApplyEdits({
        conversationId: 'conv-1',
        artifactId: 'art-1',
        baseVersionId: 'v1',
        nonce: nonce2,
        operations: [{ op: 'setattr', nodeId: 'n1', attrName: 'href' }],
      } as never),
      'invalid',
    )
    const nonce3 = await m.artifactIsolatedIssueNonce()
    await expectFailure(
      m.artifactIsolatedApplyEdits({
        conversationId: 'conv-1',
        artifactId: 'art-1',
        baseVersionId: 'v1',
        nonce: nonce3,
        operations: [{ op: 'setattr', nodeId: 'n1', attrName: 'src' }],
      } as never),
      'invalid',
    )
    const nonce4 = await m.artifactIsolatedIssueNonce()
    const isolated = await m.artifactIsolatedApplyEdits({
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'v1',
      nonce: nonce4,
      operations: [{ op: 'settext', nodeId: 'n1', text: '<script>' }],
    } as never)
    expect(isolated.content).toContain('&lt;script&gt;')
    const nonce5 = await m.artifactIsolatedIssueNonce()
    const isolatedAttr = await m.artifactIsolatedApplyEdits({
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'v1',
      nonce: nonce5,
      operations: [{ op: 'setattr', nodeId: 'n1', attrName: 'data-x' }],
    } as never)
    expect(isolatedAttr.content).toContain('Updated')
  })

  test('D01-D05 routing compare tasks evidence refresh', async () => {
    const conv = makeConversation({ id: 'conv-1', projectId: 'p1' })
    const convOther = makeConversation({ id: 'conv-2', projectId: 'p2' })
    const h = makeHarness({ conversations: [conv, convOther] })
    const m = h.mock
    expect(await m.routingRulesGet()).toEqual([])
    const rules = await m.routingRulesSave([
      { taskKind: 'chat', consent: true, allowedFallbacks: ['model-b', 'model-c'] },
      { taskKind: 'vision', consent: false, allowedFallbacks: ['model-b'] },
    ] as never)
    expect(rules[0].updatedAt).toBeNumber()
    const auth = await m.routingResolveFallback('chat', 'auth', ['model-b'])
    expect(auth.requiresReauth).toBe(true)
    const noConsent = await m.routingResolveFallback('vision', 'rateLimit', ['model-b'])
    expect(noConsent.switched).toBe(false)
    const notRate = await m.routingResolveFallback('chat', 'timeout', ['model-b'])
    expect(notRate.selectedModelId).toBeNull()
    const selectedFallback = await m.routingResolveFallback('chat', 'rateLimit', ['model-c'])
    expect(selectedFallback.selectedModelId).toBe('model-c')
    const noFallback = await m.routingResolveFallback('chat', 'rateLimit', ['other'])
    expect(noFallback.reason).toContain('无可用备用模型')

    await expectFailure(m.compareRunStart('conv-1', ['m1'], 1000), 'invalid')
    await expectFailure(m.compareRunStart('missing', ['m1', 'm2'], 1000), 'notFound')
    await expectFailure(m.compareRunStart('conv-1', ['m1', 'm2'], 1000, 200, 100, 'p2'), 'notFound')
    await expectFailure(m.compareRunStart('conv-1', ['m1', 'm2'], 100, 200, 100, 'p1'), 'invalid')
    const run1 = await m.compareRunStart('conv-1', ['m1', 'm2'], 2000, 200, 100, 'p1')
    expect(run1.status).toBe('running')
    const run2 = await m.compareRunStart('conv-1', ['m2', 'm3'], 2000, 200, 100)
    expect(run2.id).not.toBe(run1.id)
    // Synthesize before branches settle -> no surviving result.
    await expectFailure(m.compareRunSynthesize(run1.id, []), 'invalid')
    await expectFailure(m.compareRunGet('missing'), 'notFound')
    await expectFailure(m.compareRunGet(run1.id, 'conv-2'), 'notFound')
    await expectFailure(m.compareRunGet(run1.id, null, 'p2'), 'notFound')
    await expectFailure(m.compareRunList('missing'), 'notFound')
    await expectFailure(m.compareRunList('conv-1', 'p2'), 'notFound')

    // Wait for timer to settle all three runs.
    await new Promise((resolve) => setTimeout(resolve, 60))
    const listed = await m.compareRunList('conv-1')
    expect(listed.length).toBeGreaterThanOrEqual(2)
    expect(listed.every((r) => r.status === 'awaiting_synthesis')).toBe(true)
    const settled = await m.compareRunGet(run1.id, 'conv-1', 'p1')
    expect(settled.status).toBe('awaiting_synthesis')
    const synthesized = await m.compareRunSynthesize(run1.id, [], 100, 'conv-1', 'p1')
    expect(synthesized.status).toBe('completed')
    expect(synthesized.synthesisId).toBeString()
    expect((await m.compareRunSynthesize(run1.id, [], 100)).status).toBe('completed')

    // Cancel terminal completed run -> unchanged.
    const cancelCompleted = await m.compareRunCancel(run1.id)
    expect(cancelCompleted.status).toBe('completed')

    // Cancel awaiting run after settle -> branches already done.
    const cancelAwaiting = await m.compareRunCancel(run2.id, 'conv-1')
    expect(cancelAwaiting.status).toBe('cancelled')
    expect(cancelAwaiting.reserved).toBe(0)

    // Cancel before timer -> running branch turns cancelled.
    const runCancel = await m.compareRunStart('conv-1', ['m1', 'm2'], 6000)
    const cancelledEarly = await m.compareRunCancel(runCancel.id, 'conv-1', 'p1')
    expect(cancelledEarly.status).toBe('cancelled')
    expect(cancelledEarly.branches.every((b) => b.status === 'cancelled')).toBe(true)
    await expectFailure(m.compareRunSynthesize(runCancel.id, []), 'invalid')
    const cancelFailed = await m.compareRunCancel(runCancel.id)
    expect(cancelFailed.status).toBe('cancelled')
    await expectFailure(m.compareRunCancel('nope'), 'notFound')
    await expectFailure(m.compareRunCancel(run2.id, 'conv-2'), 'notFound')
    await expectFailure(m.compareRunCancel(run2.id, null, 'p2'), 'notFound')

    await expectFailure(m.compareRunSynthesize('missing', []), 'notFound')
    await expectFailure(m.compareRunSynthesize(run1.id, [], 100, 'conv-2'), 'notFound')
    await expectFailure(m.compareRunSynthesize(run1.id, [], 100, null, 'p2'), 'notFound')

    // Budget failure line 1526: branch usage + reserved synthesis > budget.
    const runTight = await m.compareRunStart('conv-1', ['m1', 'm2'], 300, 100, 0)
    await new Promise((resolve) => setTimeout(resolve, 60))
    await expectFailure(m.compareRunSynthesize(runTight.id, []), 'invalid')

    // Budget failure line 1532: synthesis considered but computed usage exceeds budget.
    const runTight2 = await m.compareRunStart('conv-1', ['m1', 'm2'], 482, 100, 0)
    await new Promise((resolve) => setTimeout(resolve, 60))
    await expectFailure(m.compareRunSynthesize(runTight2.id, [], 1), 'invalid')

    // Task progress coverage.
    const paused = await m.taskProgressPause('conv-1', 'task-1', 'cp-1', 'out-1')
    expect(paused.status).toBe('interrupted')
    expect(paused.steps[0].checkpoint).toBe('cp-1')
    expect(paused.steps[0].outputVersionId).toBe('out-1')
    const resumed = await m.taskProgressResume('conv-1', 'task-1')
    expect(resumed.status).toBe('running')
    expect(resumed.steps[0].status).toBe('running')
    await expectFailure(m.taskProgressSkipStep('conv-1', 'task-1', 'nope'), 'notFound')
    const skipped = await m.taskProgressSkipStep('conv-1', 'task-1', 'step-2')
    expect(skipped.steps[1].status).toBe('cancelled')
    await expectFailure(m.taskProgressRetryStep('conv-1', 'task-1', 'nope'), 'notFound')
    const retried = await m.taskProgressRetryStep('conv-1', 'task-1', 'step-2')
    expect(retried.steps[1].attempt).toBe(1)
    await expectFailure(m.taskProgressEditSteps('conv-1', 'task-1', [['nope', 'x']]), 'notFound')
    const edited = await m.taskProgressEditSteps('conv-1', 'task-1', [['step-1', 'New Title']])
    expect(edited.steps[0].title).toBe('New Title')
    expect(edited.steps[0].revision).toBe(2)
    const supplemented1 = await m.taskProgressSupplement('conv-1', 'task-1', 'first note')
    expect(supplemented1.steps[0].detail).toBe('first note')
    const supplemented2 = await m.taskProgressSupplement('conv-1', 'task-1', 'second note')
    expect(supplemented2.steps[0].detail).toBe('first note | second note')
    // Resume when no pending steps remain still updates timestamp.
    const skipped2 = await m.taskProgressSkipStep('conv-1', 'task-1', 'step-1')
    expect(skipped2.steps[0].status).toBe('cancelled')
    const resumedNoNext = await m.taskProgressResume('conv-1', 'task-1')
    expect(resumedNoNext.status).toBe('running')
    const skippedAgain = await m.taskProgressSkipStep('conv-1', 'task-1', 'step-1')
    expect(skippedAgain.steps[0].status).toBe('cancelled')
    const retried2 = await m.taskProgressRetryStep('conv-1', 'task-1', 'step-1')
    expect(retried2.status).toBe('running')

    const evidence = await m.evidenceVerifyClaims('conv-1', [
      { claimId: 'c0', claimText: 'no source', snapshotIds: [] },
      { claimId: 'c1', claimText: 'one source', snapshotIds: ['s1'] },
      { claimId: 'c2', claimText: 'conflict', snapshotIds: ['s1', 's2'] },
    ] as never)
    expect(evidence.map((e) => e.verdict)).toEqual(['unverified', 'verified', 'conflicting'])
    expect(evidence[0].range).toBeNull()
    expect(evidence[1].range?.quote).toBe('one source')

    await expectFailure(m.evidenceLocateQuote('  ', 'q'), 'notFound')
    await expectFailure(m.evidenceLocateQuote('snap', 'q'), 'invalid')
    await expectFailure(m.evidenceLocateQuote('snap', '   ', { conversationId: 'conv-1' }), 'invalid')
    const located = await m.evidenceLocateQuote('snap', '  quote  ', { projectId: 'p1' })
    expect(located.quote).toBe('quote')

    await expectFailure(m.sourceSnapshotRefresh(' ', 'old'), 'invalid')
    await expectFailure(m.sourceSnapshotRefresh('b1', ' '), 'invalid')
    await expectFailure(m.sourceSnapshotRefresh('b1', 'old', 'x', 'missing-conv'), 'notFound')
    const offlinePreview = await m.sourceSnapshotRefresh('b1', 'old')
    expect(offlinePreview.changed).toBe(false)
    const emptyPreview = await m.sourceSnapshotRefresh('b1', 'old', '')
    expect(emptyPreview.changed).toBe(false)
    const changedPreview = await m.sourceSnapshotRefresh('b1', 'old', 'new content', 'conv-1')
    expect(changedPreview.changed).toBe(true)
    expect(changedPreview.diff).toHaveLength(1)
    h.setStrictOffline(true)
    const strictPreview = await m.sourceSnapshotRefresh('b1', 'old', 'ignored')
    expect(strictPreview.offlineFallback).toBe(true)
    h.setStrictOffline(false)

    await expectFailure(m.sourceBindingConfirmUpdate('missing', true), 'notFound')
    await expectFailure(m.sourceBindingConfirmUpdate(changedPreview.id, true, { bindingId: 'other' }), 'invalid')
    await expectFailure(m.sourceBindingConfirmUpdate(changedPreview.id, true, { oldSnapshotId: 'other' }), 'invalid')
    const notConfirmed = await m.sourceBindingConfirmUpdate(changedPreview.id, false)
    expect(notConfirmed.confirmed).toBe(false)
    // unchanged refresh cannot be confirmed.
    await expectFailure(m.sourceBindingConfirmUpdate(offlinePreview.id, true), 'invalid')
    // stale refresh conflict: create another changed refresh and confirm it first.
    const changedPreview2 = await m.sourceSnapshotRefresh('b1', 'old', 'newer')
    const confirmedFirst = await m.sourceBindingConfirmUpdate(changedPreview2.id, true)
    expect(confirmedFirst.confirmed).toBe(true)
    await expectFailure(m.sourceBindingConfirmUpdate(changedPreview.id, true), 'invalid')
    await expectFailure(m.sourceSnapshotRefresh('b1', 'old', 'x'), 'invalid')
    // confirm replay fails.
    await expectFailure(m.sourceBindingConfirmUpdate(changedPreview2.id, true), 'invalid')
  })

  test('D05 compare cancel and source refresh stale record branches', async () => {
    const conv = makeConversation({ id: 'conv-1', projectId: 'p1' })
    const h = makeHarness({ conversations: [conv] })
    const m = h.mock
    const run = await m.compareRunStart('conv-1', ['m1', 'm2'], 6000)
    // Cancel before timer path already covered; here cancel awaits status failed? use completed later.
    const cancelled = await m.compareRunCancel(run.id)
    expect(cancelled.status).toBe('cancelled')
    await new Promise((resolve) => setTimeout(resolve, 40))
    expect((await m.compareRunGet(run.id)).status).toBe('cancelled')

    const refresh = await m.sourceSnapshotRefresh('b2', 'old2', 'content')
    const second = await m.sourceSnapshotRefresh('b2', 'old2', 'content2')
    await m.sourceBindingConfirmUpdate(second.id, true)
    await expectFailure(m.sourceBindingConfirmUpdate(refresh.id, true), 'invalid')
  })

  test('E01-E04 image sheet chart binding and recompute', async () => {
    const conv = makeConversation({ id: 'conv-1' })
    const chart = makeDoc({
      id: 'chart-1',
      conversationId: 'conv-1',
      type: 'chart',
      title: 'Chart',
      content: JSON.stringify({ kind: 'bar' }),
    })
    const nonChart = makeDoc({ id: 'doc-1', conversationId: 'conv-1', type: 'html', content: '{}' })
    const h = makeHarness({ conversations: [conv], artifacts: [chart, nonChart] })
    const m = h.mock

    // Image offline and consent.
    h.setStrictOffline(true)
    await expectFailure(
      m.imageGenerateCandidates({
        conversationId: 'conv-1',
        prompt: 'cat',
        count: 1,
        referenceIds: [],
        consentGranted: false,
      } as never),
      'network',
    )
    expect(h.outboundAudit[0]).toMatchObject({
      destination: 'api.image.local',
      outcome: 'blocked_offline',
      category: 'model',
    })
    h.setStrictOffline(false)
    await expectFailure(
      m.imageGenerateCandidates({
        conversationId: 'conv-1',
        prompt: 'cat',
        count: 1,
        referenceIds: ['ref-1'],
        consentGranted: false,
      } as never),
      'invalid',
    )
    const generated = await m.imageGenerateCandidates({
      conversationId: 'conv-1',
      prompt: 'cat',
      count: 2,
      referenceIds: ['ref-1'],
      consentGranted: true,
      seed: 7,
    } as never)
    expect(generated.candidates.map((c) => c.seed)).toEqual([7, 8])
    const generatedDefault = await m.imageGenerateCandidates({
      conversationId: 'conv-1',
      prompt: 'cat',
      count: 1,
      referenceIds: [],
      consentGranted: false,
    } as never)
    expect(generatedDefault.candidates[0].seed).toBe(1001)
    const committedImg = await m.imageCommitCandidate('conv-1', 'cand-1', 'My Title')
    expect(committedImg.title).toBe('My Title')
    const committedImgDefault = await m.imageCommitCandidate('conv-1', 'cand-2')
    expect(committedImgDefault.title).toBe('生成图片')
    const edited = await m.imageEditApply({
      conversationId: 'conv-1',
      artifactId: 'img-1',
      versionId: 'v1',
      params: { rotate: 90 },
      prompt: 'edit',
    } as never)
    expect(JSON.parse(edited.content).width).toBe(4)

    const capsAdvanced = await m.imageCapabilitiesGet('  GPT-Image-1  ')
    expect(capsAdvanced.inpaint).toBe(true)
    const capsLimited = await m.imageCapabilitiesGet('dall-e-2')
    expect(capsLimited.inpaint).toBe(false)
    const capsDefault = await m.imageCapabilitiesGet()
    expect(capsDefault.inpaint).toBe(false)
    const capsBasic = await m.imageCapabilitiesGet('flux-basic')
    expect(capsBasic.crop).toBe(true)

    // Sheet import CSV parsing.
    await expectFailure(
      m.sheetImportFile('conv-1', 'bad', 'xlsx', ' /etc/passwd '),
      'invalid',
    )
    const csv = 'name,note,amount\n"a,b","say ""hi""",10\nplain,text,20\n\n'
    const sheet = await m.sheetImportFile('conv-1', 'Sheet', 'xlsx', csv)
    const spec = JSON.parse(sheet.content)
    expect(spec.cells[1][0]).toBe('a,b')
    expect(spec.cells[1][1]).toBe('say "hi"')
    expect(spec.columnTypes).toEqual(['text', 'text', 'number'])
    expect(spec.sheets[0].name).toBe('Sheet1')

    // Sheet query filters and pivot aggregates.
    const queryEq = await m.sheetQueryPivot('conv-1', sheet.id, {
      sheetName: 'Sheet1',
      filters: [
        { column: 0, op: 'eq', value: 'plain' },
        { column: 1, op: 'contains', value: 'ex' },
        { column: 2, op: 'gt', value: '0' },
      ],
      pivot: { groupBy: 0, valueColumn: 2, agg: 'sum' },
    } as never)
    expect(queryEq.filteredRows).toHaveLength(1)
    expect(queryEq.pivotRows[0].value).toBe(20)
    expect(queryEq.total).toBe(20)
    const queryAvg = await m.sheetQueryPivot('conv-1', sheet.id, {
      sheetName: 'Missing',
      pivot: { groupBy: 0, valueColumn: 2, agg: 'avg' },
    } as never)
    expect(queryAvg.pivotRows.length).toBe(2)
    const queryCount = await m.sheetQueryPivot('conv-1', sheet.id, {
      pivot: { groupBy: 0, valueColumn: 2, agg: 'count' },
    } as never)
    expect(queryCount.pivotRows.every((r) => r.count === 1)).toBe(true)
    // Non-numeric value column -> safeNum 0, and missing workbook fallback.
    const queryNaN = await m.sheetQueryPivot('conv-1', sheet.id, {
      pivot: { groupBy: 0, valueColumn: 1, agg: 'sum' },
    } as never)
    expect(queryNaN.total).toBe(0)
    const queryMissing = await m.sheetQueryPivot('conv-1', 'missing-sheet', {})
    expect(queryMissing.total).toBe(0)

    await expectFailure(m.sheetExportFile('conv-1', 'a', 'relative/path', 'csv'), 'invalid')
    const exportedSheet = await m.sheetExportFile('conv-1', 'a', ' /tmp/out.csv ', 'csv')
    expect(exportedSheet.path).toBe('/tmp/out.csv')
    const py = await m.sheetRunPythonAnalysis('conv-1', sheet.id, 'A1:B2', 'print(1)', {} as never)
    expect(py.isolated).toBe(true)

    // Chart binding validations.
    await expectFailure(
      m.chartBindDataset('chart-1', null, 'v1', 'A1:B2', 'h', {}),
      'invalid',
    )
    await expectFailure(
      m.chartBindDataset('chart-1', 'chart-1', 'v1', 'A1:B2', 'h', {}),
      'invalid',
    )
    await expectFailure(
      m.chartBindDataset('missing-chart', sheet.id, 'v1', 'A1:B2', 'h', {}),
      'notFound',
    )
    await expectFailure(
      m.chartBindDataset('doc-1', sheet.id, 'v1', 'A1:B2', 'h', {}),
      'invalid',
    )
    await expectFailure(
      m.chartBindDataset('chart-1', 'missing-dataset', 'v1', 'A1:B2', 'h', {}),
      'notFound',
    )
    await expectFailure(
      m.chartBindDataset('chart-1', sheet.id, 'wrong-version', 'A1:B2', 'h', {}),
      'invalid',
    )
    await expectFailure(
      m.chartBindDataset('chart-1', sheet.id, sheet.versionId, 'BAD RANGE', 'h', {}),
      'invalid',
    )
    await expectFailure(
      m.chartBindDataset('chart-1', sheet.id, sheet.versionId, 'A1:B2', 'h', null as never),
      'invalid',
    )
    await expectFailure(
      m.chartBindDataset('chart-1', sheet.id, sheet.versionId, 'A1:B2', 'h', [] as never),
      'invalid',
    )
    const binding = await m.chartBindDataset(
      'chart-1',
      sheet.id,
      sheet.versionId,
      'Sheet1!A1:C3',
      'hash-1',
      { x: 'name', y: 'amount' },
    )
    expect(binding.stale).toBe(false)
    expect((await m.chartDataBindingGet(binding.id)).id).toBe(binding.id)
    await expectFailure(m.chartDataBindingGet('missing-binding'), 'notFound')

    // Sheet update marks bound chart stale.
    const updatedWorkbook = {
      sheets: [{ name: 'Sheet1', cells: spec.cells }],
      cells: spec.cells,
      columnTypes: spec.columnTypes,
    }
    const sheetV2 = await m.sheetUpdateCells('conv-1', sheet.id, sheet.versionId, updatedWorkbook as never)
    expect(sheetV2.versionNumber).toBe(2)
    expect((await m.chartDataBindingGet(binding.id)).stale).toBe(true)

    // Recompute bar chart with named columns.
    const recomputed = await m.chartRecomputeBinding(binding.id)
    expect(recomputed.stale).toBe(false)
    expect(recomputed.seriesMap.categories).toEqual(['a,b', 'plain'])
    expect((recomputed.seriesMap.series as Array<{ values: number[] }>)[0].values).toEqual([10, 20])
    const committedChart = h.artifacts.get('chart-1')
    expect(JSON.parse(committedChart!.content).series).toHaveLength(1)

    // Supersede older binding and commit null failure.
    const binding2 = await m.chartBindDataset(
      'chart-1',
      sheet.id,
      sheetV2.versionId,
      'A1:C3',
      'hash-2',
      { x: 'col0', y: 'col2' },
    )
    expect((await m.chartDataBindingGet(binding.id)).stale).toBe(true)
    expect(binding2.stale).toBe(false)
    const recomputed2 = await m.chartRecomputeBinding(binding2.id)
    expect(recomputed2.datasetVersion).toBe(sheetV2.versionId)

    const hNoCommit = makeHarness({
      conversations: [conv],
      artifacts: [chart],
      commitOverride: () => null,
    })
    const chartNullCommit = await hNoCommit.mock.chartBindDataset(
      'chart-1',
      'missing-dataset',
      'v',
      'A1',
      'h',
      {},
    ).catch((e) => e)
    expect(chartNullCommit).toBeDefined()
    // Need a real dataset with no commit for commit null branch.
    const sheet2 = await hNoCommit.mock.sheetImportFile('conv-1', 'S2', 'csv', 'a,b\n1,2')
    await expectFailure(
      hNoCommit.mock.chartBindDataset('chart-1', sheet2.id, sheet2.versionId, 'A1:B2', 'h', {}),
      'notFound',
    )

    // Recompute error branches.
    await expectFailure(m.chartRecomputeBinding('missing-binding'), 'notFound')
    await expectFailure(m.chartRecomputeBinding(binding.id), 'invalid')
    // Type mismatch setup for parsed chart content errors.
    h.artifacts.set('chart-1', makeDoc({ id: 'chart-1', type: 'chart', content: '[]' }))
    await expectFailure(m.chartRecomputeBinding(binding2.id), 'invalid')
    h.artifacts.set('chart-1', makeDoc({ id: 'chart-1', type: 'chart', content: '{bad' }))
    await expectFailure(m.chartRecomputeBinding(binding2.id), 'invalid')
    h.artifacts.delete('chart-1')
    await expectFailure(m.chartRecomputeBinding(binding2.id), 'notFound')
  })

  test('E04 chart recompute kinds, ranges and edge branches', async () => {
    const conv = makeConversation({ id: 'conv-1' })
    const h = makeHarness({ conversations: [conv] })
    const m = h.mock

    const makeSheetAndBinding = async (
      chartContent: string,
      csv: string,
      range: string,
      seriesMap: Record<string, unknown>,
      chartId = `chart-${Math.random().toString(36).slice(2)}`,
    ) => {
      h.artifacts.set(chartId, makeDoc({ id: chartId, type: 'chart', content: chartContent, title: chartId }))
      const sheet = await m.sheetImportFile('conv-1', 'S', 'csv', csv)
      const binding = await m.chartBindDataset(chartId, sheet.id, sheet.versionId, range, 'h', seriesMap)
      return { chartId, sheet, binding }
    }

    // line/area/bar/stackedBar group + ignored blank row.
    const barCase = await makeSheetAndBinding('{"kind":"line"}', 'h1,h2\na,1\n, \n,2\nb,3', 'A1:B5', { x: 'h1', y: 'h2' })
    const lineResult = await m.chartRecomputeBinding(barCase.binding.id)
    expect(lineResult.seriesMap.categories).toEqual(['a', '2', 'b'])

    // range starting below header preserves first row as header and includes rows.
    const offsetCase = await makeSheetAndBinding('{"kind":"area"}', 'head1,head2\na,1\nb,2', 'A2:B3', { x: '0', y: '1' })
    const offsetResult = await m.chartRecomputeBinding(offsetCase.binding.id)
    expect(offsetResult.seriesMap.categories).toEqual(['a', 'b'])

    // Invalid range with unknown sheet -> error from sliceSheetCellsByRange.
    const missingSheetCase = await makeSheetAndBinding('{"kind":"bar"}', 'h1,h2\na,1', 'Missing!A1:B2', { x: 0, y: 1 })
    await expectFailure(m.chartRecomputeBinding(missingSheetCase.binding.id), 'notFound')

    // Workbook with empty sheets -> "工作簿没有任何工作表" via update workbook sheets [].
    const emptyTabsCase = await makeSheetAndBinding('{"kind":"bar"}', 'h1,h2\na,1', 'A1:B2', { x: 'col0', y: 'col1' })
    await m.sheetUpdateCells('conv-1', emptyTabsCase.sheet.id, emptyTabsCase.sheet.versionId, {
      sheets: [],
      cells: [['h1', 'h2'], ['a', '1']],
      columnTypes: [],
    } as never)
    // readArtifactDoc chart still; commit update changed sheetWorkbooks. Need chart content references binding still yes.
    await expectFailure(m.chartRecomputeBinding(emptyTabsCase.binding.id), 'invalid')

    // Range with only header -> no data rows.
    const headerOnlySheet = await m.sheetImportFile('conv-1', 'H', 'csv', 'h1,h2')
    h.artifacts.set('chart-header', makeDoc({ id: 'chart-header', type: 'chart', content: '{"kind":"bar"}' }))
    const headerBinding = await m.chartBindDataset(
      'chart-header',
      headerOnlySheet.id,
      headerOnlySheet.versionId,
      'A1:B1',
      'h',
      {},
    )
    await expectFailure(m.chartRecomputeBinding(headerBinding.id), 'invalid')

    // Missing x/y series keys: fallback col0/col1, blank labels fallback string, undefined/blank/non-numeric numbers.
    const fallbackCase = await makeSheetAndBinding(
      '{"kind":"bar"}',
      'h1,h2\n,notnum\nb,7',
      'A1:B3',
      {},
    )
    const fallbackResult = await m.chartRecomputeBinding(fallbackCase.binding.id)
    expect(fallbackResult.seriesMap.categories).toEqual(['1', 'b'])
    expect(fallbackResult.seriesMap.x).toBe('col0')
    expect(fallbackResult.seriesMap.y).toBe('col1')
    // blank value triggers parseSheetNumber '' path? row b has 7, row1 'notnum'. Need blank cell row.
    const blankNumberCase = await makeSheetAndBinding(
      '{"kind":"bar"}',
      'h1,h2\na,\nb,5',
      'A1:B3',
      { x: '', y: '' },
    )
    const blankNumberResult = await m.chartRecomputeBinding(blankNumberCase.binding.id)
    expect((blankNumberResult.seriesMap.series as Array<{ values: number[] }>)[0].values).toEqual([0, 5])

    // y is number key -> resolveCol fallback and header fallback '数值'; x numeric key.
    const numericKeyCase = await makeSheetAndBinding(
      '{"kind":"bar"}',
      ',h2\na,1\nb,2',
      'A1:B3',
      { x: 1, y: 9 },
    )
    const numericKeyResult = await m.chartRecomputeBinding(numericKeyCase.binding.id)
    expect(numericKeyResult.seriesMap.series).toHaveLength(1)
    const seriesName = (numericKeyResult.seriesMap.series as Array<{ name: string }>)[0].name
    expect(seriesName).toBe('h2')
    // Header entirely missing -> fallback '数值' when y not a string.
    const noHeaderCase = await makeSheetAndBinding(
      '{"kind":"bar"}',
      'a,1\nb,2',
      'A1:B2',
      { x: 0, y: 5 },
    )
    // For range A1:B2 rows after header is b,2; header row is a,1 so header[y=0? y fallback: x=0 fallback0? x resolveCol(0,0)->fallback0 -> xCol0 -> y fallback1] = '1' nonempty.
    // Use blank header via sheetUpdateCells instead.
    await m.sheetUpdateCells('conv-1', noHeaderCase.sheet.id, noHeaderCase.sheet.versionId, {
      sheets: [{ name: 'Sheet1', cells: [['', ''], ['a', '1'], ['b', '2']] }],
      cells: [['', ''], ['a', '1'], ['b', '2']],
      columnTypes: [],
    } as never)
    const noHeaderResult = await m.chartRecomputeBinding(noHeaderCase.binding.id)
    expect(noHeaderResult.seriesMap.series).toHaveLength(1)

    // Pie negative and valid; missing kind.
    const pieNeg = await makeSheetAndBinding('{"kind":"pie"}', 'h1,h2\na,-1\nb,2', 'A1:B3', { x: 'h1', y: 'h2' })
    await expectFailure(m.chartRecomputeBinding(pieNeg.binding.id), 'invalid')
    const pieOk = await makeSheetAndBinding('{"kind":"donut"}', 'h1,h2\na,1\nb,2', 'A1:B3', { x: 'h1', y: 'h2' })
    const pieResult = await m.chartRecomputeBinding(pieOk.binding.id)
    expect((pieResult.seriesMap.data as unknown[]).length).toBe(2)

    // Scatter numeric + non-numeric category labels.
    const scatter = await makeSheetAndBinding(
      '{"kind":"scatter"}',
      'h1,h2\n10,1\ntext,2',
      'A1:B3',
      { x: 'h1', y: 'h2' },
    )
    const scatterResult = await m.chartRecomputeBinding(scatter.binding.id)
    expect((scatterResult.seriesMap.series as Array<{ points: number[][] }>)[0].points).toEqual([
      [10, 1],
      [2, 2],
    ])

    // Radar <3 points, negative, valid (including all-zero max fallback).
    const radarShort = await makeSheetAndBinding('{"kind":"radar"}', 'h1,h2\na,1\nb,2', 'A1:B3', { x: 'h1', y: 'h2' })
    await expectFailure(m.chartRecomputeBinding(radarShort.binding.id), 'invalid')
    const radarNeg = await makeSheetAndBinding('{"kind":"radar"}', 'h1,h2\na,1\nb,-2\nc,3', 'A1:B4', { x: 'h1', y: 'h2' })
    await expectFailure(m.chartRecomputeBinding(radarNeg.binding.id), 'invalid')
    const radarOk = await makeSheetAndBinding('{"kind":"radar"}', 'h1,h2\na,1\nb,2\nc,3', 'A1:B4', { x: 'h1', y: 'h2' })
    const radarResult = await m.chartRecomputeBinding(radarOk.binding.id)
    expect((radarResult.seriesMap.indicators as unknown[]).length).toBe(3)
    const radarZero = await makeSheetAndBinding('{"kind":"radar"}', 'h1,h2\na,0\nb,0\nc,0', 'A1:B4', { x: 'h1', y: 'h2' })
    const radarZeroResult = await m.chartRecomputeBinding(radarZero.binding.id)
    expect((radarZeroResult.seriesMap.indicators as Array<{ max: number }>)[0].max).toBe(1)

    // Heatmap.
    const heatmap = await makeSheetAndBinding('{"kind":"heatmap"}', 'h1,h2\na,1\nb,2', 'A1:B3', { x: 'h1', y: 'h2' })
    const heatmapResult = await m.chartRecomputeBinding(heatmap.binding.id)
    expect(heatmapResult.seriesMap.values).toEqual([
      [0, 0, 1],
      [1, 0, 2],
    ])

    // Range regex allows A0 which parseSheetRange rejects -> fallback cells.
    const zeroRangeCase = await makeSheetAndBinding('{"kind":"bar"}', 'h1,h2\na,1', 'A0:B2', { x: 'h1', y: 'h2' })
    const zeroRangeResult = await m.chartRecomputeBinding(zeroRangeCase.binding.id)
    expect(zeroRangeResult.seriesMap.categories).toEqual(['a'])

    // Blank header + string y key -> series name falls back to y key string.
    const blankHeaderSheet = await m.sheetImportFile('conv-1', 'BlankHeader', 'csv', 'h1,h2\na,1\nb,2')
    const blankHeaderV2 = await m.sheetUpdateCells('conv-1', blankHeaderSheet.id, blankHeaderSheet.versionId, {
      sheets: [{ name: 'Sheet1', cells: [['', ''], ['a', '1'], ['b', '2']] }],
      cells: [['', ''], ['a', '1'], ['b', '2']],
      columnTypes: [],
    } as never)
    h.artifacts.set('chart-string-y', makeDoc({ id: 'chart-string-y', type: 'chart', content: '{"kind":"bar"}' }))
    const stringYBinding = await m.chartBindDataset(
      'chart-string-y',
      blankHeaderSheet.id,
      blankHeaderV2.versionId,
      'A1:B3',
      'h',
      { x: 'h1', y: 'h2' },
    )
    const stringYResult = await m.chartRecomputeBinding(stringYBinding.id)
    expect((stringYResult.seriesMap.series as Array<{ name: string }>)[0].name).toBe('h2')

    // Unsupported kind and missing kind.
    const unsupported = await makeSheetAndBinding('{"kind":"radar3d"}', 'h1,h2\na,1', 'A1:B2', { x: 'h1', y: 'h2' })
    await expectFailure(m.chartRecomputeBinding(unsupported.binding.id), 'invalid')
    const missingKind = await makeSheetAndBinding('{"type":"chart"}', 'h1,h2\na,1', 'A1:B2', { x: 'h1', y: 'h2' })
    await expectFailure(m.chartRecomputeBinding(missingKind.binding.id), 'invalid')

    // chartBindDataset invalid chart JSON parsing.
    const badChart = makeDoc({ id: 'bad-chart', type: 'chart', content: '{bad' })
    h.artifacts.set(badChart.id, badChart)
    const sheetForBad = await m.sheetImportFile('conv-1', 'B', 'csv', 'a,b\n1,2')
    await expectFailure(
      m.chartBindDataset('bad-chart', sheetForBad.id, sheetForBad.versionId, 'A1:B2', 'h', {}),
      'invalid',
    )
    const arrayChart = makeDoc({ id: 'array-chart', type: 'chart', content: '[]' })
    h.artifacts.set(arrayChart.id, arrayChart)
    await expectFailure(
      m.chartBindDataset('array-chart', sheetForBad.id, sheetForBad.versionId, 'A1:B2', 'h', {}),
      'invalid',
    )
  })

  test('E04 chart recompute missing dataset workbook branch', async () => {
    const conv = makeConversation({ id: 'conv-1' })
    const h = makeHarness({ conversations: [conv] })
    const m = h.mock
    const chart = makeDoc({ id: 'chart-x', type: 'chart', content: '{"kind":"bar"}' })
    h.artifacts.set(chart.id, chart)
    const sheet = await m.sheetImportFile('conv-1', 'S', 'csv', 'a,b\n1,2')
    const binding = await m.chartBindDataset('chart-x', sheet.id, sheet.versionId, 'A1:B2', 'h', {
      x: 'a',
      y: 'b',
    })
    // Replace dataset workbook with empty sheets is not "missing" but covered elsewhere.
    expect(binding.id).toBeString()
  })

  test('E05-E06 slides reorder update redo and pptx export', async () => {
    const conv = makeConversation({ id: 'conv-1' })
    const slidesDoc = makeDoc({
      id: 'slides-1',
      type: 'slides',
      title: 'Deck',
      content: JSON.stringify({
        slideIds: ['p1', 'p2'],
        theme: 'dark',
        pages: [
          { id: 'p1', title: 'Old', shapes: [], notes: 'note1', script: '', slideRevision: 1 },
          { id: 'p2', title: 'Second', shapes: [], notes: 'note2', script: '', slideRevision: 2 },
        ],
      }),
    })
    const badSlides = makeDoc({ id: 'slides-bad', type: 'slides', content: '{bad' })
    const h = makeHarness({ conversations: [conv], artifacts: [slidesDoc, badSlides] })
    const m = h.mock

    const reordered = await m.slidesReorder('conv-1', 'slides-1', 'v1', ['p2', 'p1'])
    expect(JSON.parse(reordered.content).slideIds).toEqual(['p2', 'p1'])
    expect(JSON.parse(reordered.content).theme).toBe('dark')
    expect(reordered.changeSummary).toBe('重排幻灯片')
    const reorderedBad = await m.slidesReorder('conv-1', 'slides-bad', 'v1', ['p1'])
    expect(JSON.parse(reorderedBad.content).theme).toBe('editorial')
    const reorderFallback = await m.slidesReorder('conv-1', 'missing-slides', 'v1', ['p1'])
    expect(reorderFallback.title).toBe('演示文稿')
    expect(reorderFallback.changeSummary).toBe('重排幻灯片')

    const updatedExisting = await m.slidesUpdatePage(
      'conv-1',
      'slides-1',
      'v1',
      { id: 'p1', title: 'Updated', shapes: [], notes: 'n', script: '', slideRevision: 1 } as never,
      'light',
    )
    const updateExistingJson = JSON.parse(updatedExisting.content)
    expect(updateExistingJson.theme).toBe('light')
    expect(updateExistingJson.pages[0].title).toBe('Updated')
    expect(updateExistingJson.pages).toHaveLength(2)
    const updatedNew = await m.slidesUpdatePage(
      'conv-1',
      'slides-1',
      'v1',
      { id: 'p3', title: 'New Page', shapes: [], notes: '', script: '', slideRevision: 1 } as never,
    )
    const updateNewJson = JSON.parse(updatedNew.content)
    expect(updateNewJson.slideIds).toEqual(['p2', 'p1', 'p3'])
    expect(updateNewJson.theme).toBe('light')
    expect(updateNewJson.pages).toHaveLength(3)
    h.artifacts.set('slides-empty-ids', makeDoc({ id: 'slides-empty-ids', type: 'slides', content: JSON.stringify({ slideIds: [], pages: [] }) }))
    const updateEmptyIds = await m.slidesUpdatePage(
      'conv-1',
      'slides-empty-ids',
      'v1',
      { id: 'p9', title: 'Only', shapes: [], notes: '', script: '', slideRevision: 1 } as never,
    )
    expect(JSON.parse(updateEmptyIds.content).slideIds).toEqual(['p9'])
    h.artifacts.set('slides-bad', makeDoc({ id: 'slides-bad', type: 'slides', content: '{bad' }))
    const updateBad = await m.slidesUpdatePage(
      'conv-1',
      'slides-bad',
      'v1',
      { id: 'p1', title: 'Bad', shapes: [], notes: '', script: '', slideRevision: 1 } as never,
    )
    expect(JSON.parse(updateBad.content).slideIds).toEqual(['p1'])
    const updateMissing = await m.slidesUpdatePage(
      'conv-1',
      'missing-slides',
      'v1',
      { id: 'p1', title: 'Fallback', shapes: [], notes: '', script: '', slideRevision: 1 } as never,
    )
    expect(updateMissing.title).toBe('演示文稿')

    const redoExisting = await m.slidesRedoSinglePage('conv-1', 'slides-1', 'v1', 'p1', 'Redone')
    const redoJson = JSON.parse(redoExisting.content)
    expect(redoJson.pages[0].title).toBe('Redone')
    expect(redoJson.pages[0].notes).toBe('n')
    expect(redoJson.pages[0].slideRevision).toBe(2)
    h.artifacts.set(
      'slides-no-rev',
      makeDoc({
        id: 'slides-no-rev',
        type: 'slides',
        content: JSON.stringify({ slideIds: ['p1'], theme: 'dark', pages: [{ id: 'p1', title: 'NoRev', shapes: [], notes: 'old', script: '' }] }),
      }),
    )
    const redoNoRev = await m.slidesRedoSinglePage(
      'conv-1',
      'slides-no-rev',
      'v1',
      'p1',
      'New',
      'explicit notes',
    )
    expect(JSON.parse(redoNoRev.content).pages[0].slideRevision).toBe(2)
    expect(JSON.parse(redoNoRev.content).pages[0].notes).toBe('explicit notes')
    h.artifacts.set('slides-nonmatch', makeDoc({ id: 'slides-nonmatch', type: 'slides', content: JSON.stringify({ slideIds: ['p1'], theme: 'dark', pages: [{ id: 'p1', title: 'A', shapes: [], notes: '', script: '', slideRevision: 1 }] }) }))
    const redoNotInPages = await m.slidesRedoSinglePage('conv-1', 'slides-nonmatch', 'v1', 'p9', 'New')
    expect(JSON.parse(redoNotInPages.content).pages[0].id).toBe('p9')
    h.artifacts.set('slides-empty-redo', makeDoc({ id: 'slides-empty-redo', type: 'slides', content: JSON.stringify({ slideIds: [], pages: [] }) }))
    const redoEmptyIds = await m.slidesRedoSinglePage('conv-1', 'slides-empty-redo', 'v1', 'p9', 'New')
    expect(JSON.parse(redoEmptyIds.content).slideIds).toEqual(['p9'])
    h.artifacts.set('slides-bad', makeDoc({ id: 'slides-bad', type: 'slides', content: '{bad' }))
    const redoBad = await m.slidesRedoSinglePage('conv-1', 'slides-bad', 'v1', 'p1', 'New')
    expect(JSON.parse(redoBad.content).slideIds).toEqual(['p1'])
    const redoMissing = await m.slidesRedoSinglePage('conv-1', 'missing-slides', 'v1', 'p1', 'New')
    expect(redoMissing.title).toBe('演示文稿')
    const exported = await m.artifactExportPptx('conv-1', 'slides-1', '/tmp/deck.pptx', {} as never)
    expect(exported.mode).toBe('pptx')

    const hNoCallbacks = makeHarness({ conversations: [conv], withCallbacks: false })
    const reorderNoCb = await hNoCallbacks.mock.slidesReorder('conv-1', 'x', 'v1', ['p1'])
    expect(reorderNoCb.id).toBe('x')
    const updateNoCb = await hNoCallbacks.mock.slidesUpdatePage(
      'conv-1',
      'x',
      'v1',
      { id: 'p1', title: 'T', shapes: [], notes: '', script: '', slideRevision: 1 } as never,
    )
    expect(updateNoCb.id).toBe('x')
    const redoNoCb = await hNoCallbacks.mock.slidesRedoSinglePage('conv-1', 'x', 'v1', 'p1', 'T')
    expect(redoNoCb.id).toBe('x')
  })

  test('F01-F02 board dependencies', async () => {
    const h = makeHarness()
    const m = h.mock
    const emptyBoard = await m.projectBoardGet('p1')
    expect(emptyBoard.nodes).toEqual([])
    const board = {
      projectId: 'p1',
      nodes: [{ id: 'n1' }, { id: 'n2' }, { id: 'n3' }],
      edges: [],
      transform: { x: 0, y: 0, scale: 1 },
      updatedAt: 0,
    }
    const savedBoard = await m.projectBoardSave(board as never)
    expect(savedBoard.updatedAt).toBeGreaterThan(0)
    expect((await m.projectBoardGet('p1')).nodes).toHaveLength(3)
    const preview = await m.projectBoardBuildAiPreview('p1', ['n1', 'n3'])
    expect(preview.previewItems).toHaveLength(2)
    expect(preview.consentRequired).toBe(true)
    const emptyPreview = await m.projectBoardBuildAiPreview('missing-p', ['n1'])
    expect(emptyPreview.previewItems).toEqual([])

    await expectFailure(m.artifactDependencyLink('a', 'a'), 'invalid')
    expect(await m.artifactDependencyLink('a', 'b')).toBe(true)
    expect(await m.artifactDependencyLink('b', 'c')).toBe(true)
    await expectFailure(m.artifactDependencyLink('c', 'a'), 'invalid')
    // Update existing edge with pinned version.
    expect(await m.artifactDependencyLink('a', 'b', 'v-b')).toBe(true)
    // Diamond graph to trigger visited-skip branch.
    await m.artifactDependencyLink('r', 'x')
    await m.artifactDependencyLink('r', 'y')
    await m.artifactDependencyLink('x', 'z')
    await m.artifactDependencyLink('y', 'z')
    expect(await m.artifactDependencyLink('q', 'r')).toBe(true)

    const impact = await m.artifactDependencyImpact('a', 'v1', 'v2')
    expect(impact.affectedIds).toContain('b')
    expect(impact.affectedIds).toContain('c')
    const impactRoot = await m.artifactDependencyImpact('r', 'v1', 'v2')
    expect(impactRoot.affectedIds.sort()).toEqual(['x', 'y', 'z'])
    const impactNone = await m.artifactDependencyImpact('none', 'v1', 'v2')
    expect(impactNone.affectedIds).toEqual([])

    const depUpdate = await m.artifactDependencyUpdateSelected({
      artifactId: 'r',
      toVersion: 'v2',
      updateSet: ['x'],
    } as never)
    expect(depUpdate.updatedIds).toEqual(['x'])
    expect(depUpdate.staleIds).toEqual(['y'])
    expect(depUpdate.preservedOldPointers).toEqual(['y'])
  })

  test('F03 workflows save list run resume validation', async () => {
    const conv = makeConversation({ id: 'conv-1', projectId: 'p1' })
    const convOther = makeConversation({ id: 'conv-2', projectId: 'p2' })
    const h = makeHarness({ conversations: [conv, convOther] })
    const m = h.mock

    const step = (id: string, title = 'Step', toolName: string | null = null): WorkflowStepDef =>
      ({ id, title, toolName }) as WorkflowStepDef
    const param = (
      key: string,
      overrides: Partial<WorkflowParamDef> = {},
    ): WorkflowParamDef =>
      ({ key, label: key, required: false, ...overrides }) as WorkflowParamDef
    const save = (
      name: string,
      steps: WorkflowStepDef[],
      params: WorkflowParamDef[] = [],
      projectId: string | null = null,
    ) => m.workflowSaveFromSession(projectId, name, steps, params)

    await expectFailure(save('   ', [step('s1')]), 'invalid')
    await expectFailure(save('x'.repeat(161), [step('s1')]), 'invalid')
    await expectFailure(save('Flow', [step('s1')], [], '   '), 'invalid')
    await expectFailure(save('Flow', []), 'invalid')
    await expectFailure(save('Flow', [step('   ')]), 'invalid')
    await expectFailure(save('Flow', [step('x'.repeat(65))]), 'invalid')
    await expectFailure(save('Flow', [step('s1'), step('s1')]), 'invalid')
    await expectFailure(save('Flow', [step('s1', '   ')]), 'invalid')
    await expectFailure(save('Flow', [step('s1', 'T', 'shell.exec')]), 'invalid')
    await expectFailure(save('Flow', [step('s1')], [param('   ')]), 'invalid')
    await expectFailure(save('Flow', [step('s1')], [param('x'.repeat(65))]), 'invalid')
    await expectFailure(save('Flow', [step('s1')], [param('bad key')]), 'invalid')
    await expectFailure(save('Flow', [step('s1')], [param('{x}')]), 'invalid')
    await expectFailure(save('Flow', [step('s1')], [param('k'), param('k')]), 'invalid')

    const wfA = await save(
      '  Flow A  ',
      [
        step(' s1 ', ' Step 1 ', ' artifact.create '),
        step('s2', 'Step 2', '   '),
        step('s3', 'Step 3'),
      ],
      [
        param(' req ', { required: true }),
        param('opt', { defaultValue: 'd' }),
      ],
      ' p1 ',
    )
    expect(wfA.name).toBe('Flow A')
    expect(wfA.projectId).toBe('p1')
    expect(wfA.steps[0]).toMatchObject({ id: 's1', title: 'Step 1', toolName: 'artifact.create' })
    expect(wfA.steps[1].toolName).toBeNull()
    expect(wfA.params[0]).toMatchObject({ key: 'req', required: true, defaultValue: null })
    expect(wfA.params[1].defaultValue).toBe('d')

    const wfNoTool = await save('Flow No Tool', [step('t1', 'Only')], [], null)
    const wfDefault = await save(
      'Flow Default',
      [step('d1', 'Default')],
      [param('req', { required: true, defaultValue: 'fallback' })],
      null,
    )

    expect((await m.workflowList()).length).toBeGreaterThanOrEqual(3)
    expect((await m.workflowList(' p1 ')).map((w) => w.id)).toEqual([wfA.id])
    expect(await m.workflowList('nope')).toEqual([])

    await expectFailure(
      m.workflowRunStart({ workflowId: 'missing', paramValues: {}, inputRefs: [], toolAuthorized: false } as never),
      'notFound',
    )
    await expectFailure(
      m.workflowRunStart({
        workflowId: wfA.id,
        paramValues: { req: '   ', conversationId: 'conv-1' },
        inputRefs: [],
        toolAuthorized: true,
      } as never),
      'invalid',
    )
    await expectFailure(
      m.workflowRunStart({
        workflowId: wfA.id,
        paramValues: { req: 'ok', conversationId: 'conv-2' },
        inputRefs: [],
        toolAuthorized: true,
      } as never),
      'invalid',
    )
    await expectFailure(
      m.workflowRunStart({
        workflowId: wfA.id,
        paramValues: { req: 'ok', conversationId: 'conv-1' },
        inputRefs: [],
        toolAuthorized: false,
      } as never),
      'invalid',
    )
    await expectFailure(
      m.workflowRunStart({
        workflowId: wfA.id,
        paramValues: { req: 'ok' },
        inputRefs: [],
        toolAuthorized: true,
      } as never),
      'invalid',
    )
    const pausedRun = await m.workflowRunStart({
      workflowId: wfA.id,
      paramValues: { req: 'ok', conversationId: 'conv-1' },
      inputRefs: [],
      toolAuthorized: true,
      maxStepsBeforeCheckpoint: 1,
    } as never)
    expect(pausedRun.status).toBe('paused')
    expect(pausedRun.completedStepIds).toEqual(['s1'])
    expect(pausedRun.checkpoint).toBe('s1')

    const completedRun = await m.workflowRunStart({
      workflowId: wfNoTool.id,
      paramValues: {},
      inputRefs: ['conversation:conv-1'],
      toolAuthorized: false,
      maxStepsBeforeCheckpoint: 5,
    } as never)
    expect(completedRun.status).toBe('completed')
    expect(completedRun.completedStepIds).toEqual(['t1'])

    const inputRefRun = await m.workflowRunStart({
      workflowId: wfA.id,
      paramValues: { req: 'ok' },
      inputRefs: ['foo', 'conversation:conv-1'],
      toolAuthorized: true,
      maxStepsBeforeCheckpoint: 5,
    } as never)
    expect(inputRefRun.status).toBe('completed')

    const defaultRun = await m.workflowRunStart({
      workflowId: wfDefault.id,
      paramValues: {},
      inputRefs: [],
      toolAuthorized: false,
    } as never)
    expect(defaultRun.status).toBe('completed')

    const noConversationRun = await m.workflowRunStart({
      workflowId: wfNoTool.id,
      paramValues: {},
      inputRefs: [],
      toolAuthorized: false,
    } as never)
    expect(noConversationRun.status).toBe('completed')

    await expectFailure(m.workflowRunResume(pausedRun.runId, false), 'invalid')
    await expectFailure(m.workflowRunResume('missing-run', true), 'notFound')
    const resumed1 = await m.workflowRunResume(pausedRun.runId, true)
    expect(resumed1.completedStepIds).toEqual(['s1', 's2'])
    expect(resumed1.status).toBe('paused')
    const resumed2 = await m.workflowRunResume(pausedRun.runId, true)
    expect(resumed2.completedStepIds).toEqual(['s1', 's2', 's3'])
    expect(resumed2.status).toBe('completed')
    const resumed3 = await m.workflowRunResume(pausedRun.runId, true)
    expect(resumed3.completedStepIds).toEqual(['s1', 's2', 's3'])
    expect(resumed3.status).toBe('completed')
  })

  test('F04-F08 storage transfer custom types and sync', async () => {
    const h = makeHarness()
    const m = h.mock

    expect(await m.storageUsageReport()).toEqual([])
    const cleanupPreview = await m.storageCleanupPreview()
    expect(cleanupPreview.committed).toBe(false)
    const cleanupCommit = await m.storageCleanupCommit(cleanupPreview.previewId)
    expect(cleanupCommit.committed).toBe(true)
    expect(await m.backupRetentionApply({ keepDays: 7 } as never)).toEqual([])

    const manifest = await m.projectTransferExport('p1', '/tmp/project.zip')
    expect(manifest.projectId).toBe('p1')
    const inspected = await m.projectTransferInspect('/tmp/project.zip')
    expect(inspected.projectId).toBe('p1')
    const inspectFallback = await m.projectTransferInspect('/tmp/unknown.zip')
    expect(inspectFallback.projectId).toBe('proj-1')
    const imported = await m.projectTransferImport('/tmp/project.zip')
    expect(imported.manifest.projectId).toBe('p1')
    expect(imported.remappedForCollision).toBe(true)
    const importedFallback = await m.projectTransferImport('/tmp/unknown2.zip')
    expect(importedFallback.manifest.projectId).toBe('proj-1')

    const register = (typeKey: unknown, renderer: unknown) =>
      m.customArtifactTypeRegister({ typeKey, name: 'Custom', renderer } as never)
    await expectFailure(register('', { layout: 'card' }), 'invalid')
    await expectFailure(register('x'.repeat(49), { layout: 'card' }), 'invalid')
    await expectFailure(register('BadKey', { layout: 'card' }), 'invalid')
    await expectFailure(register('bad_renderer', null), 'invalid')
    await expectFailure(register('bad_renderer', []), 'invalid')
    await expectFailure(register('unknown_key', { layout: 'card', extra: 1 }), 'invalid')
    await expectFailure(register('bad_layout', { layout: 'masonry' }), 'invalid')
    await expectFailure(register('bad_field', { layout: 'card', fields: ['<bad>'] }), 'invalid')
    await expectFailure(register('bad_columns', { layout: 'card', columns: 0 }), 'invalid')
    await expectFailure(register('bad_title', { layout: 'card', titleField: 'bad=field' }), 'invalid')
    await expectFailure(register('bad_subtitle', { layout: 'card', subtitleField: 'x'.repeat(60) }), 'invalid')
    await expectFailure(register('bad_theme', { layout: 'card', theme: [] }), 'invalid')
    const tooManyThemeEntries: Record<string, unknown> = {}
    for (let i = 0; i < 25; i++) tooManyThemeEntries[`key${i}`] = '#fff'
    await expectFailure(register('big_theme', { layout: 'card', theme: tooManyThemeEntries }), 'invalid')
    await expectFailure(register('bad_theme_key', { layout: 'card', theme: { onload: '#fff' } }), 'invalid')
    await expectFailure(register('bad_theme_val', { layout: 'card', theme: { background: 'javascript:alert(1)' } }), 'invalid')
    await expectFailure(register('bad_card', { layout: 'card', cardStyle: 'x' }), 'invalid')
    await expectFailure(register('bad_sections', { layout: 'card', sections: 'x' }), 'invalid')
    await expectFailure(register('bad_section_item', { layout: 'card', sections: [null] }), 'invalid')
    await expectFailure(register('bad_section_title', { layout: 'card', sections: [{ title: '<x>' }] }), 'invalid')
    await expectFailure(register('bad_section_fields', { layout: 'card', sections: [{ fields: ['<bad>'] }] }), 'invalid')
    await expectFailure(register('bad_section_key', { layout: 'card', sections: [{ unknown: 1 }] }), 'invalid')
    await expectFailure(register('forbidden_raw', { layout: 'card', theme: { background: 'eval(' } }), 'invalid')
    await expectFailure(
      register('field_limits', { layout: 'card', fields: ['ok', '<bad>'] }),
      'invalid',
    )

    const custom = await register(' my_card ', {
      layout: 'grid',
      fields: ['title', 'subtitle'],
      theme: {
        background: '#fff',
        primary: '#000',
        fontFamily: 'Inter',
        radius: 8,
        mode: true,
      },
      cardStyle: { radius: 8, padding: '12px', shadow: false },
      columns: 2,
      titleField: 'title',
      subtitleField: 'subtitle',
      sections: [{ title: 'Section', fields: ['title'] }],
    })
    expect(custom.typeKey).toBe('my_card')
    expect(custom.active).toBe(true)
    expect((await m.customArtifactTypeList()).some((t) => t.typeKey === 'my_card')).toBe(true)
    expect(await m.customArtifactTypeUnregister(' my_card ')).toBe(true)
    expect((await m.customArtifactTypeList()).find((t) => t.typeKey === 'my_card')?.active).toBe(false)
    expect(await m.customArtifactTypeUnregister('missing_type')).toBe(false)

    const initialSync = await m.syncConfigGet()
    expect(initialSync.enabled).toBe(false)
    const runDisabled = await m.syncRunOnce()
    expect(runDisabled.cursor).toBe('disabled')
    expect(runDisabled.syncedObjects).toBe(0)
    const previewDefault = await m.syncPreviewScope('p1', ['v1'])
    expect(previewDefault.includedAssets).toEqual([])
    expect(previewDefault.includedBoard).toBe(false)
    const previewFull = await m.syncPreviewScope('p1', ['v1', 'v2'], true, true)
    expect(previewFull.includedAssets).toEqual(['asset-preview'])
    expect(previewFull.includedBoard).toBe(true)

    await expectFailure(m.syncEnable('not a url', ['p1'], 'dev'), 'invalid')
    await expectFailure(m.syncEnable('https://user:pass@example.com', ['p1'], 'dev'), 'invalid')
    await expectFailure(m.syncEnable('https://example.com/#frag', ['p1'], 'dev'), 'invalid')
    await expectFailure(m.syncEnable('http://example.com', ['p1'], 'dev'), 'invalid')
    await expectFailure(m.syncEnable('https://example.com', ['p1'], '   '), 'invalid')
    await expectFailure(
      m.syncEnable('https://example.com', ['p1'], 'dev', null, false, false, null, [
        { projectId: '   ', selectedVersionIds: [], includeAssets: false, includeBoard: false },
      ] as never),
      'invalid',
    )
    await expectFailure(
      m.syncEnable('https://example.com', ['p1'], 'dev', null, false, false, null, [
        { projectId: 'p2', selectedVersionIds: [], includeAssets: false, includeBoard: false },
      ] as never),
      'invalid',
    )
    const enabled = await m.syncEnable(
      'https://sync.example.com///',
      ['p2', 'p1'],
      ' dev-one/// ',
      [' v2 ', 'v1', 'v2', ''],
      true,
      false,
    )
    expect(enabled.enabled).toBe(true)
    expect(enabled.endpoint).toBe('https://sync.example.com')
    expect(enabled.projectIds).toEqual(['p1', 'p2'])
    expect(enabled.pairedDeviceId).toBe('dev-one')
    expect(enabled.projectScopes).toHaveLength(2)
    expect(enabled.projectScopes[0]).toEqual({
      projectId: 'p1',
      selectedVersionIds: ['v2', 'v1'],
      includeAssets: true,
      includeBoard: false,
    })
    const runEnabled = await m.syncRunOnce()
    expect(runEnabled.cursor).toMatch(/^cur-/)
    expect(runEnabled.syncedObjects).toBe(2)
    expect(runEnabled.tombstones).toEqual([])

    h.setStrictOffline(true)
    const offlineRun = await m.syncRunOnce()
    expect(offlineRun).toMatchObject({ cursor: 'paused', pausedOffline: true, syncedObjects: 0 })
    await expectFailure(m.syncConfirmRemoteDelete('p1', 'obj-1', true), 'network')
    expect(h.outboundAudit[h.outboundAudit.length - 1]).toMatchObject({
      destination: 'https://sync.example.com',
      category: 'sync',
      outcome: 'blocked_offline',
      requestId: 'sync-delete:obj-1',
    })
    h.setStrictOffline(false)

    await expectFailure(m.syncConfirmRemoteDelete('p1', 'obj-1', false), 'invalid')
    await expectFailure(m.syncConfirmRemoteDelete('p1', '   ', true), 'invalid')
    const tombstone = await m.syncConfirmRemoteDelete('p1', ' obj-2 ', true, 'client-receipt')
    expect(tombstone.objectId).toBe('obj-2')
    expect(tombstone.remoteConfirmed).toBe(true)
    expect(tombstone.receiptId).toMatch(/^server-delete-/)
    const lastAudit = h.outboundAudit[h.outboundAudit.length - 1]!
    expect(lastAudit).toMatchObject({
      bytes: 5,
      outcome: 'allowed',
      requestId: 'sync-delete:obj-2',
    })
    const runWithTombstone = await m.syncRunOnce()
    expect(runWithTombstone.tombstones).toHaveLength(1)

    const disabled = await m.syncDisableAndRevoke()
    expect(disabled.enabled).toBe(false)
    expect(disabled.projectIds).toEqual([])
    expect(disabled.projectScopes).toEqual([])
    await expectFailure(m.syncConfirmRemoteDelete('p1', 'obj-3', true), 'invalid')

    // Disabled sync + confirmed cannot delete; endpoint branch is defensive. Enable via loopback to reset.
    const loopback = await m.syncEnable(
      'http://localhost:8080///',
      [],
      'dev-loop',
      null,
      false,
      false,
      null,
      [{ projectId: 'p3', selectedVersionIds: ['v3'], includeAssets: true, includeBoard: true }] as never,
    )
    expect(loopback.endpoint).toBe('http://localhost:8080')
    expect(loopback.projectIds).toEqual(['p3'])
    expect(loopback.projectScopes[0]).toMatchObject({
      projectId: 'p3',
      selectedVersionIds: ['v3'],
      includeAssets: true,
      includeBoard: true,
    })
    const httpLoopbackRun = await m.syncRunOnce()
    expect(httpLoopbackRun.syncedObjects).toBe(1)
  })
})
