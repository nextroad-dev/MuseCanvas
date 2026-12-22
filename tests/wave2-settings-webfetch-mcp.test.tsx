import { afterAll, afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { createMockApi } from '@/lib/mock-api'
import type { Api } from '@/lib/backend'
import type {
  AppError,
  FetchOverview,
  FetchPipelineStep,
  FetchProviderCreateInput,
  FetchProviderInfo,
  FetchProviderTestPreview,
  FetchProviderTestResult,
  FetchReusableCandidate,
  FetchStepTarget,
  McpServerConfig,
  McpServerInfo,
  McpServerInput,
  McpToolInfo,
  RuntimePreferences,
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
  FETCH_KIND_META,
  resolveFetchStepMeta,
  sameFetchStepTarget,
  WebFetchDetailPage,
  WebFetchNewPage,
  WebFetchOverviewPage,
} = await import('@/features/settings/web-fetch-settings')
const {
  McpConfigPage,
  McpCredentialsPage,
  McpDetailPage,
  McpListPage,
  McpNewPage,
  McpToolsPage,
} = await import('@/features/settings/mcp-hierarchy')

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

function makeFetchProvider(overrides: Partial<FetchProviderInfo> = {}): FetchProviderInfo {
  return {
    id: 'fp1',
    kind: 'firecrawl',
    name: 'Firecrawl',
    baseUrl: null,
    accountId: null,
    authOptional: false,
    revision: 1,
    hasKey: true,
    costTier: 'paidApi',
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 0,
    updatedAt: 0,
    ...overrides,
  }
}

function makeCandidate(overrides: Partial<FetchReusableCandidate> = {}): FetchReusableCandidate {
  return {
    sourceCategory: 'modelProvider',
    sourceId: 'p1',
    sourceName: '智谱 AI',
    adapterKind: 'zhipu',
    hasKey: true,
    available: true,
    unavailableReason: null,
    costTier: 'reusedQuota',
    stepId: null,
    enabledInPipeline: false,
    ...overrides,
  }
}

function makeMcpTool(overrides: Partial<McpToolInfo> = {}): McpToolInfo {
  return {
    name: 'read',
    registryName: 'mcp.m1.read',
    title: 'Read File',
    description: 'Read a file',
    inputSchema: {},
    supported: true,
    unsupportedReason: null,
    ...overrides,
  }
}

function makeMcpConfig(overrides: Partial<McpServerConfig> = {}): McpServerConfig {
  return {
    id: 'm1',
    name: 'Files',
    transport: 'stdio',
    enabled: true,
    command: 'files-mcp',
    args: [],
    workingDirectory: null,
    environmentVariables: [],
    url: null,
    allowPrivateNetwork: false,
    ...overrides,
  }
}

function makeMcpServer(overrides: Partial<McpServerInfo> = {}, config: Partial<McpServerConfig> = {}): McpServerInfo {
  return {
    config: makeMcpConfig(config),
    connected: false,
    protocolVersion: null,
    configuredCredentials: [],
    tools: [],
    statusMessage: null,
    ...overrides,
  }
}

async function resetAll() {
  patchApi({
    runtimePreferencesGet: async () => structuredClone(DEFAULT_PREFS),
    runtimePreferencesUpdate: async (patchRaw: unknown) => {
      const patch = patchRaw as Partial<RuntimePreferences>
      const prefs = structuredClone(DEFAULT_PREFS)
      if (patch.allowedTools !== undefined) prefs.allowedTools = [...patch.allowedTools]
      return prefs
    },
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

describe('web fetch step helpers', () => {
  it('compares fetch step targets across every target kind', () => {
    const localHttp: FetchStepTarget = { kind: 'localHttp' }
    const localBrowser: FetchStepTarget = { kind: 'localBrowser' }
    const model: FetchStepTarget = { kind: 'reusedModelProvider', providerId: 'p1', adapterKind: 'zhipu' }
    const search: FetchStepTarget = { kind: 'reusedSearchProvider', searchProviderId: 's1', adapterKind: 'exa' }
    const fp: FetchStepTarget = { kind: 'fetchProvider', fetchProviderId: 'fp1' }

    expect(sameFetchStepTarget(localHttp, localHttp)).toBe(true)
    expect(sameFetchStepTarget(localHttp, localBrowser)).toBe(false)
    expect(sameFetchStepTarget(localBrowser, localBrowser)).toBe(true)
    expect(sameFetchStepTarget(model, { ...model })).toBe(true)
    expect(sameFetchStepTarget(model, { kind: 'reusedModelProvider', providerId: 'p2', adapterKind: 'zhipu' })).toBe(false)
    expect(sameFetchStepTarget(model, { kind: 'reusedModelProvider', providerId: 'p1', adapterKind: 'firecrawl' })).toBe(false)
    expect(sameFetchStepTarget(search, { ...search })).toBe(true)
    expect(sameFetchStepTarget(search, { kind: 'reusedSearchProvider', searchProviderId: 's2', adapterKind: 'exa' })).toBe(false)
    expect(sameFetchStepTarget(search, { kind: 'reusedSearchProvider', searchProviderId: 's1', adapterKind: 'tavily' })).toBe(false)
    expect(sameFetchStepTarget(fp, { ...fp })).toBe(true)
    expect(sameFetchStepTarget(fp, { kind: 'fetchProvider', fetchProviderId: 'fp2' })).toBe(false)
    expect(sameFetchStepTarget(fp, localHttp)).toBe(false)
  })

  it('resolves metadata for every step target variant and warning state', () => {
    const fpPresent = makeFetchProvider({ id: 'fp1', name: 'Firecrawl', costTier: 'paidApi', hasKey: true })
    const fpMissingKey = makeFetchProvider({ id: 'fp2', name: 'Firecrawl 2', hasKey: false, authOptional: false })
    const fpOptional = makeFetchProvider({ id: 'fp3', kind: 'jina', name: 'Jina', hasKey: false, authOptional: true, costTier: 'freeRemote' })
    const overview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      modelCandidates: [
        makeCandidate({ sourceId: 'p1', sourceName: '智谱 AI', adapterKind: 'zhipu', unavailableReason: '额度不足' }),
      ],
      searchCandidates: [
        makeCandidate({
          sourceCategory: 'searchProvider',
          sourceId: 's1',
          sourceName: 'Exa',
          adapterKind: 'exa',
          enabledInPipeline: true,
          unavailableReason: null,
        }),
      ],
      fetchProviders: [fpPresent, fpMissingKey, fpOptional],
    }
    const step = (target: FetchStepTarget): FetchPipelineStep => ({ id: 'x', target, enabled: true })
    expect(resolveFetchStepMeta(step({ kind: 'localHttp' }), overview)).toEqual({
      title: '本地静态抓取',
      sourceLabel: '本地',
      costTier: 'freeLocal',
      warning: null,
      removable: false,
    })
    expect(resolveFetchStepMeta(step({ kind: 'localBrowser' }), overview)).toEqual({
      title: '本地内部浏览器',
      sourceLabel: '本地',
      costTier: 'freeLocal',
      warning: null,
      removable: false,
    })
    const modelMeta = resolveFetchStepMeta(
      step({ kind: 'reusedModelProvider', providerId: 'p1', adapterKind: 'zhipu' }),
      overview,
    )
    expect(modelMeta.title).toContain('智谱 AI')
    expect(modelMeta.title).toContain('智谱 Web Reader')
    expect(modelMeta.warning).toBe('额度不足')
    expect(modelMeta.costTier).toBe('reusedQuota')
    const modelOrphan = resolveFetchStepMeta(
      step({ kind: 'reusedModelProvider', providerId: 'missing', adapterKind: 'firecrawl' }),
      overview,
    )
    expect(modelOrphan.title).toBe('Firecrawl')
    expect(modelOrphan.warning).toBe('原模型厂商已删除')
    const searchMeta = resolveFetchStepMeta(
      step({ kind: 'reusedSearchProvider', searchProviderId: 's1', adapterKind: 'exa' }),
      overview,
    )
    expect(searchMeta.title).toContain('Exa')
    expect(searchMeta.warning).toBeNull()
    expect(searchMeta.sourceLabel).toBe('搜索 · 抓取共享')
    const searchOrphan = resolveFetchStepMeta(
      step({ kind: 'reusedSearchProvider', searchProviderId: 'gone', adapterKind: 'tavily' }),
      overview,
    )
    expect(searchOrphan.title).toBe('Tavily Extract')
    expect(searchOrphan.warning).toBe('原提供商已删除')
    expect(resolveFetchStepMeta(step({ kind: 'fetchProvider', fetchProviderId: 'fp1' }), overview).warning).toBeNull()
    expect(resolveFetchStepMeta(step({ kind: 'fetchProvider', fetchProviderId: 'fp2' }), overview).warning).toBe('缺少密钥')
    expect(resolveFetchStepMeta(step({ kind: 'fetchProvider', fetchProviderId: 'fp3' }), overview).warning).toBeNull()
    const deleted = resolveFetchStepMeta(step({ kind: 'fetchProvider', fetchProviderId: 'gone' }), overview)
    expect(deleted.title).toBe('已删除的提供商')
    expect(deleted.warning).toBe('该服务已删除')
    expect(deleted.costTier).toBe('paidApi')
    expect(FETCH_KIND_META.crawl4ai.requiresBaseUrl).toBe(true)
  })
})

describe('WebFetchOverviewPage', () => {
  it('shows loading state when overview is null', () => {
    render(
      <WebFetchOverviewPage
        overview={null}
        onOverviewChange={() => {}}
        onOpenProviders={() => {}}
      />,
    )
    expect(screen.getByText('正在加载网页抓取配置…')).toBeTruthy()
  })

  it('renders all step kinds, reorders, toggles, removes, sorts, changes policy, and reports errors', async () => {
    const user = userEvent.setup()
    const fpPresent = makeFetchProvider({ id: 'fp1', kind: 'firecrawl', name: 'Firecrawl', costTier: 'paidApi' })
    const steps: FetchPipelineStep[] = [
      { id: 'local-http', target: { kind: 'localHttp' }, enabled: true },
      { id: 'local-browser', target: { kind: 'localBrowser' }, enabled: false },
      { id: 'model-p1', target: { kind: 'reusedModelProvider', providerId: 'p1', adapterKind: 'zhipu' }, enabled: true },
      {
        id: 'model-gone',
        target: { kind: 'reusedModelProvider', providerId: 'gone', adapterKind: 'jina' },
        enabled: true,
      },
      {
        id: 'search-s1',
        target: { kind: 'reusedSearchProvider', searchProviderId: 's1', adapterKind: 'exa' },
        enabled: true,
      },
      { id: 'fetch-fp', target: { kind: 'fetchProvider', fetchProviderId: 'fp1' }, enabled: true },
      { id: 'fetch-gone', target: { kind: 'fetchProvider', fetchProviderId: 'gone' }, enabled: false },
    ]
    const overview: FetchOverview = {
      config: { paidFallbackPolicy: 'askBeforePaid', steps },
      modelCandidates: [
        makeCandidate({ sourceId: 'p1', sourceName: '智谱 AI', adapterKind: 'zhipu', unavailableReason: null }),
      ],
      searchCandidates: [
        makeCandidate({ sourceCategory: 'searchProvider', sourceId: 's1', sourceName: 'Exa', adapterKind: 'exa' }),
      ],
      fetchProviders: [fpPresent],
    }
    const updates: Array<{ paidFallbackPolicy: string; steps: FetchPipelineStep[] }> = []
    let failUpdate = false
    patchApi({
      fetchPipelineUpdate: async (input: unknown) => {
        const cfg = input as { paidFallbackPolicy: FetchOverview['config']['paidFallbackPolicy']; steps: FetchPipelineStep[] }
        updates.push(cfg)
        if (failUpdate) throw makeAppError('invalid', 'pipeline failed')
        return { ...structuredClone(overview), config: { paidFallbackPolicy: cfg.paidFallbackPolicy, steps: cfg.steps } }
      },
    })
    const onOverviewChange = mock((_next: FetchOverview) => {})
    const onOpenProviders = mock(() => {})
    const { rerender } = render(
      <WebFetchOverviewPage
        overview={overview}
        onOverviewChange={onOverviewChange}
        onOpenProviders={onOpenProviders}
      />,
    )
    expect(screen.getByText('本地静态抓取')).toBeTruthy()
    expect(screen.getByText('本地内部浏览器')).toBeTruthy()
    expect(screen.getByText('智谱 AI · 智谱 Web Reader')).toBeTruthy()
    expect(screen.getByText('原模型厂商已删除')).toBeTruthy()
    expect(screen.getByText('Exa · Exa Contents')).toBeTruthy()
    expect(screen.getByText('Firecrawl')).toBeTruthy()
    expect(screen.getByText('已删除的提供商')).toBeTruthy()
    expect(screen.getByText('该服务已删除')).toBeTruthy()
    expect(screen.getByText('3 项')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /从抓取顺序移除 本地静态抓取/ })).toBeNull()

    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    expect(onOpenProviders).toHaveBeenCalledTimes(1)

    // Reorder: move localBrowser up (index 1 -> 0), then model-p1 down (index 2 -> 3)
    const upLocal = screen.getByRole('button', { name: '将 本地内部浏览器 上移' })
    expect(screen.getByRole('button', { name: '将 本地静态抓取 上移' }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: '将 已删除的提供商 下移' }).hasAttribute('disabled')).toBe(true)
    await user.click(upLocal)
    await waitUntil(() => updates.length === 1)
    expect(updates[0]!.steps.map((s) => s.id).slice(0, 2)).toEqual(['local-browser', 'local-http'])
    await user.click(screen.getByRole('button', { name: '将 智谱 AI · 智谱 Web Reader 下移' }))
    await waitUntil(() => updates.length === 2)
    expect(updates[1]!.steps.map((s) => s.id).indexOf('model-p1')).toBe(3)
    expect(onOverviewChange).toHaveBeenCalled()

    // Toggle step and remove step
    await user.click(screen.getByRole('switch', { name: '启用 本地静态抓取' }))
    await waitUntil(() => updates.length === 3)
    expect(updates[2]!.steps[0]!.enabled).toBe(false)
    await user.click(screen.getByRole('button', { name: '从抓取顺序移除 Firecrawl' }))
    await waitUntil(() => updates.length === 4)
    expect(updates[3]!.steps.some((s) => s.id === 'fetch-fp')).toBe(false)

    // Sort by cost
    await user.click(screen.getByRole('button', { name: /按费用排序/ }))
    await waitUntil(() => updates.length === 5)
    const sorted = updates[4]!.steps
    expect(sorted[0]!.target.kind).toBe('localHttp')
    expect(sorted[sorted.length - 1]!.target.kind).toBe('fetchProvider')

    // Policy select
    await user.click(document.getElementById('fetch-paid-policy')!)
    const list = await screen.findByRole('listbox')
    await user.click(within(list).getByRole('option', { name: '仅使用免费本地' }))
    await waitUntil(() => updates.length === 6)
    expect(updates[5]!.paidFallbackPolicy).toBe('localOnly')
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)

    // Error path
    failUpdate = true
    await user.click(screen.getByRole('switch', { name: '启用 本地静态抓取' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'pipeline failed')

    // Local-only policy marks non-freeLocal steps paused
    rerender(
      <WebFetchOverviewPage
        overview={{
          ...overview,
          config: { paidFallbackPolicy: 'localOnly', steps },
        }}
        onOverviewChange={onOverviewChange}
        onOpenProviders={onOpenProviders}
      />,
    )
    expect(screen.getByRole('alert').textContent).toBe('pipeline failed')
    expect(screen.getAllByText('已暂停').length).toBeGreaterThan(0)

    // Single-step disables sort button
    rerender(
      <WebFetchOverviewPage
        overview={{
          ...overview,
          config: { paidFallbackPolicy: 'autoFallback', steps: [steps[0]!] },
        }}
        onOverviewChange={onOverviewChange}
        onOpenProviders={onOpenProviders}
      />,
    )
    expect(screen.getByRole('button', { name: /按费用排序/ }).hasAttribute('disabled')).toBe(true)
  })
})

describe('WebFetchNewPage', () => {
  const preview: FetchProviderTestPreview = {
    providerName: 'Firecrawl',
    kind: 'firecrawl',
    costTier: 'paidApi',
    endpoint: 'api.firecrawl.dev/v2/scrape',
    testUrl: 'https://example.com',
    potentialCostNote: '消耗 1 credit。',
  }
  void preview

  it('handles kinds, optional auth, validation, busy state, creation payloads, and errors', async () => {
    const user = userEvent.setup()
    const createCalls: FetchProviderCreateInput[] = []
    let failCreate = false
    patchApi({
      fetchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as FetchProviderCreateInput
        createCalls.push(input)
        if (failCreate) throw makeAppError('invalid', 'create failed')
        return makeFetchProvider({
          id: `fp-${createCalls.length}`,
          kind: input.kind,
          name: input.name,
          baseUrl: input.baseUrl ?? null,
          accountId: input.accountId ?? null,
          authOptional: Boolean(input.authOptional),
          hasKey: Boolean(input.apiKey),
        })
      },
    })
    const onSaved = mock((_p: FetchProviderInfo) => {})
    const dirtyCalls: boolean[] = []
    const onDirtyChange = mock((d: boolean) => dirtyCalls.push(d))
    const view = render(<WebFetchNewPage onSaved={onSaved} onDirtyChange={onDirtyChange} />)
    expect(screen.getByText(/端点：api\.firecrawl\.dev\/v2\/scrape/)).toBeTruthy()
    expect((screen.getByLabelText('显示名称') as HTMLInputElement).placeholder).toBe('Firecrawl')
    const form = view.container.querySelector('form')!
    expect(screen.getByRole('switch', { name: '创建后加入自定义抓取顺序' }).getAttribute('aria-checked')).toBe('true')
    // default firecrawl missing key -> button disabled; submit via form shows error
    fireEvent.submit(form)
    expect(screen.getByRole('alert').textContent).toBe('请输入 API Key。')
    const keyInput = screen.getByLabelText('API Key') as HTMLInputElement
    expect(keyInput.placeholder).toBe('fc-…')
    await user.type(screen.getByLabelText('显示名称'), '  My Crawl')
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(true)
    await user.type(keyInput, ' fc-key ')
    // custom local base url enables optional auth
    expect(screen.queryByRole('switch', { name: '允许无密钥模式' })).toBeNull()
    const baseUrlInput = screen.getByLabelText('自定义地址（可选，用于自托管）') as HTMLInputElement
    fireEvent.change(baseUrlInput, { target: { value: 'http://localhost:3002' } })
    expect(screen.getByRole('switch', { name: '允许无密钥模式' })).toBeTruthy()
    await user.click(screen.getByRole('switch', { name: '允许无密钥模式' }))
    expect((screen.getByLabelText('API Key') as HTMLInputElement).placeholder).toBe('fc-…（可留空）')
    await user.click(screen.getByRole('switch', { name: '创建后加入自定义抓取顺序' }))

    const pending = deferred<FetchProviderInfo>()
    patchApi({ fetchProviderCreate: () => pending.promise })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    expect(screen.getByRole('button', { name: '添加中…' }).hasAttribute('disabled')).toBe(true)
    const created = makeFetchProvider({ id: 'fp-created', name: 'My Crawl' })
    await act(async () => {
      pending.resolve(created)
    })
    await waitUntil(() => onSaved.mock.calls.length === 1)
    expect(onSaved).toHaveBeenCalledWith(created)
    expect((screen.getByLabelText('API Key') as HTMLInputElement).value).toBe('')
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(false)

    // Switch to jina: optional auth auto-on, base/url hidden, create payload
    patchApi({
      fetchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as FetchProviderCreateInput
        createCalls.push(input)
        return makeFetchProvider({ id: 'fp-jina', kind: input.kind, name: input.name })
      },
    })
    await chooseSelectById(user, 'fp-kind', /AI 原生 · Jina Reader/)
    expect(screen.queryByLabelText(/自定义地址/)).toBeNull()
    expect(screen.getByRole('switch', { name: '允许无密钥模式' }).getAttribute('aria-checked')).toBe('true')
    expect((screen.getByLabelText('API Key（可选）') as HTMLInputElement).placeholder).toBe('jina_…（可留空）')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => createCalls.length === 1)
    expect(createCalls[0]).toEqual({
      kind: 'jina',
      name: 'My Crawl',
      apiKey: null,
      baseUrl: null,
      accountId: null,
      authOptional: true,
      addToPipeline: false,
    })

    // crawl4ai: default base url, required validation, create
    await chooseSelectById(user, 'fp-kind', /自托管 · Crawl4AI/)
    const crawlUrl = screen.getByLabelText('服务地址 (Base URL)') as HTMLInputElement
    expect(crawlUrl.value).toBe('http://localhost:11235')
    fireEvent.change(crawlUrl, { target: { value: '  ' } })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    expect(screen.getByRole('alert').textContent).toBe('请填写服务地址 (Base URL)。')
    fireEvent.change(crawlUrl, { target: { value: ' http://localhost:11235 ' } })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => createCalls.length === 2)
    expect(createCalls[1]).toMatchObject({
      kind: 'crawl4ai',
      baseUrl: 'http://localhost:11235',
      apiKey: null,
      authOptional: true,
    })

    // cloudflare: requires account id, clears account id when switching to firecrawl
    await chooseSelectById(user, 'fp-kind', /Cloudflare Browser Rendering/)
    expect(screen.queryByRole('switch', { name: '允许无密钥模式' })).toBeNull()
    expect((screen.getByLabelText('API Token') as HTMLInputElement).placeholder).toBe('Cloudflare API Token')
    fireEvent.change(screen.getByLabelText('API Token'), { target: { value: ' cf-key ' } })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    expect(screen.getByRole('alert').textContent).toBe('请填写 Cloudflare Account ID。')
    await user.type(screen.getByLabelText('Cloudflare Account ID'), ' acct-9 ')
    fireEvent.submit(view.container.querySelector('form')!)
    await waitUntil(() => createCalls.length === 3)
    expect(createCalls[2]).toMatchObject({
      kind: 'cloudflare',
      accountId: 'acct-9',
      apiKey: 'cf-key',
      baseUrl: null,
      authOptional: false,
    })
    await chooseSelectById(user, 'fp-kind', /AI 原生 · Firecrawl/)
    expect(screen.queryByLabelText('Cloudflare Account ID')).toBeNull()
    expect((document.getElementById('fp-base-url') as HTMLInputElement).value).toBe('')

    // firecrawl remote base url, missing key error, creation failure
    fireEvent.submit(view.container.querySelector('form')!)
    expect(screen.getByRole('alert').textContent).toBe('请输入 API Key。')
    fireEvent.change(document.getElementById('fp-base-url')!, { target: { value: 'https://api.firecrawl.dev' } })
    fireEvent.change(document.getElementById('fp-key')!, { target: { value: 'fc-2' } })
    failCreate = true
    patchApi({
      fetchProviderCreate: async (inputRaw: unknown) => {
        createCalls.push(inputRaw as FetchProviderCreateInput)
        throw makeAppError('invalid', 'create failed')
      },
    })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'create failed')
    expect(failCreate).toBe(true)
    view.unmount()
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(false)
  })
})

describe('WebFetchDetailPage', () => {
  const preview: FetchProviderTestPreview = {
    providerName: 'Firecrawl',
    kind: 'firecrawl',
    costTier: 'paidApi',
    endpoint: 'api.firecrawl.dev/v2/scrape',
    testUrl: 'https://example.com',
    potentialCostNote: '消耗 1 credit。',
  }

  function renderDetail(provider: FetchProviderInfo, callbacks: Partial<{
    onUpdated: (p: FetchProviderInfo) => void
    onDeleted: (id: string) => void
    onDirtyChange: (d: boolean) => void
  }> = {}) {
    const onUpdated = mock(callbacks.onUpdated ?? (() => {}))
    const onDeleted = mock(callbacks.onDeleted ?? (() => {}))
    const onDirtyChange = mock(callbacks.onDirtyChange ?? (() => {}))
    const view = render(
      <WebFetchDetailPage
        provider={provider}
        onUpdated={onUpdated}
        onDeleted={onDeleted}
        onDirtyChange={onDirtyChange}
      />,
    )
    return { ...view, onUpdated, onDeleted, onDirtyChange }
  }

  it('saves details for base-url/account-id kinds, saves/clears key, and reports errors', async () => {
    const user = userEvent.setup()
    const provider = makeFetchProvider({
      id: 'fp1',
      kind: 'firecrawl',
      name: 'Firecrawl',
      baseUrl: 'https://custom.example/v1',
      accountId: null,
      hasKey: true,
    })
    let current = provider
    const updateCalls: unknown[] = []
    const setKeyCalls: Array<[string, string]> = []
    const clearCalls: string[] = []
    let failUpdate = false
    let failSetKey = false
    let failClear = false
    patchApi({
      fetchProviderUpdate: async (input: unknown) => {
        updateCalls.push(input)
        if (failUpdate) throw makeAppError('invalid', 'update failed')
        const patch = input as { name?: string; baseUrl?: string; clearBaseUrl?: boolean }
        current = {
          ...current,
          name: patch.name ?? current.name,
          baseUrl: patch.clearBaseUrl ? null : (patch.baseUrl ?? current.baseUrl),
        }
        return structuredClone(current)
      },
      fetchProviderSetKey: async (id: string, key: string) => {
        setKeyCalls.push([id, key])
        if (failSetKey) throw makeAppError('auth', 'key failed')
        return structuredClone(current)
      },
      fetchProviderClearKey: async (id: string) => {
        clearCalls.push(id)
        if (failClear) throw makeAppError('invalid', 'clear failed')
        return { ...current, hasKey: false }
      },
      fetchProviderTestPreview: async () => preview,
      fetchProviderTest: async () => ({
        provider: { ...current, lastTestStatus: 'ok' },
        status: 'ok',
        durationMs: 10,
        message: '抓取成功',
        title: 'Title',
        excerptChars: 50,
      }),
      fetchProviderDelete: async () => {},
    })
    const { onUpdated, onDeleted, onDirtyChange, unmount } = renderDetail(provider)
    expect(screen.getByText('Firecrawl')).toBeTruthy()
    expect(screen.getByText('独立付费')).toBeTruthy()
    expect(screen.getByText('已配置')).toBeTruthy()
    expect(screen.getByText(FETCH_KIND_META.firecrawl.costHint)).toBeTruthy()
    const nameInput = screen.getByLabelText('名称') as HTMLInputElement
    const baseUrlInput = screen.getByLabelText('自定义地址（可选）') as HTMLInputElement
    const saveButton = screen.getByRole('button', { name: '保存更改' })
    expect(saveButton.hasAttribute('disabled')).toBe(true)
    await user.clear(nameInput)
    expect(saveButton.hasAttribute('disabled')).toBe(true)
    await user.type(nameInput, '  Renamed ')
    expect(onDirtyChange).toHaveBeenLastCalledWith(true)
    fireEvent.change(baseUrlInput, { target: { value: '  ' } })

    const pending = deferred<FetchProviderInfo>()
    patchApi({ fetchProviderUpdate: () => pending.promise })
    await user.click(saveButton)
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pending.resolve(current)
    })
    await waitUntil(() => onUpdated.mock.calls.length === 1)
    expect(updateCalls).toEqual([])
    patchApi({
      fetchProviderUpdate: async (input: unknown) => {
        updateCalls.push(input)
        if (failUpdate) throw makeAppError('invalid', 'update failed')
        const patch = input as { name?: string }
        current = { ...current, name: patch.name ?? current.name, baseUrl: null }
        return structuredClone(current)
      },
    })
    await user.click(screen.getByRole('button', { name: '保存更改' }))
    await waitUntil(() => updateCalls.length === 1)
    expect(updateCalls[0]).toEqual({
      id: 'fp1',
      name: 'Renamed',
      baseUrl: undefined,
      clearBaseUrl: true,
      accountId: undefined,
      clearAccountId: false,
      authOptional: false,
    })

    failUpdate = true
    await user.type(nameInput, 'x')
    await user.click(screen.getByRole('button', { name: '保存更改' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'update failed')
    failUpdate = false

    // save key empty + success + error; clear key success/error
    const keyInput = screen.getByPlaceholderText('已设置，输入新密钥以替换') as HTMLInputElement
    const keyForm = keyInput.closest('form')!
    fireEvent.submit(keyForm)
    expect(screen.getByRole('alert').textContent).toBe('请输入新的 API Key。')
    fireEvent.change(keyInput, { target: { value: ' new-key ' } })
    await user.click(within(keyForm).getByRole('button', { name: '保存' }))
    await waitUntil(() => setKeyCalls.length === 1)
    expect(setKeyCalls[0]).toEqual(['fp1', ' new-key '])
    expect(keyInput.value).toBe('')
    failSetKey = true
    fireEvent.change(keyInput, { target: { value: 'bad' } })
    await user.click(within(keyForm).getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'key failed')
    failSetKey = false

    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => clearCalls.length === 1)
    expect(clearCalls[0]).toBe('fp1')
    failClear = true
    patchApi({
      fetchProviderClearKey: async () => {
        throw makeAppError('invalid', 'clear failed')
      },
    })
    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'clear failed')

    // Delete cancel/confirm/error
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除检索提供商？' })
    expect(dialog.textContent).toContain('Firecrawl')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    patchApi({
      fetchProviderDelete: async () => {
        throw makeAppError('invalid', 'delete failed')
      },
    })
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除检索提供商？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'delete failed')
    patchApi({ fetchProviderDelete: async () => {} })
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除检索提供商？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => onDeleted.mock.calls.length === 1)
    expect(onDeleted).toHaveBeenCalledWith('fp1')
    unmount()
    expect(onDirtyChange).toHaveBeenLastCalledWith(false)
  })

  it('handles cloudflare account ids, jina optional auth, local firecrawl URL, and errors', async () => {
    const user = userEvent.setup()
    const updateCalls: unknown[] = []
    patchApi({
      fetchProviderUpdate: async (input: unknown) => {
        updateCalls.push(input)
        return makeFetchProvider({ id: 'cf', kind: 'cloudflare', name: 'CF', accountId: null })
      },
    })
    const cf = makeFetchProvider({
      id: 'cf',
      kind: 'cloudflare',
      name: 'Cloudflare',
      accountId: 'acct-old',
      baseUrl: null,
      authOptional: false,
      hasKey: true,
    })
    const cfView = renderDetail(cf)
    const accInput = screen.getByLabelText('Cloudflare Account ID') as HTMLInputElement
    expect(accInput.value).toBe('acct-old')
    fireEvent.change(accInput, { target: { value: '  ' } })
    await user.click(screen.getByRole('button', { name: '保存更改' }))
    await waitUntil(() => updateCalls.length === 1)
    expect(updateCalls[0]).toEqual({
      id: 'cf',
      name: 'Cloudflare',
      baseUrl: undefined,
      clearBaseUrl: false,
      accountId: undefined,
      clearAccountId: true,
      authOptional: false,
    })
    cfView.unmount()

    // jina optional auth switch and payload
    updateCalls.length = 0
    patchApi({
      fetchProviderUpdate: async (input: unknown) => {
        updateCalls.push(input)
        return makeFetchProvider({ id: 'jina', kind: 'jina', name: 'Jina', authOptional: true })
      },
    })
    const jina = makeFetchProvider({
      id: 'jina',
      kind: 'jina',
      name: 'Jina',
      baseUrl: null,
      accountId: null,
      authOptional: false,
      hasKey: true,
    })
    const jinaView = renderDetail(jina)
    const optSwitch = screen.getByRole('switch', { name: '允许无密钥模式' })
    expect(optSwitch.getAttribute('aria-checked')).toBe('false')
    await user.click(optSwitch)
    await user.click(screen.getByRole('button', { name: '保存更改' }))
    await waitUntil(() => updateCalls.length === 1)
    expect(updateCalls[0]).toMatchObject({
      id: 'jina',
      authOptional: true,
      baseUrl: undefined,
      clearBaseUrl: false,
      clearAccountId: false,
      accountId: undefined,
    })
    jinaView.unmount()

    // firecrawl local URL enables optional auth
    patchApi({
      fetchProviderUpdate: async (input: unknown) => {
        updateCalls.push(input)
        return makeFetchProvider({ id: 'local', kind: 'firecrawl', name: 'Local' })
      },
    })
    const local = makeFetchProvider({
      id: 'local',
      kind: 'firecrawl',
      name: 'Local',
      baseUrl: 'http://127.0.0.1:3002',
      authOptional: false,
      hasKey: true,
    })
    const localView = renderDetail(local)
    const localOpt = screen.getByRole('switch', { name: '允许无密钥模式' })
    await user.click(localOpt)
    await user.click(screen.getByRole('button', { name: '保存更改' }))
    await waitUntil(() => updateCalls.length === 2)
    expect(updateCalls[1]).toMatchObject({ id: 'local', baseUrl: 'http://127.0.0.1:3002', authOptional: true })
    localView.unmount()
  })

  it('opens test preview, runs tests with provider update/null/status/errors, and disabled test button', async () => {
    const user = userEvent.setup()
    const base = makeFetchProvider({
      id: 'fp1',
      name: 'Firecrawl',
      kind: 'firecrawl',
      hasKey: true,
      authOptional: false,
    })
    const testCalls: string[] = []
    let previewFail = false
    let testFail = false
    let testResult: FetchProviderTestResult = {
      provider: makeFetchProvider({ ...base, lastTestStatus: 'ok' }),
      status: 'ok',
      durationMs: 8,
      message: '抓取成功',
      title: 'T',
      excerptChars: 10,
    }
    patchApi({
      fetchProviderTestPreview: async () => {
        if (previewFail) throw makeAppError('invalid', 'preview failed')
        return { ...preview, providerName: 'Firecrawl' }
      },
      fetchProviderTest: async (id: string) => {
        testCalls.push(id)
        if (testFail) throw makeAppError('internal', 'test failed')
        return testResult
      },
    })
    const { onUpdated, rerender, onDirtyChange } = renderDetail(base)
    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    expect(dialog.textContent).toContain('Firecrawl')
    expect(dialog.textContent).toContain(preview.endpoint)
    expect(dialog.textContent).toContain(preview.potentialCostNote)
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    previewFail = true
    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'preview failed')
    previewFail = false

    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('抓取成功') !== null)
    expect(onUpdated).toHaveBeenCalledTimes(1)
    expect(testCalls[0]).toBe('fp1')

    testResult = { ...testResult, provider: null, status: 'error', message: '失败' }
    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('失败') !== null)
    expect(onUpdated).toHaveBeenCalledTimes(1)

    testFail = true
    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'test failed')
    testFail = false

    const pending = deferred<FetchProviderTestResult>()
    patchApi({ fetchProviderTest: () => pending.promise })
    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.getByRole('button', { name: '测试中…' }).hasAttribute('disabled'))
    await act(async () => {
      pending.resolve(testResult)
    })
    await waitUntil(() => screen.queryByRole('button', { name: /测试连接/ }) !== null)

    // Provider changes reset local fields; missing key disables test unless optionalAuth
    const noKeyNoOptional = makeFetchProvider({
      ...base,
      id: 'fp2',
      name: 'NoKey',
      hasKey: false,
      authOptional: false,
      baseUrl: null,
    })
    rerender(
      <WebFetchDetailPage
        provider={noKeyNoOptional}
        onUpdated={onUpdated}
        onDeleted={() => {}}
        onDirtyChange={onDirtyChange}
      />,
    )
    expect((screen.getByLabelText('名称') as HTMLInputElement).value).toBe('NoKey')
    expect(screen.getByRole('button', { name: /测试连接/ }).hasAttribute('disabled')).toBe(true)
    expect(screen.queryByRole('button', { name: '清除' })).toBeNull()

    const noKeyOptional = {
      ...noKeyNoOptional,
      id: 'fp3',
      name: 'Optional',
      authOptional: true,
      lastTestStatus: null,
    }
    rerender(
      <WebFetchDetailPage
        provider={noKeyOptional}
        onUpdated={onUpdated}
        onDeleted={() => {}}
        onDirtyChange={onDirtyChange}
      />,
    )
    expect(screen.getByRole('button', { name: /测试连接/ }).hasAttribute('disabled')).toBe(false)
    expect(screen.getByText('无密钥模式')).toBeTruthy()

    // success and danger status badge variants
    const okProvider = { ...noKeyNoOptional, id: 'fp4', name: 'OK', hasKey: true, lastTestStatus: 'ok' as const }
    rerender(
      <WebFetchDetailPage
        provider={okProvider}
        onUpdated={onUpdated}
        onDeleted={() => {}}
        onDirtyChange={onDirtyChange}
      />,
    )
    expect(screen.getByText('可用')).toBeTruthy()
    rerender(
      <WebFetchDetailPage
        provider={{ ...okProvider, id: 'fp5', lastTestStatus: 'authFailed' }}
        onUpdated={onUpdated}
        onDeleted={() => {}}
        onDirtyChange={onDirtyChange}
      />,
    )
    expect(screen.getByText('认证失败')).toBeTruthy()
  })
})

describe('MCP hierarchy', () => {
  it('McpListPage shows empty state and server rows with status tones', async () => {
    const user = userEvent.setup()
    const onAdd = mock(() => {})
    const onSelect = mock((id: string) => id)
    const { unmount } = render(<McpListPage servers={[]} onAdd={onAdd} onSelect={onSelect} />)
    expect(screen.getByText('尚未添加 MCP 服务')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /添加服务/ }))
    expect(onAdd).toHaveBeenCalledTimes(1)
    unmount()

    patchApi({
      runtimePreferencesGet: async () => ({ ...structuredClone(DEFAULT_PREFS), allowedTools: ['mcp.m1.read'] }),
    })
    await store.loadRuntimePreferences()
    const servers: McpServerInfo[] = [
      makeMcpServer({ connected: true, tools: [makeMcpTool()] }, { id: 'm1', name: 'Connected' }),
      makeMcpServer({ connected: false }, { id: 'm2', name: 'Disconnected' }),
      makeMcpServer({ connected: true, tools: [] }, { id: 'm3', name: 'EmptyTools' }),
      makeMcpServer({ connected: true, tools: [makeMcpTool()] }, { id: 'm4', name: 'Disabled', enabled: false }),
    ]
    render(<McpListPage servers={servers} onAdd={onAdd} onSelect={onSelect} />)
    expect(screen.getByText('已连接 · 1/1')).toBeTruthy()
    expect(screen.getByText('未连接')).toBeTruthy()
    expect(screen.getByText('已连接')).toBeTruthy()
    expect(screen.getByText('已关闭')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /Connected/ }))
    await user.click(screen.getByRole('button', { name: /Disconnected/ }))
    expect(onSelect).toHaveBeenCalledWith('m1')
    expect(onSelect).toHaveBeenCalledWith('m2')
    await user.click(screen.getAllByRole('button', { name: /添加服务/ })[0]!)
    expect(onAdd).toHaveBeenCalledTimes(2)
  })

  it('McpDetailPage connects/disconnects, refreshes tools, navigates, toggles status messages, and deletes', async () => {
    const user = userEvent.setup()
    const connectedServer = makeMcpServer(
      {
        connected: true,
        statusMessage: '一切正常',
        configuredCredentials: ['TOKEN'],
        tools: [
          makeMcpTool(),
          makeMcpTool({ name: 'write', registryName: 'mcp.m1.write', title: null, supported: false }),
        ],
      },
      { id: 'm1', name: 'Files', environmentVariables: ['TOKEN', 'OTHER'] },
    )
    patchApi({
      runtimePreferencesGet: async () => ({ ...structuredClone(DEFAULT_PREFS), allowedTools: ['mcp.m1.read'] }),
      agentToolList: async () => [],
      mcpServerDisconnect: async () => makeMcpServer({ connected: false }, { id: 'm1', name: 'Files' }),
      mcpServerConnect: async () => makeMcpServer({ connected: true, statusMessage: '已连接' }, { id: 'm1', name: 'Files' }),
      mcpServerRemove: async () => {},
    })
    await store.loadRuntimePreferences()
    const onOpenConfig = mock(() => {})
    const onOpenCredentials = mock(() => {})
    const onOpenTools = mock(() => {})
    const onUpdated = mock((_s: McpServerInfo) => {})
    const onDeleted = mock((_id: string) => {})
    const pendingDisconnect = deferred<McpServerInfo>()
    patchApi({ mcpServerDisconnect: () => pendingDisconnect.promise })
    const view = render(
      <McpDetailPage
        server={connectedServer}
        onOpenConfig={onOpenConfig}
        onOpenCredentials={onOpenCredentials}
        onOpenTools={onOpenTools}
        onUpdated={onUpdated}
        onDeleted={onDeleted}
      />,
    )
    expect(screen.getByText('本机进程')).toBeTruthy()
    expect(screen.getByText('已连接 · 1/2')).toBeTruthy()
    expect(screen.getByText('1/2 已配置')).toBeTruthy()
    expect(screen.getByText('已允许 1/2')).toBeTruthy()
    expect(screen.getByText('一切正常')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /连接配置/ }))
    await user.click(screen.getByRole('button', { name: /凭据管理/ }))
    await user.click(screen.getByRole('button', { name: /已发现工具/ }))
    expect(onOpenConfig).toHaveBeenCalledTimes(1)
    expect(onOpenCredentials).toHaveBeenCalledTimes(1)
    expect(onOpenTools).toHaveBeenCalledTimes(1)

    // Disconnect pending -> busy label
    await user.click(screen.getByRole('button', { name: '断开' }))
    expect(screen.getByRole('button', { name: '处理中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pendingDisconnect.resolve(makeMcpServer({ connected: false }, { id: 'm1', name: 'Files' }))
    })
    await waitUntil(() => onUpdated.mock.calls.length === 1)

    // Refresh tools chain success
    patchApi({
      mcpServerDisconnect: async () => makeMcpServer({ connected: false }, { id: 'm1', name: 'Files' }),
      mcpServerConnect: async () => makeMcpServer({ connected: true }, { id: 'm1', name: 'Files' }),
    })
    await user.click(screen.getByRole('button', { name: /刷新工具/ }))
    await waitUntil(() => onUpdated.mock.calls.length === 2)
    expect(onUpdated.mock.calls[1]![0].connected).toBe(true)

    // Refresh tools chain failure
    patchApi({
      mcpServerDisconnect: async () => {
        throw makeAppError('invalid', 'refresh failed')
      },
    })
    await user.click(screen.getByRole('button', { name: /刷新工具/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'refresh failed')
    expect(screen.queryByText('一切正常')).toBeNull()

    // Delete cancel then confirm success
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除 MCP 服务？' })
    expect(dialog.textContent).toContain('Files')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除 MCP 服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => onDeleted.mock.calls.length === 1)
    expect(onDeleted).toHaveBeenCalledWith('m1')
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // Delete failure closes dialog and shows error; HTTP transport labels
    patchApi({
      mcpServerRemove: async () => {
        throw makeAppError('internal', 'remove failed')
      },
      mcpServerConnect: async () => {
        throw makeAppError('internal', 'connect failed')
      },
      mcpServerDisconnect: async () => {
        throw makeAppError('internal', 'disconnect failed')
      },
    })
    const httpServer = makeMcpServer(
      { connected: false, tools: [], statusMessage: 'ready elsewhere' },
      { id: 'm2', name: 'Remote', transport: 'streamableHttp', url: 'https://mcp.example/mcp', environmentVariables: [] },
    )
    view.unmount()
    render(
      <McpDetailPage
        server={httpServer}
        onOpenConfig={onOpenConfig}
        onOpenCredentials={onOpenCredentials}
        onOpenTools={onOpenTools}
        onUpdated={onUpdated}
        onDeleted={onDeleted}
      />,
    )
    expect(screen.getByText('HTTP')).toBeTruthy()
    expect(screen.getByText('0/1 已配置')).toBeTruthy()
    expect(screen.getByText('未发现')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '连接' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'connect failed')
    expect(screen.queryByText('ready elsewhere')).toBeNull()
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除 MCP 服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'remove failed')
    expect(screen.queryByRole('alertdialog')).toBeNull()
  })

  it('McpNewPage and McpConfigPage save transports with payload normalization and errors', async () => {
    const user = userEvent.setup()
    const saveCalls: McpServerInput[] = []
    let failSave = false
    patchApi({
      mcpServerSave: async (input: McpServerInput) => {
        saveCalls.push(input)
        if (failSave) throw makeAppError('invalid', 'save failed')
        return makeMcpServer({}, { ...input, id: input.id ?? 'new-id' })
      },
    })
    const onSaved = mock((_s: McpServerInfo) => {})
    const dirtyCalls: boolean[] = []
    const onDirtyChange = mock((d: boolean) => dirtyCalls.push(d))
    const view = render(<McpNewPage onSaved={onSaved} onDirtyChange={onDirtyChange} />)
    expect(dirtyCalls[0]).toBe(false)
    expect(screen.getByRole('button', { name: '添加' }).hasAttribute('disabled')).toBe(true)
    const nameInput = screen.getByLabelText('名称') as HTMLInputElement
    await user.type(nameInput, '  New Server  ')
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(true)
    fireEvent.change(screen.getByLabelText('可执行文件路径'), { target: { value: '  C:\\bin\\mcp.exe  ' } })
    fireEvent.change(screen.getByLabelText('参数（每行一个）'), { target: { value: '  --flag  \n\n --other ' } })
    fireEvent.change(screen.getByLabelText('工作目录（可选）'), { target: { value: '  C:\\work  ' } })
    fireEvent.change(screen.getByLabelText('环境变量名（每行一个）'), { target: { value: ' TOKEN \n\n OTHER ' } })
    await user.click(screen.getByRole('switch', { name: '启用' }))
    const pending = deferred<McpServerInfo>()
    patchApi({ mcpServerSave: () => pending.promise })
    await user.click(screen.getByRole('button', { name: '添加' }))
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pending.resolve(makeMcpServer({}, { id: 'new-id', name: 'New Server' }))
    })
    await waitUntil(() => onSaved.mock.calls.length === 1)
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(false)
    view.unmount()

    // Submit stdio payload and error branch
    patchApi({
      mcpServerSave: async (input: McpServerInput) => {
        saveCalls.push(input)
        throw makeAppError('invalid', 'save failed')
      },
    })
    const view2 = render(<McpNewPage onSaved={onSaved} onDirtyChange={onDirtyChange} />)
    await user.type(screen.getByLabelText('名称'), ' Stdio Server ')
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'save failed')
    const payload = saveCalls[saveCalls.length - 1]!
    expect(payload).toMatchObject({
      id: null,
      name: 'Stdio Server',
      transport: 'stdio',
      enabled: true,
      command: null,
      workingDirectory: null,
      args: [],
      environmentVariables: [],
      url: null,
      allowPrivateNetwork: false,
    })
    failSave = false
    view2.unmount()

    // Configure HTTP server existing
    const server = makeMcpServer(
      {},
      {
        id: 'm1',
        name: 'Existing',
        transport: 'stdio',
        enabled: true,
        command: 'cmd',
        args: ['--a', 'b'],
        workingDirectory: 'C:\\old',
        environmentVariables: ['TOKEN'],
        url: null,
        allowPrivateNetwork: false,
      },
    )
    patchApi({
      mcpServerSave: async (input: McpServerInput) => {
        saveCalls.push(input)
        return makeMcpServer({}, { ...input, id: 'm1' })
      },
    })
    const onSaved2 = mock(() => {})
    const dirty2: boolean[] = []
    render(<McpConfigPage server={server} onSaved={onSaved2} onDirtyChange={(d) => dirty2.push(d)} />)
    expect((screen.getByLabelText('名称') as HTMLInputElement).value).toBe('Existing')
    expect((screen.getByLabelText('可执行文件路径') as HTMLInputElement).value).toBe('cmd')
    expect((screen.getByLabelText('参数（每行一个）') as HTMLTextAreaElement).value).toBe('--a\nb')
    expect((screen.getByLabelText('工作目录（可选）') as HTMLInputElement).value).toBe('C:\\old')
    expect((screen.getByLabelText('环境变量名（每行一个）') as HTMLTextAreaElement).value).toBe('TOKEN')
    expect(dirty2[0]).toBe(false)
    await user.clear(screen.getByLabelText('名称'))
    await user.type(screen.getByLabelText('名称'), 'Updated')
    expect(dirty2[dirty2.length - 1]).toBe(true)
    fireEvent.change(screen.getByLabelText('参数（每行一个）'), { target: { value: '--x\n\ny' } })
    fireEvent.change(screen.getByLabelText('环境变量名（每行一个）'), { target: { value: 'A\nB' } })
    await chooseSelectById(user, 'mcp-transport', 'HTTP')
    expect((document.getElementById('mcp-url') as HTMLInputElement).value).toBe('')
    fireEvent.change(document.getElementById('mcp-url')!, { target: { value: ' https://new.example/mcp ' } })
    await user.click(screen.getByRole('switch', { name: '允许回环或私网地址' }))
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => onSaved2.mock.calls.length === 1)
    const httpPayload = saveCalls[saveCalls.length - 1]!
    expect(httpPayload).toMatchObject({
      id: 'm1',
      name: 'Updated',
      transport: 'streamableHttp',
      enabled: true,
      command: null,
      workingDirectory: null,
      url: 'https://new.example/mcp',
      allowPrivateNetwork: true,
      args: ['--x', 'y'],
      environmentVariables: ['A', 'B'],
    })
    expect(failSave).toBe(false)
  })

  it('McpCredentialsPage handles empty env, stdio/http forms, save/clear, refresh found/missing, and errors', async () => {
    const user = userEvent.setup()
    const empty = makeMcpServer({}, { id: 'm0', environmentVariables: [] })
    const emptyView = render(<McpCredentialsPage server={empty} onUpdated={() => {}} />)
    expect(screen.getByText(/未声明环境变量/)).toBeTruthy()
    emptyView.unmount()

    const setCalls: Array<[string, string, string]> = []
    const clearCalls: Array<[string, string]> = []
    let failSet = false
    let failClear = false
    let listResult: McpServerInfo[] = []
    patchApi({
      mcpServerSetCredential: async (id: string, name: string, secret: string) => {
        setCalls.push([id, name, secret])
        if (failSet) throw makeAppError('invalid', 'set failed')
      },
      mcpServerClearCredential: async (id: string, name: string) => {
        clearCalls.push([id, name])
        if (failClear) throw makeAppError('invalid', 'clear failed')
      },
      mcpServerList: async () => listResult,
    })
    const server = makeMcpServer(
      { configuredCredentials: ['TOKEN'] },
      { id: 'm1', environmentVariables: ['TOKEN', 'MISSING'] },
    )
    const onUpdated = mock((_s: McpServerInfo) => {})
    render(<McpCredentialsPage server={server} onUpdated={onUpdated} />)
    expect(document.body.textContent).toContain('TOKEN · 已配置')
    expect(document.body.textContent).toContain('MISSING · 未配置')
    const tokenInput = document.getElementById('mcp-cred-TOKEN') as HTMLInputElement
    const missingInput = document.getElementById('mcp-cred-MISSING') as HTMLInputElement
    expect(tokenInput.placeholder).toBe('输入新值以替换')
    expect(missingInput.placeholder).toBe('输入凭据值')
    expect(screen.getAllByRole('button', { name: '清除' })).toHaveLength(1)

    // save empty -> error
    const tokenForm = tokenInput.closest('form')!
    fireEvent.submit(tokenForm)
    expect(screen.getByRole('alert').textContent).toBe('请输入「TOKEN」的值。')

    // save success + refresh found
    const updatedServer = makeMcpServer({ configuredCredentials: ['TOKEN', 'MISSING'] }, { id: 'm1', environmentVariables: ['TOKEN', 'MISSING'] })
    listResult = [updatedServer]
    fireEvent.change(tokenInput, { target: { value: 'secret-value' } })
    const pending = deferred<void>()
    patchApi({ mcpServerSetCredential: () => pending.promise })
    await user.click(within(tokenForm).getByRole('button', { name: '保存' }))
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pending.resolve()
    })
    await waitUntil(() => onUpdated.mock.calls.length === 1)
    expect(setCalls).toHaveLength(0)
    expect(tokenInput.value).toBe('')
    expect(onUpdated).toHaveBeenCalledWith(updatedServer)

    // restore recorder and test save failure
    patchApi({
      mcpServerSetCredential: async (id: string, name: string, secret: string) => {
        setCalls.push([id, name, secret])
        if (failSet) throw makeAppError('invalid', 'set failed')
      },
    })
    failSet = true
    fireEvent.change(missingInput, { target: { value: 'val' } })
    await user.click(within(missingInput.closest('form')!).getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'set failed')
    expect(setCalls[0]).toEqual(['m1', 'MISSING', 'val'])
    failSet = false

    // save success with server not found in refresh -> no onUpdated call
    listResult = []
    await user.click(within(missingInput.closest('form')!).getByRole('button', { name: '保存' }))
    await waitUntil(() => setCalls.length === 2)
    expect(setCalls[1]).toEqual(['m1', 'MISSING', 'val'])
    await act(async () => {
      await new Promise((r) => setTimeout(r, 15))
    })
    expect(onUpdated).toHaveBeenCalledTimes(1)

    // clear success + failure
    listResult = [updatedServer]
    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => clearCalls.length === 1)
    expect(clearCalls[0]).toEqual(['m1', 'TOKEN'])
    await waitUntil(() => onUpdated.mock.calls.length === 2)
    expect(tokenInput.value).toBe('')

    failClear = true
    patchApi({
      mcpServerClearCredential: async (id: string, name: string) => {
        clearCalls.push([id, name])
        if (failClear) throw makeAppError('invalid', 'clear failed')
      },
    })
    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'clear failed')
    expect(clearCalls[1]).toEqual(['m1', 'TOKEN'])

    // HTTP server uses httpBearer credential
    cleanup()
    const httpServer = makeMcpServer(
      { configuredCredentials: ['httpBearer'] },
      { id: 'm2', name: 'Remote', transport: 'streamableHttp', environmentVariables: [] },
    )
    patchApi({ mcpServerList: async () => [httpServer] })
    render(<McpCredentialsPage server={httpServer} onUpdated={onUpdated} />)
    expect(document.getElementById('mcp-cred-httpBearer')).toBeTruthy()
    expect(document.body.textContent).toContain('httpBearer · 已配置')
  })

  it('McpToolsPage handles empty connected/disconnected, connect flow, tool toggles, unsupported badges', async () => {
    const user = userEvent.setup()
    const disconnectedEmpty = makeMcpServer({ connected: false, tools: [] }, { id: 'm0' })
    const connectCalls: string[] = []
    let failConnect = false
    patchApi({
      mcpServerConnect: async (id: string) => {
        connectCalls.push(id)
        if (failConnect) throw makeAppError('invalid', 'connect failed')
        return makeMcpServer({ connected: true, tools: [makeMcpTool()] }, { id })
      },
      agentToolList: async () => [],
    })
    const onUpdated = mock((_s: McpServerInfo) => {})
    const view = render(<McpToolsPage server={disconnectedEmpty} onUpdated={onUpdated} />)
    expect(screen.getByText('尚未连接')).toBeTruthy()
    const pending = deferred<McpServerInfo>()
    patchApi({ mcpServerConnect: () => pending.promise })
    await user.click(screen.getByRole('button', { name: /连接$/ }))
    expect(screen.getByRole('button', { name: '连接中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pending.resolve(makeMcpServer({ connected: true, tools: [] }, { id: 'm0' }))
    })
    await waitUntil(() => onUpdated.mock.calls.length === 1)
    expect(screen.getByRole('button', { name: /连接$/ })).toBeTruthy()
    view.unmount()

    // connect error
    patchApi({
      mcpServerConnect: async (id: string) => {
        connectCalls.push(id)
        if (failConnect) throw makeAppError('invalid', 'connect failed')
        return makeMcpServer({ connected: true, tools: [] }, { id })
      },
    })
    const connectedEmpty = makeMcpServer({ connected: true, tools: [] }, { id: 'm1' })
    const view2 = render(<McpToolsPage server={connectedEmpty} />)
    expect(screen.getByText('暂无可用工具')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /连接/ })).toBeNull()
    view2.unmount()

    failConnect = true
    const view3 = render(<McpToolsPage server={disconnectedEmpty} />)
    await user.click(screen.getByRole('button', { name: /连接$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'connect failed')
    expect(connectCalls).toEqual(['m0'])
    view3.unmount()

    // tools list with toggles
    const prefs: RuntimePreferences = { ...structuredClone(DEFAULT_PREFS), allowedTools: ['mcp.m1.read', 'mcp.m1.read'] }
    const updateCalls: unknown[] = []
    patchApi({
      runtimePreferencesGet: async () => structuredClone(prefs),
      runtimePreferencesUpdate: async (patchRaw: unknown) => {
        const patch = patchRaw as Partial<RuntimePreferences>
        updateCalls.push(patch)
        const next = structuredClone(prefs)
        if (patch.allowedTools) next.allowedTools = [...patch.allowedTools]
        Object.assign(prefs, next)
        return structuredClone(next)
      },
    })
    await store.loadRuntimePreferences()
    const serverTools = makeMcpServer(
      {
        connected: true,
        tools: [
          makeMcpTool({ name: 'read', title: 'Read File', registryName: 'mcp.m1.read' }),
          makeMcpTool({
            name: 'write',
            title: null,
            registryName: null,
            supported: false,
            unsupportedReason: '只读模式',
          }),
          makeMcpTool({ name: 'list', title: 'List', registryName: 'mcp.m1.list', supported: true }),
        ],
      },
      { id: 'm1', name: 'Files' },
    )
    render(<McpToolsPage server={serverTools} onUpdated={onUpdated} />)
    expect(screen.getByText('Read File')).toBeTruthy()
    expect(screen.getByText('write')).toBeTruthy()
    expect(screen.getByText('不支持')).toBeTruthy()
    const readSwitch = screen.getByRole('switch', { name: '允许工具 read' })
    expect(readSwitch.getAttribute('aria-checked')).toBe('true')
    expect(screen.getByRole('switch', { name: '允许工具 write' }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('switch', { name: '允许工具 list' }).hasAttribute('disabled')).toBe(false)

    // toggling off removes duplicates from allowedTools
    await user.click(readSwitch)
    await waitUntil(() => updateCalls.length === 1)
    expect(updateCalls[0]).toEqual({ allowedTools: [] })
    expect(readSwitch.getAttribute('aria-checked')).toBe('false')
    // toggling on deduplicates
    await user.click(readSwitch)
    await waitUntil(() => updateCalls.length === 2)
    expect(updateCalls[1]).toEqual({ allowedTools: ['mcp.m1.read'] })
    expect(readSwitch.getAttribute('aria-checked')).toBe('true')
    await user.click(screen.getByRole('switch', { name: '允许工具 list' }))
    await waitUntil(() => updateCalls.length === 3)
    expect(updateCalls[2]).toEqual({ allowedTools: ['mcp.m1.read', 'mcp.m1.list'] })
  })
})
