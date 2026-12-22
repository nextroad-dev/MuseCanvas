/**
 * RF06 · 检查外发记录并开启严格离线 (P0 真实前端行为测试)
 * 覆盖规格 F06：默认关闭、显式开启持久保持、注入阻断外部请求、隐私说明与外发接口参数、备份隐私披露。
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import {
  buildPrivacyDisclosureSummary,
  formatExcludedCategory,
} from '@/features/settings/backup-helpers'
import type { RuntimePreferences } from '@/lib/contract'
import * as realApi from '@/lib/api'
import { createMemoryStorage } from './helpers/workspace-082'

const originalStorage = globalThis.localStorage
const originalWindow = (globalThis as { window?: unknown }).window

function makePreferences(strictOffline: boolean): RuntimePreferences {
  return {
    globalInstructions: '',
    contextBudgetTokens: null,
    defaultModelId: null,
    manualModelId: null,
    strictOffline,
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
}

describe('RF06 · 严格离线与外发记录审计（真实前端行为）', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
    ;(globalThis as { window?: unknown }).window = originalWindow
  })

  test('真实 store 默认严格离线关闭，显式开启后持久保持并阻断发送/重答/编辑重发等模型外连', async () => {
    const store = await import('@/state/store')
    const strictCalls: boolean[] = []
    let sendCalls = 0
    let retryCalls = 0
    let editCalls = 0

    store.__setStoreApiForTest({
      runtimePreferencesGet: async () => makePreferences(false),
      strictOfflineSet: async (offline) => {
        strictCalls.push(offline)
        return makePreferences(offline)
      },
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      stylePackList: async () => [],
      chatSend: async () => {
        sendCalls += 1
        return { requestId: 'req-offline', userMessageId: 'u', assistantMessageId: 'a' }
      },
      chatRetry: async () => {
        retryCalls += 1
        return { requestId: 'req-offline', userMessageId: 'u', assistantMessageId: 'a' }
      },
      chatEditResend: async () => {
        editCalls += 1
        return { requestId: 'req-offline', userMessageId: 'u', assistantMessageId: 'a' }
      },
    })

    await store.loadRuntimePreferences()
    expect(store.getState().strictOffline).toBe(false)

    await store.setStrictOffline(true)
    expect(strictCalls).toEqual([true])
    expect(store.getState().strictOffline).toBe(true)
    expect(store.getState().preferences.strictOffline).toBe(true)

    const sent = await store.send('private prompt body sk-secret-9999')
    expect(sent).toBe(false)
    expect(sendCalls).toBe(0)
    expect(store.getState().loadError?.message).toContain('严格离线模式已开启，已阻止外部模型请求')

    await store.retry('conv-f06', 'msg-f06')
    expect(retryCalls).toBe(0)
    expect(store.getState().loadError?.message).toContain('严格离线模式已开启，已阻止外部模型请求')

    await expect(
      store.editAndResendUserMessage('conv-f06', 'msg-f06', 'edited prompt'),
    ).rejects.toMatchObject({ kind: 'network' })
    expect(editCalls).toBe(0)

    await store.setStrictOffline(false)
    expect(strictCalls).toEqual([true, false])
    expect(store.getState().strictOffline).toBe(false)
  })

  test('严格离线偏好加载后保持开启并可关闭恢复，再次加载时从持久偏好恢复状态', async () => {
    const store = await import('@/state/store')
    let persistentOffline = false
    store.__setStoreApiForTest({
      runtimePreferencesGet: async () => makePreferences(persistentOffline),
      strictOfflineSet: async (next) => {
        persistentOffline = next
        return makePreferences(next)
      },
      agentToolList: async () => [],
      searchProviderList: async () => [],
      fetchOverviewGet: async () => null,
      stylePackList: async () => [],
    })
    await store.loadRuntimePreferences()
    expect(store.getState().strictOffline).toBe(false)
    await store.setStrictOffline(true)
    expect(store.getState().strictOffline).toBe(true)
    await store.setStrictOffline(false)
    expect(store.getState().strictOffline).toBe(false)
    await store.setStrictOffline(true)
    await store.loadRuntimePreferences()
    expect(store.getState().strictOffline).toBe(true)
    await store.setStrictOffline(false)
  })

  test('隐私/外发真实 API 包装传入正确命令与参数，备份隐私披露排除凭据类别', async () => {
    const calls: Array<{ cmd: string; args: unknown }> = []
    const previousWindow = (globalThis as { window?: unknown }).window
    ;(globalThis as { window?: unknown }).window = {
      __TAURI_INTERNALS__: {
        invoke: async (cmd: string, args: unknown) => {
          calls.push({ cmd, args })
          if (cmd === 'strict_offline_set') return makePreferences(true)
          if (cmd === 'outbound_audit_list') return []
          if (cmd === 'outbound_audit_clear') return 0
          return null
        },
      },
    }
    try {
      const prefs = await realApi.strictOfflineSet(true)
      expect(prefs.strictOffline).toBe(true)
      expect(await realApi.outboundAuditList(20)).toEqual([])
      expect(await realApi.outboundAuditList()).toEqual([])
      expect(await realApi.outboundAuditClear()).toBe(0)
      expect(calls).toEqual([
        { cmd: 'strict_offline_set', args: { offline: true } },
        { cmd: 'outbound_audit_list', args: { limit: 20 } },
        { cmd: 'outbound_audit_list', args: { limit: null } },
        { cmd: 'outbound_audit_clear', args: {} },
      ])
    } finally {
      ;(globalThis as { window?: unknown }).window = previousWindow
    }

    expect(formatExcludedCategory('credentials')).toBe('API Key 与凭据')
    expect(formatExcludedCategory('environmentVariables')).toBe('环境变量')
    expect(formatExcludedCategory('rebuildableCaches')).toBe('可重建缓存')
    expect(buildPrivacyDisclosureSummary()).toContain('不包含 API Key、OAuth 令牌')
  })
})
