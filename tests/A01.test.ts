/**
 * RA01 · 保持会话选模与搜索隔离 (P0)
 * 覆盖规格 A01 与 plan.md 中 store.ts 旧空会话回退全局、手选延续、禁用阻断、重启恢复、搜索开关隔离。
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import type { Conversation, Message, Model, Provider } from '@/lib/contract'
import {
  createMemoryStorage,
  makeTestConversation,
  makeTestMessage,
  makeTestModel,
  makeTestProvider,
} from './helpers/workspace-082'

const originalStorage = globalThis.localStorage

const providerA: Provider = makeTestProvider({ id: 'prov-a', name: 'Provider A', enabled: true })
const providerB: Provider = makeTestProvider({ id: 'prov-b', name: 'Provider B', enabled: true })
const modelA: Model = makeTestModel({ id: 'model-a', providerId: providerA.id, remoteId: 'alpha', name: 'Model Alpha' })
const modelB: Model = makeTestModel({ id: 'model-b', providerId: providerB.id, remoteId: 'beta', name: 'Model Beta' })

describe('RA01 · 会话选模与搜索隔离', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
  })

  test('[GREEN regression] 新会话仅继承上次有效手选，无记录或禁用时不回退列表首项或旧默认模型', async () => {
    const { effectiveModelId } = await import('@/state/store')
    const base = {
      activeId: null,
      selectedModelId: null as string | null,
      providers: [providerA, providerB],
      models: { [providerA.id]: [modelA], [providerB.id]: [modelB] },
      conversations: [] as Conversation[],
      messages: {} as Record<string, Message[]>,
    }

    expect(effectiveModelId(base)).toBeNull()
    expect(effectiveModelId({ ...base, selectedModelId: modelB.id })).toBe(modelB.id)
    expect(
      effectiveModelId({
        ...base,
        selectedModelId: modelB.id,
        providers: [providerA, { ...providerB, enabled: false }],
      }),
    ).toBeNull()
    expect(effectiveModelId({ ...base, selectedModelId: 'deleted-model' })).toBeNull()
  })

  test('[GREEN regression] 已有会话保持各自模型且逐会话搜索开关互不影响', async () => {
    const store = await import('@/state/store')
    const convA = makeTestConversation({ id: 'conv-a', preferredModelId: modelA.id, webSearchEnabled: true })
    const convB = makeTestConversation({ id: 'conv-b', preferredModelId: modelB.id, webSearchEnabled: false })
    const savedToggles: Array<{ id: string; enabled: boolean }> = []

    store.__setStoreApiForTest({
      providerList: async () => [providerA, providerB],
      modelList: async (pid) => (pid === providerA.id ? [modelA] : [modelB]),
      conversationList: async () => [convA, convB],
      messageList: async (cid) => [
        makeTestMessage({ id: `m-${cid}`, conversationId: cid, role: 'assistant', modelId: cid === convA.id ? modelA.id : modelB.id }),
      ],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationSetWebSearchEnabled: async (cid, enabled) => {
        savedToggles.push({ id: cid, enabled })
        const base = cid === convA.id ? convA : convB
        return { ...base, webSearchEnabled: enabled }
      },
    })

    await store.loadProviders()
    await store.loadConversations()

    expect(store.effectiveModelId(store.getState(), convA.id)).toBe(modelA.id)
    expect(store.effectiveModelId(store.getState(), convB.id)).toBe(modelB.id)

    await store.setConversationWebSearchEnabled(convA.id, false)
    const after = store.getState().conversations
    expect(after.find((c) => c.id === convA.id)?.webSearchEnabled).toBe(false)
    expect(after.find((c) => c.id === convB.id)?.webSearchEnabled).toBe(false)
    await store.setConversationWebSearchEnabled(convB.id, true)
    expect(store.getState().conversations.find((c) => c.id === convA.id)?.webSearchEnabled).toBe(false)
    expect(store.getState().conversations.find((c) => c.id === convB.id)?.webSearchEnabled).toBe(true)
    expect(savedToggles).toEqual([
      { id: convA.id, enabled: false },
      { id: convB.id, enabled: true },
    ])
  })

  test('[RED gap] 旧空会话无自身选择记录时不得静默回退到全局手选模型 (plan.md 专测)', async () => {
    const { effectiveModelId } = await import('@/state/store')
    const legacyEmpty = makeTestConversation({
      id: 'conv-legacy-empty',
      preferredModelId: null,
    })
    const state = {
      activeId: legacyEmpty.id,
      selectedModelId: modelB.id,
      providers: [providerA, providerB],
      models: { [providerA.id]: [modelA], [providerB.id]: [modelB] },
      conversations: [legacyEmpty],
      // 历史旧空会话消息列表为空且无 preferredModelId / 会话级存储记录
      messages: { [legacyEmpty.id]: [] },
    }
    // 规格要求：已有会话只恢复自身选择，无自身选择时不得把全局手选模型静默套到旧空会话上
    expect(effectiveModelId(state, legacyEmpty.id)).toBeNull()
  })

  test('[RED gap] 手选甲再乙、回甲后新建取乙、禁用乙阻断发送、真实 store 持久化 manualModelId/preferredModelId', async () => {
    const store = await import('@/state/store')
    const convA = makeTestConversation({ id: 'conv-a', preferredModelId: null })
    const convB = makeTestConversation({ id: 'conv-b', preferredModelId: null })
    let createdIndex = 0
    let sendInvocations = 0
    const preferredPersistCalls: Array<{ id: string; modelId: string | null }> = []
    const manualPersistCalls: Array<string | null> = []

    store.__setStoreApiForTest({
      providerList: async () => [providerA, providerB],
      modelList: async (pid) => (pid === providerA.id ? [modelA] : [modelB]),
      conversationList: async () => [convA, convB],
      messageList: async () => [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationCreate: async (title) =>
        makeTestConversation({ id: `conv-new-${++createdIndex}`, title: title ?? '新会话', preferredModelId: null }),
      conversationSetPreferredModel: async (conversationId, modelId) => {
        preferredPersistCalls.push({ id: conversationId, modelId })
        const base =
          conversationId === convA.id
            ? convA
            : conversationId === convB.id
              ? convB
              : makeTestConversation({ id: conversationId })
        return { ...base, preferredModelId: modelId }
      },
      runtimePreferencesUpdate: async (patch) => {
        manualPersistCalls.push(patch.manualModelId ?? null)
        const current = store.getState().preferences
        return {
          ...current,
          manualModelId: patch.manualModelId ?? current.manualModelId ?? null,
        }
      },
      chatSend: async () => {
        sendInvocations += 1
        return { requestId: 'req-1', userMessageId: 'u-1', assistantMessageId: 'a-1' }
      },
    })

    await store.loadProviders()
    await store.loadConversations()

    // 手选甲给 A，再手选乙给 B，浏览回 A 不得覆盖全局手选键
    store.selectConversation(convA.id)
    store.selectModel(modelA.id)
    store.selectConversation(convB.id)
    store.selectModel(modelB.id)
    store.selectConversation(convA.id)
    expect(store.getState().selectedModelId).toBe(modelB.id)
    expect(globalThis.localStorage.getItem(`muse-model:${convA.id}`)).toBe(modelA.id)
    expect(globalThis.localStorage.getItem(`muse-model:${convB.id}`)).toBe(modelB.id)
    expect(globalThis.localStorage.getItem('muse-model')).toBe(modelB.id)
    expect(manualPersistCalls).toEqual([modelA.id, modelB.id])
    expect(preferredPersistCalls).toEqual([
      { id: convA.id, modelId: modelA.id },
      { id: convB.id, modelId: modelB.id },
    ])

    // 新建会话应显式继承上次手选乙（持久化到新会话），而非依赖空消息隐式回退
    await store.newConversation()
    const newId = store.getState().activeId!
    expect(store.effectiveModelId(store.getState(), newId)).toBe(modelB.id)
    expect(globalThis.localStorage.getItem(`muse-model:${newId}`)).toBe(modelB.id)
    expect(preferredPersistCalls).toContainEqual({ id: newId, modelId: modelB.id })

    // 禁用乙后，新会话有效模型留空且必须阻止发送（sendInvocations 保持为 0）
    store.__setStoreApiForTest({
      providerList: async () => [providerA, { ...providerB, enabled: false }],
      modelList: async (pid) => (pid === providerA.id ? [modelA] : [modelB]),
      chatSend: async () => {
        sendInvocations += 1
        return { requestId: 'req-blocked', userMessageId: 'u-2', assistantMessageId: 'a-2' }
      },
    })
    await store.loadProviders()
    expect(store.effectiveModelId(store.getState(), newId)).toBeNull()
    const sent = await store.send('禁用后尝试发送')
    expect(sent).toBe(false)
    expect(sendInvocations).toBe(0)

    // 持久化与重启恢复校验：逐会话 localStorage 选择与后端 preferredModelId 均可在重启后恢复
    const restartedA = { ...convA, preferredModelId: null }
    const restartedB = { ...convB, preferredModelId: null }
    const restartedFromBackend = makeTestConversation({
      id: 'conv-restart-backend',
      preferredModelId: modelB.id,
    })
    store.__setStoreApiForTest({
      providerList: async () => [providerA, providerB],
      modelList: async (pid) => (pid === providerA.id ? [modelA] : [modelB]),
      conversationList: async () => [restartedA, restartedB, restartedFromBackend],
      messageList: async () => [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })
    await store.loadProviders()
    await store.loadConversations()
    expect(store.effectiveModelId(store.getState(), convA.id)).toBe(modelA.id)
    expect(store.effectiveModelId(store.getState(), convB.id)).toBe(modelB.id)
    expect(store.effectiveModelId(store.getState(), restartedFromBackend.id)).toBe(modelB.id)
  })
})
