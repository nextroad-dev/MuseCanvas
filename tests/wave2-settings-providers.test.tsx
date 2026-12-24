import { afterAll, afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { createMockApi } from '@/lib/mock-api'
import type { Api } from '@/lib/backend'
import type {
  AppError,
  FetchOverview,
  Model,
  ModelCapabilities,
  ModelProbeResult,
  ModelSyncStatus,
  NewProvider,
  Provider,
  ProviderPatch,
  RuntimePreferences,
  ToolAvailability,
} from '@/lib/contract'

const actualBackend = await import('@/lib/backend')

interface SettingsApiState {
  base: Api
  overrides: Record<string, (...args: unknown[]) => unknown>
  passthrough: boolean
  actualApi: Api
}

const globalHolder = globalThis as unknown as { __wave2SettingsApiState?: SettingsApiState }
const apiState: SettingsApiState =
  globalHolder.__wave2SettingsApiState ??
  (globalHolder.__wave2SettingsApiState = {
    base: createMockApi(),
    overrides: {},
    passthrough: false,
    actualApi: actualBackend.api,
  })
apiState.actualApi = actualBackend.api

function dispatchApi(key: string, args: unknown[]): unknown {
  const override = apiState.overrides[key]
  if (override) return override(...args)
  if (apiState.passthrough) {
    return (apiState.actualApi as unknown as Record<string, (...a: unknown[]) => unknown>)[key]!(...args)
  }
  return (apiState.base as unknown as Record<string, (...a: unknown[]) => unknown>)[key]!(...args)
}

const dynamicApi = Object.fromEntries(
  Object.keys(apiState.base).map((key) => [key, (...args: unknown[]) => dispatchApi(key, args)]),
) as unknown as Api

mock.module('@/lib/backend', () => ({ api: dynamicApi, usingMock: false }))

const store = await import('@/state/store')
const {
  AddModelPage,
  NewProviderPanel,
  ProviderDetailPanel,
  providerStatusLabel,
} = await import('@/features/settings/providers-settings')

store.__setStoreApiForTest(dynamicApi as unknown as Partial<Api>)

function patchApi(overrides: Record<string, (...args: never[]) => unknown>) {
  Object.assign(apiState.overrides, overrides)
}

async function waitUntil(check: () => boolean, timeout = 4000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 8))
    })
  }
  throw new Error('Timed out waiting for condition')
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeAppError(kind: AppError['kind'], message: string): AppError {
  return { kind, message }
}

const DEFAULT_CONFIG = {
  languageStyle: 'default' as const,
  workStyle: 'default' as const,
  responseLength: 'default' as const,
  replyLanguage: 'auto' as const,
  directConclusion: false,
  proactiveCritique: false,
  emojiPolicy: 'default' as const,
  extraNote: '',
}

const DEFAULT_PREFS: RuntimePreferences = {
  globalInstructions: '',
  contextBudgetTokens: null,
  defaultModelId: null,
  toolsEnabled: true,
  allowedTools: [],
  artifactEnabled: true,
  artifactPartialMigrationNotice: false,
  webSearchEnabled: true,
  webSearchMode: 'model',
  defaultSearchProviderId: null,
  reasoningSummaryMode: 'concise',
  styleProfile: { activePackId: null, config: DEFAULT_CONFIG },
}

const EMPTY_OVERVIEW: FetchOverview = {
  config: {
    paidFallbackPolicy: 'askBeforePaid',
    steps: [
      { id: 'local-http', target: { kind: 'localHttp' }, enabled: true },
      { id: 'local-browser', target: { kind: 'localBrowser' }, enabled: true },
    ],
  },
  modelCandidates: [],
  searchCandidates: [],
  fetchProviders: [],
}

function makeProvider(overrides: Partial<Provider> = {}): Provider {
  return {
    id: 'prov-1',
    presetId: 'openai',
    name: 'OpenAI',
    protocol: 'openai-responses',
    baseUrl: 'https://api.openai.com/v1',
    authMode: 'api-key',
    accountMeta: null,
    enabled: true,
    hasKey: true,
    createdAt: 0,
    ...overrides,
  }
}

function makeModel(overrides: Partial<Model> = {}): Model {
  return {
    id: 'model-1',
    providerId: 'prov-1',
    remoteId: 'gpt-4o',
    name: 'GPT-4o',
    ...overrides,
  }
}

function makeCaps(overrides: Partial<ModelCapabilities> = {}): ModelCapabilities {
  return {
    streaming: 'supported',
    systemInstruction: 'supported',
    toolCalling: 'supported',
    temperature: 'supported',
    vision: 'unknown',
    thinkingOptions: [
      { id: 'low', label: '低', setting: { kind: 'effort', value: 'low' } },
      { id: 'high', label: '高', setting: { kind: 'effort', value: 'high' } },
    ],
    contextTokens: 128000,
    maxOutputTokens: 4096,
    evidence: 'evidence text',
    checkedAt: '2026-01-01',
    ruleVersion: 'rule-1',
    normalizedModelId: 'gpt-4o',
    isChatModel: 'supported',
    details: {
      streaming: { state: 'supported', source: 'officialRule', reason: 'r-stream' },
      systemInstruction: { state: 'supported', source: 'providerMetadata', reason: 'r-sys' },
      toolCalling: { state: 'supported', source: 'thirdPartyCatalog', reason: 'r-tool' },
      temperature: { state: 'unknown', source: 'protocolDefault', reason: 'r-temp' },
      thinking: { state: 'supported', source: 'unknown', reason: 'r-think' },
    },
    metadataFetchedAt: 1_700_000_000_000,
    refreshError: null,
    ...overrides,
  }
}

function makeAvailability(overrides: Partial<ToolAvailability> = {}): ToolAvailability {
  return {
    available: true,
    effectiveTools: [],
    blockers: [],
    artifactStatus: { state: 'available', label: '作品可用', detail: '', settingsTarget: null },
    webSearchStatus: { state: 'manualOnly', label: '仅手动', detail: '', settingsTarget: null },
    mcpStatus: { state: 'disconnected', label: '未连接', detail: '', settingsTarget: null },
    ...overrides,
  }
}

function makeSyncStatus(overrides: Partial<ModelSyncStatus> = {}): ModelSyncStatus {
  return {
    lastSyncedAt: 1_700_000_000_000,
    lastAttemptAt: 1_700_000_000_000,
    source: 'remote',
    stale: false,
    lastError: null,
    ...overrides,
  }
}

async function resetAll() {
  patchApi({
    runtimePreferencesGet: async () => structuredClone(DEFAULT_PREFS),
    agentToolList: async () => [],
    searchProviderList: async () => [],
    fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW),
    stylePackList: async () => [],
    providerList: async () => [],
    modelList: async () => [],
    projectList: async () => [],
  })
  await Promise.all([
    store.loadRuntimePreferences(),
    store.loadStylePacks(),
    store.refreshSearchProviders(),
    store.refreshFetchOverview(),
    store.loadProviders(),
  ])
  store.closeSettings()
  store.clearSettingsTarget()
}

async function setProviders(providers: Provider[], models: Record<string, Model[]> = {}) {
  patchApi({
    providerList: async () => structuredClone(providers),
    modelList: async (pid: string) => structuredClone(models[pid] ?? []),
  })
  await store.loadProviders()
}

beforeEach(async () => {
  apiState.base = createMockApi()
  apiState.overrides = {}
  apiState.passthrough = false
  store.__setStoreApiForTest(dynamicApi as unknown as Partial<Api>)
  await resetAll()
})

afterEach(() => {
  cleanup()
  store.closeSettings()
  store.clearSettingsTarget()
})

afterAll(() => {
  apiState.passthrough = true
  apiState.overrides = {}
  store.__setStoreApiForTest(null)
})

async function chooseSelectById(user: ReturnType<typeof userEvent.setup>, id: string, optionName: string | RegExp) {
  const trigger = document.getElementById(id)
  if (!trigger) throw new Error(`Missing select ${id}`)
  await user.click(trigger)
  const listbox = await screen.findByRole('listbox')
  await user.click(within(listbox).getByRole('option', { name: optionName }))
  await waitUntil(() => document.querySelector('[role="listbox"]') === null)
}

describe('providerStatusLabel & NewProviderPanel', () => {
  it('labels provider states for api-key and codex auth', () => {
    expect(providerStatusLabel(makeProvider({ hasKey: true }))).toEqual({ text: '已设置', active: true })
    expect(providerStatusLabel(makeProvider({ hasKey: false }))).toEqual({ text: '未设置 Key', active: false })
    expect(providerStatusLabel(makeProvider({ authMode: 'codex-oauth', hasKey: true }))).toEqual({
      text: 'Codex 已登录',
      active: true,
    })
    expect(providerStatusLabel(makeProvider({ authMode: 'codex-oauth', hasKey: false }))).toEqual({
      text: '未登录',
      active: false,
    })
  })

  it('creates a custom provider with protocol defaults, validation errors, back navigation, and presets', async () => {
    const user = userEvent.setup()
    const createdCalls: NewProvider[] = []
    let failCreate = false
    patchApi({
      providerCreate: async (inputRaw: unknown) => {
        const input = inputRaw as NewProvider
        createdCalls.push(input)
        if (failCreate) throw makeAppError('invalid', 'bad config')
        return makeProvider({
          id: `new-${createdCalls.length}`,
          name: input.name,
          protocol: input.protocol,
          baseUrl: input.baseUrl,
          presetId: input.presetId ?? null,
          authMode: input.authMode ?? 'api-key',
          hasKey: Boolean(input.apiKey),
        })
      },
    })
    const onSaved = mock(() => {})
    const onSelectExisting = mock(() => {})
    const view = render(<NewProviderPanel onSaved={onSaved} onSelectExisting={onSelectExisting} />)
    expect(screen.getByRole('button', { name: /ChatGPT \/ Codex/ }).textContent).toContain('订阅')
    await user.click(screen.getByRole('button', { name: /自定义厂商/ }))
    const nameInput = screen.getByLabelText('名称') as HTMLInputElement
    const baseUrlInput = screen.getByLabelText('服务地址') as HTMLInputElement
    const keyInput = screen.getByLabelText('API Key') as HTMLInputElement
    expect(baseUrlInput.value).toBe('https://api.openai.com/v1')
    expect(screen.getByRole('button', { name: '添加' }).hasAttribute('disabled')).toBe(true)
    await user.type(nameInput, ' 自定义 ')
    await chooseSelectById(user, 'pf-new-protocol', /Anthropic Messages/)
    expect(baseUrlInput.value).toBe('https://api.anthropic.com/v1')
    fireEvent.change(baseUrlInput, { target: { value: 'https://custom.example/v1' } })
    await chooseSelectById(user, 'pf-new-protocol', /Google Gemini/)
    expect(baseUrlInput.value).toBe('https://custom.example/v1')
    await user.type(keyInput, 'sk-test')
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => onSaved.mock.calls.length === 1)
    expect(createdCalls[0]).toEqual({
      name: '自定义',
      protocol: 'gemini',
      baseUrl: 'https://custom.example/v1',
      presetId: null,
      authMode: 'api-key',
      apiKey: 'sk-test',
    })
    expect(await screen.findByText('已保存')).toBeTruthy()
    expect(store.getState().providers.some((p) => p.id === 'new-1')).toBe(true)

    failCreate = true
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '请求无效：bad config')
    await user.click(screen.getByRole('button', { name: /返回厂商列表/ }))
    expect(await screen.findByRole('button', { name: /自定义厂商/ })).toBeTruthy()

    // Preset form save & back
    await user.click(screen.getByRole('button', { name: /DeepSeek/ }))
    const presetName = screen.getByLabelText('名称') as HTMLInputElement
    expect(presetName.value).toBe('DeepSeek')
    expect((screen.getByLabelText('服务地址') as HTMLInputElement).value).toBe('https://api.deepseek.com/v1')
    expect((screen.getByLabelText('API Key') as HTMLInputElement).placeholder).toBe('sk-...')
    failCreate = false
    await user.type(screen.getByLabelText('API Key'), 'sk-ds')
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => createdCalls.length === 3)
    expect(createdCalls[2]).toMatchObject({ name: 'DeepSeek', presetId: 'deepseek', authMode: 'api-key' })
    await user.click(screen.getByRole('button', { name: /返回厂商列表/ }))

    // Codex preset with no existing provider shows auth card, then back
    await user.click(screen.getByRole('button', { name: /ChatGPT \/ Codex/ }))
    expect(screen.getByRole('region', { name: 'ChatGPT / Codex 订阅登录' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /返回厂商列表/ }))
    expect(await screen.findByRole('button', { name: /自定义厂商/ })).toBeTruthy()
    view.unmount()

    // Existing codex provider redirects to existing detail instead of new auth
    await setProviders([makeProvider({ id: 'codex-existing', authMode: 'codex-oauth', presetId: 'codex' })])
    render(<NewProviderPanel onSaved={onSaved} onSelectExisting={onSelectExisting} />)
    await user.click(screen.getByRole('button', { name: /ChatGPT \/ Codex/ }))
    expect(onSelectExisting).toHaveBeenCalledWith('codex-existing')
  })
})

describe('ProviderDetailPanel api-key form and models section', () => {
  it('requires endpoint confirmation before setting a key on a recovered remote HTTP provider', async () => {
    const user = userEvent.setup()
    const current = makeProvider({ id: 'recovered-http', name: 'Recovered', baseUrl: 'http://models.example/v1', hasKey: false })
    const setKey = mock(async () => ({ ...current, hasKey: true }))
    patchApi({ providerSetKey: setKey, providerSyncStatus: async () => makeSyncStatus() })
    await setProviders([current])
    render(<ProviderDetailPanel provider={current} onAdd={() => {}} />)
    const address = screen.getByLabelText('服务地址')
    fireEvent.change(address, { target: { value: 'not a URL' } })
    expect((screen.getByRole('button', { name: '保存' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.change(address, { target: { value: current.baseUrl } })
    await user.type(screen.getByLabelText('API Key'), 'recovered-secret')
    await user.click(screen.getByRole('button', { name: '保存' }))
    let dialog = await screen.findByRole('alertdialog', { name: '确认模型连接地址？' })
    expect(dialog.textContent).toContain(current.baseUrl)
    expect(setKey).not.toHaveBeenCalled()
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect((screen.getByLabelText('API Key') as HTMLInputElement).value).toBe('recovered-secret')
    await user.click(screen.getByRole('button', { name: '保存' }))
    dialog = await screen.findByRole('alertdialog', { name: '确认模型连接地址？' })
    await user.click(within(dialog).getByRole('button', { name: '确认连接' }))
    await waitUntil(() => setKey.mock.calls.length === 1)
    expect(setKey).toHaveBeenCalledWith(current.id, 'recovered-secret', true)
  })

  it('handles key-only save, field updates, clear-key, delete, and all error branches', async () => {
    const user = userEvent.setup()
    let current = makeProvider({ id: 'p1', name: 'OpenAI', baseUrl: 'https://api.openai.com/v1', hasKey: true })
    const updateCalls: Array<{ id: string; patch: ProviderPatch }> = []
    const setKeyCalls: Array<{ id: string; key: string }> = []
    const deleteCalls: string[] = []
    patchApi({
      providerList: async () => structuredClone([current]),
      modelList: async () => [],
      providerUpdate: async (id: string, patch: ProviderPatch) => {
        updateCalls.push({ id, patch })
        current = { ...current, ...patch }
        return structuredClone(current)
      },
      providerSetKey: async (id: string, key: string) => {
        setKeyCalls.push({ id, key })
        current = { ...current, hasKey: true }
        return structuredClone(current)
      },
      providerClearKey: async () => {
        current = { ...current, hasKey: false }
        return structuredClone(current)
      },
      providerDelete: async (id: string) => {
        deleteCalls.push(id)
      },
      providerSyncStatus: async () => makeSyncStatus(),
      modelCapabilities: async () => makeCaps(),
      chatToolAvailability: async () => makeAvailability(),
    })
    await store.loadProviders()
    const onAdd = mock(() => {})
    const view = render(<ProviderDetailPanel provider={current} onAdd={onAdd} />)
    // Empty models state + add button
    expect(screen.getByText('尚未添加模型')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '添加模型' }))
    expect(onAdd).toHaveBeenCalledTimes(1)
    await waitUntil(() => screen.queryByText(/上次同步/) !== null)
    expect(screen.getByText('已设置')).toBeTruthy()
    expect(screen.getByRole('button', { name: '清除' })).toBeTruthy()

    // Key-only save: providerUpdate skipped, providerSetKey called
    const keyInput = screen.getByLabelText('API Key') as HTMLInputElement
    await user.type(keyInput, '  sk-one  ')
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => setKeyCalls.length === 1)
    expect(setKeyCalls[0]).toEqual({ id: 'p1', key: 'sk-one' })
    expect(updateCalls).toEqual([])
    expect(keyInput.value).toBe('')
    expect(await screen.findByText('已保存')).toBeTruthy()

    // Clear key success -> store updated
    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => store.getState().providers.find((p) => p.id === 'p1')?.hasKey === false)

    // Edit name, protocol default url, custom url, then switch protocol preserving custom url
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: 'Renamed' } })
    await chooseSelectById(user, 'pf-p1-protocol', /Anthropic Messages/)
    const urlInput = screen.getByLabelText('服务地址') as HTMLInputElement
    expect(urlInput.value).toBe('https://api.anthropic.com/v1')
    fireEvent.change(urlInput, { target: { value: 'https://custom.example/v1' } })
    await chooseSelectById(user, 'pf-p1-protocol', /Google Gemini/)
    expect(urlInput.value).toBe('https://custom.example/v1')
    await user.type(screen.getByLabelText('API Key'), 'sk-two')
    await user.click(screen.getByRole('button', { name: '保存' }))
    const endpointDialog = await screen.findByRole('alertdialog', { name: '确认模型连接地址？' })
    expect(endpointDialog.textContent).toContain('https://custom.example/v1')
    expect(updateCalls).toHaveLength(0)
    await user.click(within(endpointDialog).getByRole('button', { name: '确认连接' }))
    await waitUntil(() => updateCalls.length === 1)
    expect(updateCalls[0]).toEqual({
      id: 'p1',
      patch: { name: 'Renamed', protocol: 'gemini', baseUrl: 'https://custom.example/v1' },
    })
    expect(setKeyCalls[1]).toEqual({ id: 'p1', key: 'sk-two' })
    await waitUntil(() => setKeyCalls.length === 2)

    // Delete provider cancel then confirm
    await user.click(screen.getByRole('button', { name: /删除厂商/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除模型厂商？' })
    expect(dialog.textContent).toContain('OpenAI')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getByRole('button', { name: /删除厂商/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除模型厂商？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => deleteCalls.length === 1)
    expect(deleteCalls).toEqual(['p1'])
    expect(store.getState().providers.some((p) => p.id === 'p1')).toBe(false)
    view.unmount()

    // Error branches: clear key, update, set key, delete
    const fresh = makeProvider({ id: 'p2', name: 'Fresh', hasKey: true })
    await setProviders([fresh])
    patchApi({
      providerClearKey: async () => {
        throw makeAppError('invalid', 'clear failed')
      },
      providerUpdate: async () => {
        throw makeAppError('invalid', 'update failed')
      },
      providerSetKey: async () => {
        throw makeAppError('auth', 'key failed')
      },
      providerDelete: async () => {
        throw new Error('delete failed')
      },
      providerSyncStatus: async () => makeSyncStatus(),
    })
    render(<ProviderDetailPanel provider={fresh} onAdd={onAdd} />)
    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '请求无效：clear failed')
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: 'Broken' } })
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '请求无效：update failed')
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: 'Fresh' } })
    await user.type(screen.getByLabelText('API Key'), 'sk-bad')
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '认证失败：key failed')
    await user.click(screen.getByRole('button', { name: /删除厂商/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除模型厂商？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '内部错误：delete failed')
  })

  it('renders unsupported protocol option and removes existing models including expanded state and errors', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({
      id: 'p3',
      name: 'Legacy',
      protocol: 'legacy' as Provider['protocol'],
      baseUrl: 'https://legacy.example/v1',
      hasKey: true,
    })
    const models = [
      makeModel({ id: 'm1', providerId: 'p3', remoteId: 'r1', name: '模型一' }),
      makeModel({ id: 'm2', providerId: 'p3', remoteId: 'r2', name: 'r2' }),
    ]
    const deleteCalls: string[] = []
    patchApi({
      modelCapabilities: async () => makeCaps(),
      chatToolAvailability: async () => makeAvailability(),
      modelDelete: async (id: string) => {
        deleteCalls.push(id)
        if (id === 'bad') throw makeAppError('invalid', 'cannot delete')
      },
      providerSyncStatus: async () => makeSyncStatus({ source: 'preset', lastSyncedAt: null }),
      providerFetchModels: async () => [],
    })
    await setProviders([provider], { p3: models })
    render(<ProviderDetailPanel provider={provider} onAdd={() => {}} />)
    await waitUntil(() => screen.queryByText('预置列表') !== null)
    // Unsupported protocol option in select
    await user.click(document.getElementById('pf-p3-protocol')!)
    const listbox = await screen.findByRole('listbox')
    expect(within(listbox).getByRole('option', { name: /legacy（不支持）/ })).toBeTruthy()
    await user.click(within(listbox).getByRole('option', { name: /OpenAI Chat 兼容/ }))
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)

    // Expand capabilities then delete model clears expandedModelId
    await user.click(screen.getByRole('button', { name: '查看模型能力 模型一' }))
    await screen.findByText('当前可用功能')
    await user.click(screen.getByRole('button', { name: '查看模型能力 模型一' }))
    expect(screen.queryByText('当前可用功能')).toBeNull()
    await user.click(screen.getByRole('button', { name: '删除模型 模型一' }))
    await waitUntil(() => deleteCalls.includes('m1'))
    await waitUntil(() => screen.queryByRole('button', { name: '删除模型 模型一' }) === null)
    expect(store.getState().models.p3?.map((m) => m.id)).toEqual(['m2'])
    // Show model id when name differs from remote id (r2 name equals remote id, use other)
    expect(screen.getByRole('button', { name: '查看模型能力 r2' })).toBeTruthy()
  })

  it('reports model delete errors', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p4', name: 'P4' })
    const model = makeModel({ id: 'm-bad', providerId: 'p4', remoteId: 'gpt-x', name: 'GPT-X' })
    patchApi({
      providerSyncStatus: async () => makeSyncStatus({ source: 'unknown' }),
      modelDelete: async () => {
        throw makeAppError('invalid', 'cannot delete')
      },
    })
    await setProviders([provider], { p4: [model] })
    render(<ProviderDetailPanel provider={provider} onAdd={() => {}} />)
    await user.click(screen.getByRole('button', { name: '删除模型 GPT-X' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '请求无效：cannot delete')
  })
})

describe('AddModelPage & ModelsSection fetching, adding, and manual models', () => {
  it('shows empty provider state and routes to add provider', async () => {
    const user = userEvent.setup()
    const onNew = mock(() => {})
    render(<AddModelPage onNew={onNew} />)
    expect(screen.getByText('请先添加模型厂商，再获取或手动添加模型。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '添加模型厂商' }))
    expect(onNew).toHaveBeenCalledTimes(1)
  })

  it('selects provider, syncs labels, fetches/adds models with partial failures, manual add, and error states', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI' })
    const provider2 = makeProvider({
      id: 'p2',
      name: 'Anthropic',
      presetId: 'anthropic',
      protocol: 'anthropic',
      baseUrl: 'https://api.anthropic.com/v1',
    })
    await setProviders([provider, provider2], { p1: [], p2: [] })

    let syncStatus: ModelSyncStatus = makeSyncStatus({ stale: true })
    let fetchResult: Array<{ remoteId: string; name: string }> = []
    let fetchImpl: () => Promise<Array<{ remoteId: string; name: string }>>
    const fetchCalls: string[] = []
    const addCalls: Array<{ pid: string; remoteId: string; name?: string }> = []
    let addFail: string | null = null
    let modelSeq = 0
    patchApi({
      providerSyncStatus: async () => structuredClone(syncStatus),
      providerFetchModels: async (pid: string) => {
        fetchCalls.push(pid)
        return fetchImpl()
      },
      modelAdd: async (pid: string, remoteId: string, name?: string) => {
        addCalls.push({ pid, remoteId, name })
        if (addFail === remoteId) throw makeAppError('invalid', `failed ${remoteId}`)
        modelSeq += 1
        return makeModel({ id: `new-${modelSeq}`, providerId: pid, remoteId, name: name ?? remoteId })
      },
    })
    fetchImpl = async () => {
      throw makeAppError('network', 'network down')
    }
    const view = render(<AddModelPage onNew={() => {}} />)
    await user.click(screen.getByRole('combobox'))
    const providerList = await screen.findByRole('listbox')
    await user.click(within(providerList).getByRole('option', { name: 'OpenAI' }))
    await waitUntil(() => screen.queryByText(/上次同步/) !== null)
    expect(screen.getByText(/已过期/)).toBeTruthy()
    expect(screen.getByText('从厂商获取')).toBeTruthy()

    // fetch error and sync status refreshed to non-stale remote
    syncStatus = makeSyncStatus({ stale: false })
    await user.click(screen.getByRole('button', { name: /获取模型/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '网络错误：network down')
    expect(fetchCalls).toEqual(['p1'])
    await waitUntil(() => screen.queryByText(/上次同步（已过期）/) === null)

    // fetch success with two candidates
    const fetchDeferred = deferred<Array<{ remoteId: string; name: string }>>()
    fetchImpl = () => fetchDeferred.promise
    const fetchButton = screen.getByRole('button', { name: /获取模型/ })
    await user.click(fetchButton)
    expect(fetchButton.hasAttribute('disabled')).toBe(true)
    await act(async () => {
      fetchDeferred.resolve([
        { remoteId: 'r1', name: 'R1' },
        { remoteId: 'r2', name: 'Model Two' },
      ])
    })
    await waitUntil(() => screen.queryByText('已同步 2 个模型') !== null)
    expect(screen.getByText('可添加的模型（2）')).toBeTruthy()
    expect(screen.getByText('r2')).toBeTruthy()
    const checkboxes = screen.getAllByRole('checkbox') as HTMLInputElement[]
    expect(checkboxes).toHaveLength(2)
    await user.click(screen.getByRole('button', { name: '全选' }))
    expect(screen.getByRole('button', { name: '取消全选' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '取消全选' }))
    await user.click(checkboxes[0]!)
    await user.click(checkboxes[1]!)
    expect(screen.getByRole('button', { name: '添加所选（2）' })).toBeTruthy()

    // partial failure: r2 fails, r1 succeeds
    addFail = 'r2'
    await user.click(screen.getByRole('button', { name: '添加所选（2）' }))
    await waitUntil(() => screen.queryByText('已添加 1 个模型') !== null)
    expect(addCalls.length).toBe(2)
    expect(screen.queryByRole('alert')?.textContent).toBe('请求无效：failed r2')
    expect(screen.getByText('可添加的模型（1）')).toBeTruthy()
    expect(screen.getByRole('button', { name: '添加所选（1）' })).toBeTruthy()

    // retry remaining succeeds -> all added state
    addFail = null
    await user.click(screen.getByRole('button', { name: '添加所选（1）' }))
    await waitUntil(() => screen.queryByText('拉取到的模型都已添加。') !== null)
    expect(screen.getByText('可添加的模型（0）')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '收起' }))
    expect(screen.queryByText(/可添加的模型/)).toBeNull()

    // fetch empty list -> message and collapse
    fetchImpl = async () => []
    await user.click(screen.getByRole('button', { name: /获取模型/ }))
    await waitUntil(() => screen.queryByText('厂商未返回模型，可手动添加。') !== null)
    expect(screen.getByText('可添加的模型（0）')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '收起' }))

    // fetch all-existing list
    fetchImpl = async () => [{ remoteId: 'r1', name: 'R1' }]
    await user.click(screen.getByRole('button', { name: /获取模型/ }))
    await waitUntil(() => screen.queryByText('拉取到的模型都已添加。') !== null)
    await user.click(screen.getByRole('button', { name: '收起' }))

    // manual add duplicate, failure, success
    const manualInput = screen.getByLabelText('手动添加') as HTMLInputElement
    expect(screen.getByRole('button', { name: '添加' }).hasAttribute('disabled')).toBe(true)
    await user.type(manualInput, 'r1')
    await user.click(screen.getByRole('button', { name: '添加' }))
    expect(screen.getByRole('alert').textContent).toBe('请求无效：模型 r1 已存在')
    await user.clear(manualInput)
    await user.type(manualInput, 'manual-fail')
    addFail = 'manual-fail'
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => screen.queryByText('请求无效：failed manual-fail') !== null)
    await user.clear(manualInput)
    await user.type(manualInput, 'manual-ok')
    addFail = null
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => screen.queryByText('已添加 1 个模型') !== null)
    expect(manualInput.value).toBe('')
    expect(store.getState().models.p1?.some((m) => m.remoteId === 'manual-ok')).toBe(true)
    view.unmount()
  })

  it('covers anthropic placeholder, provider switch, preset sync label, and provided initial id', async () => {
    const user = userEvent.setup()
    const p1 = makeProvider({ id: 'p1', name: 'OpenAI' })
    const p2 = makeProvider({
      id: 'p2',
      name: 'Claude',
      protocol: 'anthropic',
      baseUrl: 'https://api.anthropic.com/v1',
      presetId: 'anthropic',
    })
    patchApi({
      providerSyncStatus: async () => makeSyncStatus({ source: 'preset', lastSyncedAt: null }),
      providerFetchModels: async () => [],
    })
    await setProviders([p1, p2], { p2: [makeModel({ id: 'cm', providerId: 'p2', remoteId: 'claude-3', name: 'Claude 3' })] })
    render(<AddModelPage initialId="p2" onNew={() => {}} />)
    await waitUntil(() => screen.queryByText('预置列表') !== null)
    // adding mode shows manual placeholder for anthropic
    expect((screen.getByLabelText('手动添加') as HTMLInputElement).placeholder).toBe(
      '模型 ID，例如 claude-sonnet-4-20250514',
    )
    // switching provider keeps syncing status
    await user.click(document.getElementById('model-provider')!)
    const list = await screen.findByRole('listbox')
    await user.click(within(list).getByRole('option', { name: 'OpenAI' }))
    await waitUntil(() => document.getElementById('manual-p1') !== null)
    expect((document.getElementById('manual-p1') as HTMLInputElement).placeholder).toBe('模型 ID，例如 gpt-4o')
  })

  it('ignores sync status rejection before and after fetch success/error', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI' })
    await setProviders([provider], { p1: [] })
    let fetchCall = 0
    patchApi({
      providerSyncStatus: async () => {
        throw new Error('sync status failed')
      },
      providerFetchModels: async () => {
        fetchCall += 1
        if (fetchCall === 1) return []
        throw makeAppError('invalid', 'fetch failed')
      },
    })
    const view = render(<AddModelPage initialId="p1" onNew={() => {}} />)
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    expect(screen.queryByText(/上次同步/)).toBeNull()
    await user.click(screen.getByRole('button', { name: /获取模型/ }))
    await waitUntil(() => screen.queryByText('厂商未返回模型，可手动添加。') !== null)
    await user.click(screen.getByRole('button', { name: '收起' }))
    await user.click(screen.getByRole('button', { name: /获取模型/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '请求无效：fetch failed')
    view.unmount()
  })

  it('handles add guards, bulk failure, and stale response ignored', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI' })
    await setProviders([provider], { p1: [] })
    let resolveFirst: ((list: Array<{ remoteId: string; name: string }>) => void) | undefined
    let rejectFirst: ((reason?: unknown) => void) | undefined
    const pendingFirst = new Promise<Array<{ remoteId: string; name: string }>>((resolve, reject) => {
      resolveFirst = resolve
      rejectFirst = reject
    })
    let fetchCalls = 0
    let addCalls = 0
    patchApi({
      providerSyncStatus: async () => makeSyncStatus(),
      providerFetchModels: () => {
        fetchCalls += 1
        if (fetchCalls === 1) return pendingFirst
        return Promise.resolve([{ remoteId: 'late', name: 'Late' }])
      },
      modelAdd: async () => {
        addCalls += 1
        throw makeAppError('invalid', 'all failed')
      },
    })
    const view = render(<AddModelPage initialId="p1" onNew={() => {}} />)
    await waitUntil(() => screen.queryByText(/上次同步/) !== null)
    await user.click(screen.getByRole('button', { name: /获取模型/ }))
    // Trigger fetch again via manual? button disabled while fetching, unmount covers cleanup
    view.unmount()
    resolveFirst?.([{ remoteId: 'ignored', name: 'Ignored' }])
    rejectFirst?.(new Error('late'))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 10))
    })

    // Bulk failure returns false and preserves candidates/checks
    const view2 = render(<AddModelPage initialId="p1" onNew={() => {}} />)
    await waitUntil(() => screen.queryByText(/上次同步/) !== null)
    await user.click(screen.getByRole('button', { name: /获取模型/ }))
    await waitUntil(() => screen.queryByText('已同步 1 个模型') !== null)
    await user.click(screen.getByRole('checkbox'))
    await user.click(screen.getByRole('button', { name: '添加所选（1）' }))
    await waitUntil(() => screen.queryByText('请求无效：all failed') !== null)
    expect(addCalls).toBeGreaterThan(0)
    expect(screen.getByText('可添加的模型（1）')).toBeTruthy()
    expect(screen.getByRole('button', { name: '添加所选（1）' })).toBeTruthy()
    view2.unmount()
  })
})

describe('Model capabilities panel', () => {
  it('renders supported capabilities, availability states, details, refresh, thinking selection, and probe states', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI' })
    const model = makeModel({ id: 'm1', providerId: 'p1', remoteId: 'gpt-4o', name: 'GPT-4o' })
    let probeArgs: unknown[] = []
    let probeResult: ModelProbeResult = {
      requestAccepted: true,
      responseTextObserved: true,
      durationMs: 12,
      note: 'ok',
    }
    let fetchModelsCalls = 0
    patchApi({
      providerSyncStatus: async () => makeSyncStatus(),
      modelCapabilities: async () => makeCaps(),
      chatToolAvailability: async () => makeAvailability(),
      providerFetchModels: async () => {
        fetchModelsCalls += 1
        return []
      },
      modelProbe: async (...args: unknown[]) => {
        probeArgs = args
        return probeResult
      },
    })
    await setProviders([provider], { p1: [model] })
    render(<ProviderDetailPanel provider={provider} onAdd={() => {}} />)
    await user.click(screen.getByRole('button', { name: '查看模型能力 GPT-4o' }))
    await screen.findByText('当前可用功能')
    expect(screen.getByText('128,000 tokens')).toBeTruthy()
    expect(screen.getByText('4,096 tokens')).toBeTruthy()
    expect(screen.getByText('低 / 高')).toBeTruthy()
    expect(screen.getByText('作品可用')).toBeTruthy()
    expect(screen.getByText('仅手动')).toBeTruthy()
    expect(screen.getByText('未连接')).toBeTruthy()
    expect(screen.getByText('官方规则')).toBeTruthy()
    expect(screen.getByText('厂商元数据')).toBeTruthy()
    expect(screen.getByText('模型能力库')).toBeTruthy()
    expect(screen.getByText('协议默认')).toBeTruthy()
    expect(screen.getByText(/同步于/)).toBeTruthy()
    expect(screen.getByText(/r-stream/)).toBeTruthy()

    // refresh metadata triggers fetchModels
    await user.click(screen.getByRole('button', { name: /刷新元数据/ }))
    await waitUntil(() => fetchModelsCalls === 1)

    // thinking select + probe success, then false result, then error
    const thinkingSelect = screen.getByRole('combobox', { name: '思考控制测试档位 GPT-4o' })
    await user.click(thinkingSelect)
    const thinkList = await screen.findByRole('listbox', { name: '思考控制测试档位 GPT-4o' })
    await user.click(within(thinkList).getByRole('option', { name: '高' }))
    const probeButton = screen.getByRole('button', { name: /测试文本输出（可能计费）/ })
    await user.click(probeButton)
    await waitUntil(() => screen.queryByText(/请求已接受 · 收到输出 · 12 ms/) !== null)
    expect(probeArgs).toEqual(['m1', { kind: 'effort', value: 'high' }])

    probeResult = { requestAccepted: false, responseTextObserved: false, durationMs: 5, note: '' }
    await user.click(probeButton)
    await waitUntil(() => screen.queryByText(/请求未接受 · 未收到输出 · 5 ms/) !== null)

    probeResult = { requestAccepted: true, responseTextObserved: false, durationMs: 3, note: '' }
    await user.click(probeButton)
    await waitUntil(() => screen.queryByText(/请求已接受 · 未收到输出 · 3 ms/) !== null)

    const probePending = deferred<ModelProbeResult>()
    patchApi({ modelProbe: () => probePending.promise })
    await user.click(probeButton)
    expect(probeButton.hasAttribute('disabled')).toBe(true)
    await act(async () => {
      probePending.reject(makeAppError('auth', 'probe rejected'))
    })
    await waitUntil(() => screen.queryByText('认证失败：probe rejected') !== null)
  })

  it('covers capability variants, refresh errors, availability failure, missing metadata, and probe errors', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'pv', name: 'P' })
    const model = makeModel({ id: 'mv', providerId: 'pv', remoteId: 'custom', name: 'Custom' })
    await setProviders([provider], { pv: [model] })
    patchApi({ providerSyncStatus: async () => makeSyncStatus() })

    const variantCases: Array<{
      caps: ModelCapabilities
      availability?: ToolAvailability | null
      availabilityError?: boolean
      expectTexts: string[]
    }> = [
      {
        caps: makeCaps({
          isChatModel: 'unsupported',
          toolCalling: 'supported',
          thinkingOptions: [],
          contextTokens: null,
          maxOutputTokens: null,
          details: {
            ...makeCaps().details,
            thinking: { state: 'supported', source: 'officialRule', reason: 'r' },
            vision: { state: 'supported', source: 'unknown', reason: 'vision detail' },
          },
          metadataFetchedAt: null,
        }),
        availability: { available: false, effectiveTools: [], blockers: [] },
        expectTexts: ['非对话模型，不支持对话或工具调用。', '内置开启', '未知', '读取中'],
      },
      {
        caps: makeCaps({
          isChatModel: 'supported',
          toolCalling: 'unknown',
          thinkingOptions: [],
          details: {
            ...makeCaps().details,
            thinking: { state: 'unsupported', source: 'protocolDefault', reason: 'r' },
          },
          refreshError: 'refresh failed',
        }),
        availabilityError: true,
        expectTexts: ['未知 · 可尝试', '不支持', '刷新失败：refresh failed', '读取中'],
      },
      {
        caps: makeCaps({
          isChatModel: 'supported',
          toolCalling: 'supported',
          thinkingOptions: [],
          details: {
            ...makeCaps().details,
            thinking: { state: 'unknown', source: 'thirdPartyCatalog', reason: 'r' },
          },
        }),
        availability: makeAvailability({
          artifactStatus: null,
          webSearchStatus: { state: 'disabled', label: '已关闭', detail: '', settingsTarget: null },
          mcpStatus: { state: 'noEnabledTools', label: '未启用工具', detail: '', settingsTarget: null },
        }),
        expectTexts: ['未知', '已关闭', '未启用工具'],
      },
    ]
    for (const [index, c] of variantCases.entries()) {
      patchApi({
        modelCapabilities: async () => c.caps,
        chatToolAvailability: async () => {
          if (c.availabilityError) throw new Error('availability failed')
          return c.availability ?? null
        },
      })
      const view = render(<ProviderDetailPanel key={index} provider={provider} onAdd={() => {}} />)
      await user.click(screen.getByRole('button', { name: '查看模型能力 Custom' }))
      await screen.findByText('当前可用功能')
      for (const text of c.expectTexts) {
        expect(screen.getAllByText(text).length, `missing ${text}`).toBeGreaterThan(0)
      }
      view.unmount()
    }

    // initial capabilities error
    patchApi({
      modelCapabilities: async () => {
        throw makeAppError('provider', 'capabilities failed')
      },
      chatToolAvailability: async () => makeAvailability(),
    })
    const errorView = render(<ProviderDetailPanel provider={provider} onAdd={() => {}} />)
    await user.click(screen.getByRole('button', { name: '查看模型能力 Custom' }))
    await waitUntil(() => screen.queryByText('模型服务出错：capabilities failed') !== null)
    errorView.unmount()
  })

  it('renders codex-specific warnings and hides probe controls', async () => {
    const user = userEvent.setup()
    const codex = makeProvider({
      id: 'cx',
      presetId: 'codex',
      name: 'ChatGPT / Codex',
      protocol: 'openai-responses',
      baseUrl: 'https://chatgpt.com/backend-api/codex',
      authMode: 'codex-oauth',
      hasKey: false,
      accountMeta: { email: null, planType: null, accountId: 'acct', expiresAt: null },
    })
    const model = makeModel({ id: 'cm', providerId: 'cx', remoteId: 'gpt-5', name: 'GPT-5' })
    patchApi({
      providerSyncStatus: async () => makeSyncStatus(),
      modelCapabilities: async () => makeCaps({ thinkingOptions: [{ id: 'l', label: 'Low', setting: { kind: 'effort', value: 'low' } }] }),
      chatToolAvailability: async () => makeAvailability(),
      providerFetchModels: async () => [],
      codexLoginStart: async () => ({ loginId: 'l', authUrl: 'https://x', redirectUri: 'http://cb' }),
      codexLoginCancel: async () => {},
    })
    await setProviders([codex], { cx: [model] })
    const view = render(<ProviderDetailPanel provider={codex} onAdd={() => {}} />)
    expect(screen.getByRole('region', { name: 'ChatGPT / Codex 订阅登录' })).toBeTruthy()
    expect(screen.queryByLabelText('API Key')).toBeNull()
    await user.click(screen.getByRole('button', { name: '查看模型能力 GPT-5' }))
    await screen.findByText('当前可用功能')
    expect(document.body.textContent).toContain('接口：openai-responses · 认证：Codex 订阅')
    expect(screen.getByText('请先登录 ChatGPT / Codex 账号。')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /测试文本输出/ })).toBeNull()
    expect(screen.queryByRole('combobox', { name: /思考控制测试档位/ })).toBeNull()
    view.unmount()

    // Invalid endpoint warning
    const invalidCodex = {
      ...codex,
      baseUrl: 'https://evil.example/v1',
    }
    const invalidView = render(<ProviderDetailPanel provider={invalidCodex} onAdd={() => {}} />)
    await user.click(screen.getByRole('button', { name: '查看模型能力 GPT-5' }))
    await waitUntil(() => screen.queryByText(/当前地址非官方 Codex 端点/) !== null)
    invalidView.unmount()

    // Valid endpoint + hasKey hides login warning
    const loggedIn = { ...codex, hasKey: true }
    await setProviders([loggedIn], { cx: [model] })
    render(<ProviderDetailPanel provider={loggedIn} onAdd={() => {}} />)
    await user.click(screen.getByRole('button', { name: '查看模型能力 GPT-5' }))
    await screen.findByText('当前可用功能')
    expect(screen.queryByText('请先登录 ChatGPT / Codex 账号。')).toBeNull()
  })
})
