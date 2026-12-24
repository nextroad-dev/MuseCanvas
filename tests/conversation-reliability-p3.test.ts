import { afterEach, describe, expect, it } from 'bun:test'
import type {
  ChatEvent,
  Conversation,
  Message,
  MessageCursor,
  MessagePage,
  Model,
  Provider,
  SourceBindingView,
} from '@/lib/contract'

if (typeof globalThis.localStorage === 'undefined') {
  const map = new Map<string, string>()
  globalThis.localStorage = {
    get length() {
      return map.size
    },
    clear: () => map.clear(),
    getItem: (k: string) => map.get(k) ?? null,
    key: (i: number) => [...map.keys()][i] ?? null,
    removeItem: (k: string) => {
      map.delete(k)
    },
    setItem: (k: string, v: string) => {
      map.set(k, v)
    },
  } as Storage
}

function makeConversation(id: string): Conversation {
  return {
    id,
    title: `Conv ${id}`,
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: 'p3-model-1',
    toolApprovalPolicy: 'allow',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 1000,
  }
}

const TEST_PROVIDER: Provider = {
  id: 'p3-prov',
  presetId: null,
  name: 'P3 Provider',
  protocol: 'openai-chat',
  baseUrl: 'https://example.invalid/v1',
  authMode: 'api-key',
  accountMeta: null,
  enabled: true,
  hasKey: true,
  createdAt: 1,
}

const TEST_MODEL: Model = {
  id: 'p3-model-1',
  providerId: TEST_PROVIDER.id,
  remoteId: 'p3-model',
  name: 'P3 Model',
}

function buildDataset(cid: string, count: number, tieGroupSize = 1): Message[] {
  const out: Message[] = []
  for (let i = 0; i < count; i++) {
    const id = `${cid}-m-${String(i).padStart(5, '0')}`
    const ts = 10_000 + Math.floor(i / tieGroupSize) * 1000
    const isAsst = i % 2 === 1
    out.push({
      id,
      conversationId: cid,
      role: isAsst ? 'assistant' : 'user',
      content: isAsst ? `Reply #${i} [A1]` : `Prompt #${i}`,
      reasoningContent: null,
      status: 'done',
      modelId: isAsst ? TEST_MODEL.id : null,
      usage: null,
      error: null,
      toolCalls: [],
      blocks: [],
      sources: [],
      attachments: [],
      createdAt: ts,
    })
  }
  return out
}

function compareMsg(a: Pick<Message, 'createdAt' | 'id'>, b: Pick<Message, 'createdAt' | 'id'>): number {
  if (a.createdAt !== b.createdAt) return a.createdAt - b.createdAt
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0
}

function servePage(
  all: Message[],
  before: MessageCursor | null | undefined,
  after: MessageCursor | null | undefined,
  limit: number | null | undefined,
): MessagePage {
  const sorted = [...all].sort(compareMsg)
  const pageSize = Math.min(Math.max(limit ?? 100, 1), 500)
  if (after) {
    const filtered = sorted.filter(
      (m) => m.createdAt > after.createdAt || (m.createdAt === after.createdAt && m.id > after.id),
    )
    const hasNewer = filtered.length > pageSize
    const slice = filtered.slice(0, pageSize)
    return {
      messages: slice,
      hasOlder: true,
      hasNewer,
      oldestCursor: slice.length > 0 ? { createdAt: slice[0].createdAt, id: slice[0].id } : null,
      newestCursor: slice.length > 0 ? { createdAt: slice[slice.length - 1].createdAt, id: slice[slice.length - 1].id } : null,
    }
  }
  const filtered = before
    ? sorted.filter(
        (m) => m.createdAt < before.createdAt || (m.createdAt === before.createdAt && m.id < before.id),
      )
    : sorted
  const hasOlder = filtered.length > pageSize
  const slice = hasOlder ? filtered.slice(filtered.length - pageSize) : filtered
  return {
    messages: slice,
    hasOlder,
    hasNewer: Boolean(before),
    oldestCursor: slice.length > 0 ? { createdAt: slice[0].createdAt, id: slice[0].id } : null,
    newestCursor: slice.length > 0 ? { createdAt: slice[slice.length - 1].createdAt, id: slice[slice.length - 1].id } : null,
  }
}

function serveAround(
  all: Message[],
  targetId: string,
  beforeLimit: number | null | undefined,
  afterLimit: number | null | undefined,
): MessagePage {
  const sorted = [...all].sort(compareMsg)
  const idx = sorted.findIndex((m) => m.id === targetId)
  if (idx === -1) {
    throw { kind: 'notFound', message: '目标消息不存在或已被删除' }
  }
  const b = beforeLimit ?? 50
  const a = afterLimit ?? 50
  const start = Math.max(0, idx - b)
  const end = Math.min(sorted.length, idx + 1 + a)
  const slice = sorted.slice(start, end)
  return {
    messages: slice,
    hasOlder: start > 0,
    hasNewer: end < sorted.length,
    oldestCursor: slice.length > 0 ? { createdAt: slice[0].createdAt, id: slice[0].id } : null,
    newestCursor: slice.length > 0 ? { createdAt: slice[slice.length - 1].createdAt, id: slice[slice.length - 1].id } : null,
  }
}

describe('Phase 3: cursor pagination, jump-to-message, streaming & history edits (US6)', () => {
  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
  })

  it('US6.1: loads at most 100 latest messages initially, walks all pages across identical timestamps with zero duplicates/gaps, and blocks concurrent duplicate older loads', async () => {
    const store = await import('@/state/store')
    const cid = 'p3-ties-250'
    // 250 messages with groups of 10 sharing the exact same createdAt!
    const db = buildDataset(cid, 250, 10)
    let pageCalls = 0
    const sourceBatchSizes: number[] = []
    let releaseSlowOlder: (() => void) | null = null

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      messageListPage: async (_cid, before, after, limit) => {
        pageCalls += 1
        if (before && pageCalls === 2) {
          await new Promise<void>((r) => {
            releaseSlowOlder = r
          })
        }
        return servePage(db, before, after, limit)
      },
      sourcesForMessages: async (_cid, ids) => {
        sourceBatchSizes.push(ids.length)
        return {}
      },
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })

    await store.loadConversations()

    // Initial load fetches at most 100 latest messages (150..249)
    expect(store.getState().messages[cid]).toHaveLength(100)
    expect(store.getState().messages[cid]?.[0]?.id).toBe(`${cid}-m-00150`)
    expect(store.getState().messages[cid]?.[99]?.id).toBe(`${cid}-m-00249`)
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(true)
    expect(store.getState().messagePagination[cid]?.hasNewer).toBe(false)
    // Only cite candidates from the 100 loaded messages (50 assistant messages) queried!
    expect(sourceBatchSizes).toEqual([50])

    // Concurrent duplicate loadOlderMessages must be deduplicated into 1 IPC call
    const p1 = store.loadOlderMessages(cid)
    const p2 = store.loadOlderMessages(cid)
    expect(pageCalls).toBe(2)
    releaseSlowOlder!()
    const [added1, added2] = await Promise.all([p1, p2])
    expect(added1).toBe(100)
    expect(added2).toBe(0)
    expect(store.getState().messages[cid]).toHaveLength(200)
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(true)

    // Load final older page (remaining 50 messages)
    const added3 = await store.loadOlderMessages(cid)
    expect(added3).toBe(50)
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(false)

    // Keep a bounded contiguous window, then recover the evicted tail by cursor.
    const oldestWindow = store.getState().messages[cid] ?? []
    expect(oldestWindow.map((m) => m.id)).toEqual(db.slice(0, 240).map((m) => m.id))
    expect(store.getState().messagePagination[cid]?.hasNewer).toBe(true)
    await store.loadNewerMessages(cid)
    const latestWindow = store.getState().messages[cid] ?? []
    expect(latestWindow.map((m) => m.id)).toEqual(db.slice(10).map((m) => m.id))
    expect(new Set([...oldestWindow, ...latestWindow].map((m) => m.id)).size).toBe(250)
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(true)
  })

  it('US6.2: paging upward while streaming or receiving new messages preserves live stream and causes zero duplicates or omissions', async () => {
    const store = await import('@/state/store')
    const cid = 'p3-stream-page'
    const db = buildDataset(cid, 180, 1)
    let onEvent: ((e: ChatEvent) => void) | null = null

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      messageListPage: async (_cid, before, after, limit) => servePage(db, before, after, limit),
      sourcesForMessages: async () => ({}),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatSend: (_cid, _mid, content, _thinking, cb) => {
        onEvent = cb
        const uId = `${cid}-m-00180`
        const aId = `${cid}-m-00181`
        const baseTs = db[db.length - 1].createdAt + 1000
        db.push(
          {
            id: uId, conversationId: cid, role: 'user', content, reasoningContent: null,
            status: 'done', modelId: null, usage: null, error: null, toolCalls: [], blocks: [], sources: [], attachments: [],
            createdAt: baseTs,
          },
          {
            id: aId, conversationId: cid, role: 'assistant', content: 'Streamed final text', reasoningContent: null,
            status: 'done', modelId: TEST_MODEL.id, usage: null, error: null, toolCalls: [], blocks: [], sources: [], attachments: [],
            createdAt: baseTs + 1,
          },
        )
        return Promise.resolve({ requestId: 'req-p3-1', userMessageId: uId, assistantMessageId: aId })
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectModel(TEST_MODEL.id)
    expect(store.getState().messages[cid]).toHaveLength(100)

    // Start streaming a new turn
    await store.send('一边流式生成一边翻页')
    expect(onEvent).not.toBeNull()
    onEvent!({ type: 'delta', text: '正在输出中…' })

    // User scrolls up and loads older 80 messages DURING live streaming!
    const added = await store.loadOlderMessages(cid)
    expect(added).toBe(80)
    // Total visible: 180 persisted + 2 newly sent/streaming = 182, no duplicates!
    const midStreamList = store.getState().messages[cid]!
    expect(midStreamList).toHaveLength(182)
    expect(new Set(midStreamList.map((m) => m.id)).size).toBe(182)

    // Stream finishes and refreshes latest tail: MUST preserve the 80 older messages already loaded!
    onEvent!({ type: 'delta', text: '完成。' })
    onEvent!({ type: 'done' })
    await Promise.resolve()
    await Promise.resolve()
    await Promise.resolve()

    const afterDoneList = store.getState().messages[cid]!
    expect(afterDoneList).toHaveLength(182)
    expect(afterDoneList[0]?.id).toBe(`${cid}-m-00000`)
    expect(afterDoneList[181]?.id).toBe(`${cid}-m-00181`)
  })

  it('US6.3: jumpToMessage loads only focused window for unloaded target, supports bidirectional paging, handles deleted target, and snaps to tail on send', async () => {
    const store = await import('@/state/store')
    const cid = 'p3-jump-500'
    const db = buildDataset(cid, 500, 1)
    let aroundCalls = 0
    let pageCalls = 0

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      messageListPage: async (_cid, before, after, limit) => {
        pageCalls += 1
        return servePage(db, before, after, limit)
      },
      messageListAround: async (_cid, targetId, b, a) => {
        aroundCalls += 1
        return serveAround(db, targetId, b, a)
      },
      sourcesForMessages: async () => ({}),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatSend: (_cid, _mid, content, _thinking, cb) => {
        const uId = `${cid}-m-00500`
        const aId = `${cid}-m-00501`
        const ts = db[db.length - 1].createdAt + 1000
        db.push(
          {
            id: uId, conversationId: cid, role: 'user', content, reasoningContent: null,
            status: 'done', modelId: null, usage: null, error: null, toolCalls: [], blocks: [], sources: [], attachments: [],
            createdAt: ts,
          },
          {
            id: aId, conversationId: cid, role: 'assistant', content: 'Tail reply', reasoningContent: null,
            status: 'done', modelId: TEST_MODEL.id, usage: null, error: null, toolCalls: [], blocks: [], sources: [], attachments: [],
            createdAt: ts + 1,
          },
        )
        queueMicrotask(() => cb({ type: 'done' }))
        return Promise.resolve({ requestId: 'req-jump-send', userMessageId: uId, assistantMessageId: aId })
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectModel(TEST_MODEL.id)
    expect(store.getState().messages[cid]).toHaveLength(100) // 400..499

    // Jump to an already-loaded message -> 0 server calls
    const localHit = await store.jumpToMessage(cid, `${cid}-m-00450`)
    expect(localHit).toEqual({ found: true, loadedFromServer: false })
    expect(aroundCalls).toBe(0)

    // Jump to an unloaded old message (#120) -> loads focused window [70..170] (101 msgs), NOT all 500!
    const remoteHit = await store.jumpToMessage(cid, `${cid}-m-00120`, 50, 50)
    expect(remoteHit.found).toBe(true)
    expect(remoteHit.loadedFromServer).toBe(true)
    expect(aroundCalls).toBe(1)
    expect(store.getState().messages[cid]).toHaveLength(101)
    expect(store.getState().messages[cid]?.[0]?.id).toBe(`${cid}-m-00070`)
    expect(store.getState().messages[cid]?.[100]?.id).toBe(`${cid}-m-00170`)
    expect(store.getState().messagePagination[cid]?.hasOlder).toBe(true)
    expect(store.getState().messagePagination[cid]?.hasNewer).toBe(true)
    expect(store.getState().messagePagination[cid]?.detachedFromTail).toBe(true)

    // Can page both older and newer from the jumped window
    const olderAdded = await store.loadOlderMessages(cid, 50)
    expect(olderAdded).toBe(50)
    expect(store.getState().messages[cid]?.[0]?.id).toBe(`${cid}-m-00020`)

    const newerAdded = await store.loadNewerMessages(cid, 50)
    expect(newerAdded).toBe(50)
    expect(store.getState().messages[cid]?.at(-1)?.id).toBe(`${cid}-m-00220`)
    expect(store.getState().messagePagination[cid]?.hasNewer).toBe(true)

    // Jumping to a deleted message returns found:false without wiping current messages
    const deletedRes = await store.jumpToMessage(cid, 'deleted-msg-id')
    expect(deletedRes.found).toBe(false)
    expect(deletedRes.error?.kind).toBe('notFound')
    expect(store.getState().messages[cid]?.length).toBe(201)

    // Sending a new message while detached in history snaps back to live tail first!
    const pageCallsBeforeSend = pageCalls
    const sent = await store.send('从历史窗口发送新消息')
    expect(sent).toBe(true)
    expect(pageCalls).toBeGreaterThan(pageCallsBeforeSend)
    expect(store.getState().messagePagination[cid]?.detachedFromTail).toBe(false)
    expect(store.getState().messages[cid]?.some((m) => m.id === `${cid}-m-00499`)).toBe(true)
    expect(store.getState().messages[cid]?.some((m) => m.id === `${cid}-m-00500`)).toBe(true)
  })

  it('US6.4: edit-resend and rollback on an old message in a paginated window cleanly reset hasNewer/detachedFromTail', async () => {
    const store = await import('@/state/store')
    const cid = 'p3-edit-hist'
    let db = buildDataset(cid, 300, 1)

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      messageListPage: async (_cid, before, after, limit) => servePage(db, before, after, limit),
      messageListAround: async (_cid, targetId, b, a) => serveAround(db, targetId, b, a),
      sourcesForMessages: async () => ({}),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatEditResend: (_cid, userMessageId, newContent, _mid, _th, cb) => {
        const idx = db.findIndex((m) => m.id === userMessageId)
        db = db.slice(0, idx + 1)
        db[idx] = { ...db[idx], content: newContent }
        const newAsst: Message = {
          id: `${cid}-m-edited-asst`,
          conversationId: cid,
          role: 'assistant',
          content: 'Regenerated answer',
          reasoningContent: null,
          status: 'done',
          modelId: TEST_MODEL.id,
          usage: null,
          error: null,
          toolCalls: [],
          blocks: [],
          sources: [],
          attachments: [],
          createdAt: db[idx].createdAt + 1,
        }
        db.push(newAsst)
        queueMicrotask(() => cb({ type: 'done' }))
        return Promise.resolve({
          requestId: 'req-edit-1',
          userMessageId,
          assistantMessageId: newAsst.id,
        })
      },
      chatRollback: async (_cid, userMessageId) => {
        const idx = db.findIndex((m) => m.id === userMessageId)
        const removed = db.slice(idx).map((m) => m.id)
        const target = db[idx]
        db = db.slice(0, idx)
        return {
          conversationId: cid,
          removedMessageIds: removed,
          restoredContent: target.content,
          restoredSources: [],
          restoredAttachments: [],
          restoredEditTarget: null,
          cancelledProposalCount: 0,
        }
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectModel(TEST_MODEL.id)

    // Jump back to user message #100 (even index -> user role)
    const hit = await store.jumpToMessage(cid, `${cid}-m-00100`, 20, 20)
    expect(hit.found).toBe(true)
    expect(store.getState().messagePagination[cid]?.hasNewer).toBe(true)

    // Edit & resend message #100 -> truncates everything after #100, clears hasNewer/detachedFromTail!
    await store.editAndResendUserMessage(cid, `${cid}-m-00100`, '修改后的第 100 条问题')
    await Promise.resolve()
    await Promise.resolve()

    expect(store.getState().messagePagination[cid]?.hasNewer).toBe(false)
    expect(store.getState().messagePagination[cid]?.detachedFromTail).toBe(false)
    const editedUser = store.getState().messages[cid]?.find((m) => m.id === `${cid}-m-00100`)
    expect(editedUser?.content).toBe('修改后的第 100 条问题')
    expect(store.getState().messages[cid]?.at(-1)?.id).toBe(`${cid}-m-edited-asst`)

    // Rollback message #100 -> resets window cleanly to [0..99]
    const rb = await store.rollbackUserMessage(cid, `${cid}-m-00100`)
    await Promise.resolve()
    await Promise.resolve()
    expect(rb.restoredContent).toBe('修改后的第 100 条问题')
    expect(store.getState().messages[cid]?.some((m) => m.id === `${cid}-m-00100`)).toBe(false)
    expect(store.getState().messages[cid]?.at(-1)?.id).toBe(`${cid}-m-00099`)
  })

  it('US6.5 (audit): concurrent source batches for disjoint pages (tail + older) do not cancel each other', async () => {
    const store = await import('@/state/store')
    const cid = 'p3-disjoint-src'
    const db = buildDataset(cid, 200, 1)
    let resolveTailSources!: (v: Record<string, SourceBindingView[]>) => void
    let resolveOlderSources!: (v: Record<string, SourceBindingView[]>) => void
    let callNum = 0

    const makeView = (mid: string): SourceBindingView => ({
      bindingId: `b-${mid}`,
      localLabel: 'A1',
      labelGroup: 'manual',
      position: 0,
      anchor: null,
      verificationStatus: 'verified',
      snapshot: {
        id: `s-${mid}`, kind: 'web', title: mid, safeUrl: `https://example.invalid/${mid}`,
        canonicalUrl: `https://example.invalid/${mid}`, domain: 'example.invalid', retrievedAt: 1,
        publishedAt: null, providerId: null, providerDisplayName: null, providerKind: null,
        batchId: null, runId: null, queryText: null, snippet: 'ok', snippetBasis: 'searchSnippet',
        supportsFacts: true, assetId: null, assetSha256: null, assetName: null, locator: null,
        warnings: [], duplicateOfSourceId: null, republicationOfSourceId: null, createdAt: 1,
      },
    })

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      messageListPage: async (_cid, before, after, limit) => servePage(db, before, after, limit),
      sourcesForMessages: () => {
        callNum += 1
        return new Promise((resolve) => {
          if (callNum === 1) resolveTailSources = resolve
          else resolveOlderSources = resolve
        })
      },
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })

    // Start initial tail load (messages 100..199); its source fetch stays pending
    const tailLoad = store.loadMessages(cid)
    await Promise.resolve()
    await Promise.resolve()

    // While tail sources are STILL pending, load older page (messages 0..99)
    await store.loadOlderMessages(cid)
    expect(callNum).toBe(2)

    // Older sources resolve first, then tail sources resolve second — BOTH must survive!
    resolveOlderSources({ [`${cid}-m-00001`]: [makeView(`${cid}-m-00001`)] })
    resolveTailSources({ [`${cid}-m-00199`]: [makeView(`${cid}-m-00199`)] })
    await tailLoad
    await Promise.resolve()
    await Promise.resolve()

    expect(store.getState().messageSources[`${cid}-m-00001`]?.[0]?.localLabel).toBe('A1')
    expect(store.getState().messageSources[`${cid}-m-00199`]?.[0]?.localLabel).toBe('A1')
  })
})
