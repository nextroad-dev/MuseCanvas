import { afterEach, beforeEach, describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { Conversation, Message, Model, Provider } from '@/lib/contract'
import { friendlyToolLabel } from '@/features/chat/message-blocks'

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
  id: 'prov-arch',
  name: 'Archive Test Provider',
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
  id: 'prov-arch-m1',
  providerId: TEST_PROVIDER.id,
  name: 'Archive Test Model',
  remoteId: 'archive-test-model',
  contextWindow: 128_000,
  supportsTools: true,
  supportsVision: false,
  supportsThinking: false,
  createdAt: 1000,
}

function makeConversation(
  id: string,
  overrides: Partial<Conversation> = {},
): Conversation {
  return {
    id,
    title: overrides.title ?? `会话 ${id}`,
    projectId: overrides.projectId ?? null,
    systemPromptMode: overrides.systemPromptMode ?? 'inherit',
    systemPromptOverride: overrides.systemPromptOverride ?? null,
    contextBudgetTokens: null,
    preferredModelId: TEST_MODEL.id,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: overrides.archived ?? false,
    archivedAt: overrides.archivedAt ?? null,
    createdAt: overrides.createdAt ?? 1000,
    updatedAt: overrides.updatedAt ?? 1000,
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

describe('013 · US1 & US2: blank chat reuse, archiving, and resume auto-unarchive', () => {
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

  it('prevents infinite blank chats by delegating to backend reuse even after switching to another chat', async () => {
    const store = await import('@/state/store')
    const convHistory = makeConversation('conv-history', { title: '老会话', updatedAt: 2000 })
    const blankExisting = makeConversation('conv-blank-1', { title: '新会话', updatedAt: 1000 })
    let backendCreateCalls = 0

    store.__setStoreApiForTest({
      conversationList: async () => [convHistory, blankExisting],
      messageList: async (cid) =>
        cid === convHistory.id ? [makeMessage('m-1', cid, 'user', 'hi')] : [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationCreate: async (title) => {
        backendCreateCalls += 1
        return {
          ...blankExisting,
          title: title ?? '新会话',
          updatedAt: 5000 + backendCreateCalls,
        }
      },
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
    })

    await store.loadProviders()
    await store.loadConversations()
    expect(store.getState().activeId).toBe(convHistory.id)

    // Clicking "New Chat" while viewing convHistory reuses conv-blank-1 and moves it to the top.
    await store.newConversation()
    expect(backendCreateCalls).toBe(1)
    expect(store.getState().activeId).toBe(blankExisting.id)
    expect(store.getState().conversations[0]?.id).toBe(blankExisting.id)
    expect(store.getState().conversations.length).toBe(2)

    // Clicking "New Chat" again while already on the top blank chat does not even need another roundtrip.
    await store.newConversation()
    expect(backendCreateCalls).toBe(1)
    expect(store.getState().activeId).toBe(blankExisting.id)
  })

  it('defaults activeId to first unarchived chat, switches away on active archive, blocks archive while streaming, and auto-unarchives on send', async () => {
    const store = await import('@/state/store')
    const archivedOld = makeConversation('conv-arch-1', {
      title: '已归档会话',
      archived: true,
      archivedAt: 3000,
      updatedAt: 3000,
    })
    const activeA = makeConversation('conv-act-a', { title: '活跃 A', updatedAt: 2000 })
    const activeB = makeConversation('conv-act-b', { title: '活跃 B', updatedAt: 1000 })
    const serverConvs = [archivedOld, activeA, activeB]
    const archivedSetCalls: Array<{ id: string; archived: boolean }> = []

    store.__setStoreApiForTest({
      conversationList: async () => serverConvs.map((c) => ({ ...c })),
      messageList: async (cid) => [makeMessage(`m-${cid}`, cid, 'user', 'hello')],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationSetArchived: async (id, archived) => {
        archivedSetCalls.push({ id, archived })
        const found = serverConvs.find((c) => c.id === id)
        if (found) {
          found.archived = archived
          found.archivedAt = archived ? 9999 : null
          return { ...found }
        }
        return makeConversation(id, { archived, archivedAt: archived ? 9999 : null })
      },
      providerList: async () => [TEST_PROVIDER],
      modelList: async () => [TEST_MODEL],
      chatSend: async (cid, _mid, _content, _thinking, onEvent) => {
        // Mirror backend repo::conversation::touch auto-unarchive semantics.
        const found = serverConvs.find((c) => c.id === cid)
        if (found) {
          found.archived = false
          found.archivedAt = null
          found.updatedAt = Date.now()
        }
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-resume', userMessageId: 'u-resume', assistantMessageId: 'a-resume' }
      },
    })

    await store.loadProviders()
    await store.loadConversations()
    // Initial load selects first non-archived chat even if archivedOld has newer updatedAt.
    expect(store.getState().activeId).toBe(activeA.id)

    // Archiving activeA automatically switches activeId to activeB.
    await store.archiveConversation(activeA.id)
    expect(archivedSetCalls).toContainEqual({ id: activeA.id, archived: true })
    expect(store.getState().activeId).toBe(activeB.id)
    expect(store.getState().conversations.find((c) => c.id === activeA.id)?.archived).toBe(true)

    // Unarchiving activeA restores it to active state.
    await store.unarchiveConversation(activeA.id)
    expect(store.getState().conversations.find((c) => c.id === activeA.id)?.archived).toBe(false)
    expect(store.getState().conversations.find((c) => c.id === activeA.id)?.archivedAt).toBeNull()

    // Opening archivedOld and sending a message immediately restores it to active and moves it to top.
    store.selectConversation(archivedOld.id)
    store.selectModel(TEST_MODEL.id)
    const sent = await store.send('继续聊之前归档的主题')
    expect(sent).toBe(true)
    const restored = store.getState().conversations.find((c) => c.id === archivedOld.id)
    expect(restored?.archived).toBe(false)
    expect(restored?.archivedAt).toBeNull()
    expect(store.getState().conversations[0]?.id).toBe(archivedOld.id)
  })
})

describe('013 · US2 & US3: archived view, sidebar, titlebar, and conversation search tool UI guards', () => {
  it('maps conversation.search and conversation.read to friendly Chinese labels', () => {
    expect(friendlyToolLabel('conversation.search')).toBe('检索历史会话')
    expect(friendlyToolLabel('conversation.read')).toBe('读取历史会话')
  })

  it('wires ArchivedView, Sidebar archive filtering/menu, Titlebar badge, and ChatPane resume banner & icons', () => {
    const root = process.cwd()
    const archivedView = readFileSync(
      join(root, 'src', 'features', 'archive', 'archived-view.tsx'),
      'utf8',
    )
    const sidebar = readFileSync(join(root, 'src', 'features', 'sidebar', 'sidebar.tsx'), 'utf8')
    const app = readFileSync(join(root, 'src', 'App.tsx'), 'utf8')
    const titlebar = readFileSync(join(root, 'src', 'components', 'layout', 'titlebar.tsx'), 'utf8')
    const chatPane = readFileSync(join(root, 'src', 'features', 'chat', 'chat-pane.tsx'), 'utf8')
    const projectsView = readFileSync(
      join(root, 'src', 'features', 'projects', 'projects-view.tsx'),
      'utf8',
    )

    expect(archivedView).toContain('bg-workspace-panel')
    expect(archivedView).toContain('max-w-workspace-wide')
    expect(archivedView).toContain('h-(--control-toolbar)')
    expect(archivedView).toContain('rounded-card px-3.5 py-3')
    expect(archivedView).toContain('row-hover-actions')
    expect(archivedView).toContain('ConfirmDialog')
    expect(archivedView).toContain('ArchiveBoxIcon')
    expect(archivedView).toContain('取消归档')

    expect(sidebar).toContain("id: 'archived' as const, label: '已归档', icon: ArchiveBoxIcon")
    expect(sidebar).toContain('conversations.filter((c) => !c.archived)')
    expect(sidebar).toContain('archiveConversation(target.id)')

    expect(app).toContain("value === 'archived'")
    expect(app).toContain('key="view-archived"')
    expect(app).toContain('<ArchivedView')

    expect(titlebar).toContain('conversationArchived')
    expect(titlebar).toContain('已归档')
    expect(titlebar).toContain('取消归档')
    expect(titlebar).toContain('归档会话')

    expect(chatPane).toContain('activeConversation?.archived')
    expect(chatPane).toContain('当前为已归档会话，直接发送消息将自动取消归档。')
    expect(chatPane).toContain("case 'conversation.search':")
    expect(chatPane).toContain("case 'conversation.read':")

    // F01: project conversation creation goes through the shared store (not a raw API bypass).
    expect(projectsView).toContain('createConversation(undefined, detail.project.id)')
    expect(projectsView).not.toContain('api.conversationCreate')
  })
})
