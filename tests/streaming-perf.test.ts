import { afterEach, describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { ChatEvent, Conversation, Model, Provider } from '@/lib/contract'

// Minimal localStorage stub so store initializes cleanly under Bun's non-DOM test runner.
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

const ROOT = process.cwd()

function readSrc(...segments: string[]): string {
  return readFileSync(join(ROOT, ...segments), 'utf8').replace(/\r\n/g, '\n')
}

function makeConversation(id: string): Conversation {
  return {
    id,
    title: `会话 ${id}`,
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: 'perf-model-1',
    toolApprovalPolicy: 'allow',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1,
    updatedAt: 1,
  }
}

const TEST_PROVIDER: Provider = {
  id: 'perf-prov-1',
  presetId: null,
  name: 'Test Provider',
  protocol: 'openai-chat',
  baseUrl: 'https://example.invalid/v1',
  authMode: 'api-key',
  accountMeta: null,
  enabled: true,
  hasKey: true,
  createdAt: 1,
}

const TEST_MODEL: Model = {
  id: 'perf-model-1',
  providerId: TEST_PROVIDER.id,
  remoteId: 'test-model',
  name: 'Test Model',
}

describe('store rAF batching, flush ordering, adoption, and cross-conversation isolation', () => {
  const originalRaf = globalThis.requestAnimationFrame
  const originalCancelRaf = globalThis.cancelAnimationFrame

  afterEach(async () => {
    globalThis.requestAnimationFrame = originalRaf
    globalThis.cancelAnimationFrame = originalCancelRaf
    const { __setStoreApiForTest } = await import('@/state/store')
    __setStoreApiForTest(null)
  })

  it('batches 50 synchronous delta/reasoningDelta chunks into 1 notification per frame and preserves exact order', async () => {
    const store = await import('@/state/store')
    const rafQueue = new Map<number, FrameRequestCallback>()
    let nextRafId = 1
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      const id = nextRafId++
      rafQueue.set(id, cb)
      return id
    }) as typeof requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      rafQueue.delete(id)
    }) as typeof cancelAnimationFrame

    const flushFrame = () => {
      const pending = [...rafQueue.values()]
      rafQueue.clear()
      for (const cb of pending) cb(16.67)
    }

    const convId = `perf-batch-${Date.now()}`
    let capturedOnEvent: ((e: ChatEvent) => void) | null = null
    let resolveSend!: (res: { requestId: string; userMessageId: string; assistantMessageId: string }) => void
    const sendPromise = new Promise<{ requestId: string; userMessageId: string; assistantMessageId: string }>((r) => {
      resolveSend = r
    })

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(convId)],
      messageList: async () => [],
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatSend: (_cid, _mid, _content, _thinking, onEvent) => {
        capturedOnEvent = onEvent
        return sendPromise
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectConversation(convId)
    store.selectModel(TEST_MODEL.id)

    const sendCall = store.send('测试合帧')
    expect(capturedOnEvent).not.toBeNull()

    let notifyCount = 0
    const unsub = store.subscribeStore(() => {
      notifyCount += 1
    })

    // Emit 50 interleaved chunks synchronously in the same frame:
    // 20 reasoning -> 15 text -> 10 reasoning -> 5 text.
    let expectedText = ''
    for (let i = 0; i < 20; i += 1) {
      capturedOnEvent!({ type: 'reasoningDelta', text: `R${i}` })
    }
    for (let i = 0; i < 15; i += 1) {
      const t = `T${i}`
      expectedText += t
      capturedOnEvent!({ type: 'delta', text: t })
    }
    for (let i = 20; i < 30; i += 1) {
      capturedOnEvent!({ type: 'reasoningDelta', text: `R${i}` })
    }
    for (let i = 15; i < 20; i += 1) {
      const t = `T${i}`
      expectedText += t
      capturedOnEvent!({ type: 'delta', text: t })
    }

    // No synchronous store notification before the rAF tick.
    expect(notifyCount).toBe(0)
    expect(rafQueue.size).toBe(1)

    flushFrame()

    // All 50 chunks collapsed into exactly ONE notification.
    expect(notifyCount).toBe(1)
    const msgBeforeAdopt = store.getState().messages[convId]?.find((m) => m.role === 'assistant')
    expect(msgBeforeAdopt).toBeDefined()
    const tempAssistantId = msgBeforeAdopt!.id
    expect(msgBeforeAdopt!.content).toBe(expectedText)
    expect(msgBeforeAdopt!.blocks?.map((b) => b.type)).toEqual(['thinking', 'text', 'thinking', 'text'])
    expect(msgBeforeAdopt!.reasoningContent).toContain('\n\n')

    // Emit another buffered text chunk, then adopt() BEFORE rAF fires:
    // adopt() must flush buffered text before renaming local-* to real id, and preserve render key.
    capturedOnEvent!({ type: 'delta', text: '-before-adopt' })
    resolveSend({
      requestId: 'req-perf-1',
      userMessageId: 'real-u-perf-1',
      assistantMessageId: 'real-a-perf-1',
    })
    await sendCall

    const msgAfterAdopt = store.getState().messages[convId]?.find((m) => m.id === 'real-a-perf-1')
    expect(msgAfterAdopt).toBeDefined()
    expect(msgAfterAdopt!.content).toBe(`${expectedText}-before-adopt`)
    expect(store.getStableMessageKey('real-a-perf-1')).toBe(tempAssistantId)

    // Emit buffered text immediately followed by toolStatus and done BEFORE rAF fires:
    // buffered text must flush synchronously BEFORE toolStatus and done so block order stays exact.
    capturedOnEvent!({ type: 'delta', text: '-before-tool' })
    capturedOnEvent!({
      type: 'toolStatus',
      callId: 'call-order-1',
      toolName: 'web.search',
      status: 'running',
      summary: '正在检索',
      sideEffectCommitted: false,
      outcomeUncertain: false,
      artifactId: null,
      artifactVersionId: null,
      artifactTitle: null,
      artifactType: null,
      artifactOperation: null,
    })
    capturedOnEvent!({ type: 'delta', text: '-before-done' })
    capturedOnEvent!({ type: 'done' })

    const finalMsg = store.getState().messages[convId]?.find((m) => m.id === 'real-a-perf-1')
    expect(finalMsg?.status).toBe('done')
    expect(finalMsg?.content).toBe(`${expectedText}-before-adopt-before-tool-before-done`)
    expect(finalMsg?.blocks?.map((b) => b.type)).toEqual([
      'thinking',
      'text',
      'thinking',
      'text',
      'toolCall',
      'text',
    ])

    unsub()
  })

  it('isolates foreground selectors from background conversation streaming and clears buffers on conversation delete', async () => {
    const store = await import('@/state/store')
    const rafQueue = new Map<number, FrameRequestCallback>()
    let nextRafId = 1
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      const id = nextRafId++
      rafQueue.set(id, cb)
      return id
    }) as typeof requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      rafQueue.delete(id)
    }) as typeof cancelAnimationFrame

    const flushFrame = () => {
      const pending = [...rafQueue.values()]
      rafQueue.clear()
      for (const cb of pending) cb(16.67)
    }

    const fgId = `perf-fg-${Date.now()}`
    const bgId = `perf-bg-${Date.now()}`
    let bgOnEvent: ((e: ChatEvent) => void) | null = null

    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(bgId), makeConversation(fgId)],
      messageList: async () => [],
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationDelete: async () => {},
      chatCancel: async () => {},
      chatSend: (_cid, _mid, _content, _thinking, onEvent) => {
        bgOnEvent = onEvent
        return Promise.resolve({
          requestId: 'req-bg-1',
          userMessageId: 'u-bg-1',
          assistantMessageId: 'a-bg-1',
        })
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectConversation(bgId)
    store.selectModel(TEST_MODEL.id)
    await store.send('后台任务')
    expect(bgOnEvent).not.toBeNull()

    // Switch foreground to fgId while bgId keeps streaming.
    store.selectConversation(fgId)
    const beforeState = store.getState()
    const fgLiveIdBefore = store.selectActiveLiveId(beforeState)
    const fgLiveTpsBefore = store.selectActiveLiveTps(beforeState)
    const fgMessagesBefore = beforeState.messages[fgId]
    const inflightBefore = beforeState.inflight

    for (let i = 0; i < 10; i += 1) {
      bgOnEvent!({ type: 'delta', text: `bg-${i}` })
    }
    flushFrame()

    const afterState = store.getState()
    expect(Object.is(store.selectActiveLiveId(afterState), fgLiveIdBefore)).toBe(true)
    expect(Object.is(store.selectActiveLiveTps(afterState), fgLiveTpsBefore)).toBe(true)
    expect(afterState.messages[fgId]).toBe(fgMessagesBefore)
    // liveTps did not change in <250ms, so inflight object reference stays stable too.
    expect(afterState.inflight).toBe(inflightBefore)
    expect(afterState.messages[bgId]?.find((m) => m.id === 'a-bg-1')?.content).toContain('bg-9')

    // Queue more background deltas, then delete bgId before frame flushes: no error, no inflight leak, no resurrection.
    bgOnEvent!({ type: 'delta', text: '-after-delete' })
    await store.deleteConversation(bgId)
    expect(Object.values(store.getState().inflight).some((f) => f.conversationId === bgId)).toBe(false)
    flushFrame()
    expect(store.getState().messages[bgId]).toBeUndefined()
    expect(Object.values(store.getState().inflight).some((f) => f.conversationId === bgId)).toBe(false)
  })

  it('discards buffered deltas from a failed retry attempt before restoring the previous message', async () => {
    const store = await import('@/state/store')
    const rafQueue = new Map<number, FrameRequestCallback>()
    let nextRafId = 1
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      const id = nextRafId++
      rafQueue.set(id, cb)
      return id
    }) as typeof requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      rafQueue.delete(id)
    }) as typeof cancelAnimationFrame

    const convId = `perf-retry-${Date.now()}`
    const existingAssistant = {
      id: 'real-a-retry-1',
      conversationId: convId,
      role: 'assistant' as const,
      content: '原始历史回复内容',
      reasoningContent: '原始历史思考',
      status: 'cancelled' as const,
      modelId: TEST_MODEL.id,
      usage: null,
      error: null,
      toolCalls: [],
      blocks: [
        { type: 'thinking' as const, text: '原始历史思考' },
        { type: 'text' as const, text: '原始历史回复内容' },
      ],
      sources: [],
      createdAt: 2,
    }

    let loadCount = 0
    store.__setStoreApiForTest({
      conversationList: async () => [makeConversation(convId)],
      messageList: async () => {
        loadCount += 1
        return [
          {
            id: 'real-u-retry-1',
            conversationId: convId,
            role: 'user',
            content: '请重试',
            reasoningContent: null,
            status: 'done',
            modelId: null,
            usage: null,
            error: null,
            toolCalls: [],
            blocks: [],
            sources: [],
            createdAt: 1,
          },
          loadCount === 1
            ? existingAssistant
            : { ...existingAssistant, status: 'streaming', content: '', reasoningContent: null, blocks: [] },
        ]
      },
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatRetry: async (_aid, _mid, _thinking, onEvent) => {
        // Emit partial deltas into the rAF buffer, then fail before adopt().
        onEvent({ type: 'reasoningDelta', text: '失败尝试思考碎片' })
        onEvent({ type: 'delta', text: '失败尝试正文碎片' })
        throw { kind: 'network', message: '连接重置' }
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectConversation(convId)
    store.selectModel(TEST_MODEL.id)
    if (!store.getState().messages[convId]?.length) {
      await store.loadMessages(convId)
    }
    expect(store.getState().messages[convId]?.find((m) => m.id === existingAssistant.id)?.content).toBe(
      '原始历史回复内容',
    )

    await store.retry(convId, existingAssistant.id)

    // Flush any remaining scheduled rAF ticks to ensure failed chunks never leak later either.
    for (const cb of [...rafQueue.values()]) cb(16.67)
    rafQueue.clear()

    const restored = store.getState().messages[convId]?.find((m) => m.id === existingAssistant.id)
    expect(restored?.status).toBe('error')
    expect(restored?.error?.message).toBe('连接重置')
    expect(restored?.content).toBe('原始历史回复内容')
    expect(restored?.reasoningContent).toBe('原始历史思考')
    expect(restored?.blocks).toEqual(existingAssistant.blocks)
    expect(store.getState().inflight[existingAssistant.id]).toBeUndefined()
  })
})

describe('rendering performance & window-resize source invariants', () => {
  const app = readSrc('src', 'App.tsx')
  const chatPane = readSrc('src', 'features', 'chat', 'chat-pane.tsx')
  const titlebar = readSrc('src', 'components', 'layout', 'titlebar.tsx')
  const echarts = readSrc('src', 'features', 'artifact', 'echarts-renderer.tsx')
  const css = readSrc('src', 'styles', 'globals.css')

  it('memoizes MessageItem and ThinkingBlock and avoids inline MarkdownView closures', () => {
    expect(chatPane).toContain('const MessageItem = memo(function MessageItem(')
    expect(chatPane).toContain('const ThinkingBlock = memo(function ThinkingBlock(')
    expect(chatPane).toContain('key={getStableMessageKey(m.id)}')
    expect(chatPane).toContain('const handleOpenSource = useCallback(')
    expect(chatPane).toContain('onOpenSource={onOpenSources ? handleOpenSource : undefined}')
    expect(chatPane).not.toContain('onOpenSource={onOpenSources ? (label) => onOpenSources(boundSources, label) : undefined}')
  })

  it('uses fine-grained inflight selectors and keeps rollback/edit callbacks decoupled from messages', () => {
    expect(chatPane).toContain('const liveId = useStore(selectActiveLiveId)')
    expect(chatPane).toContain('const liveTps = useStore(selectActiveLiveTps)')
    expect(chatPane).not.toContain('const inflight = useStore((s) => s.inflight)')
    expect(chatPane).toContain('editingDraft={isRowEditing ? editingDraft : \'\'}')
    expect(chatPane).toContain('editingError={isRowEditing ? editingError : null}')
    expect(chatPane).toContain('computeUserMessageTruncationImpact(messagesRef.current, message.id)')
  })

  it('keeps ChatPane mounted via CSS hidden during artifact fullscreen and synchronously restores outer and thinking scroll state', () => {
    expect(app).toContain("showPanel && expanded\n                      ? 'hidden'")
    expect(app).not.toContain('{(!showPanel || !expanded) && (')
    expect(app).toContain('const activeArtifactContext = useMemo<ActiveArtifactContext | null>(')
    expect(app).toContain('const handleOpenSources = useCallback(')
    expect(app).toContain('const handleClearHighlightMessage = useCallback(')
    expect(app).toContain('if (isResizing) return\n    localStorage.setItem(SPLIT_STORAGE_KEY')
    expect(chatPane).toContain('if (!el || el.clientHeight === 0) return')
    expect(chatPane).toContain('outerWasHiddenRef.current = true')

    // Outer ChatPane ResizeObserver must restore synchronously on unhide BEFORE scheduling outerResizeRafRef.
    const unhideIdx = chatPane.indexOf('if (outerWasHiddenRef.current) {')
    const outerRafIdx = chatPane.indexOf('outerResizeRafRef.current = requestAnimationFrame(', unhideIdx)
    expect(unhideIdx).toBeGreaterThan(-1)
    expect(outerRafIdx).toBeGreaterThan(unhideIdx)
    const unhideBlock = chatPane.slice(unhideIdx, outerRafIdx)
    expect(unhideBlock).toContain('pinOuterToBottom(el)')
    expect(unhideBlock).toContain('outerProgrammaticScrollTopRef.current = applied')

    // Inner ThinkingBlock must track hidden state and synchronously resync scrollTop & refs on unhide.
    const thinkingStart = chatPane.indexOf('const ThinkingBlock = memo(')
    const thinkingSrc = chatPane.slice(thinkingStart)
    expect(thinkingSrc).toContain('const wasHiddenRef = useRef(false)')
    expect(thinkingSrc).toContain('wasHiddenRef.current = true')
    expect(thinkingSrc).toContain('if (wasHiddenRef.current) {')
    expect(thinkingSrc).toContain('pinToBottom(el)')
    expect(thinkingSrc).toContain('programmaticScrollTopRef.current = applied')
  })

  it('throttles titlebar onResized and ECharts ResizeObserver with requestAnimationFrame', () => {
    expect(titlebar).toContain('resizeRaf = requestAnimationFrame(')
    expect(titlebar).toContain('cancelAnimationFrame(resizeRaf)')
    expect(titlebar).toContain('setMaximized((prev) => (prev === m ? prev : m))')
    expect(echarts).toContain('resizeRaf = requestAnimationFrame(')
    expect(echarts).toContain('cancelAnimationFrame(resizeRaf)')
  })

  it('adds composer containment hints while preserving scroll-fade mask classes', () => {
    expect(css).toContain('contain: layout style;')
    expect(css).toContain('.scroll-fade-top {')
    expect(css).toContain('.scroll-fade-y {')
  })
})
