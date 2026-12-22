import { afterAll, afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { createMockApi } from '@/lib/mock-api'
import type { Api } from '@/lib/backend'
import type {
  AppError,
  FetchOverview,
  FetchProviderCreateInput,
  FetchProviderInfo,
  FetchProviderTestPreview,
  FetchProviderTestResult,
  FetchReusableCandidate,
  FetchStepTarget,
  RuntimePreferences,
  SearchProviderCreateInput,
  SearchProviderInfo,
  SearchProviderTestResult,
  SearchProviderUpdateInput,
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
const { buildPipelineWithReuseToggled, ToolProviderNewPage, ToolProvidersOverviewPage } = await import(
  '@/features/settings/tool-providers-settings'
)
const { WebSearchDetailPage, WebSearchNewPage, WebSearchOverviewPage } = await import(
  '@/features/settings/web-search-settings'
)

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

function makeSearchProvider(overrides: Partial<SearchProviderInfo> = {}): SearchProviderInfo {
  return {
    id: 'sp1',
    kind: 'exa',
    name: 'Exa',
    revision: 1,
    hasKey: true,
    isDefault: false,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 0,
    updatedAt: 0,
    ...overrides,
  }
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
    sourceId: 'prov-1',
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

const PREVIEW: FetchProviderTestPreview = {
  providerName: '智谱 AI',
  kind: 'zhipu',
  costTier: 'reusedQuota',
  endpoint: 'open.bigmodel.cn/api/paas/v4/reader',
  testUrl: 'https://example.com',
  potentialCostNote: '可能消耗少量额度。',
}

async function resetAll() {
  patchApi({
    runtimePreferencesGet: async () => structuredClone(DEFAULT_PREFS),
    runtimePreferencesUpdate: async (patchRaw: unknown) => {
      const patch = patchRaw as Partial<RuntimePreferences> & { clearDefaultSearchProvider?: boolean }
      const prefs = { ...structuredClone(DEFAULT_PREFS) }
      if (patch.webSearchMode !== undefined) prefs.webSearchMode = patch.webSearchMode
      if (patch.defaultSearchProviderId !== undefined) prefs.defaultSearchProviderId = patch.defaultSearchProviderId
      if (patch.clearDefaultSearchProvider) prefs.defaultSearchProviderId = null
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

describe('buildPipelineWithReuseToggled helpers', () => {
  it('toggles existing step, appends disabled no-op, and inserts new step after reused-quota steps', () => {
    const overview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      config: {
        paidFallbackPolicy: 'askBeforePaid',
        steps: [
          { id: 'local-http', target: { kind: 'localHttp' }, enabled: true },
          {
            id: 'model-p1',
            target: { kind: 'reusedModelProvider', providerId: 'p1', adapterKind: 'zhipu' },
            enabled: false,
          },
          { id: 'fetch-fp1', target: { kind: 'fetchProvider', fetchProviderId: 'fp1' }, enabled: true },
        ],
      },
    }
    const existing = buildPipelineWithReuseToggled(
      overview,
      { kind: 'reusedModelProvider', providerId: 'p1', adapterKind: 'zhipu' },
      'model',
      'p1',
      true,
    )
    expect(existing.map((s) => s.enabled)).toEqual([true, true, true])
    expect(existing[1]?.id).toBe('model-p1')

    const unchanged = buildPipelineWithReuseToggled(
      overview,
      { kind: 'reusedSearchProvider', searchProviderId: 'sp1', adapterKind: 'exa' },
      'search',
      'sp1',
      false,
    )
    expect(unchanged).toBe(overview.config.steps)

    const inserted = buildPipelineWithReuseToggled(
      overview,
      { kind: 'reusedSearchProvider', searchProviderId: 'sp1', adapterKind: 'exa' },
      'search',
      'sp1',
      true,
    )
    expect(inserted.map((s) => s.id)).toEqual(['local-http', 'model-p1', 'search-sp1', 'fetch-fp1'])

    const empty: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      config: { paidFallbackPolicy: 'autoFallback', steps: [] },
    }
    const first = buildPipelineWithReuseToggled(
      empty,
      { kind: 'localHttp' },
      'search',
      'x',
      true,
    )
    expect(first).toHaveLength(1)
  })
})

describe('ToolProvidersOverviewPage', () => {
  it('renders empty state and add callback', async () => {
    const user = userEvent.setup()
    const onAddProvider = mock(() => {})
    render(
      <ToolProvidersOverviewPage
        searchProviders={[]}
        fetchOverview={null}
        onOverviewChange={() => {}}
        onOpenModelProviders={() => {}}
        onAddProvider={onAddProvider}
        onSelectSearchProvider={() => {}}
        onSelectFetchProvider={() => {}}
      />,
    )
    expect(screen.getByText('尚未添加提供商')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /添加提供商/ }))
    expect(onAddProvider).toHaveBeenCalledTimes(1)
  })

  it('renders search/fetch/model rows, toggles reuse, handles test preview/run and errors', async () => {
    const user = userEvent.setup()
    const searchProviders = [
      makeSearchProvider({ id: 's1', kind: 'exa', name: 'Exa', hasKey: true, isDefault: true, lastTestStatus: 'ok' }),
      makeSearchProvider({ id: 's2', kind: 'tavily', name: 'Tavily', hasKey: false, lastTestStatus: null }),
      makeSearchProvider({ id: 's3', kind: 'brave', name: 'Brave', hasKey: true, lastTestStatus: 'authFailed' }),
      makeSearchProvider({ id: 's4', kind: 'exa', name: 'Exa4', hasKey: true, lastTestStatus: 'error' }),
    ]
    const fetchProviders = [
      makeFetchProvider({ id: 'f1', name: 'Firecrawl', costTier: 'paidApi', lastTestStatus: 'ok' }),
      makeFetchProvider({
        id: 'f2',
        kind: 'jina',
        name: 'Jina',
        costTier: 'freeRemote',
        hasKey: false,
        authOptional: true,
        lastTestStatus: null,
      }),
      makeFetchProvider({
        id: 'f3',
        kind: 'cloudflare',
        name: 'CF',
        costTier: 'freeLocal',
        lastTestStatus: 'rateLimited',
      }),
      makeFetchProvider({ id: 'f4', name: 'Spider', costTier: 'reusedQuota', lastTestStatus: 'authFailed' }),
    ]
    const searchCandidates = [
      makeCandidate({
        sourceCategory: 'searchProvider',
        sourceId: 's1',
        sourceName: 'Exa',
        adapterKind: 'exa',
        enabledInPipeline: true,
        stepId: 'search-s1',
      }),
      makeCandidate({
        sourceCategory: 'searchProvider',
        sourceId: 's2',
        sourceName: 'Tavily',
        adapterKind: 'tavily',
        enabledInPipeline: false,
      }),
    ]
    const modelCandidates = [
      makeCandidate({
        sourceId: 'p1',
        sourceName: '智谱 AI',
        adapterKind: 'zhipu',
        available: true,
        enabledInPipeline: false,
      }),
      makeCandidate({
        sourceId: 'p2',
        sourceName: '不可用模型',
        adapterKind: 'firecrawl',
        available: false,
        unavailableReason: '余额不足',
        enabledInPipeline: false,
      }),
    ]
    const overview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      modelCandidates,
      searchCandidates,
      fetchProviders,
    }
    const pipelineUpdates: unknown[] = []
    let rejectPipeline = false
    patchApi({
      fetchPipelineUpdate: async (input: unknown) => {
        pipelineUpdates.push(input)
        if (rejectPipeline) throw makeAppError('invalid', 'pipeline failed')
        const cfg = input as { paidFallbackPolicy: FetchOverview['config']['paidFallbackPolicy']; steps: FetchOverview['config']['steps'] }
        return { ...structuredClone(overview), config: { paidFallbackPolicy: cfg.paidFallbackPolicy, steps: cfg.steps } }
      },
      fetchReusedTestPreview: async () => PREVIEW,
      fetchReusedTest: async () => ({
        provider: null,
        status: 'ok',
        durationMs: 5,
        message: '测试成功',
        title: 'T',
        excerptChars: 10,
      }),
    })
    const onOverviewChange = mock((_next: FetchOverview) => {})
    const onOpenModelProviders = mock(() => {})
    const onAddProvider = mock(() => {})
    const onSelectSearchProvider = mock((id: string) => id)
    const onSelectFetchProvider = mock((id: string) => id)
    const { rerender } = render(
      <ToolProvidersOverviewPage
        searchProviders={searchProviders}
        fetchOverview={overview}
        onOverviewChange={onOverviewChange}
        onOpenModelProviders={onOpenModelProviders}
        onAddProvider={onAddProvider}
        onSelectSearchProvider={onSelectSearchProvider}
        onSelectFetchProvider={onSelectFetchProvider}
      />,
    )
    expect(screen.getByText('抓取已启用')).toBeTruthy()
    expect(screen.getAllByText('支持抓取').length).toBeGreaterThan(0)
    expect(screen.getByText('余额不足')).toBeTruthy()
    expect(screen.getByText('独立付费')).toBeTruthy()
    expect(screen.getByText('免费 · 云端限额')).toBeTruthy()
    expect(screen.getByText('免费 · 本地')).toBeTruthy()
    expect(screen.getAllByText('复用额度').length).toBeGreaterThan(0)

    await user.click(screen.getByRole('button', { name: /管理模型厂商/ }))
    await user.click(screen.getByRole('button', { name: /添加提供商/ }))
    await user.click(screen.getAllByRole('button', { name: /Exa/ })[0]!)
    await user.click(screen.getByRole('button', { name: /Firecrawl/ }))
    expect(onOpenModelProviders).toHaveBeenCalledTimes(1)
    expect(onAddProvider).toHaveBeenCalledTimes(1)
    expect(onSelectSearchProvider).toHaveBeenCalledWith('s1')
    expect(onSelectFetchProvider).toHaveBeenCalledWith('f1')

    // Toggle model reuse on
    const reuseSwitch = screen.getByRole('switch', { name: '复用 智谱 AI 抓取网页' })
    await user.click(reuseSwitch)
    await waitUntil(() => pipelineUpdates.length === 1)
    const update = pipelineUpdates[0] as { paidFallbackPolicy: string; steps: Array<{ target: FetchStepTarget; enabled: boolean }> }
    expect(update.paidFallbackPolicy).toBe('askBeforePaid')
    expect(update.steps.some((s) => s.target.kind === 'reusedModelProvider' && s.target.providerId === 'p1' && s.enabled)).toBe(true)
    expect(onOverviewChange).toHaveBeenCalled()

    // Toggle error
    rejectPipeline = true
    await user.click(reuseSwitch)
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'pipeline failed')
    rejectPipeline = false

    // Toggle model reuse off for unavailable candidate disabled
    const unavailableSwitch = screen.getByRole('switch', { name: '复用 不可用模型 抓取网页' })
    expect(unavailableSwitch.hasAttribute('disabled')).toBe(true)
    expect(screen.getAllByRole('button', { name: '测试' })).toHaveLength(2)

    // Preview test cancel + confirm success + error
    let previewCalls = 0
    let testResult: FetchProviderTestResult = {
      provider: null,
      status: 'ok',
      durationMs: 1,
      message: 'ok',
      title: null,
      excerptChars: 0,
    }
    patchApi({
      fetchReusedTestPreview: async () => {
        previewCalls += 1
        return PREVIEW
      },
      fetchReusedTest: async (target: unknown) => {
        expect(target).toEqual({ kind: 'reusedModelProvider', providerId: 'p1', adapterKind: 'zhipu' })
        return testResult
      },
    })
    const testButtons = screen.getAllByRole('button', { name: '测试' })
    // p1 test button is enabled; p2 disabled
    const enabledTest = testButtons.find((b) => !b.hasAttribute('disabled'))!
    await user.click(enabledTest)
    let dialog = await screen.findByRole('alertdialog', { name: '测试复用抓取连接？' })
    expect(dialog.textContent).toContain('智谱 AI')
    expect(dialog.textContent).toContain(PREVIEW.endpoint)
    expect(dialog.textContent).toContain(PREVIEW.testUrl)
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(previewCalls).toBe(1)

    await user.click(enabledTest)
    dialog = await screen.findByRole('alertdialog', { name: '测试复用抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('智谱 AI：ok') !== null)

    testResult = { ...testResult, status: 'error', message: '失败信息' }
    await user.click(enabledTest)
    dialog = await screen.findByRole('alertdialog', { name: '测试复用抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('智谱 AI：失败信息') !== null)

    patchApi({
      fetchReusedTestPreview: async () => {
        throw makeAppError('invalid', 'preview failed')
      },
    })
    await user.click(enabledTest)
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'preview failed')

    patchApi({ fetchReusedTestPreview: async () => PREVIEW })
    const pendingTest = deferred<FetchProviderTestResult>()
    patchApi({ fetchReusedTest: () => pendingTest.promise })
    await user.click(enabledTest)
    dialog = await screen.findByRole('alertdialog', { name: '测试复用抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => enabledTest.hasAttribute('disabled'))
    await act(async () => {
      pendingTest.reject(makeAppError('internal', 'test crashed'))
    })
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'test crashed')

    // fetchOverview null -> toggle returns early not reachable; rerender minimal
    rerender(
      <ToolProvidersOverviewPage
        searchProviders={[makeSearchProvider({ id: 'only-brave', kind: 'brave', name: 'Brave' })]}
        fetchOverview={null}
        onOverviewChange={onOverviewChange}
        onOpenModelProviders={onOpenModelProviders}
        onAddProvider={onAddProvider}
        onSelectSearchProvider={onSelectSearchProvider}
        onSelectFetchProvider={onSelectFetchProvider}
      />,
    )
    expect(screen.getByText('Brave')).toBeTruthy()
    expect(screen.queryByText('支持抓取')).toBeNull()
  })
})

describe('ToolProviderNewPage', () => {
  it('validates and creates search providers including fetch pipeline reuse', async () => {
    const user = userEvent.setup()
    const createCalls: SearchProviderCreateInput[] = []
    const pipelineCalls: unknown[] = []
    const overviewGetCalls: string[] = []
    let created = makeSearchProvider({ id: 'sp-created', kind: 'exa', name: 'Exa' })
    let searchCreateFail = false
    let pipelineFail = false
    patchApi({
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        createCalls.push(input)
        if (searchCreateFail) throw makeAppError('invalid', 'create failed')
        created = makeSearchProvider({ id: 'sp-created', kind: input.kind, name: input.name, hasKey: true })
        return created
      },
      fetchOverviewGet: async () => {
        overviewGetCalls.push('get')
        return structuredClone(EMPTY_OVERVIEW)
      },
      fetchPipelineUpdate: async (input: unknown) => {
        pipelineCalls.push(input)
        if (pipelineFail) throw makeAppError('invalid', 'pipeline failed')
        return structuredClone(EMPTY_OVERVIEW)
      },
    })
    const onSavedSearch = mock((_p: SearchProviderInfo) => {})
    const onSavedFetch = mock((_p: FetchProviderInfo) => {})
    const dirtyCalls: boolean[] = []
    const onDirtyChange = mock((d: boolean) => dirtyCalls.push(d))
    const view = render(
      <ToolProviderNewPage
        hasExistingSearch={false}
        fetchOverview={null}
        onSavedSearch={onSavedSearch}
        onSavedFetch={onSavedFetch}
        onDirtyChange={onDirtyChange}
      />,
    )
    expect(screen.getByText(/同一 API Key 可同时用于/)).toBeTruthy()
    expect(screen.getByRole('switch', { name: '设为默认搜索服务商' }).getAttribute('aria-checked')).toBe('true')
    expect(screen.getByRole('switch', { name: '加入网页抓取顺序' }).getAttribute('aria-checked')).toBe('true')
    const form = view.container.querySelector('form')!
    fireEvent.submit(form)
    expect(screen.getByRole('alert').textContent).toBe('请输入 API Key。')

    const keyInput = screen.getByLabelText('API Key') as HTMLInputElement
    expect(keyInput.placeholder).toBe('exa-…')
    await user.type(screen.getByLabelText('名称'), '  My Exa ')
    await user.type(keyInput, '  exa-key  ')
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(true)

    const pendingCreate = deferred<SearchProviderInfo>()
    patchApi({ searchProviderCreate: () => pendingCreate.promise })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    expect(screen.getByRole('button', { name: '添加中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pendingCreate.resolve(created)
    })
    await waitUntil(() => onSavedSearch.mock.calls.length === 1)
    expect(onSavedSearch).toHaveBeenCalledWith(created)
    expect(keyInput.value).toBe('')
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(false)
    // After success, fetchOverview was still null -> get called and pipeline updated
    expect(overviewGetCalls).toEqual(['get'])
    expect(pipelineCalls.length).toBe(1)
    const firstPipeline = pipelineCalls[0] as {
      paidFallbackPolicy: string
      steps: Array<{ target: FetchStepTarget; enabled: boolean }>
    }
    expect(firstPipeline.steps.some((s) => s.target.kind === 'reusedSearchProvider' && s.target.searchProviderId === 'sp-created' && s.target.adapterKind === 'exa')).toBe(true)

    // With provided fetchOverview and Exa, uncheck fetch pipeline; create error
    searchCreateFail = true
    patchApi({
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        createCalls.push(input)
        throw makeAppError('invalid', 'create failed')
      },
    })
    const provided: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      config: { paidFallbackPolicy: 'autoFallback', steps: [{ id: 'local', target: { kind: 'localHttp' }, enabled: true }] },
    }
    view.rerender(
      <ToolProviderNewPage
        hasExistingSearch={true}
        fetchOverview={provided}
        onSavedSearch={onSavedSearch}
        onSavedFetch={onSavedFetch}
        onDirtyChange={onDirtyChange}
      />,
    )
    await user.type(screen.getByLabelText('API Key'), 'key2')
    await user.click(screen.getByRole('switch', { name: '加入网页抓取顺序' }))
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'create failed')
    searchCreateFail = false

    // Change to brave: no fetch option, default label fallback name, create no pipeline
    const kindSelect = document.getElementById('tp-kind')!
    await user.click(kindSelect)
    let list = await screen.findByRole('listbox')
    await user.click(within(list).getByRole('option', { name: /仅搜索 · Brave Search/ }))
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)
    expect(screen.queryByRole('switch', { name: '加入网页抓取顺序' })).toBeNull()
    expect((screen.getByLabelText('API Key') as HTMLInputElement).placeholder).toBe('BSA…')
    expect((screen.getByLabelText('名称') as HTMLInputElement).placeholder).toBe('Brave Search')
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: '' } })
    patchApi({
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        createCalls.push(input)
        return makeSearchProvider({ id: 'brave-1', kind: 'brave', name: input.name })
      },
    })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => createCalls.some((c) => c.kind === 'brave'))
    expect(createCalls[createCalls.length - 1]).toMatchObject({ kind: 'brave', name: 'Brave Search' })

    // Change to tavily: supports fetch, enabled pipeline and adapterKind tavily
    await user.click(document.getElementById('tp-kind')!)
    list = await screen.findByRole('listbox')
    await user.click(within(list).getByRole('option', { name: /搜索 \+ 抓取 · Tavily/ }))
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)
    await user.type(screen.getByLabelText('API Key'), 'tvly-key')
    const pipelineBefore = pipelineCalls.length
    patchApi({
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        return makeSearchProvider({ id: 'tav-1', kind: 'tavily', name: input.name })
      },
      fetchPipelineUpdate: async (input: unknown) => {
        pipelineCalls.push(input)
        return provided
      },
    })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => pipelineCalls.length > pipelineBefore)
    const lastPipeline = pipelineCalls[pipelineCalls.length - 1] as { steps: Array<{ target: FetchStepTarget }>; paidFallbackPolicy: string }
    expect(lastPipeline.paidFallbackPolicy).toBe('autoFallback')
    expect(lastPipeline.steps.some((s) => s.target.kind === 'reusedSearchProvider' && s.target.adapterKind === 'tavily')).toBe(true)
    view.unmount()
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(false)
  })

  it('handles pipeline failure after search create and fetch provider creation variants', async () => {
    const user = userEvent.setup()
    const fetchCreateCalls: FetchProviderCreateInput[] = []
    patchApi({
      fetchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as FetchProviderCreateInput
        fetchCreateCalls.push(input)
        const info: FetchProviderInfo = makeFetchProvider({
          id: `fp-${fetchCreateCalls.length}`,
          kind: input.kind,
          name: input.name,
          baseUrl: input.baseUrl ?? null,
          accountId: input.accountId ?? null,
          authOptional: Boolean(input.authOptional),
          hasKey: Boolean(input.apiKey),
        })
        return info
      },
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        return makeSearchProvider({ id: 'sp-pf', kind: input.kind, name: input.name })
      },
      fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW),
      fetchPipelineUpdate: async () => {
        throw makeAppError('invalid', 'pipeline failed')
      },
    })
    const onSavedSearch = mock(() => {})
    const onSavedFetch = mock(() => {})
    const view = render(
      <ToolProviderNewPage
        hasExistingSearch={false}
        fetchOverview={null}
        onSavedSearch={onSavedSearch}
        onSavedFetch={onSavedFetch}
      />,
    )
    await user.type(screen.getByLabelText('API Key'), 'exa-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'pipeline failed')
    expect(onSavedSearch).not.toHaveBeenCalled()
    view.unmount()

    // Fetch kind: jina optional auth, then crawl4ai required base url, cloudflare account id, firecrawl local URL
    const onDirtyChange = mock(() => {})
    const selectKind = async (name: RegExp) => {
      await user.click(document.getElementById('tp-kind')!)
      const lb = await screen.findByRole('listbox')
      await user.click(within(lb).getByRole('option', { name }))
      await waitUntil(() => document.querySelector('[role="listbox"]') === null)
    }
    const fetchView = render(
      <ToolProviderNewPage
        hasExistingSearch={false}
        fetchOverview={null}
        onSavedSearch={onSavedSearch}
        onSavedFetch={onSavedFetch}
        onDirtyChange={onDirtyChange}
      />,
    )
    await selectKind(/抓取 · Jina Reader/)
    expect(screen.getByText(/端点：r\.jina\.ai/)).toBeTruthy()
    expect(screen.getByRole('switch', { name: '允许无密钥模式' }).getAttribute('aria-checked')).toBe('true')
    expect((screen.getByLabelText('API Key（可选）') as HTMLInputElement).placeholder).toBe('jina_…（可留空）')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => onSavedFetch.mock.calls.length === 1)
    expect(fetchCreateCalls[0]).toEqual({
      kind: 'jina',
      name: 'Jina Reader',
      apiKey: null,
      baseUrl: null,
      accountId: null,
      authOptional: true,
      addToPipeline: true,
    })
    await user.click(screen.getByRole('switch', { name: '允许无密钥模式' }))
    expect((screen.getByLabelText('API Key（可选）') as HTMLInputElement).placeholder).toBe('jina_…')
    fireEvent.submit(fetchView.container.querySelector('form')!)
    expect(screen.getByRole('alert').textContent).toBe('请输入 API Key（可选）。')
    await user.type(screen.getByLabelText('API Key（可选）'), 'jina-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => fetchCreateCalls.length === 2)
    expect(fetchCreateCalls[1]).toMatchObject({ apiKey: 'jina-key', authOptional: false })

    // crawl4ai auto base url; clear it -> validation error, then succeed
    await selectKind(/抓取 · Crawl4AI/)
    const baseUrlInput = screen.getByLabelText('服务地址 (Base URL)') as HTMLInputElement
    expect(baseUrlInput.value).toBe('http://localhost:11235')
    expect(screen.getByRole('switch', { name: '允许无密钥模式' }).getAttribute('aria-checked')).toBe('true')
    fireEvent.change(baseUrlInput, { target: { value: '   ' } })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    expect(screen.getByRole('alert').textContent).toBe('请填写服务地址 (Base URL)。')
    fireEvent.change(baseUrlInput, { target: { value: ' http://localhost:11235 ' } })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => fetchCreateCalls.length === 3)
    expect(fetchCreateCalls[2]).toMatchObject({ kind: 'crawl4ai', baseUrl: 'http://localhost:11235', authOptional: true })

    // cloudflare requires account id
    await selectKind(/抓取 · Cloudflare Browser Rendering/)
    expect(screen.getByLabelText('Cloudflare Account ID')).toBeTruthy()
    expect(screen.queryByRole('switch', { name: '允许无密钥模式' })).toBeNull()
    await user.type(screen.getByLabelText('API Token'), 'cf-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    expect(screen.getByRole('alert').textContent).toBe('请填写 Cloudflare Account ID。')
    await user.type(screen.getByLabelText('Cloudflare Account ID'), ' acct-1 ')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => fetchCreateCalls.length === 4)
    expect(fetchCreateCalls[3]).toMatchObject({ kind: 'cloudflare', accountId: 'acct-1', apiKey: 'cf-key' })

    // firecrawl base url local enables optional auth; switching to exa clears base/account
    await selectKind(/抓取 · Firecrawl/)
    const fcUrl = screen.getByLabelText('自定义地址（可选，用于自托管）') as HTMLInputElement
    expect(screen.queryByRole('switch', { name: '允许无密钥模式' })).toBeNull()
    fireEvent.change(fcUrl, { target: { value: 'http://localhost:3002' } })
    expect(screen.getByRole('switch', { name: '允许无密钥模式' })).toBeTruthy()
    await user.click(screen.getByRole('switch', { name: '允许无密钥模式' }))
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => fetchCreateCalls.length === 5)
    expect(fetchCreateCalls[4]).toMatchObject({
      kind: 'firecrawl',
      baseUrl: 'http://localhost:3002',
      authOptional: true,
      apiKey: null,
    })
    await selectKind(/搜索 \+ 抓取 · Exa/)
    expect(screen.queryByLabelText('自定义地址（可选，用于自托管）')).toBeNull()
    expect(screen.queryByLabelText('Cloudflare Account ID')).toBeNull()

    // Fetch provider creation failure
    await selectKind(/抓取 · Jina Reader/)
    patchApi({
      fetchProviderCreate: async () => {
        throw makeAppError('invalid', 'fetch create failed')
      },
    })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'fetch create failed')
    fetchView.unmount()
  })
})

describe('WebSearchOverviewPage', () => {
  it('updates mode/default provider, clears default, shows errors, and navigates to providers', async () => {
    const user = userEvent.setup()
    const updateCalls: unknown[] = []
    let failUpdate = false
    const prefs: RuntimePreferences = {
      ...structuredClone(DEFAULT_PREFS),
      webSearchMode: 'model',
      defaultSearchProviderId: 'sp1',
    }
    patchApi({
      runtimePreferencesGet: async () => structuredClone(prefs),
      runtimePreferencesUpdate: async (patchRaw: unknown) => {
        if (failUpdate) throw new Error('update failed')
        const patch = patchRaw as Partial<RuntimePreferences> & { clearDefaultSearchProvider?: boolean }
        updateCalls.push(patch)
        if (patch.webSearchMode !== undefined) prefs.webSearchMode = patch.webSearchMode
        if (patch.defaultSearchProviderId !== undefined) prefs.defaultSearchProviderId = patch.defaultSearchProviderId
        if (patch.clearDefaultSearchProvider) prefs.defaultSearchProviderId = null
        return structuredClone(prefs)
      },
    })
    await store.loadRuntimePreferences()
    const onOpenProviders = mock(() => {})
    render(
      <WebSearchOverviewPage
        providers={[
          makeSearchProvider({ id: 'sp1', name: 'Exa', hasKey: true, isDefault: true }),
          makeSearchProvider({ id: 'sp2', name: 'Tavily', hasKey: false }),
        ]}
        onOpenProviders={onOpenProviders}
      />,
    )
    expect(screen.getByText('2 个可用')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    expect(onOpenProviders).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('radio', { name: '仅手动' }))
    await waitUntil(() => updateCalls.length === 1)
    expect(updateCalls[0]).toEqual({ webSearchMode: 'manual' })

    await user.click(screen.getByRole('combobox', { name: '默认搜索服务商' }))
    let listbox = await screen.findByRole('listbox', { name: '默认搜索服务商' })
    expect(within(listbox).getByRole('option', { name: 'Tavily（缺少密钥）' })).toBeTruthy()
    await user.click(within(listbox).getByRole('option', { name: 'Tavily（缺少密钥）' }))
    await waitUntil(() => updateCalls.length === 2)
    expect(updateCalls[1]).toEqual({ defaultSearchProviderId: 'sp2' })
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)

    await user.click(screen.getByRole('combobox', { name: '默认搜索服务商' }))
    listbox = await screen.findByRole('listbox', { name: '默认搜索服务商' })
    await user.click(within(listbox).getByRole('option', { name: '未选择' }))
    await waitUntil(() => updateCalls.length === 3)
    expect(updateCalls[2]).toEqual({ clearDefaultSearchProvider: true })

    failUpdate = true
    await user.click(screen.getByRole('radio', { name: '关闭' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '无法更新，请重试。')
    failUpdate = false
    await user.click(screen.getByRole('radio', { name: '允许模型' }))
    await waitUntil(() => screen.queryByRole('alert') === null)

    // empty providers shows go configure status
    cleanup()
    render(<WebSearchOverviewPage providers={[]} onOpenProviders={onOpenProviders} />)
    expect(screen.getByText('去配置')).toBeTruthy()
  })
})

describe('WebSearchNewPage', () => {
  it('validates, creates search providers with default name fallback, and reports errors', async () => {
    const user = userEvent.setup()
    const createCalls: SearchProviderCreateInput[] = []
    const dirtyCalls: boolean[] = []
    const onDirtyChange = mock((d: boolean) => dirtyCalls.push(d))
    const onSaved = mock((_p: SearchProviderInfo) => {})
    patchApi({
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        createCalls.push(input)
        if (input.apiKey === 'bad-key') throw makeAppError('auth', 'bad key')
        return makeSearchProvider({ id: 'new-sp', kind: input.kind, name: input.name })
      },
    })
    const view = render(<WebSearchNewPage hasExisting={true} onSaved={onSaved} onDirtyChange={onDirtyChange} />)
    expect(screen.getByRole('switch', { name: '设为默认服务商' }).getAttribute('aria-checked')).toBe('false')
    const form = view.container.querySelector('form')!
    fireEvent.submit(form)
    expect(screen.getByRole('alert').textContent).toBe('请输入 API Key。')
    const nameInput = screen.getByLabelText('名称') as HTMLInputElement
    const keyInput = screen.getByLabelText('API Key') as HTMLInputElement
    expect(nameInput.placeholder).toBe('Exa')
    expect(keyInput.placeholder).toBe('exa-…')
    expect(screen.getByRole('button', { name: /^添加$/ }).hasAttribute('disabled')).toBe(true)
    fireEvent.change(nameInput, { target: { value: '  My Search  ' } })
    fireEvent.change(keyInput, { target: { value: '  key-1  ' } })
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(true)
    await user.click(screen.getByRole('switch', { name: '设为默认服务商' }))
    // switch kind to tavily and clear name to test fallback
    await user.click(screen.getByRole('combobox', { name: '服务商' }))
    let listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByRole('option', { name: 'Tavily' }))
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)
    expect((screen.getByLabelText('API Key') as HTMLInputElement).placeholder).toBe('tvly-…')
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: '  ' } })

    const pending = deferred<SearchProviderInfo>()
    const created = makeSearchProvider({ id: 'new-sp', kind: 'tavily', name: 'Tavily' })
    patchApi({
      searchProviderCreate: () => pending.promise,
    })
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    expect(screen.getByRole('button', { name: '添加中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pending.resolve(created)
    })
    await waitUntil(() => onSaved.mock.calls.length === 1)
    expect(onSaved).toHaveBeenCalledWith(created)
    expect(createCalls.length).toBe(0)
    expect((screen.getByLabelText('API Key') as HTMLInputElement).value).toBe('')
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(false)
    view.unmount()

    // Error path with real createCalls recorder
    render(<WebSearchNewPage hasExisting={false} onSaved={onSaved} />)
    expect(screen.getByRole('switch', { name: '设为默认服务商' }).getAttribute('aria-checked')).toBe('true')
    patchApi({
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        createCalls.push(input)
        throw makeAppError('auth', 'bad key')
      },
    })
    await user.type(screen.getByLabelText('API Key'), 'bad-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'bad key')
    expect(createCalls[0]).toEqual({ kind: 'exa', name: 'Exa', apiKey: 'bad-key', setDefault: true })
  })
})

describe('WebSearchDetailPage', () => {
  const baseProvider = makeSearchProvider({
    id: 'sp1',
    kind: 'exa',
    name: 'Exa',
    hasKey: true,
    isDefault: false,
    lastTestStatus: null,
  })
  const preview: FetchProviderTestPreview = {
    providerName: 'Exa',
    kind: 'exa',
    costTier: 'reusedQuota',
    endpoint: 'api.exa.ai/contents',
    testUrl: 'https://example.com',
    potentialCostNote: '约 $1/千页。',
  }

  function renderDetail(overrides: Partial<Parameters<typeof WebSearchDetailPage>[0]> = {}) {
    const onOverviewChange = mock((_next: FetchOverview) => {})
    const onUpdated = mock((_p: SearchProviderInfo) => {})
    const onDeleted = mock((_id: string) => {})
    const onDirtyChange = mock((_d: boolean) => {})
    const props: Parameters<typeof WebSearchDetailPage>[0] = {
      provider: baseProvider,
      fetchOverview: structuredClone(EMPTY_OVERVIEW),
      onOverviewChange,
      onUpdated,
      onDeleted,
      onDirtyChange,
      ...overrides,
    }
    const view = render(<WebSearchDetailPage {...props} />)
    return { ...view, props, onOverviewChange, onUpdated, onDeleted, onDirtyChange, rerenderWith: (next: Partial<Parameters<typeof WebSearchDetailPage>[0]>) => {
      const merged = { ...props, ...next }
      view.rerender(<WebSearchDetailPage {...merged} />)
    } }
  }

  it('renames, toggles default, saves/clears keys, and reports update errors', async () => {
    const user = userEvent.setup()
    const updatedProvider = makeSearchProvider({ ...baseProvider, name: 'Exa Renamed', isDefault: true })
    const updateCalls: SearchProviderUpdateInput[] = []
    let failUpdate = false
    const setKeyCalls: Array<[string, string]> = []
    const clearCalls: string[] = []
    patchApi({
      searchProviderUpdate: async (input: SearchProviderUpdateInput) => {
        updateCalls.push(input)
        if (failUpdate) throw makeAppError('invalid', 'update failed')
        return updatedProvider
      },
      searchProviderSetKey: async (id: string, key: string) => {
        setKeyCalls.push([id, key])
        return updatedProvider
      },
      searchProviderClearKey: async (id: string) => {
        clearCalls.push(id)
        return baseProvider
      },
      searchProviderTest: async () => ({
        provider: updatedProvider,
        status: 'ok',
        durationMs: 10,
        message: 'ok',
      }),
      searchProviderDelete: async () => {},
    })
    const { onUpdated, onDirtyChange, rerenderWith, unmount } = renderDetail()
    expect(screen.getByText('搜索')).toBeTruthy()
    expect(screen.getByText('抓取复用')).toBeTruthy()
    expect(screen.getByText('已配置')).toBeTruthy()
    const nameInput = screen.getByLabelText('名称') as HTMLInputElement
    const renameSection = nameInput.closest('section')!
    const renameSave = () => within(renameSection).getByRole('button', { name: '保存' })
    expect(nameInput.value).toBe('Exa')
    expect(renameSave().hasAttribute('disabled')).toBe(true)
    await user.clear(nameInput)
    expect(renameSave().hasAttribute('disabled')).toBe(true)
    await user.type(nameInput, '  Exa Renamed  ')
    expect(onDirtyChange).toHaveBeenLastCalledWith(true)

    const pendingUpdate = deferred<SearchProviderInfo>()
    patchApi({ searchProviderUpdate: () => pendingUpdate.promise })
    await user.click(renameSave())
    expect(within(renameSection).getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pendingUpdate.resolve(updatedProvider)
    })
    await waitUntil(() => onUpdated.mock.calls.length === 1)
    expect(updateCalls).toEqual([])
    expect(onUpdated).toHaveBeenCalledWith(updatedProvider)
    patchApi({
      searchProviderUpdate: async (input: SearchProviderUpdateInput) => {
        updateCalls.push(input)
        if (failUpdate) throw makeAppError('invalid', 'update failed')
        return updatedProvider
      },
    })
    await user.clear(nameInput)
    await user.type(nameInput, 'Exa Renamed')
    await user.click(renameSave())
    await waitUntil(() => updateCalls.length === 1)
    expect(updateCalls[0]).toEqual({ id: 'sp1', name: 'Exa Renamed' })

    failUpdate = true
    await user.type(nameInput, 'x')
    await user.click(renameSave())
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'update failed')
    failUpdate = false

    // Toggle default success then error
    await user.click(screen.getByRole('switch', { name: '设为默认搜索服务商' }))
    await waitUntil(() => updateCalls.some((u) => u.setDefault === true))
    failUpdate = true
    await user.click(screen.getByRole('switch', { name: '设为默认搜索服务商' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'update failed')
    failUpdate = false

    // API key save empty, success, error; clear key success/error
    const keyInput = screen.getByPlaceholderText('已设置，输入新密钥以替换') as HTMLInputElement
    const keyForm = within(keyInput.closest('form')!).getByRole('button', { name: '保存' })
    fireEvent.submit(keyInput.closest('form')!)
    expect(screen.getByRole('alert').textContent).toBe('请输入新的 API Key。')
    fireEvent.change(keyInput, { target: { value: ' new-key ' } })
    await user.click(keyForm)
    await waitUntil(() => setKeyCalls.length === 1)
    expect(setKeyCalls[0]).toEqual(['sp1', ' new-key '])
    expect(keyInput.value).toBe('')
    await waitUntil(() => onUpdated.mock.calls.length >= 3)

    patchApi({
      searchProviderSetKey: async () => {
        throw makeAppError('auth', 'bad key')
      },
    })
    fireEvent.change(keyInput, { target: { value: 'bad' } })
    await user.click(keyForm)
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'bad key')

    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => clearCalls.length === 1)
    expect(clearCalls[0]).toBe('sp1')
    patchApi({
      searchProviderClearKey: async () => {
        throw makeAppError('invalid', 'clear failed')
      },
    })
    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'clear failed')

    // Rerender with provider change resets name and provider without key hides clear
    rerenderWith({ provider: makeSearchProvider({ ...baseProvider, id: 'sp2', name: 'Other', hasKey: false }) })
    expect((screen.getByLabelText('名称') as HTMLInputElement).value).toBe('Other')
    expect(screen.queryByRole('button', { name: '清除' })).toBeNull()
    expect(screen.getByText('缺少密钥')).toBeTruthy()
    expect(screen.getByRole('button', { name: /测试搜索/ }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: /测试抓取/ }).hasAttribute('disabled')).toBe(true)
    unmount()
    expect(onDirtyChange).toHaveBeenLastCalledWith(false)
  })

  it('reuses fetch pipeline with and without existing overview, and handles fetch preview/test', async () => {
    const user = userEvent.setup()
    const pipelineCalls: unknown[] = []
    const overviewGet = mock(async () => structuredClone(EMPTY_OVERVIEW))
    const previewCalls: unknown[] = []
    const runCalls: unknown[] = []
    let runResult: FetchProviderTestResult = {
      provider: null,
      status: 'ok',
      durationMs: 5,
      message: '抓取成功',
      title: null,
      excerptChars: 20,
    }
    let failPreview = false
    let failTest = false
    patchApi({
      fetchOverviewGet: overviewGet,
      fetchPipelineUpdate: async (input: unknown) => {
        pipelineCalls.push(input)
        const cfg = input as { paidFallbackPolicy: FetchOverview['config']['paidFallbackPolicy']; steps: FetchOverview['config']['steps'] }
        return { ...structuredClone(EMPTY_OVERVIEW), config: cfg }
      },
      fetchReusedTestPreview: async (target: unknown) => {
        previewCalls.push(target)
        if (failPreview) throw makeAppError('invalid', 'preview failed')
        return preview
      },
      fetchReusedTest: async (target: unknown) => {
        runCalls.push(target)
        if (failTest) throw makeAppError('internal', 'test failed')
        return runResult
      },
    })
    const { onOverviewChange, rerenderWith, unmount } = renderDetail({ fetchOverview: null })
    const fetchSwitch = screen.getByRole('switch', { name: '同时用于网页抓取' })
    expect(fetchSwitch.getAttribute('aria-checked')).toBe('false')
    await user.click(fetchSwitch)
    await waitUntil(() => pipelineCalls.length === 1)
    expect(overviewGet).toHaveBeenCalledTimes(1)
    const first = pipelineCalls[0] as {
      paidFallbackPolicy: string
      steps: Array<{ target: FetchStepTarget }>
    }
    expect(first.steps.some((s) => s.target.kind === 'reusedSearchProvider' && s.target.searchProviderId === 'sp1' && s.target.adapterKind === 'exa')).toBe(true)
    expect(onOverviewChange).toHaveBeenCalled()

    // With fetch overview already containing candidate, switch is checked
    const overviewWithCand: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      searchCandidates: [
        makeCandidate({
          sourceCategory: 'searchProvider',
          sourceId: 'sp1',
          sourceName: 'Exa',
          adapterKind: 'exa',
          enabledInPipeline: true,
          stepId: 'search-sp1',
        }),
      ],
      config: {
        paidFallbackPolicy: 'autoFallback',
        steps: [
          { id: 'local', target: { kind: 'localHttp' }, enabled: true },
          {
            id: 'search-sp1',
            target: { kind: 'reusedSearchProvider', searchProviderId: 'sp1', adapterKind: 'exa' },
            enabled: true,
          },
        ],
      },
    }
    rerenderWith({ fetchOverview: overviewWithCand })
    expect(screen.getByRole('switch', { name: '同时用于网页抓取' }).getAttribute('aria-checked')).toBe('true')
    await user.click(screen.getByRole('switch', { name: '同时用于网页抓取' }))
    await waitUntil(() => pipelineCalls.length === 2)
    const second = pipelineCalls[1] as { steps: Array<{ target: FetchStepTarget; enabled: boolean }>; paidFallbackPolicy: string }
    expect(second.paidFallbackPolicy).toBe('autoFallback')
    expect(second.steps.find((s) => s.target.kind === 'reusedSearchProvider')?.enabled).toBe(false)

    // Pipeline update failure while toggling fetch reuse
    patchApi({
      fetchPipelineUpdate: async () => {
        throw makeAppError('invalid', 'pipeline toggle failed')
      },
    })
    await user.click(screen.getByRole('switch', { name: '同时用于网页抓取' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'pipeline toggle failed')

    // Open fetch preview then cancel
    await user.click(screen.getByRole('button', { name: /测试抓取/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    expect(dialog.textContent).toContain('Exa')
    expect(dialog.textContent).toContain(preview.endpoint)
    expect(dialog.textContent).toContain(preview.testUrl)
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // Preview error
    failPreview = true
    await user.click(screen.getByRole('button', { name: /测试抓取/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'preview failed')
    failPreview = false

    // Confirm run test ok, then non-ok, then error, then pending state
    await user.click(screen.getByRole('button', { name: /测试抓取/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('网页抓取：抓取成功') !== null)
    expect(runCalls[0]).toEqual({
      kind: 'reusedSearchProvider',
      searchProviderId: 'sp1',
      adapterKind: 'exa',
    })

    runResult = { ...runResult, status: 'error', message: '失败原因' }
    await user.click(screen.getByRole('button', { name: /测试抓取/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('网页抓取：失败原因') !== null)

    failTest = true
    await user.click(screen.getByRole('button', { name: /测试抓取/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'test failed')
    failTest = false

    const pending = deferred<FetchProviderTestResult>()
    patchApi({
      fetchReusedTest: () => pending.promise,
    })
    await user.click(screen.getByRole('button', { name: /测试抓取/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByRole('button', { name: '测试中…' }) !== null)
    await act(async () => {
      pending.resolve(runResult)
    })
    await waitUntil(() => screen.queryByText('网页抓取：失败原因') !== null)

    // Missing key disables fetch switch when not enabled and hides? for exa shows disabled
    rerenderWith({ provider: makeSearchProvider({ ...baseProvider, id: 'sp-x', kind: 'exa', hasKey: false }) })
    expect(screen.getByRole('switch', { name: '同时用于网页抓取' }).hasAttribute('disabled')).toBe(true)
    unmount()
  })

  it('runs search tests with confirmation, statuses, busy state, and delete confirmation variants', async () => {
    const user = userEvent.setup()
    const testCalls: string[] = []
    let testResult: SearchProviderTestResult = {
      provider: makeSearchProvider({ ...baseProvider, lastTestStatus: 'ok' }),
      status: 'ok',
      durationMs: 12,
      message: 'ok',
    }
    const deleteCalls: string[] = []
    let failTest = false
    let failDelete = false
    patchApi({
      searchProviderTest: async (id: string) => {
        testCalls.push(id)
        if (failTest) throw makeAppError('network', 'test failed')
        return testResult
      },
      searchProviderDelete: async (id: string) => {
        deleteCalls.push(id)
        if (failDelete) throw makeAppError('invalid', 'delete failed')
      },
    })
    const { onUpdated, onDeleted, rerenderWith, unmount } = renderDetail()
    await user.click(screen.getByRole('button', { name: /测试搜索/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '测试搜索连接？' })
    expect(dialog.textContent).toContain('api.exa.ai')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(testCalls).toEqual([])

    const pending = deferred<SearchProviderTestResult>()
    patchApi({ searchProviderTest: () => pending.promise })
    await user.click(screen.getByRole('button', { name: /测试搜索/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试搜索连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.getByRole('button', { name: '测试中…' }).hasAttribute('disabled'))
    await act(async () => {
      pending.resolve(testResult)
    })
    await waitUntil(() => screen.queryByText('连接成功') !== null)
    expect(onUpdated).toHaveBeenCalledWith(testResult.provider)

    testResult = {
      provider: testResult.provider,
      status: 'rateLimited',
      durationMs: 5,
      message: 'too many requests',
    }
    patchApi({
      searchProviderTest: async () => {
        testCalls.push('sp1')
        if (failTest) throw makeAppError('network', 'test failed')
        return testResult
      },
    })
    await user.click(screen.getByRole('button', { name: /测试搜索/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试搜索连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('too many requests') !== null)

    testResult = { ...testResult, message: '' }
    await user.click(screen.getByRole('button', { name: /测试搜索/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试搜索连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByText('连接失败，请检查密钥') !== null)

    failTest = true
    await user.click(screen.getByRole('button', { name: /测试搜索/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试搜索连接？' })
    await user.click(within(dialog).getByRole('button', { name: '发送测试' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'test failed')
    failTest = false

    // Delete non-default
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除搜索服务？' })
    expect(dialog.textContent).not.toContain('清空默认服务商')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    failDelete = true
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除搜索服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'delete failed')
    failDelete = false

    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除搜索服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => onDeleted.mock.calls.length === 1)
    expect(deleteCalls[1]).toBe('sp1')
    expect(onDeleted).toHaveBeenCalledWith('sp1')

    // Default provider delete description + default badge + ok status
    rerenderWith({
      provider: makeSearchProvider({
        ...baseProvider,
        id: 'sp-def',
        isDefault: true,
        lastTestStatus: 'ok',
      }),
    })
    expect(screen.getByText('默认 · 可用')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除搜索服务？' })
    expect(dialog.textContent).toContain('并清空默认服务商')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))

    // Brave has no fetch reuse controls; authFailed status
    rerenderWith({
      provider: makeSearchProvider({
        ...baseProvider,
        id: 'sp-brave',
        kind: 'brave',
        name: 'Brave',
        hasKey: true,
        lastTestStatus: 'authFailed',
      }),
    })
    expect(screen.queryByText('抓取复用')).toBeNull()
    expect(screen.queryByRole('switch', { name: '同时用于网页抓取' })).toBeNull()
    expect(screen.queryByRole('button', { name: /测试抓取/ })).toBeNull()
    expect(screen.getByText('认证失败')).toBeTruthy()
    unmount()
  })
})

