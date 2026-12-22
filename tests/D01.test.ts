/**
 * RD01 · 按任务选模并授权备用（真实前端行为测试）
 * 覆盖：任务类型判定、重答请求携带任务类型且不改写全局手选模型、路由授权面板安全说明与保存入口。
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { classifyChatTaskKind } from '@/features/chat/task-kind'
import { TaskRoutingPanel } from '@/features/settings/routing'
import type { RuntimePreferences } from '@/lib/contract'
import {
  createMemoryStorage,
  makeTestConversation,
  makeTestMessage,
  makeTestModel,
  makeTestProvider,
} from './helpers/workspace-082'

const originalStorage = globalThis.localStorage

const runtimePreferences: RuntimePreferences = {
  globalInstructions: '',
  contextBudgetTokens: null,
  defaultModelId: null,
  manualModelId: 'manual-primary',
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

describe('RD01 · 按任务选模与授权备用回退（真实前端行为）', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
  })

  test('任务类型按显式编码/分析线索判定，其余回落到写作且不被制品编辑目标覆盖', () => {
    expect(classifyChatTaskKind('请帮我修这个 bug：```ts\nconst x = 1\n```', { hasArtifactOrEdit: true })).toBe('coding')
    expect(classifyChatTaskKind('请分析这份数据的趋势并写总结', { hasArtifactOrEdit: true })).toBe('analysis')
    expect(classifyChatTaskKind('帮我润色这段产品文案', { hasArtifactOrEdit: true })).toBe('writing')
    expect(classifyChatTaskKind('')).toBe('writing')
  })

  test('真实 store 重答时携带分析任务类型，同时保持全局手选模型不变', async () => {
    const store = await import('@/state/store')
    const provider = makeTestProvider({ id: 'prov-d01' })
    const model = makeTestModel({ id: 'model-writing', providerId: provider.id })
    const manual = makeTestModel({ id: 'manual-primary', providerId: provider.id })
    const conv = makeTestConversation({
      id: 'conv-d01',
      preferredModelId: model.id,
    })
    const userMsg = makeTestMessage({
      id: 'user-d01',
      conversationId: conv.id,
      role: 'user',
      content: '请分析这份数据的趋势并写总结',
    })
    const assistantMsg = makeTestMessage({
      id: 'assistant-d01',
      conversationId: conv.id,
      role: 'assistant',
      status: 'error',
      content: '',
    })
    const taskKinds: Array<string | null> = []

    store.__setStoreApiForTest({
      providerList: async () => [provider],
      modelList: async () => [model, manual],
      runtimePreferencesGet: async () => runtimePreferences,
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      stylePackList: async () => [],
      conversationList: async () => [conv],
      messageList: async () => [userMsg, assistantMsg],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      runtimePreferencesUpdate: async () => runtimePreferences,
      conversationSetPreferredModel: async () => conv,
      chatRetry: async (
        _assistantId,
        _modelId,
        _thinking,
        onEvent,
        _activeArtifact,
        _searchProviderId,
        _policy,
        _webSearch,
        taskKind,
      ) => {
        taskKinds.push(taskKind ?? null)
        onEvent({ type: 'done', usage: null })
        return {
          requestId: 'req-d01',
          userMessageId: userMsg.id,
          assistantMessageId: assistantMsg.id,
        }
      },
    })

    await store.loadProviders()
    await store.loadRuntimePreferences()
    store.selectModel(manual.id)
    await store.loadConversations()
    store.selectConversation(conv.id)

    await store.retry(conv.id, assistantMsg.id)

    expect(taskKinds).toEqual(['analysis'])
    expect(store.getState().preferences.manualModelId).toBe('manual-primary')
    expect(store.getState().selectedModelId).toBe('manual-primary')
  })

  test('路由授权面板说明仅 429 且已授权时切换、认证失败需重登且不改全局手选，并提供保存规则入口', () => {
    const html = renderToStaticMarkup(
      createElement(TaskRoutingPanel, {
        models: [makeTestModel({ id: 'm1', name: '模型甲' })],
      }),
    )

    expect(html).toContain('按任务选模与备用模型')
    expect(html).toContain('仅在主模型限流 (429) 且已授权时切换至适配备用模型')
    expect(html).toContain('认证失败始终提示重登，不修改全局手选模型')
    expect(html).toContain('保存规则')
  })
})
