/**
 * RB02 · 分支对话并换模型重答（真实前端行为测试）
 * 覆盖：兄弟分支消息无损保留、已有会话模型选择彼此独立、分支换模不改写全局手选模型偏好。
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import type { RuntimePreferences } from '@/lib/contract'
import {
  createMemoryStorage,
  makeTestConversation,
  makeTestMessage,
  makeTestModel,
  makeTestProvider,
} from './helpers/workspace-082'

const originalStorage = globalThis.localStorage
const provider = makeTestProvider({ id: 'prov-b02', name: 'B02 Provider' })
const modelManual = makeTestModel({ id: 'model-manual-keep', providerId: provider.id, name: '全局手选' })
const modelA = makeTestModel({ id: 'model-conv-a', providerId: provider.id, name: '会话甲模型' })
const modelB = makeTestModel({ id: 'model-conv-b', providerId: provider.id, name: '会话乙模型' })

const runtimePreferences: RuntimePreferences = {
  globalInstructions: '',
  contextBudgetTokens: null,
  defaultModelId: null,
  manualModelId: modelManual.id,
  strictOffline: false,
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
}

describe('RB02 · 对话分支与换模型重答（真实前端行为）', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
  })

  test('同一父消息的多个换模兄弟变体无损保留，且已有会话继续使用各自模型', async () => {
    const store = await import('@/state/store')
    const convA = makeTestConversation({
      id: 'conv-branch-a',
      title: '分支会话甲',
      preferredModelId: modelA.id,
    })
    const convB = makeTestConversation({
      id: 'conv-branch-b',
      title: '分支会话乙',
      preferredModelId: modelB.id,
    })
    const parent = {
      ...makeTestMessage({
        id: 'msg-parent-1',
        conversationId: convA.id,
        role: 'user',
        content: '同一问题',
      }),
      parentMessageId: null,
      variantId: null,
    }
    const variantA = {
      ...makeTestMessage({
        id: 'msg-variant-a',
        conversationId: convA.id,
        role: 'assistant',
        content: '方案 A 答复',
        modelId: 'model-alt-a',
      }),
      parentMessageId: parent.id,
      variantId: 'variant-a',
    }
    const variantB = {
      ...makeTestMessage({
        id: 'msg-variant-b',
        conversationId: convA.id,
        role: 'assistant',
        content: '方案 B 答复',
        modelId: 'model-alt-b',
      }),
      parentMessageId: parent.id,
      variantId: 'variant-b',
    }

    store.__setStoreApiForTest({
      providerList: async () => [provider],
      modelList: async () => [modelManual, modelA, modelB],
      runtimePreferencesGet: async () => runtimePreferences,
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      stylePackList: async () => [],
      conversationList: async () => [convA, convB],
      messageList: async (cid) =>
        cid === convA.id ? [parent, variantA, variantB] : [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      runtimePreferencesUpdate: async () => runtimePreferences,
      conversationSetPreferredModel: async () => convA,
    })

    await store.loadProviders()
    await store.loadRuntimePreferences()
    store.selectModel(modelManual.id)
    await store.loadConversations()

    const state = store.getState()
    // 全局手选模型保持为后端偏好，不会被既有会话或分支模型覆盖。
    expect(state.preferences.manualModelId).toBe(modelManual.id)
    expect(state.selectedModelId).toBe(modelManual.id)

    // 同一父消息下两个换模兄弟变体都完整保存在当前会话中。
    const loaded = state.messages[convA.id] ?? []
    const siblings = loaded.filter((m) => m.parentMessageId === parent.id)
    expect(siblings.map((m) => m.variantId)).toEqual(['variant-a', 'variant-b'])
    expect(siblings.map((m) => m.content)).toEqual(['方案 A 答复', '方案 B 答复'])
    expect(siblings.map((m) => m.modelId)).toEqual(['model-alt-a', 'model-alt-b'])

    // 每个既有会话恢复自己的模型，不读取其他会话或全局手选模型覆盖。
    expect(store.effectiveModelId(state, convA.id)).toBe(modelA.id)
    expect(store.effectiveModelId(state, convB.id)).toBe(modelB.id)

    store.selectConversation(convB.id)
    expect(store.getState().preferences.manualModelId).toBe(modelManual.id)
    expect(store.getState().selectedModelId).toBe(modelManual.id)
    expect(store.getState().messages[convA.id]?.filter((m) => m.variantId)).toHaveLength(2)
  })
})
