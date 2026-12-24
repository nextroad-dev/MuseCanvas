import { afterEach, describe, expect, it } from 'bun:test'
import type { Conversation, Message, SourceBindingView } from '@/lib/contract'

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
    preferredModelId: null,
    toolApprovalPolicy: 'allow',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 1000,
  }
}

function makeCitedMessage(id: string, conversationId: string, idx: number): Message {
  return {
    id,
    conversationId,
    role: 'assistant',
    content: `结论 #${idx} [A1]`,
    reasoningContent: null,
    status: 'done',
    modelId: 'm1',
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    attachments: [],
    createdAt: 1000 + idx,
  }
}

function makeSource(mid: string, label = 'A1'): SourceBindingView {
  return {
    bindingId: `b-${mid}-${label}`,
    localLabel: label,
    labelGroup: 'manual',
    position: 0,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: `snap-${mid}`,
      kind: 'web',
      title: `Ref for ${mid}`,
      safeUrl: `https://example.invalid/${mid}`,
      canonicalUrl: `https://example.invalid/${mid}`,
      domain: 'example.invalid',
      retrievedAt: 1000,
      publishedAt: null,
      providerId: 'sp1',
      providerDisplayName: 'Search',
      providerKind: null,
      batchId: null,
      runId: null,
      queryText: 'q',
      snippet: 'evidence',
      snippetBasis: 'searchSnippet',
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
  }
}

describe('Phase 2: batched citation sources IPC & error resilience (US4-US5)', () => {
  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
  })

  it('US4.1: batches only retained cited messages in groups of at most 100, including oversized legacy responses', async () => {
    const store = await import('@/state/store')
    const cases = [
      { count: 0, expectedCalls: 0 },
      { count: 10, expectedCalls: 1 },
      { count: 100, expectedCalls: 1 },
      { count: 200, expectedCalls: 2 },
      { count: 1000, expectedCalls: 3 },
    ]

    for (const tc of cases) {
      const cid = `p2-batch-${tc.count}`
      const msgs = Array.from({ length: tc.count }, (_, i) => makeCitedMessage(`${cid}-m-${i}`, cid, i))
      const batchesReceived: string[][] = []
      let singleCallCount = 0

      store.__setStoreApiForTest({
        conversationList: async () => [makeConversation(cid)],
        messageList: async () => msgs,
        sourcesForMessage: async () => {
          singleCallCount += 1
          return []
        },
        sourcesForMessages: async (_cid, ids) => {
          batchesReceived.push([...ids])
          const res: Record<string, SourceBindingView[]> = {}
          for (const id of ids) res[id] = [makeSource(id)]
          return res
        },
        memoryProposalList: async () => [],
        taskProgressList: async () => [],
      })

      await store.loadMessages(cid)

      expect(singleCallCount).toBe(0)
      expect(batchesReceived.length).toBe(tc.expectedCalls)
      for (const b of batchesReceived) {
        expect(b.length).toBeLessThanOrEqual(store.SOURCES_BATCH_SIZE)
      }
      if (tc.count > 0) {
        const retained = store.getState().messages[cid] ?? []
        expect(retained.length).toBeLessThanOrEqual(240)
        expect(store.getState().messageSources[retained[0]!.id]?.[0]?.localLabel).toBe('A1')
        if (tc.count > 240) expect(store.getState().messageSources[cid + '-m-0']).toBeUndefined()
        expect(store.getState().messageSources[`${cid}-m-${tc.count - 1}`]?.[0]?.localLabel).toBe('A1')
      }
    }
  })

  it('US4.2: partial batch failure preserves succeeded batches, records failed IDs, retries only failed IDs, and empty result clears stale sources', async () => {
    const store = await import('@/state/store')
    const cid = 'p2-partial-fail'
    const msgs = Array.from({ length: 150 }, (_, i) => makeCitedMessage(`${cid}-m-${i}`, cid, i))
    let callIdx = 0
    const seenBatches: string[][] = []

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      messageList: async () => msgs,
      sourcesForMessages: async (_cid, ids) => {
        callIdx += 1
        seenBatches.push([...ids])
        if (callIdx === 2) {
          throw { kind: 'internal', message: 'batch 2 sqlite busy' }
        }
        const out: Record<string, SourceBindingView[]> = {}
        for (const id of ids) out[id] = [makeSource(id)]
        return out
      },
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })

    await store.loadMessages(cid)

    // Batch 1 (100 msgs) succeeded and MUST remain cached; Batch 2 (50 msgs) failed and is recorded for retry
    expect(seenBatches).toHaveLength(2)
    expect(store.getState().messageSources[`${cid}-m-0`]).toHaveLength(1)
    expect(store.getState().messageSources[`${cid}-m-99`]).toHaveLength(1)
    expect(store.getState().messageSources[`${cid}-m-100`]).toBeUndefined()
    expect(store.getState().sourceLoadErrors[cid]?.error.message).toBe('batch 2 sqlite busy')
    expect(store.getState().sourceLoadErrors[cid]?.failedMessageIds).toHaveLength(50)

    // Retry ONLY failed 50 IDs (1 single IPC call!)
    seenBatches.length = 0
    await store.retryLoadMessageSources(cid)
    expect(seenBatches).toHaveLength(1)
    expect(seenBatches[0]).toHaveLength(50)
    expect(store.getState().sourceLoadErrors[cid]).toBeNull()
    expect(store.getState().messageSources[`${cid}-m-100`]).toHaveLength(1)
    expect(store.getState().messageSources[`${cid}-m-149`]).toHaveLength(1)

    // Reloading where backend returns empty for a previously cached message MUST clear stale source cache
    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      messageList: async () => [msgs[0]],
      sourcesForMessages: async () => ({}),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })
    await store.loadMessages(cid)
    expect(store.getState().messageSources[`${cid}-m-0`]).toBeUndefined()
  })

  it('US5: failed message/attachment reload preserves already-displayed messages and surfaces retryable error', async () => {
    const store = await import('@/state/store')
    const cid = 'p2-att-err'
    const existing = [makeCitedMessage(`${cid}-m-1`, cid, 1)]
    let failNow = false

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(cid)],
      messageList: async () => {
        if (failNow) throw { kind: 'internal', message: 'attachment query failed' }
        return existing
      },
      sourcesForMessages: async () => ({}),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })

    await store.loadConversations()
    expect(store.getState().messages[cid]).toHaveLength(1)
    expect(store.getState().messageLoadErrors[cid]).toBeFalsy()

    // Trigger reload failure (e.g. DB attachment error)
    failNow = true
    await store.loadMessages(cid)

    // Previously displayed messages MUST remain intact, and error is surfaced for retry
    expect(store.getState().messages[cid]).toHaveLength(1)
    expect(store.getState().messageLoadErrors[cid]?.message).toBe('attachment query failed')

    // Retry succeeds and clears the error
    failNow = false
    await store.loadMessages(cid)
    expect(store.getState().messageLoadErrors[cid]).toBeNull()
  })
})
