import { afterEach, beforeEach, describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { Conversation, Message, Model, Provider, ToolApprovalPolicy } from '@/lib/contract'
import { resolveSidebarScrollTarget } from '@/features/sidebar/sidebar-helpers'

function createMemoryStorage(): Storage {
  const map = new Map<string, string>()
  return {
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

if (typeof globalThis.localStorage === 'undefined') {
  globalThis.localStorage = createMemoryStorage()
}

const TEST_PROVIDER: Provider = {
  id: 'prov-policy',
  name: 'Policy Provider',
  protocol: 'openaiResponses',
  baseUrl: 'https://example.invalid/v1',
  authMode: 'apiKey',
  presetId: null,
  enabled: true,
  hasKey: true,
  createdAt: 1000,
  updatedAt: 1000,
}

const TEST_MODEL: Model = {
  id: 'prov-policy-m1',
  providerId: TEST_PROVIDER.id,
  name: 'Policy Model',
  remoteId: 'policy-model',
  contextWindow: 128_000,
  supportsTools: true,
  supportsVision: false,
  supportsThinking: false,
  createdAt: 1000,
}

function makeConversation(
  id: string,
  policy: ToolApprovalPolicy,
  title = `会话 ${id}`,
): Conversation {
  return {
    id,
    title,
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: TEST_MODEL.id,
    toolApprovalPolicy: policy,
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 1000,
  }
}

function makeMessage(
  id: string,
  conversationId: string,
  role: Message['role'],
  content: string,
): Message {
  return {
    id,
    conversationId,
    role,
    content,
    reasoningContent: null,
    status: 'done',
    modelId: role === 'assistant' ? TEST_MODEL.id : null,
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    attachments: [],
    createdAt: 1000,
  }
}

describe('012 · US2: app-session-wide toolApprovalPolicy', () => {
  const originalStorage = globalThis.localStorage

  beforeEach(async () => {
    globalThis.localStorage = createMemoryStorage()
    const store = await import('@/state/store')
    store.setToolApprovalPolicy('ask')
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    store.setToolApprovalPolicy('ask')
    globalThis.localStorage = originalStorage
  })

  it('starts at ask regardless of historical DB policies and persists across switches, new chats, deletes, and reloads without touching storage or DB', async () => {
    const store = await import('@/state/store')
    const convA = makeConversation('conv-a', 'allow', '历史会话 A')
    const convB = makeConversation('conv-b', 'deny', '历史会话 B')
    let createdCount = 0
    let dbPolicyWriteCalls = 0
    let storageReads = 0
    let storageWrites = 0

    store.__setStoreApiForTest({
      conversationList: async () => [convA, convB],
      messageList: async (cid) => [makeMessage(`m-${cid}`, cid, 'user', 'hi')],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationCreate: async (title) =>
        makeConversation(`conv-new-${++createdCount}`, 'ask', title ?? '新会话'),
      conversationDelete: async () => {},
      conversationSetToolApprovalPolicy: async (cid, policy) => {
        dbPolicyWriteCalls += 1
        return makeConversation(cid, policy)
      },
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
    })

    await store.loadProviders()
    await store.loadConversations()
    // Even though convA had 'allow' in DB, app-session policy stays at safe default 'ask'.
    expect(store.getState().toolApprovalPolicy).toBe('ask')

    const spyStorage = createMemoryStorage()
    globalThis.localStorage = {
      get length() {
        return spyStorage.length
      },
      clear: () => spyStorage.clear(),
      key: (i: number) => spyStorage.key(i),
      removeItem: (k: string) => spyStorage.removeItem(k),
      getItem: (k: string) => {
        storageReads += 1
        return spyStorage.getItem(k)
      },
      setItem: (k: string, v: string) => {
        storageWrites += 1
        spyStorage.setItem(k, v)
      },
    } as Storage

    store.setToolApprovalPolicy('allow')
    expect(store.getState().toolApprovalPolicy).toBe('allow')
    expect(storageReads).toBe(0)
    expect(storageWrites).toBe(0)
    expect(dbPolicyWriteCalls).toBe(0)

    // Switching to historical conversation B (DB='deny') preserves session-wide 'allow'.
    store.selectConversation(convB.id)
    expect(store.getState().toolApprovalPolicy).toBe('allow')

    // Creating a new conversation (DB='ask') preserves session-wide 'allow'.
    await store.newConversation()
    expect(store.getState().activeId).toBe('conv-new-1')
    expect(store.getState().toolApprovalPolicy).toBe('allow')

    // Switching to 'deny' also stays sticky across delete + create + reload.
    store.setToolApprovalPolicy('deny')
    await store.deleteConversation('conv-new-1')
    await store.createConversation('再新建')
    await store.loadConversations()
    expect(store.getState().toolApprovalPolicy).toBe('deny')
    expect(dbPolicyWriteCalls).toBe(0)
  })

  it('passes app-session toolApprovalPolicy in send (incl. implicit new chat), retry, and editAndResend even when caller omits it', async () => {
    const store = await import('@/state/store')
    const sentPolicies: Array<ToolApprovalPolicy | null> = []
    const retryPolicies: Array<ToolApprovalPolicy | null> = []
    const editPolicies: Array<ToolApprovalPolicy | null> = []
    let dbPolicyWriteCalls = 0
    const existingConv = makeConversation('conv-existing', 'ask', '已有会话')
    const userMsg = makeMessage('u-1', existingConv.id, 'user', '原始提问')
    const asstMsg = makeMessage('a-1', existingConv.id, 'assistant', '原始回答')

    store.__setStoreApiForTest({
      conversationList: async () => [],
      messageList: async (cid) => (cid === existingConv.id ? [userMsg, asstMsg] : []),
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationCreate: async (title) => makeConversation('conv-implicit', 'ask', title ?? '新会话'),
      conversationSetToolApprovalPolicy: async (cid, policy) => {
        dbPolicyWriteCalls += 1
        return makeConversation(cid, policy)
      },
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      chatSend: async (
        _cid,
        _modelId,
        _content,
        _thinking,
        onEvent,
        _activeArtifact,
        _sources,
        _searchProviderId,
        _attachments,
        policy,
      ) => {
        sentPolicies.push(policy ?? null)
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-send', userMessageId: 'u-new', assistantMessageId: 'a-new' }
      },
      chatRetry: async (
        _assistantId,
        _modelId,
        _thinking,
        onEvent,
        _activeArtifact,
        _searchProviderId,
        policy,
      ) => {
        retryPolicies.push(policy ?? null)
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-retry', userMessageId: userMsg.id, assistantMessageId: asstMsg.id }
      },
      chatEditResend: async (
        _cid,
        _userMessageId,
        _content,
        _modelId,
        _thinking,
        onEvent,
        _activeArtifact,
        _searchProviderId,
        policy,
      ) => {
        editPolicies.push(policy ?? null)
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-edit', userMessageId: userMsg.id, assistantMessageId: 'a-edited' }
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    store.selectModel(TEST_MODEL.id)

    // 1. Implicit new conversation send when caller omits toolApprovalPolicy (e.g. resumeConversationTask).
    store.setToolApprovalPolicy('allow')
    const ok = await store.send('从空态发送首条消息')
    expect(ok).toBe(true)
    expect(sentPolicies).toEqual(['allow'])
    expect(dbPolicyWriteCalls).toBe(0)

    // 2. Load existing DB conversation (whose DB column is 'ask'), switch policy to 'deny', and retry / edit-resend without explicit policy arg.
    store.__setStoreApiForTest({
      conversationList: async () => [existingConv],
      messageList: async () => [userMsg, asstMsg],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      chatRetry: async (
        _assistantId,
        _modelId,
        _thinking,
        onEvent,
        _activeArtifact,
        _searchProviderId,
        policy,
      ) => {
        retryPolicies.push(policy ?? null)
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-retry', userMessageId: userMsg.id, assistantMessageId: asstMsg.id }
      },
      chatEditResend: async (
        _cid,
        _userMessageId,
        _content,
        _modelId,
        _thinking,
        onEvent,
        _activeArtifact,
        _searchProviderId,
        policy,
      ) => {
        editPolicies.push(policy ?? null)
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-edit', userMessageId: userMsg.id, assistantMessageId: 'a-edited' }
      },
    })
    await store.loadConversations()
    store.selectConversation(existingConv.id)
    store.setToolApprovalPolicy('deny')

    await store.retry(existingConv.id, asstMsg.id)
    expect(retryPolicies).toEqual(['deny'])

    await store.editAndResendUserMessage(existingConv.id, userMsg.id, '编辑后的提问')
    expect(editPolicies).toEqual(['deny'])
  })
})

describe('012 · US1: new conversation navigation, sidebar scroll target, and focus guards', () => {
  it('resolveSidebarScrollTarget handles empty, missing, first, and middle conversations', () => {
    const list = [{ id: 'c1' }, { id: 'c2' }, { id: 'c3' }]
    expect(resolveSidebarScrollTarget(list, null)).toBe('wait')
    expect(resolveSidebarScrollTarget([], 'c1')).toBe('wait')
    expect(resolveSidebarScrollTarget(list, 'c-pending')).toBe('wait')
    expect(resolveSidebarScrollTarget(list, 'c1')).toBe('top')
    expect(resolveSidebarScrollTarget(list, 'c2')).toBe('row')
    expect(resolveSidebarScrollTarget(list, 'c3')).toBe('row')
  })

  it('wires App, Sidebar, and ChatPane for view switch, panel unexpand, list scroll, composer focus, and session-wide policy', () => {
    const root = process.cwd()
    const app = readFileSync(join(root, 'src', 'App.tsx'), 'utf8')
    const sidebar = readFileSync(join(root, 'src', 'features', 'sidebar', 'sidebar.tsx'), 'utf8')
    const chatPane = readFileSync(join(root, 'src', 'features', 'chat', 'chat-pane.tsx'), 'utf8')

    // App coordinates view return, unexpanding artifact panel, sidebar scroll, and composer focus for both button & Ctrl+N.
    expect(app).toContain('const handleNewConversation = useCallback(async () => requestEditorLeave(async () => {')
    expect(app).toContain("setSidebarView('chat')")
    expect(app).toContain('setExpanded(false)')
    expect(app).toContain('onNewConversation: () => void handleNewConversation()')
    expect(app).toContain('onNewConversation={() => void handleNewConversation()}')
    expect(app).toContain('scrollToActiveSeq={sidebarScrollSeq}')
    expect(app).toContain('focusRequestSeq={composerFocusRequestSeq}')
    expect(app).toContain('scheduleComposerFocus(op)')

    // Sidebar scrolls active row into view / top of nav and routes both collapsed/expanded buttons through handleNewClick.
    expect(sidebar).toContain('resolveSidebarScrollTarget(activeConversations, activeId)')
    expect(sidebar).toContain('ref={listNavRef}')
    expect(sidebar).toContain('data-conversation-id={c.id}')
    expect(sidebar).toContain('onClick={handleNewClick}')
    expect(sidebar).toContain('listNavRef.current.scrollTop = 0')
    expect(sidebar).toContain("scrollIntoView({ block: 'nearest' })")

    // ChatPane reads and writes app-session-wide toolApprovalPolicy and wires focusRequestSeq into Composer focusKey.
    expect(chatPane).toContain('const toolApprovalPolicy = useStore((s) => s.toolApprovalPolicy)')
    expect(chatPane).toContain('setToolApprovalPolicy(next)')
    expect(chatPane).toContain('focusKey={`${activeId ?? \'\'}:${composerFocusSeq}:${focusRequestSeq}`}')
    expect(chatPane).toContain('工具授权策略（本次打开期间全局保持，重启后恢复询问）')
    expect(chatPane).not.toContain('工具授权策略（按会话记忆）')
  })
})
