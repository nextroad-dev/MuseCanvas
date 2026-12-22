import { afterAll, afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { createMockApi } from '@/lib/mock-api'
import type { Api } from '@/lib/backend'
import type {
  AppError,
  BackupExportResult,
  BackupManifest,
  BackupPreview,
  BackupRestoreResult,
  CodexAuthStart,
  CustomStylePack,
  FetchOverview,
  FetchProviderCreateInput,
  FetchProviderInfo,
  FetchProviderTestPreview,
  McpServerInfo,
  McpServerInput,
  Model,
  Provider,
  RuntimePreferences,
  SearchProviderCreateInput,
  SearchProviderInfo,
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
const { SettingsModal } = await import('@/features/settings/settings-modal')

store.__setStoreApiForTest(dynamicApi as unknown as Partial<Api>)

const restorers: Array<() => void> = []

function patchApi(overrides: Record<string, (...args: never[]) => unknown>) {
  Object.assign(apiState.overrides, overrides)
}

async function waitUntil(check: () => boolean, timeout = 4000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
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
  allowedTools: ['mcp.m1.read'],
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

function makeSearchProvider(overrides: Partial<SearchProviderInfo> = {}): SearchProviderInfo {
  return {
    id: 'sp1',
    kind: 'exa',
    name: 'Exa',
    revision: 1,
    hasKey: true,
    isDefault: true,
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

function makeMcpServer(overrides: Partial<McpServerInfo> = {}, config: Partial<McpServerInfo['config']> = {}): McpServerInfo {
  return {
    config: {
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
      ...config,
    },
    connected: false,
    protocolVersion: null,
    configuredCredentials: [],
    tools: [],
    statusMessage: null,
    ...overrides,
  }
}

const BACKUP_COUNTS = {
  projects: 1,
  conversations: 2,
  messages: 3,
  artifacts: 4,
  artifactVersions: 0,
  assets: 5,
  researchRuns: 0,
  searchBatches: 0,
  sourceSnapshots: 0,
  searchProviders: 0,
}

function makeManifest(): BackupManifest {
  return {
    formatVersion: 1,
    appVersion: '0.0.2',
    schemaVersion: 5,
    createdAt: 1000,
    includesPrivateHistory: true,
    fileProtectionNote: '',
    excludedCategories: [],
    counts: BACKUP_COUNTS,
    files: [],
  }
}

function makePreview(path: string): BackupPreview {
  return {
    archivePath: path,
    archiveSha256: 'a'.repeat(64),
    manifest: makeManifest(),
    integrityOk: true,
    foreignKeysOk: true,
    migrationsNeeded: false,
    warnings: [],
    reconfigureNotices: [],
  }
}

function makeRestore(path: string): BackupRestoreResult {
  return {
    restoredFromPath: path,
    safetyBackupPath: 'D:\\safety.zip',
    counts: BACKUP_COUNTS,
    schemaVersion: 5,
    reconfigureNotices: [],
    warnings: [],
  }
}

async function resetAll() {
  patchApi({
    smartSettings: async () => ({ enabled: true, privateSessions: [] }),
    mcpServerList: async () => [],
    runtimePreferencesGet: async () => structuredClone(DEFAULT_PREFS),
    runtimePreferencesUpdate: async (patchRaw: unknown) => {
      const patch = patchRaw as Partial<RuntimePreferences> & { clearDefaultSearchProvider?: boolean }
      const prefs = structuredClone(DEFAULT_PREFS)
      if (patch.globalInstructions !== undefined) prefs.globalInstructions = patch.globalInstructions
      if (patch.styleProfile !== undefined) prefs.styleProfile = structuredClone(patch.styleProfile)
      if (patch.allowedTools !== undefined) prefs.allowedTools = [...patch.allowedTools]
      if (patch.webSearchMode !== undefined) prefs.webSearchMode = patch.webSearchMode
      if (patch.defaultSearchProviderId !== undefined) prefs.defaultSearchProviderId = patch.defaultSearchProviderId
      if (patch.clearDefaultSearchProvider) prefs.defaultSearchProviderId = null
      if (patch.reasoningSummaryMode !== undefined) prefs.reasoningSummaryMode = patch.reasoningSummaryMode
      return prefs
    },
    agentToolList: async () => [],
    searchProviderList: async () => [],
    fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW),
    stylePackList: async () => [],
    providerList: async () => [],
    modelList: async () => [],
    projectList: async () => [],
    conversationList: async () => [],
    capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    capabilityCatalogSync: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    settingsGet: async () => null,
    settingsSet: async () => {},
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

async function openModal(target?: string) {
  cleanup()
  await act(async () => {
    store.closeSettings()
    store.clearSettingsTarget()
  })
  const view = render(<SettingsModal />)
  await act(async () => {
    store.openSettings(target)
  })
  await waitUntil(() => screen.queryAllByRole('dialog', { name: '设置' }).length === 1)
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 20))
  })
  return view
}

async function closeModalClean() {
  await act(async () => {
    store.closeSettings()
  })
  await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
}

function headingText() {
  return screen.getByRole('heading', { level: 1 }).textContent
}

beforeEach(async () => {
  apiState.base = createMockApi()
  apiState.overrides = {}
  apiState.passthrough = false
  store.__setStoreApiForTest(dynamicApi as unknown as Partial<Api>)
  await resetAll()
})

afterEach(() => {
  for (const restore of restorers.splice(0).reverse()) restore()
  cleanup()
  store.closeSettings()
  store.clearSettingsTarget()
})

afterAll(() => {
  apiState.passthrough = true
  apiState.overrides = {}
  store.__setStoreApiForTest(null)
})

describe('SettingsModal shell, loading, close, and layered Escape', () => {
  it('opens with passive loads, refreshes memory on smart-refresh, closes via button/Escape/backdrop, and tolerates load failures', async () => {
    const user = userEvent.setup()
    let smartCalls = 0
    let mcpCalls = 0
    patchApi({
      smartSettings: async () => {
        smartCalls += 1
        return { enabled: smartCalls === 1, privateSessions: [] }
      },
      mcpServerList: async () => {
        mcpCalls += 1
        return [makeMcpServer({}, { id: 'm1', name: 'Files' })]
      },
    })
    await openModal()
    expect(screen.getByRole('navigation', { name: '设置导航' })).toBeTruthy()
    expect(headingText()).toBe('外观与阅读')
    expect(screen.getByRole('region', { name: '界面偏好' })).toBeTruthy()
    expect(smartCalls).toBe(1)
    expect(mcpCalls).toBe(1)
    await act(async () => {
      window.dispatchEvent(new Event('smart-refresh'))
    })
    await waitUntil(() => smartCalls === 2)
    // Visit personalization overview to confirm memory status updated to 已关闭
    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    expect(screen.getByText('已关闭')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '工具与连接' }))
    await waitUntil(() => headingText() === '工具与连接')
    await user.click(screen.getByRole('button', { name: '数据与备份' }))
    await waitUntil(() => headingText() === '数据与备份')
    await user.click(screen.getByRole('button', { name: '外观与阅读' }))
    await waitUntil(() => headingText() === '外观与阅读')
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    expect(store.getState().settingsOpen).toBe(false)

    // Escape on top-level closes; backdrop click closes; failure loads keep modal functional
    patchApi({
      smartSettings: async () => {
        throw new Error('smart failed')
      },
      mcpServerList: async () => {
        throw new Error('mcp failed')
      },
    })
    await openModal()
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    await openModal()
    const scrim = document.querySelector('.fixed.inset-0 > [aria-hidden="true"]')
    expect(scrim).toBeTruthy()
    fireEvent.click(scrim!)
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)

    await openModal('tools:mcp')
    expect(screen.getByText('尚未添加 MCP 服务')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
  })

  it('ignores late smartSettings/mcpServerList resolutions after close', async () => {
    const smart = deferred<{ enabled: boolean; privateSessions: string[] }>()
    const mcp = deferred<McpServerInfo[]>()
    patchApi({
      smartSettings: () => smart.promise,
      mcpServerList: () => mcp.promise,
    })
    await openModal()
    await act(async () => {
      store.closeSettings()
    })
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    await act(async () => {
      smart.resolve({ enabled: true, privateSessions: [] })
      mcp.resolve([makeMcpServer()])
      await new Promise((r) => setTimeout(r, 10))
    })
    expect(store.getState().settingsOpen).toBe(false)
  })
})

describe('SettingsModal deep links', () => {
  it('resolves every supported target and renders each route', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI Provider' })
    const searchProvider = makeSearchProvider({ id: 'sp1', name: 'Exa' })
    const fetchProvider = makeFetchProvider({ id: 'fp1', name: 'Firecrawl' })
    const server = makeMcpServer({}, { id: 'm1', name: 'Files' })
    const overview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      fetchProviders: [fetchProvider],
    }
    patchApi({
      providerList: async () => [provider],
      modelList: async () => [makeModel()],
      searchProviderList: async () => [searchProvider],
      fetchOverviewGet: async () => structuredClone(overview),
      mcpServerList: async () => [server],
    })
    await store.loadProviders()
    const targets: Array<[string, string]> = [
      ['appearance', '外观与阅读'],
      ['memory', '长期记忆'],
      ['personalization:style', '风格偏好'],
      ['personalization', '个性化'],
      ['models:add', '添加模型'],
      ['models', '模型'],
      ['tools', '工具与连接'],
      ['tools:artifacts', '工具与连接'],
      ['backup', '数据与备份'],
      ['tools:providers', '提供商配置'],
      ['tools:web-search', '联网检索'],
      ['tools:web-fetch', '网页抓取'],
      ['tools:mcp', 'MCP 服务'],
      ['models:provider:p1', 'OpenAI Provider'],
      ['models:provider:', '模型厂商'],
      ['unknown-target', '外观与阅读'],
    ]
    const view = render(<SettingsModal />)
    for (const [target, expected] of targets) {
      await act(async () => {
        store.openSettings(target)
      })
      await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) !== null)
      await waitUntil(() => headingText() === expected)
      expect(store.getState().settingsTarget).toBeNull()
      await act(async () => {
        store.closeSettings()
      })
      await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    }

    // Verify key pages actually mounted
    await act(async () => {
      store.openSettings('personalization:style')
    })
    await waitUntil(() => headingText() === '风格偏好')
    expect(screen.getByText('内置预设')).toBeTruthy()
    await closeModalClean()

    await act(async () => {
      store.openSettings('tools:web-search')
    })
    await waitUntil(() => headingText() === '联网检索')
    expect(screen.getByText('检索模式')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    await waitUntil(() => headingText() === '提供商配置')
    await closeModalClean()
    view.unmount()
  })

  it('falls back to list routes when referenced entities disappear', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'p1', name: 'OpenAI' })
    const searchProvider = makeSearchProvider({ id: 'sp1', name: 'Exa' })
    const fetchProvider = makeFetchProvider({ id: 'fp1', name: 'Firecrawl' })
    const overview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      fetchProviders: [fetchProvider],
    }
    patchApi({
      providerList: async () => [],
      modelList: async () => [],
      searchProviderList: async () => [searchProvider],
      fetchOverviewGet: async () => structuredClone(overview),
      stylePackList: async () => [],
      agentToolList: async () => [],
      mcpServerList: async () => [],
      capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    })
    await store.loadProviders()
    await openModal('models:provider:missing')
    expect(headingText()).toBe('模型厂商')
    expect(screen.getByText('尚未添加模型厂商')).toBeTruthy()

    // Navigate to search detail then remove provider externally -> fallback to providers
    await closeModalClean()
    patchApi({
      providerList: async () => [provider],
      modelList: async () => [],
      searchProviderList: async () => [searchProvider],
      fetchOverviewGet: async () => structuredClone(overview),
      mcpServerList: async () => [],
    })
    await store.loadProviders()
    await openModal('tools:providers')
    expect(headingText()).toBe('提供商配置')
    await waitUntil(() => screen.getAllByRole('button', { name: /Exa/ }).length > 0)
    await user.click(screen.getAllByRole('button', { name: /Exa/ })[0]!)
    await waitUntil(() => headingText() === 'Exa')
    patchApi({ searchProviderList: async () => [] })
    await act(async () => {
      await store.refreshSearchProviders()
    })
    await waitUntil(() => headingText() === '提供商配置')

    // Fetch detail fallback when fetch overview loses the provider
    patchApi({ fetchOverviewGet: async () => structuredClone(overview) })
    await act(async () => {
      await store.refreshFetchOverview()
    })
    await waitUntil(() => screen.getAllByRole('button', { name: /Firecrawl/ }).length > 0)
    await user.click(screen.getAllByRole('button', { name: /Firecrawl/ })[0]!)
    await waitUntil(() => headingText() === 'Firecrawl')
    patchApi({ fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW) })
    await act(async () => {
      store.setFetchOverview(structuredClone(EMPTY_OVERVIEW))
    })
    await waitUntil(() => headingText() === '提供商配置')

    // Re-add provider then remove store providers while on detail -> fallback providers
    patchApi({
      providerList: async () => [provider],
      modelList: async () => [makeModel()],
      searchProviderList: async () => [],
    })
    await store.loadProviders()
    await closeModalClean()
    await openModal('models:provider:p1')
    await waitUntil(() => headingText() === 'OpenAI')
    await act(async () => {
      await store.loadProviders()
      patchApi({ providerList: async () => [] })
      await store.loadProviders()
    })
    await waitUntil(() => headingText() === '模型厂商')
  })
})

describe('SettingsModal dirty leave, focus, and keyboard behavior', () => {
  it('guards navigation/back/close while dirty and applies confirm actions for route/back/close', async () => {
    const user = userEvent.setup()
    const view = await openModal('personalization')
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    const textarea = screen.getByLabelText('自定义指令') as HTMLTextAreaElement
    await user.type(textarea, '未保存')

    // Route guard cancel
    await user.click(screen.getByRole('button', { name: '模型' }))
    let dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(headingText()).toBe('自定义指令')
    expect(textarea.value).toContain('未保存')

    // Back guard cancel
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // Close guard cancel
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '继续编辑' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // Escape while dirty triggers back guard; second Escape ignored while pendingLeave exists
    fireEvent.keyDown(window, { key: 'Escape' })
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    fireEvent.keyDown(window, { key: 'Escape' })
    // ConfirmDialog itself handles Escape by cancelling; verify back dialog close then reopen
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(headingText()).toBe('自定义指令')

    // Confirm back action
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '放弃并离开' }))
    await waitUntil(() => headingText() === '个性化')

    // Confirm route action
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    await user.type(screen.getByLabelText('自定义指令'), 'x')
    await user.click(screen.getByRole('button', { name: '外观与阅读' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '放弃并离开' }))
    await waitUntil(() => headingText() === '外观与阅读')

    // Confirm close action
    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    await user.type(screen.getByLabelText('自定义指令'), 'y')
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    dialog = await screen.findByRole('alertdialog', { name: '放弃未保存更改？' })
    await user.click(within(dialog).getByRole('button', { name: '放弃并离开' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    expect(store.getState().settingsOpen).toBe(false)
    view.unmount()
  })

  it('supports initial focus, focus trap, opener restore, and Escape back on non-dirty child routes', async () => {
    const user = userEvent.setup()
    const originalOffsetParent = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetParent')
    Object.defineProperty(HTMLElement.prototype, 'offsetParent', {
      configurable: true,
      get() {
        return this.isConnected ? document.body : null
      },
    })
    restorers.push(() => {
      if (originalOffsetParent) Object.defineProperty(HTMLElement.prototype, 'offsetParent', originalOffsetParent)
      else Reflect.deleteProperty(HTMLElement.prototype, 'offsetParent')
    })

    const opener = document.createElement('button')
    opener.textContent = 'open settings'
    document.body.appendChild(opener)
    opener.focus()
    restorers.push(() => opener.remove())

    await openModal()
    const dialog = screen.getByRole('dialog', { name: '设置' })
    await waitUntil(() => dialog.contains(document.activeElement))
    const focusables = Array.from(
      dialog.querySelectorAll<HTMLElement>(
        'button:not([disabled]), a[href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    )
    const first = focusables[0]!
    const last = focusables[focusables.length - 1]!
    first.focus()
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true })
    expect(document.activeElement === last).toBe(true)
    last.focus()
    fireEvent.keyDown(window, { key: 'Tab' })
    expect(document.activeElement === first).toBe(true)
    // Focus outside dialog should wrap into dialog
    opener.focus()
    fireEvent.keyDown(window, { key: 'Tab' })
    expect(document.activeElement === first).toBe(true)
    opener.focus()
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true })
    expect(document.activeElement === last).toBe(true)

    // Escape on child route navigates back to parent
    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /风格偏好/ }))
    await waitUntil(() => headingText() === '风格偏好')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitUntil(() => headingText() === '个性化')

    // Close via button restores focus to opener
    await user.click(screen.getByRole('button', { name: '关闭设置' }))
    await waitUntil(() => screen.queryByRole('dialog', { name: '设置' }) === null)
    expect(document.activeElement === opener).toBe(true)
  })

  it('saves scroll and focus snapshots when drilling into children and restores them on back', async () => {
    const user = userEvent.setup()
    await openModal('personalization')
    await waitUntil(() => headingText() === '个性化')
    const scrollEl = document.querySelector('.overflow-x-hidden.overflow-y-auto') as HTMLDivElement
    scrollEl.scrollTop = 140
    const styleRow = document.querySelector<HTMLButtonElement>('[data-focus-key="personalization:style"]')!
    styleRow.focus()
    await user.click(styleRow)
    await waitUntil(() => headingText() === '风格偏好')
    expect(scrollEl.scrollTop).toBe(0)
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')
    await waitUntil(() => scrollEl.scrollTop === 140)
    await waitUntil(() => (document.activeElement as HTMLElement | null)?.dataset.focusKey === 'personalization:style')

    // Deep-linked child back has no snapshot (pending key without snap) and still works
    await closeModalClean()
    await openModal('tools:providers')
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '工具与连接')
  })
})

describe('SettingsModal models, tools, and provider flows', () => {
  it('navigates personalization/models routes and provider creation flows', async () => {
    const user = userEvent.setup()
    const provider = makeProvider({ id: 'prov-1', name: 'OpenAI' })
    let providers = [provider]
    patchApi({
      providerList: async () => structuredClone(providers),
      modelList: async () => [makeModel()],
      providerSyncStatus: async () => ({
        lastSyncedAt: null,
        lastAttemptAt: null,
        source: 'preset',
        stale: false,
        lastError: null,
      }),
      capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
      providerCreate: async (inputRaw: unknown) => {
        const input = inputRaw as { name: string; protocol: Provider['protocol']; baseUrl: string; presetId?: string | null; authMode?: Provider['authMode'] }
        const created = makeProvider({
          id: `prov-${providers.length + 1}`,
          name: input.name,
          protocol: input.protocol,
          baseUrl: input.baseUrl,
          presetId: input.presetId ?? null,
          authMode: input.authMode ?? 'api-key',
          hasKey: true,
        })
        providers = [...providers, created]
        return created
      },
      providerUpdate: async (id: string, patch: Partial<Provider>) => {
        const found = providers.find((p) => p.id === id)!
        const updated = { ...found, ...patch }
        providers = providers.map((p) => (p.id === id ? updated : p))
        return updated
      },
      providerFetchModels: async () => [],
      providerDelete: async (id: string) => {
        providers = providers.filter((p) => p.id !== id)
      },
      searchProviderList: async () => [makeSearchProvider({ id: 'sp1', name: 'Exa' })],
      fetchOverviewGet: async () => structuredClone(EMPTY_OVERVIEW),
      mcpServerList: async () => [makeMcpServer({}, { id: 'm1', name: 'Files' })],
    })
    await store.loadProviders()
    const view = await openModal()
    // Same nav item click is a no-op
    await user.click(screen.getByRole('button', { name: '外观与阅读' }))
    expect(headingText()).toBe('外观与阅读')

    await user.click(screen.getByRole('button', { name: '个性化' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /风格偏好/ }))
    await waitUntil(() => headingText() === '风格偏好')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await waitUntil(() => headingText() === '自定义指令')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')
    await user.click(screen.getByRole('button', { name: /长期记忆/ }))
    await waitUntil(() => headingText() === '长期记忆')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '个性化')

    // Models overview -> providers -> provider detail -> add model (fromDetail)
    await user.click(screen.getByRole('button', { name: '模型' }))
    await waitUntil(() => headingText() === '模型')
    await user.click(screen.getByRole('button', { name: /模型厂商/ }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /OpenAI/ }))
    await waitUntil(() => headingText() === 'OpenAI')
    await waitUntil(() => screen.queryByRole('button', { name: '添加模型' }) !== null)
    await user.click(screen.getByRole('button', { name: '添加模型' }))
    await waitUntil(() => headingText() === '添加模型')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'OpenAI')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型')

    // Add model from overview (no fromDetail), then back to overview
    await user.click(screen.getByRole('button', { name: /^添加模型/ }))
    await waitUntil(() => headingText() === '添加模型')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型')

    // Providers -> add provider -> save -> provider detail; then codex existing select
    await user.click(screen.getByRole('button', { name: /模型厂商/ }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /添加厂商/ }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /添加厂商/ }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: /DeepSeek/ }))
    await user.type(screen.getByLabelText('API Key'), 'sk-test')
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => headingText() === 'DeepSeek')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await closeModalClean()

    // Add provider with existing codex provider -> selects existing detail
    providers = [
      ...providers,
      makeProvider({
        id: 'codex-1',
        presetId: 'codex',
        name: 'ChatGPT / Codex',
        authMode: 'codex-oauth',
        protocol: 'openai-responses',
        baseUrl: 'https://chatgpt.com/backend-api/codex',
      }),
    ]
    await store.loadProviders()
    await openModal('models:provider:prov-1')
    await waitUntil(() => headingText() === 'OpenAI')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '模型厂商')
    await user.click(screen.getByRole('button', { name: /添加厂商/ }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: /ChatGPT \/ Codex/ }))
    await waitUntil(() => headingText() === 'ChatGPT / Codex')
    await closeModalClean()
    view.unmount()

    // For-model provider creation flow with empty providers
    providers = []
    patchApi({ providerList: async () => [] })
    await store.loadProviders()
    await openModal('models:add')
    expect(headingText()).toBe('添加模型')
    expect(screen.getByText('请先添加模型厂商，再获取或手动添加模型。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '添加模型厂商' }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '添加模型')
    await user.click(screen.getByRole('button', { name: '添加模型厂商' }))
    await waitUntil(() => headingText() === '添加模型厂商')
    await user.click(screen.getByRole('button', { name: /OpenAI$/ }))
    await user.type(screen.getByLabelText('API Key'), 'sk-new')
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => headingText() === '添加模型')
    expect(screen.getByRole('combobox')).toBeTruthy()
    await closeModalClean()

    // For-model select existing codex provider
    providers = [
      makeProvider({
        id: 'codex-2',
        presetId: 'codex',
        name: 'ChatGPT / Codex',
        authMode: 'codex-oauth',
        protocol: 'openai-responses',
        baseUrl: 'https://chatgpt.com/backend-api/codex',
      }),
    ]
    await act(async () => {
      patchApi({ providerList: async () => [] })
      await store.loadProviders()
    })
    // ensure empty providers initially
    await act(async () => {
      patchApi({ providerList: async () => [] })
      await store.loadProviders()
    })
    await openModal('models:add')
    await user.click(screen.getByRole('button', { name: '添加模型厂商' }))
    await waitUntil(() => headingText() === '添加模型厂商')
    patchApi({ providerList: async () => structuredClone(providers) })
    await act(async () => {
      await store.loadProviders()
    })
    await user.click(screen.getByRole('button', { name: /ChatGPT \/ Codex/ }))
    await waitUntil(() => headingText() === '添加模型')
  })

  it('flows through tools routes, search/fetch detail updates and deletes, and provider-new saves', async () => {
    const user = userEvent.setup()
    let searchProviders = [makeSearchProvider({ id: 'sp1', name: 'Exa', hasKey: true })]
    let fetchProviders = [makeFetchProvider({ id: 'fp1', name: 'Firecrawl', hasKey: true })]
    let fetchOverview: FetchOverview = { ...structuredClone(EMPTY_OVERVIEW), fetchProviders }
    const updateSearchCalls: unknown[] = []
    const updateFetchCalls: unknown[] = []
    const fetchPreview: FetchProviderTestPreview = {
      providerName: 'Firecrawl',
      kind: 'firecrawl',
      costTier: 'paidApi',
      endpoint: 'api.firecrawl.dev',
      testUrl: 'https://example.com',
      potentialCostNote: '',
    }
    let searchRefreshCalls = 0
    let fetchRefreshCalls = 0
    patchApi({
      providerList: async () => [makeProvider()],
      modelList: async () => [],
      searchProviderList: async () => {
        searchRefreshCalls += 1
        return structuredClone(searchProviders)
      },
      fetchOverviewGet: async () => {
        fetchRefreshCalls += 1
        return { ...structuredClone(fetchOverview), fetchProviders: structuredClone(fetchProviders) }
      },
      runtimePreferencesGet: async () => structuredClone(DEFAULT_PREFS),
      runtimePreferencesUpdate: async () => structuredClone(DEFAULT_PREFS),
      agentToolList: async () => [],
      stylePackList: async () => [],
      mcpServerList: async () => [],
      searchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as SearchProviderCreateInput
        const created = makeSearchProvider({ id: 'sp-new', kind: input.kind, name: input.name, hasKey: true })
        searchProviders = [...searchProviders, created]
        return created
      },
      searchProviderUpdate: async (input: { id: string; name?: string; setDefault?: boolean }) => {
        updateSearchCalls.push(input)
        const found = searchProviders.find((p) => p.id === input.id)!
        const updated = {
          ...found,
          name: input.name ?? found.name,
          isDefault: input.setDefault ?? found.isDefault,
        }
        searchProviders = searchProviders.map((p) => (p.id === input.id ? updated : p))
        return updated
      },
      searchProviderDelete: async (id: string) => {
        searchProviders = searchProviders.filter((p) => p.id !== id)
      },
      fetchProviderCreate: async (inputRaw: unknown) => {
        const input = inputRaw as FetchProviderCreateInput
        const created = makeFetchProvider({
          id: 'fp-new',
          kind: input.kind,
          name: input.name,
          hasKey: true,
          baseUrl: input.baseUrl ?? null,
          accountId: input.accountId ?? null,
          authOptional: Boolean(input.authOptional),
        })
        fetchProviders = [...fetchProviders, created]
        return created
      },
      fetchProviderUpdate: async (input: { id: string; name?: string }) => {
        updateFetchCalls.push(input)
        const found = fetchProviders.find((f) => f.id === input.id)!
        const updated = { ...found, name: input.name ?? found.name }
        fetchProviders = fetchProviders.map((f) => (f.id === input.id ? updated : f))
        return updated
      },
      fetchProviderTestPreview: async () => fetchPreview,
      fetchProviderTest: async () => ({
        provider: null,
        status: 'ok',
        durationMs: 1,
        message: 'ok',
        title: null,
        excerptChars: 0,
      }),
      fetchProviderDelete: async (id: string) => {
        fetchProviders = fetchProviders.filter((f) => f.id !== id)
      },
      fetchPipelineUpdate: async (input: { paidFallbackPolicy: FetchOverview['config']['paidFallbackPolicy']; steps: FetchOverview['config']['steps'] }) => {
        fetchOverview = { ...fetchOverview, config: { paidFallbackPolicy: input.paidFallbackPolicy, steps: input.steps } }
        return structuredClone(fetchOverview)
      },
    })
    await Promise.all([store.loadProviders(), store.refreshSearchProviders(), store.refreshFetchOverview()])
    const view = await openModal('tools')

    // Tools overview drill buttons
    await user.click(screen.getByRole('button', { name: /联网检索/ }))
    await waitUntil(() => headingText() === '联网检索')
    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '工具与连接')

    await user.click(screen.getByRole('button', { name: /网页抓取/ }))
    await waitUntil(() => headingText() === '网页抓取')
    await waitUntil(() => screen.queryByRole('switch', { name: '启用 本地静态抓取' }) !== null)
    await user.click(screen.getByRole('switch', { name: '启用 本地静态抓取' }))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    await user.click(screen.getByRole('button', { name: /管理提供商配置/ }))
    await waitUntil(() => headingText() === '提供商配置')

    // Search provider detail update + delete
    await user.click(screen.getAllByRole('button', { name: /Exa/ })[0]!)
    await waitUntil(() => headingText() === 'Exa')
    const nameInput = screen.getByLabelText('名称') as HTMLInputElement
    await user.clear(nameInput)
    await user.type(nameInput, 'Exa Updated')
    await user.click(within(nameInput.closest('section')!).getByRole('button', { name: '保存' }))
    await waitUntil(() => updateSearchCalls.length === 1)
    await waitUntil(() => searchRefreshCalls >= 2 && fetchRefreshCalls >= 2)
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getAllByRole('button', { name: /Exa Updated/ })[0]!)
    await waitUntil(() => headingText() === 'Exa Updated')
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除搜索服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => headingText() === '提供商配置')
    await waitUntil(() => searchRefreshCalls >= 3)

    // Fetch provider detail update + test + delete via modal onDeleted
    await user.click(screen.getAllByRole('button', { name: /Firecrawl/ })[0]!)
    await waitUntil(() => headingText() === 'Firecrawl')
    const fetchNameInput = screen.getByLabelText('名称') as HTMLInputElement
    await user.clear(fetchNameInput)
    await user.type(fetchNameInput, 'Firecrawl Updated')
    await user.click(screen.getByRole('button', { name: '保存更改' }))
    await waitUntil(() => updateFetchCalls.length === 1)
    await waitUntil(() => fetchRefreshCalls >= 3)
    await user.click(screen.getByRole('button', { name: /测试连接/ }))
    dialog = await screen.findByRole('alertdialog', { name: '测试网页抓取连接？' })
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    dialog = await screen.findByRole('alertdialog', { name: '删除检索提供商？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => headingText() === '提供商配置')

    // Provider-new: search provider creation navigates to detail
    await user.click(screen.getByRole('button', { name: /添加提供商/ }))
    await waitUntil(() => headingText() === '添加提供商')
    await user.type(screen.getByLabelText('API Key'), 'exa-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => headingText() === 'Exa')
    await closeModalClean()

    // Provider-new: fetch provider creation navigates to fetch detail
    await openModal('tools:providers')
    await waitUntil(() => headingText() === '提供商配置')
    await user.click(screen.getByRole('button', { name: /添加提供商/ }))
    await waitUntil(() => headingText() === '添加提供商')
    await user.click(document.getElementById('tp-kind')!)
    const kindList = await screen.findByRole('listbox')
    await user.click(within(kindList).getByRole('option', { name: /抓取 · Firecrawl/ }))
    await waitUntil(() => document.querySelector('[role="listbox"]') === null)
    await user.type(screen.getByLabelText('API Key'), 'fc-key')
    await user.click(screen.getByRole('button', { name: /^添加$/ }))
    await waitUntil(() => headingText() === 'Firecrawl')
    await closeModalClean()
    view.unmount()
  })

  it('flows through MCP routes, config/credentials/tools pages, delete, and centered empty states', async () => {
    const user = userEvent.setup()
    let servers: McpServerInfo[] = []
    let saveCounter = 0
    const serverListCalls: number[] = []
    patchApi({
      mcpServerList: async () => {
        serverListCalls.push(1)
        return structuredClone(servers)
      },
      mcpServerSave: async (inputRaw: unknown) => {
        const input = inputRaw as McpServerInput
        saveCounter += 1
        const id = input.id ?? `m-${saveCounter}`
        const saved = makeMcpServer(
          { connected: false, configuredCredentials: input.environmentVariables, tools: [] },
          { ...input, id },
        )
        servers = servers.some((s) => s.config.id === id)
          ? servers.map((s) => (s.config.id === id ? saved : s))
          : [...servers, saved]
        return saved
      },
      mcpServerConnect: async (id: string) => {
        const found = servers.find((s) => s.config.id === id)!
        const updated = { ...found, connected: true, statusMessage: 'connected' }
        servers = servers.map((s) => (s.config.id === id ? updated : s))
        return updated
      },
      mcpServerDisconnect: async (id: string) => {
        const found = servers.find((s) => s.config.id === id)!
        const updated = { ...found, connected: false, statusMessage: 'disconnected' }
        servers = servers.map((s) => (s.config.id === id ? updated : s))
        return updated
      },
      mcpServerRemove: async (id: string) => {
        servers = servers.filter((s) => s.config.id !== id)
      },
      mcpServerSetCredential: async () => {},
      mcpServerClearCredential: async () => {},
      agentToolList: async () => [],
    })
    const view = await openModal('tools')
    await user.click(screen.getByRole('button', { name: /MCP 服务/ }))
    await waitUntil(() => headingText() === 'MCP 服务')
    expect(screen.getByText('尚未添加 MCP 服务')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /添加服务/ }))
    await waitUntil(() => headingText() === '添加 MCP 服务')
    await user.type(screen.getByLabelText('名称'), 'Files')
    await user.type(screen.getByLabelText('可执行文件路径'), 'files-mcp')
    fireEvent.change(screen.getByLabelText('环境变量名（每行一个）'), { target: { value: 'TOKEN' } })
    await user.click(screen.getByRole('button', { name: '添加' }))
    await waitUntil(() => headingText() === 'Files')
    expect(screen.getAllByText('未连接').length).toBeGreaterThan(0)

    // Connect from detail; use it
    await user.click(screen.getByRole('button', { name: '连接' }))
    await waitUntil(() => screen.queryByRole('button', { name: '断开' }) !== null)

    // Config page open, save update existing, back to detail
    await user.click(screen.getByRole('button', { name: /连接配置/ }))
    await waitUntil(() => headingText() === '连接配置')
    await user.clear(screen.getByLabelText('名称'))
    await user.type(screen.getByLabelText('名称'), 'Files Updated')
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => headingText() === 'Files Updated')

    // Credentials page non-empty and save credential; back to detail
    await user.click(screen.getByRole('button', { name: /凭据管理/ }))
    await waitUntil(() => headingText() === '凭据管理')
    const credInput = document.getElementById('mcp-cred-TOKEN') as HTMLInputElement
    fireEvent.change(credInput, { target: { value: 'secret' } })
    await user.click(within(credInput.closest('form')!).getByRole('button', { name: '保存' }))
    await waitUntil(() => serverListCalls.length >= 2)
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'Files Updated')

    // Tools page empty centered (no tools) and back
    await user.click(screen.getByRole('button', { name: /已发现工具/ }))
    await waitUntil(() => headingText() === '已发现工具')
    expect(screen.getByText('尚未连接')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'Files Updated')

    // Delete server from detail -> list empty
    await user.click(screen.getByRole('button', { name: /删除服务/ }))
    const dialog = await screen.findByRole('alertdialog', { name: '删除 MCP 服务？' })
    await user.click(within(dialog).getByRole('button', { name: /删除$/ }))
    await waitUntil(() => headingText() === 'MCP 服务')
    expect(screen.getByText('尚未添加 MCP 服务')).toBeTruthy()
    await closeModalClean()

    // Stdio server with no env: credentials and tools pages show centered empty state
    servers = [makeMcpServer({ connected: true, tools: [] }, { id: 'm-empty', name: 'Empty Server', environmentVariables: [] })]
    await openModal('tools:mcp')
    await waitUntil(() => screen.getAllByRole('button', { name: /Empty Server/ }).length > 0)
    await user.click(screen.getAllByRole('button', { name: /Empty Server/ })[0]!)
    await waitUntil(() => headingText() === 'Empty Server')
    await user.click(screen.getByRole('button', { name: /凭据管理/ }))
    await waitUntil(() => headingText() === '凭据管理')
    expect(screen.getByText(/未声明环境变量/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '返回上一级' }))
    await waitUntil(() => headingText() === 'Empty Server')
    await user.click(screen.getByRole('button', { name: /已发现工具/ }))
    await waitUntil(() => headingText() === '已发现工具')
    expect(screen.getByText('暂无可用工具')).toBeTruthy()
    await closeModalClean()
    view.unmount()
  })

  it('backup restore refreshes app state including mcp server reload success and failure', async () => {
    const user = userEvent.setup()
    let mcpListFailOnRestore = false
    let mcpCalls = 0
    const restore = makeRestore('D:\\backup.zip')
    patchApi({
      backupPickRestorePath: async () => 'D:\\backup.zip',
      backupInspectArchive: async (path: string) => makePreview(path),
      backupRestoreConfirm: async () => restore,
      mcpServerList: async () => {
        mcpCalls += 1
        if (mcpListFailOnRestore && mcpCalls > 1) throw new Error('mcp restore failed')
        return [makeMcpServer({}, { id: 'm1', name: 'Files' })]
      },
      conversationList: async () => [],
      projectList: async () => [],
    })
    await openModal('backup')
    await waitUntil(() => screen.getByRole('region', { name: '数据与备份' }) !== null)
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await screen.findByRole('button', { name: '恢复备份…' })
    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(dialog).getByRole('button', { name: '确认恢复' }))
    await waitUntil(() => screen.queryByText('备份恢复完成') !== null)
    await waitUntil(() => mcpCalls >= 2)
    expect(store.getState().capabilitiesRevision).toBeGreaterThan(0)

    // failure path for mcp reload inside onRestored
    mcpListFailOnRestore = true
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await screen.findByRole('button', { name: '恢复备份…' })
    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog2 = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(dialog2).getByRole('button', { name: '确认恢复' }))
    await waitUntil(() => mcpCalls >= 3)
    await closeModalClean()
  })
})
