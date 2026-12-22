import { afterAll, afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { createMockApi } from '@/lib/mock-api'
import type { Api } from '@/lib/backend'
import type {
  AppError,
  BackupCounts,
  BackupExportResult,
  BackupManifest,
  BackupPreview,
  BackupRestoreResult,
  BackupSavePathSelection,
  CodexAuthStart,
  CodexAuthStatus,
  CustomStylePack,
  FetchOverview,
  FetchProviderInfo,
  McpServerInfo,
  Model,
  ModelCapabilities,
  Provider,
  RuntimePreferences,
  SearchProviderInfo,
  StyleConfig,
  StylePackDeleteImpact,
  StyleProfile,
  ToolAvailability,
  UserMemory,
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
const { SettingsDrillRow } = await import('@/features/settings/settings-drill-row')
const { BackupSettings } = await import('@/features/settings/backup-settings')
const { MemorySettings } = await import('@/features/settings/memory-settings')
const { PersonalizationOverview, GlobalInstructionsPage } = await import('@/features/settings/personalization-settings')
const { ModelsOverview, ProvidersListPage } = await import('@/features/settings/models-settings')
const { ToolsOverview } = await import('@/features/settings/tools-settings')
const { CodexAuthCard } = await import('@/features/settings/codex-auth-card')
const { StyleConfigFields } = await import('@/features/settings/style-editor')
const { StylePreferencesPage } = await import('@/features/settings/style-settings')

store.__setStoreApiForTest(dynamicApi as unknown as Partial<Api>)

const restorers: Array<() => void> = []

function patchApi(overrides: Record<string, (...args: never[]) => unknown>) {
  Object.assign(apiState.overrides, overrides)
}

function restoreApi() {
  for (const restore of restorers.splice(0).reverse()) restore()
}

async function waitUntil(check: () => boolean, timeout = 3000) {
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

const DEFAULT_CONFIG: StyleConfig = {
  languageStyle: 'default',
  workStyle: 'default',
  responseLength: 'default',
  replyLanguage: 'auto',
  directConclusion: false,
  proactiveCritique: false,
  emojiPolicy: 'default',
  extraNote: '',
}

const EFFICIENT_CONFIG: StyleConfig = {
  languageStyle: 'direct',
  workStyle: 'actionFirst',
  responseLength: 'concise',
  replyLanguage: 'auto',
  directConclusion: true,
  proactiveCritique: false,
  emojiPolicy: 'minimal',
  extraNote: '',
}

const DEFAULT_PREFS: RuntimePreferences = {
  globalInstructions: '',
  contextBudgetTokens: null,
  defaultModelId: null,
  toolsEnabled: true,
  allowedTools: ['artifact.list', 'artifact.read', 'artifact.create', 'artifact.update', 'artifact.patch', 'web.search'],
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

function makeMcpServer(overrides: Partial<McpServerInfo> = {}): McpServerInfo {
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
    },
    connected: true,
    protocolVersion: '2025-11-25',
    configuredCredentials: [],
    tools: [
      {
        name: 'read',
        registryName: 'mcp.m1.read',
        title: 'Read',
        description: '',
        inputSchema: {},
        supported: true,
        unsupportedReason: null,
      },
    ],
    statusMessage: null,
    ...overrides,
  }
}

async function resetStoreState() {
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

beforeEach(async () => {
  apiState.base = createMockApi()
  apiState.overrides = {}
  apiState.passthrough = false
  store.__setStoreApiForTest(dynamicApi as unknown as Partial<Api>)
  await resetStoreState()
})

afterEach(() => {
  restoreApi()
  store.closeSettings()
  store.clearSettingsTarget()
})

afterAll(() => {
  apiState.passthrough = true
  apiState.overrides = {}
  store.__setStoreApiForTest(null)
})

function makeBackupApi(overrides: Record<string, (...args: never[]) => unknown> = {}) {
  const defaults = {
    backupPickExportPath: async (): Promise<BackupSavePathSelection | null> => null,
    backupPickRestorePath: async (): Promise<string | null> => null,
    backupExport: async (path: string): Promise<BackupExportResult> => makeBackupExport(path),
    backupInspectArchive: async (path: string): Promise<BackupPreview> => makeBackupPreview(path),
    backupRestoreConfirm: async (path: string): Promise<BackupRestoreResult> => makeBackupRestore(path),
  }
  return { ...defaults, ...overrides } as unknown as {
    backupPickExportPath: (defaultName?: string | null) => Promise<BackupSavePathSelection | null>
    backupPickRestorePath: () => Promise<string | null>
    backupExport: (path: string, allowOverwrite?: boolean) => Promise<BackupExportResult>
    backupInspectArchive: (path: string) => Promise<BackupPreview>
    backupRestoreConfirm: (path: string, expectedHash: string) => Promise<BackupRestoreResult>
  }
}

const BACKUP_COUNTS: BackupCounts = {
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

function makeManifest(overrides: Partial<BackupManifest> = {}): BackupManifest {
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
    ...overrides,
  }
}

function makeBackupExport(path: string, manifest: Partial<BackupManifest> = {}): BackupExportResult {
  return { path, sizeBytes: 512, sha256: 'a'.repeat(64), manifest: makeManifest(manifest) }
}

function makeBackupPreview(path: string, overrides: Partial<BackupPreview> = {}): BackupPreview {
  return {
    archivePath: path,
    archiveSha256: 'a'.repeat(64),
    manifest: makeManifest(),
    integrityOk: true,
    foreignKeysOk: true,
    migrationsNeeded: false,
    warnings: [],
    reconfigureNotices: [],
    ...overrides,
  }
}

function makeBackupRestore(path: string, overrides: Partial<BackupRestoreResult> = {}): BackupRestoreResult {
  return {
    restoredFromPath: path,
    safetyBackupPath: 'D:\\safety.zip',
    counts: BACKUP_COUNTS,
    schemaVersion: 5,
    reconfigureNotices: [],
    warnings: [],
    ...overrides,
  }
}

function makeMemory(overrides: Partial<UserMemory> = {}): UserMemory {
  return {
    id: 'mem-1',
    category: 'creative_style',
    content: '偏好水彩风格',
    enabled: true,
    sendToModel: true,
    sourceSessionId: null,
    sourceConversationId: null,
    sourceSessionTitle: '海报设计',
    hitCount: 5,
    createdAt: 1000,
    updatedAt: Date.now() - 60_000,
    ...overrides,
  }
}

function makeMemoryApi(initial: UserMemory[], overrides: Record<string, (...args: never[]) => unknown> = {}) {
  let items = structuredClone(initial)
  let enabled = true
  const api = {
    smartSettings: mock(async (_session?: string | null, value?: boolean | null) => {
      if (value !== undefined && value !== null) enabled = value
      return { enabled, privateSessions: [] }
    }),
    memoryList: mock(async () => structuredClone(items)),
    memoryCreate: mock(async (input: { category: UserMemory['category']; content: string; enabled?: boolean; sendToModel?: boolean }) => {
      const created = makeMemory({
        id: `mem-${items.length + 1}`,
        category: input.category,
        content: input.content,
        enabled: input.enabled ?? true,
        sendToModel: input.sendToModel ?? true,
        sourceSessionTitle: null,
        hitCount: 0,
        updatedAt: Date.now(),
      })
      items = [created, ...items]
      return created
    }),
    memoryUpdate: mock(async (patch: { id: string; category?: UserMemory['category']; content?: string }) => {
      const existing = items.find((m) => m.id === patch.id)
      if (!existing) throw new Error('memory not found')
      const updated: UserMemory = {
        ...existing,
        category: patch.category ?? existing.category,
        content: patch.content ?? existing.content,
        updatedAt: Date.now(),
      }
      items = items.map((m) => (m.id === updated.id ? updated : m))
      return updated
    }),
    memoryDelete: mock(async (id: string) => {
      items = items.filter((m) => m.id !== id)
    }),
    memoryClearAll: mock(async () => {
      const count = items.length
      items = []
      return count
    }),
    ...overrides,
  }
  return { api: api as unknown as Parameters<typeof MemorySettings>[0]['api'], current: () => items }
}

describe('SettingsDrillRow', () => {
  it('renders all slots and handles activation', async () => {
    const user = userEvent.setup()
    const onClick = mock(() => {})
    render(
      <SettingsDrillRow
        id="drill-1"
        title="标题"
        description="说明文字"
        status={<span>状态</span>}
        icon={<span>图标</span>}
        className="custom-class"
        data-focus-key="drill:key"
        onClick={onClick}
      />,
    )
    const button = screen.getByRole('button', { name: /标题/ })
    expect(button.id).toBe('drill-1')
    expect(button.dataset.focusKey).toBe('drill:key')
    expect(button.className).toContain('custom-class')
    expect(screen.getByText('说明文字')).toBeTruthy()
    expect(screen.getByText('状态')).toBeTruthy()
    await user.click(button)
    expect(onClick).toHaveBeenCalledTimes(1)
    cleanup()

    const { unmount } = render(<SettingsDrillRow title="最简" onClick={onClick} />)
    expect(screen.queryByText('状态')).toBeNull()
    expect(screen.getAllByRole('button')[0]?.textContent).toContain('最简')
    unmount()
  })
})

describe('BackupSettings remaining UI paths', () => {
  it('supports manual export fallback, cancel, retry, and invalid input', async () => {
    const user = userEvent.setup()
    let pickCalls = 0
    const api = makeBackupApi({
      backupPickExportPath: async () => {
        pickCalls += 1
        if (pickCalls === 1) throw new Error('dialog unavailable')
        return { path: 'D:\\成功.zip', overwriteConfirmed: false }
      },
      backupExport: async (path) => makeBackupExport(path, { excludedCategories: [] }),
    })
    render(<BackupSettings api={api} />)
    await user.click(screen.getByRole('button', { name: '导出备份…' }))
    expect((await screen.findByRole('alert')).textContent).toContain('手动输入路径')
    await user.click(screen.getByRole('button', { name: '手动输入路径' }))
    const input = screen.getByLabelText('备份文件保存路径')
    fireEvent.change(input, { target: { value: '   ' } })
    expect(screen.getByRole('button', { name: '导出' }).hasAttribute('disabled')).toBe(true)
    fireEvent.change(input, { target: { value: 'D:\\bad\\' } })
    await user.click(screen.getByRole('button', { name: '导出' }))
    expect(screen.getByRole('alert').textContent).toContain('请指定具体的备份文件名')
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByLabelText('备份文件保存路径')).toBeNull()

    await user.click(screen.getByRole('button', { name: '重试' }))
    expect(pickCalls).toBe(2)
    expect(await screen.findByText('备份导出完成')).toBeTruthy()
    expect(screen.queryByText(/未包含项/)).toBeNull()
  })

  it('exposes manual restore fallback, selects file, clears selection, and handles failures', async () => {
    const user = userEvent.setup()
    let pickFail = true
    const inspectCalls: string[] = []
    const api = makeBackupApi({
      backupPickRestorePath: async () => {
        if (pickFail) throw { kind: 'internal', message: 'dialog unavailable' }
        return null
      },
      backupInspectArchive: async (path) => {
        inspectCalls.push(path)
        if (path.includes('bad')) throw { kind: 'invalid', message: 'corrupt archive' }
        return makeBackupPreview(path, {
          manifest: makeManifest({ createdAt: 0, counts: {} as BackupCounts }),
          warnings: [],
          reconfigureNotices: [],
        })
      },
      backupRestoreConfirm: async () => {
        throw makeAppError('internal', 'restore failed')
      },
    })
    render(<BackupSettings api={api} />)
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    expect((await screen.findByRole('alert')).textContent).toContain('手动输入路径')
    await user.click(screen.getByRole('button', { name: '手动输入路径' }))
    const input = screen.getByLabelText('备份文件路径')
    expect(screen.getByRole('button', { name: '校验' }).hasAttribute('disabled')).toBe(true)
    fireEvent.change(input, { target: { value: 'D:\\bad.zip' } })
    await user.click(screen.getByRole('button', { name: '校验' }))
    await waitUntil(() => screen.getByRole('alert').textContent?.includes('损坏') === true)
    expect(inspectCalls).toEqual(['D:\\bad.zip'])

    fireEvent.change(input, { target: { value: '  D:\\good.zip  ' } })
    await user.click(screen.getByRole('button', { name: '校验' }))
    await waitUntil(() => screen.queryByText('good.zip') !== null)
    expect(screen.getByText('校验已通过')).toBeTruthy()
    expect(screen.queryByLabelText('备份文件路径')).toBeNull()

    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByText('good.zip')).toBeNull()

    pickFail = false
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    await waitUntil(() => screen.queryByText('good.zip') === null)

    // Open fallback again manually via rejected picker and cancel the fallback form.
    pickFail = true
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await screen.findByRole('alert')
    await user.click(screen.getByRole('button', { name: '手动输入路径' }))
    await user.click(screen.getByRole('button', { name: '取消', exact: true }))
    expect(screen.queryByLabelText('备份文件路径')).toBeNull()
  })

  it('shows restore result with safety backup only and reports restore errors', async () => {
    const user = userEvent.setup()
    const api = makeBackupApi({
      backupPickRestorePath: async () => 'D:\\src.zip',
      backupInspectArchive: async (path) =>
        makeBackupPreview(path, {
          manifest: makeManifest({ counts: {} as BackupCounts, createdAt: 0 }),
        }),
      backupRestoreConfirm: async () => makeBackupRestore('D:\\src.zip', { safetyBackupPath: null }),
    })
    const onRestored = mock(() => {})
    const { rerender } = render(<BackupSettings api={api} onRestored={onRestored} />)
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await screen.findByRole('button', { name: '恢复备份…' })
    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(dialog).getByRole('button', { name: '确认恢复' }))
    await waitUntil(() => screen.queryByText('备份恢复完成') !== null)
    expect(onRestored).toHaveBeenCalledTimes(1)
    expect(screen.queryByText('恢复前安全备份路径：', { exact: false })).toBeNull()

    const failingApi = makeBackupApi({
      backupPickRestorePath: async () => 'D:\\src.zip',
      backupInspectArchive: async (path) => makeBackupPreview(path),
      backupRestoreConfirm: async () => {
        throw new Error('restore failed')
      },
    })
    rerender(<BackupSettings api={failingApi} />)
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await screen.findByRole('button', { name: '恢复备份…' })
    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog2 = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(dialog2).getByRole('button', { name: '确认恢复' }))
    expect(await screen.findByRole('alert')).toBeTruthy()
    expect(screen.getByRole('alert').textContent).toContain('restore failed')
  })
})

describe('MemorySettings remaining branches', () => {
  it('handles load errors, recovery via smart-refresh, and fallback error messages', async () => {
    const user = userEvent.setup()
    let fail = true
    const { api } = makeMemoryApi([makeMemory()], {
      memoryList: mock(async () => {
        if (fail) throw new Error('加载失败')
        return [makeMemory()]
      }),
    })
    const first = render(<MemorySettings api={api} />)
    await waitUntil(() => screen.queryByRole('alert') !== null)
    expect(screen.getByRole('alert').textContent).toContain('加载失败')
    fail = false
    await act(async () => {
      window.dispatchEvent(new Event('smart-refresh'))
    })
    await waitUntil(() => screen.queryByText('已保存记忆（1 / 30）') !== null)
    expect(screen.queryByRole('alert')).toBeNull()
    first.unmount()

    const failingToggle = makeMemoryApi([], {
      memoryList: mock(async () => []),
      smartSettings: mock(async () => {
        throw 'not-an-error'
      }) as unknown as ReturnType<typeof makeMemoryApi>['api']['smartSettings'],
    })
    render(<MemorySettings api={failingToggle.api} />)
    await waitUntil(() => screen.queryByText('已保存记忆（0 / 30）') !== null)
    await user.click(screen.getByRole('switch', { name: '开启长期记忆' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '操作失败，请重试。')
    await user.click(screen.getByRole('button', { name: /手动补充/ }))
    await user.type(screen.getByLabelText('新增记忆'), 'x')
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it('covers cancel, error, full-list, time buckets, legacy categories, and AI summary variants', async () => {
    const user = userEvent.setup()
    const now = Date.now()
    const many: UserMemory[] = []
    for (let i = 0; i < 30; i += 1) {
      many.push(
        makeMemory({
          id: `mem-${i}`,
          category: i === 0 ? 'name' : i === 1 ? 'language' : i === 2 ? 'style' : i === 3 ? 'preference' : 'constraints',
          content: i === 0 ? '称呼' : `记忆 ${i}`,
          hitCount: 30 - i,
          updatedAt: now - 1000,
        }),
      )
    }
    const { api } = makeMemoryApi(many, {
      smartSettings: mock(async () => ({ enabled: false, privateSessions: [] })) as unknown as ReturnType<typeof makeMemoryApi>['api']['smartSettings'],
      memoryCreate: mock(async () => {
        throw new Error('add failed')
      }),
      memoryUpdate: mock(async () => {
        throw {}
      }),
      memoryDelete: mock(async () => {
        throw new Error('delete failed')
      }),
      memoryClearAll: mock(async () => {
        throw new Error('clear failed')
      }),
    })
    render(<MemorySettings api={api} />)
    await waitUntil(() => screen.queryByText('已保存记忆（30 / 30）') !== null)
    expect(screen.getByText('已满，自动新增已暂停')).toBeTruthy()
    expect(screen.getByText(/长期记忆当前已关闭/)).toBeTruthy()
    expect(screen.queryByText('注入系统提示词的记忆摘要预览')).toBeNull()
    expect(screen.getAllByText('称呼').length).toBeGreaterThan(0)
    expect(screen.getAllByText(/手动补充/).length).toBeGreaterThan(0)
    expect(screen.getAllByText(/刚刚/).length).toBeGreaterThan(0)

    // Cancel manual add
    await user.click(screen.getByRole('button', { name: /手动补充/ }))
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByLabelText('新增记忆')).toBeNull()

    // Add error and error clearing while typing
    await user.click(screen.getByRole('button', { name: /手动补充/ }))
    await user.type(screen.getByLabelText('新增记忆'), '新内容')
    await user.click(screen.getByRole('button', { name: /添加/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'add failed')
    await user.type(screen.getByLabelText('新增记忆'), '!')
    expect(screen.queryByRole('alert')).toBeNull()
    await user.click(screen.getByRole('button', { name: '取消' }))

    // Edit, cancel, and update error with non-object error
    const firstEdit = screen.getByRole('button', { name: '编辑记忆：称呼' })
    await user.click(firstEdit)
    await user.click(screen.getByRole('button', { name: /取消/ }))
    expect(screen.queryByLabelText('编辑记忆内容')).toBeNull()
    await user.click(screen.getByRole('button', { name: '称呼' }))
    const editInput = screen.getByLabelText('编辑记忆内容')
    await user.clear(editInput)
    expect(screen.getByRole('button', { name: /^保存$/ }).hasAttribute('disabled')).toBe(true)
    await user.type(editInput, '新称呼')
    await user.click(screen.getByRole('button', { name: /^保存$/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '操作失败，请重试。')
    await user.click(screen.getByRole('button', { name: /取消/ }))

    // Delete error
    await user.click(screen.getByRole('button', { name: /删除记忆：称呼/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'delete failed')

    // Clear error
    await user.click(screen.getByRole('button', { name: '清空全部' }))
    const dialog = await screen.findByRole('alertdialog', { name: '清空全部记忆？' })
    await user.click(within(dialog).getByRole('button', { name: '清空' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'clear failed')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
  })

  it('shows memory ages across buckets, prompt preview when enabled, and category filtering', async () => {
    const user = userEvent.setup()
    const now = Date.now()
    const items = [
      makeMemory({ id: 'm1', content: '很旧', updatedAt: now - 9 * 24 * 60 * 60 * 1000, hitCount: 1 }),
      makeMemory({ id: 'm2', content: '两天', updatedAt: now - 2 * 24 * 60 * 60 * 1000, hitCount: 2 }),
      makeMemory({ id: 'm3', content: '两小时', updatedAt: now - 2 * 60 * 60 * 1000, hitCount: 3 }),
      makeMemory({ id: 'm4', content: '五分钟', updatedAt: now - 5 * 60 * 1000, hitCount: 4, category: 'constraints' }),
    ]
    const { api } = makeMemoryApi(items)
    render(<MemorySettings api={api} />)
    await waitUntil(() => screen.queryByText('已保存记忆（4 / 30）') !== null)
    expect(screen.getAllByText(/天前/).length).toBeGreaterThan(0)
    expect(screen.getAllByText(/小时前/).length).toBeGreaterThan(0)
    expect(screen.getAllByText(/分钟前/).length).toBeGreaterThan(0)
    expect(screen.getAllByText('五分钟').length).toBeGreaterThan(0)
    expect(screen.getByText('注入系统提示词的记忆摘要预览')).toBeTruthy()
    expect(screen.getByText('AI 眼中的你')).toBeTruthy()
    expect(screen.getByText(/开启长期记忆后，普通会话会按当前问题/)).toBeTruthy()

    await user.click(screen.getByRole('button', { name: '禁忌与约束' }))
    expect(screen.queryByText('很旧')).toBeNull()
    expect(screen.getAllByText('五分钟').length).toBeGreaterThan(0)
  })

  it('hides prompt preview when all remembered content is blank and supports adding with custom category', async () => {
    const user = userEvent.setup()
    const blank = makeMemory({ id: 'blank', content: '   ' })
    const { api } = makeMemoryApi([blank])
    render(<MemorySettings api={api} />)
    await waitUntil(() => screen.queryByText('已保存记忆（1 / 30）') !== null)
    expect(screen.queryByText('注入系统提示词的记忆摘要预览')).toBeNull()
    await user.click(screen.getByRole('button', { name: /手动补充/ }))
    await user.click(screen.getByRole('combobox', { name: '记忆分类' }))
    const listbox = await screen.findByRole('listbox', { name: '记忆分类' })
    await user.click(within(listbox).getByRole('option', { name: '禁忌与约束' }))
    await user.type(screen.getByLabelText('新增记忆'), '不要用饰线')
    await user.click(screen.getByRole('button', { name: /添加/ }))
    await waitUntil(() => screen.queryByText('不要用饰线') !== null)
    expect(api.memoryCreate).toHaveBeenCalledWith({
      category: 'constraints',
      content: '不要用饰线',
      enabled: true,
      sendToModel: true,
    })
  })
})

describe('Personalization settings', () => {
  function setupPreferences(prefs: Partial<RuntimePreferences>, packs: CustomStylePack[] = []) {
    let current: RuntimePreferences = { ...structuredClone(DEFAULT_PREFS), ...structuredClone(prefs) }
    const updates: unknown[] = []
    patchApi({
      runtimePreferencesGet: async () => structuredClone(current),
      runtimePreferencesUpdate: async (patchRaw: unknown) => {
        const patch = patchRaw as {
          globalInstructions?: string
          reasoningSummaryMode?: RuntimePreferences['reasoningSummaryMode']
          styleProfile?: StyleProfile
        }
        updates.push(patch)
        if (patch.globalInstructions !== undefined) current = { ...current, globalInstructions: patch.globalInstructions }
        if (patch.reasoningSummaryMode !== undefined) current = { ...current, reasoningSummaryMode: patch.reasoningSummaryMode }
        if (patch.styleProfile !== undefined) current = { ...current, styleProfile: structuredClone(patch.styleProfile) }
        return structuredClone(current)
      },
      stylePackList: async () => structuredClone(packs),
    })
  }

  it('overview shows dynamic statuses, opens subpages, and updates reasoning summary mode', async () => {
    const user = userEvent.setup()
    const packs: CustomStylePack[] = [
      {
        id: 'p1',
        name: '周报包',
        description: '',
        config: { ...DEFAULT_CONFIG, languageStyle: 'direct' },
        createdAt: 0,
        updatedAt: 0,
      },
    ]
    setupPreferences(
      {
        globalInstructions: '  be concise ',
        styleProfile: { activePackId: 'custom:p1', config: DEFAULT_CONFIG },
        reasoningSummaryMode: 'concise',
      },
      packs,
    )
    await Promise.all([store.loadRuntimePreferences(), store.loadStylePacks()])
    const onOpenStyle = mock(() => {})
    const onOpenInstructions = mock(() => {})
    const onOpenMemory = mock(() => {})
    render(
      <PersonalizationOverview
        memoryEnabled={true}
        onOpenStyle={onOpenStyle}
        onOpenInstructions={onOpenInstructions}
        onOpenMemory={onOpenMemory}
      />,
    )
    expect(screen.getByText('周报包')).toBeTruthy()
    expect(screen.getByText('已设置')).toBeTruthy()
    expect(screen.getByText('已开启')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /风格偏好/ }))
    await user.click(screen.getByRole('button', { name: /自定义指令/ }))
    await user.click(screen.getByRole('button', { name: /长期记忆/ }))
    expect(onOpenStyle).toHaveBeenCalledTimes(1)
    expect(onOpenInstructions).toHaveBeenCalledTimes(1)
    expect(onOpenMemory).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('radio', { name: '详细' }))
    await waitUntil(() => store.getState().preferences.reasoningSummaryMode === 'detailed')
    expect(screen.getByRole('radio', { name: '详细' }).getAttribute('aria-checked')).toBe('true')
    const { unmount } = render(
      <PersonalizationOverview
        memoryEnabled={false}
        onOpenStyle={onOpenStyle}
        onOpenInstructions={onOpenInstructions}
        onOpenMemory={onOpenMemory}
      />,
    )
    expect(screen.getAllByText('已关闭')[0]).toBeTruthy()
    unmount()

    setupPreferences({})
    await Promise.all([store.loadRuntimePreferences(), store.loadStylePacks()])
    const second = render(
      <PersonalizationOverview
        memoryEnabled={false}
        onOpenStyle={onOpenStyle}
        onOpenInstructions={onOpenInstructions}
        onOpenMemory={onOpenMemory}
      />,
    )
    expect(screen.getAllByText('未设置')[0]).toBeTruthy()
    expect(screen.getAllByText('默认')[0]).toBeTruthy()
    second.unmount()
  })

  it('instructions page tracks dirty state, restores, saves, shows busy, and reports failure', async () => {
    const user = userEvent.setup()
    setupPreferences({ globalInstructions: '旧指令' })
    await store.loadRuntimePreferences()
    const dirtyCalls: boolean[] = []
    const onDirtyChange = mock((dirty: boolean) => dirtyCalls.push(dirty))
    const { unmount } = render(<GlobalInstructionsPage onDirtyChange={onDirtyChange} />)
    const textarea = screen.getByLabelText('自定义指令')
    expect((textarea as HTMLTextAreaElement).value).toBe('旧指令')
    expect(screen.getByRole('button', { name: '保存' }).hasAttribute('disabled')).toBe(true)
    await user.type(textarea, '!')
    expect(onDirtyChange).toHaveBeenLastCalledWith(true)
    await user.click(screen.getByRole('button', { name: '还原' }))
    expect((textarea as HTMLTextAreaElement).value).toBe('旧指令')
    expect(onDirtyChange).toHaveBeenLastCalledWith(false)

    await user.type(textarea, ' 新')
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByText('已保存') !== null)
    expect(store.getState().preferences.globalInstructions).toBe('旧指令 新')
    await user.type(textarea, '!')
    expect(screen.queryByText('已保存')).toBeNull()
    expect(screen.getByText('6 / 64,000')).toBeTruthy()

    // Save failure
    patchApi({
      runtimePreferencesUpdate: async () => {
        throw new Error('save failed')
      },
    })
    await user.click(screen.getByRole('button', { name: '保存' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '保存失败，请重试。')
    await user.type(textarea, '?')
    expect(screen.queryByRole('alert')).toBeNull()
    unmount()
    expect(dirtyCalls[dirtyCalls.length - 1]).toBe(false)

    // Busy state with pending promise
    const pending = deferred<RuntimePreferences>()
    patchApi({
      runtimePreferencesGet: async () => ({ ...structuredClone(DEFAULT_PREFS), globalInstructions: '' }),
      runtimePreferencesUpdate: () => pending.promise,
    })
    await store.loadRuntimePreferences()
    render(<GlobalInstructionsPage />)
    const area2 = screen.getByLabelText('自定义指令')
    await user.type(area2, 'abc')
    await user.click(screen.getByRole('button', { name: '保存' }))
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pending.resolve({ ...structuredClone(DEFAULT_PREFS), globalInstructions: 'abc' })
    })
    await waitUntil(() => screen.queryByRole('button', { name: '保存' }) !== null)
  })
})

describe('Models and tools overview pages', () => {
  it('ModelsOverview shows catalog status, syncs catalog, and handles status/sync errors', async () => {
    const user = userEvent.setup()
    let statusCalls = 0
    let synced = false
    patchApi({
      providerList: async () => [makeProvider()],
      modelList: async () => [],
      capabilityCatalogStatus: async () => {
        statusCalls += 1
        return { source: 'remote', entryCount: synced ? 2400 : 1200, lastSyncedAt: synced ? 2000 : 1000 }
      },
      capabilityCatalogSync: async () => {
        synced = true
        return { source: 'remote', entryCount: 2400, lastSyncedAt: 2000 }
      },
    })
    await store.loadProviders()
    const onAddModel = mock(() => {})
    const onOpenProviders = mock(() => {})
    const first = render(<ModelsOverview onAddModel={onAddModel} onOpenProviders={onOpenProviders} />)
    expect(screen.getByText('1 家')).toBeTruthy()
    await waitUntil(() => screen.queryByText('已缓存 1,200 条') !== null)
    await user.click(screen.getByRole('button', { name: /^添加模型/ }))
    await user.click(screen.getByRole('button', { name: /^模型厂商/ }))
    expect(onAddModel).toHaveBeenCalledTimes(1)
    expect(onOpenProviders).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: /更新能力库/ }))
    await waitUntil(() => statusCalls >= 2)
    expect(screen.getByText('已缓存 2,400 条')).toBeTruthy()
    first.unmount()

    // status rejection -> fetch label
    patchApi({
      capabilityCatalogStatus: async () => {
        throw new Error('status failed')
      },
      capabilityCatalogSync: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
    })
    const second = render(<ModelsOverview onAddModel={onAddModel} onOpenProviders={onOpenProviders} />)
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    expect(screen.getAllByRole('button', { name: /拉取能力库/ }).length).toBeGreaterThan(0)
    await user.click(screen.getByRole('button', { name: /拉取能力库/ }))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    second.unmount()

    // sync pending + failure
    const pending = deferred<{ source: string; entryCount: number; lastSyncedAt: number | null }>()
    let syncCalls = 0
    patchApi({
      capabilityCatalogStatus: async () => ({ source: 'remote', entryCount: 0, lastSyncedAt: null }),
      capabilityCatalogSync: () => {
        syncCalls += 1
        if (syncCalls === 1) return pending.promise
        return Promise.reject({ kind: 'network', message: 'sync failed' })
      },
    })
    render(<ModelsOverview onAddModel={onAddModel} onOpenProviders={onOpenProviders} />)
    await waitUntil(() => screen.getAllByRole('button', { name: /拉取能力库/ }).length > 0)
    await user.click(screen.getByRole('button', { name: /拉取能力库/ }))
    expect(screen.getByRole('button', { name: '更新中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      pending.resolve({ source: 'remote', entryCount: 0, lastSyncedAt: null })
    })
    await waitUntil(() => screen.queryByRole('button', { name: /拉取能力库/ }) !== null)
    await user.click(screen.getByRole('button', { name: /拉取能力库/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === 'sync failed')
  })

  it('ProvidersListPage shows empty and provider rows with model counts', async () => {
    const user = userEvent.setup()
    const onAddProvider = mock(() => {})
    const onSelectProvider = mock((id: string) => id)
    const { unmount } = render(<ProvidersListPage onAddProvider={onAddProvider} onSelectProvider={onSelectProvider} />)
    await user.click(screen.getByRole('button', { name: /添加厂商/ }))
    expect(onAddProvider).toHaveBeenCalledTimes(1)
    expect(screen.getByText('尚未添加模型厂商')).toBeTruthy()
    unmount()

    patchApi({
      providerList: async () => [
        makeProvider({ id: 'p1', name: 'OpenAI', hasKey: true }),
        makeProvider({
          id: 'p2',
          name: 'Codex',
          authMode: 'codex-oauth',
          presetId: 'codex',
          protocol: 'openai-responses',
          baseUrl: 'https://chatgpt.com/backend-api/codex',
          hasKey: false,
        }),
      ],
      modelList: async (pid: string) => (pid === 'p1' ? [makeModel({ id: 'm1', providerId: 'p1' }), makeModel({ id: 'm2', providerId: 'p1', remoteId: 'x', name: 'X' })] : []),
    })
    await store.loadProviders()
    render(<ProvidersListPage onAddProvider={onAddProvider} onSelectProvider={onSelectProvider} />)
    expect(screen.getByText('已设置 · 2 个模型')).toBeTruthy()
    expect(screen.getByText('未登录')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /OpenAI/ }))
    expect(onSelectProvider).toHaveBeenCalledWith('p1')
    await user.click(screen.getByRole('button', { name: /Codex/ }))
    expect(onSelectProvider).toHaveBeenCalledWith('p2')
    await user.click(screen.getAllByRole('button', { name: /添加厂商/ })[0]!)
    expect(onAddProvider).toHaveBeenCalledTimes(2)
  })

  it('ToolsOverview renders statuses, tones, and navigation callbacks', async () => {
    const user = userEvent.setup()
    const prefs = {
      ...structuredClone(DEFAULT_PREFS),
      webSearchMode: 'model' as const,
      defaultSearchProviderId: 'sp1',
      toolsEnabled: true,
      allowedTools: ['mcp.m1.read'],
    }
    patchApi({ runtimePreferencesGet: async () => structuredClone(prefs) })
    await store.loadRuntimePreferences()
    const callbacks = {
      onOpenToolProviders: mock(() => {}),
      onOpenWebSearch: mock(() => {}),
      onOpenWebFetch: mock(() => {}),
      onOpenMcp: mock(() => {}),
    }
    const searchProvider = makeSearchProvider({ id: 'sp1', hasKey: true, isDefault: true, lastTestStatus: 'ok' })
    const fetchOverview: FetchOverview = {
      ...structuredClone(EMPTY_OVERVIEW),
      config: {
        paidFallbackPolicy: 'autoFallback',
        steps: [
          { id: 'local', target: { kind: 'localHttp' }, enabled: true },
          { id: 'fp', target: { kind: 'fetchProvider', fetchProviderId: 'fp1' }, enabled: true },
        ],
      },
      fetchProviders: [makeFetchProvider({ lastTestStatus: 'ok' })],
    }
    const { rerender } = render(
      <ToolsOverview
        mcpServers={[]}
        searchProviders={[]}
        fetchOverview={null}
        {...callbacks}
      />,
    )
    expect(screen.getAllByText('未配置').length).toBeGreaterThanOrEqual(3)
    expect(screen.getByText('本地优先')).toBeTruthy()

    rerender(
      <ToolsOverview
        mcpServers={[makeMcpServer()]}
        searchProviders={[searchProvider]}
        fetchOverview={fetchOverview}
        {...callbacks}
      />,
    )
    expect(screen.getByText('已配置 2 项')).toBeTruthy()
    expect(screen.getByText('Exa')).toBeTruthy()
    expect(screen.getByText('已启用 2 个源')).toBeTruthy()
    expect(screen.getByText('已连接 · 1 个')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /提供商配置/ }))
    await user.click(screen.getByRole('button', { name: /联网检索/ }))
    await user.click(screen.getByRole('button', { name: /网页抓取/ }))
    await user.click(screen.getByRole('button', { name: /MCP 服务/ }))
    expect(callbacks.onOpenToolProviders).toHaveBeenCalledTimes(1)
    expect(callbacks.onOpenWebSearch).toHaveBeenCalledTimes(1)
    expect(callbacks.onOpenWebFetch).toHaveBeenCalledTimes(1)
    expect(callbacks.onOpenMcp).toHaveBeenCalledTimes(1)
  })
})

describe('CodexAuthCard', () => {
  function stubIntervalsAndClipboard() {
    const originalSetInterval = window.setInterval
    const originalClearInterval = window.clearInterval
    const originalOpen = window.open
    let intervalFn: (() => void) | null = null
    let cleared = 0
    window.setInterval = ((fn: TimerHandler, delay?: number, ...args: unknown[]) => {
      if (delay === 1200) {
        intervalFn = fn as () => void
        return 4242
      }
      return originalSetInterval(fn, delay, ...args)
    }) as unknown as typeof window.setInterval
    window.clearInterval = ((id?: number) => {
      if (id === 4242) {
        cleared += 1
        intervalFn = null
        return undefined
      }
      return originalClearInterval(id)
    }) as unknown as typeof window.clearInterval
    const opened: string[] = []
    window.open = ((url?: string | URL) => {
      opened.push(String(url))
      return null
    }) as unknown as typeof window.open
    const writeText = mock(async () => {})
    const clipboard = { writeText }
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    Object.defineProperty(navigator, 'clipboard', { value: clipboard, configurable: true })
    restorers.push(() => {
      window.setInterval = originalSetInterval
      window.clearInterval = originalClearInterval
      window.open = originalOpen
      if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
      else Reflect.deleteProperty(navigator, 'clipboard')
    })
    return {
      opened,
      writeText,
      tick: async () => {
        await act(async () => {
          intervalFn?.()
          await new Promise((r) => setTimeout(r, 0))
        })
      },
      isPolling: () => intervalFn !== null,
      clearCount: () => cleared,
    }
  }

  function stubTimeouts() {
    const originalSetTimeout = window.setTimeout
    const callbacks: Array<() => void> = []
    window.setTimeout = ((fn: TimerHandler, delay?: number, ...args: unknown[]) => {
      if (delay === 1800) {
        if (typeof fn === 'function') callbacks.push(fn as () => void)
        return 777
      }
      return originalSetTimeout(fn, delay, ...args)
    }) as unknown as typeof window.setTimeout
    restorers.push(() => {
      window.setTimeout = originalSetTimeout
    })
    return {
      flush: async () => {
        await act(async () => {
          callbacks.splice(0).forEach((cb) => cb())
        })
      },
    }
  }

  const authStart: CodexAuthStart = {
    loginId: 'login-1',
    authUrl: 'https://auth.example.com/login',
    redirectUri: 'http://localhost/callback',
  }

  it('starts login, polls pending/success, copies URL, completes manual callback, and handles cancel', async () => {
    const user = userEvent.setup()
    const env = stubIntervalsAndClipboard()
    const timeouts = stubTimeouts()
    const startDeferred = deferred<CodexAuthStart>()
    const provider = makeProvider({
      id: 'codex-1',
      name: 'ChatGPT / Codex',
      presetId: 'codex',
      authMode: 'codex-oauth',
      protocol: 'openai-responses',
      baseUrl: 'https://chatgpt.com/backend-api/codex',
      hasKey: false,
    })
    patchApi({
      codexLoginStart: () => startDeferred.promise,
      codexLoginStatus: async () =>
        ({ state: 'pending', provider: null, error: null }) as CodexAuthStatus,
      codexLoginCompleteUrl: async () => provider,
      codexLoginCancel: async () => {},
      modelList: async () => [],
      openExternalUrl: async () => {},
    })
    const onAuthenticated = mock(() => {})
    const onUpdated = mock(() => {})
    render(<CodexAuthCard provider={provider} onAuthenticated={onAuthenticated} onUpdated={onUpdated} />)
    expect(screen.getByText('未登录')).toBeTruthy()
    const loginButton = screen.getByRole('button', { name: /登录…/ })
    await user.click(loginButton)
    await waitUntil(() => loginButton.hasAttribute('disabled'))
    await act(async () => {
      startDeferred.resolve(authStart)
    })
    await waitUntil(() => screen.queryByText('请在浏览器中完成授权…') !== null)
    expect(screen.getByText('未登录')).toBeTruthy()
    expect(env.opened).toEqual(['https://auth.example.com/login'])
    expect(env.isPolling()).toBe(true)
    await env.tick()
    expect(screen.queryByText('请在浏览器中完成授权…')).not.toBeNull()

    // copy
    await user.click(screen.getByRole('button', { name: /复制链接/ }))
    await waitUntil(() => screen.queryByRole('button', { name: /已复制/ }) !== null)
    expect(env.writeText).toHaveBeenCalledWith(authStart.authUrl)
    await timeouts.flush()
    await waitUntil(() => screen.queryByRole('button', { name: /复制链接/ }) !== null)

    // manual completion with whitespace
    await user.click(screen.getByRole('button', { name: /手动粘贴回调链接/ }))
    const input = screen.getByPlaceholderText(`${authStart.redirectUri}?code=...&state=...`)
    const completeButton = screen.getByRole('button', { name: '完成' })
    expect(completeButton.hasAttribute('disabled')).toBe(true)
    await user.type(input, '  http://localhost/callback?code=abc  ')
    await user.click(completeButton)
    await waitUntil(() => onAuthenticated.mock.calls.length === 1)
    expect(onAuthenticated).toHaveBeenCalledWith(provider)
    expect(onUpdated).toHaveBeenCalledWith(provider)
    expect(store.getState().providers.some((p) => p.id === 'codex-1')).toBe(true)
    expect(screen.queryByText('请在浏览器中完成授权…')).toBeNull()

    // cancelled poll
    patchApi({
      codexLoginStart: async () => authStart,
      codexLoginStatus: async () => ({ state: 'cancelled', provider: null, error: null }),
    })
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await env.tick()
    await waitUntil(() => screen.queryByText('请在浏览器中完成授权…') === null)

    // cancel login with cancel API rejection ignored
    patchApi({
      codexLoginStart: async () => authStart,
      codexLoginStatus: async () => ({ state: 'pending', provider: null, error: null }),
      codexLoginCancel: async () => {
        throw new Error('cancel failed')
      },
    })
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await user.click(screen.getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByText('请在浏览器中完成授权…') === null)
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it('handles login failures, poll outcomes, manual completion errors, copy failure, and tauri external open', async () => {
    const user = userEvent.setup()
    const env = stubIntervalsAndClipboard()
    const provider = makeProvider({ id: 'codex-1', authMode: 'codex-oauth', hasKey: false, presetId: 'codex' })

    // Start failure
    patchApi({
      codexLoginStart: async () => {
        throw makeAppError('network', 'start failed')
      },
    })
    const view = render(<CodexAuthCard provider={provider} />)
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent?.includes('start failed') === true)
    view.unmount()

    // failed poll with explicit error
    patchApi({
      codexLoginStart: async () => authStart,
      codexLoginStatus: async () => ({
        state: 'failed',
        provider: null,
        error: makeAppError('auth', 'denied'),
      }),
    })
    const view2 = render(<CodexAuthCard provider={provider} />)
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await env.tick()
    await waitUntil(() => screen.queryByText(/denied/) !== null)
    expect(screen.queryByText('请在浏览器中完成授权…')).toBeNull()

    // failed poll without error -> fallback message
    patchApi({
      codexLoginStatus: async () => ({ state: 'failed', provider: null, error: null }),
    })
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await env.tick()
    await waitUntil(() => screen.queryByText(/登录失败，请重试/) !== null)

    // poll throws
    patchApi({
      codexLoginStatus: async () => {
        throw makeAppError('internal', 'poll boom')
      },
    })
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await env.tick()
    await waitUntil(() => screen.queryByText(/poll boom/) !== null)

    // success with provider finishes authentication
    patchApi({
      codexLoginStatus: async () => ({
        state: 'succeeded',
        provider: makeProvider({ id: 'codex-poll', authMode: 'codex-oauth', hasKey: true }),
        error: null,
      }),
    })
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await env.tick()
    await waitUntil(() => screen.queryByText('请在浏览器中完成授权…') === null)
    expect(store.getState().providers.some((p) => p.id === 'codex-poll')).toBe(true)

    // success without provider ends waiting
    patchApi({
      codexLoginStatus: async () => ({ state: 'succeeded', provider: null, error: null }),
    })
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await env.tick()
    await waitUntil(() => screen.queryByText('请在浏览器中完成授权…') === null)
    expect(screen.queryByRole('alert')).toBeNull()

    // manual completion failure + copy failure
    patchApi({
      codexLoginStatus: async () => ({ state: 'pending', provider: null, error: null }),
      codexLoginCompleteUrl: async () => {
        throw makeAppError('invalid', 'bad url')
      },
      codexLoginCancel: async () => {},
    })
    env.writeText.mockImplementationOnce(async () => {
      throw new Error('clipboard denied')
    })
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await user.click(screen.getByRole('button', { name: /复制链接/ }))
    await waitUntil(() => screen.queryByText(/无法复制链接/) !== null)
    await user.click(screen.getByRole('button', { name: /手动粘贴回调链接/ }))
    await user.type(screen.getByPlaceholderText(`${authStart.redirectUri}?code=...&state=...`), 'http://cb')
    await user.click(screen.getByRole('button', { name: '完成' }))
    await waitUntil(() => screen.queryByText(/bad url/) !== null)
    await user.click(screen.getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByText('请在浏览器中完成授权…') === null)
    view2.unmount()

    // Tauri desktop openExternalUrl success and failure, reopening auth page
    ;(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {}
    restorers.push(() => {
      Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
    })
    const externalCalls: string[] = []
    let failExternal = false
    patchApi({
      codexLoginStart: async () => authStart,
      codexLoginStatus: async () => ({ state: 'pending', provider: null, error: null }),
      openExternalUrl: async (url: string) => {
        externalCalls.push(url)
        if (failExternal) throw makeAppError('internal', 'open failed')
      },
    })
    render(<CodexAuthCard provider={provider} />)
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    expect(externalCalls).toEqual([authStart.authUrl])
    failExternal = true
    await user.click(screen.getByRole('button', { name: /重新打开/ }))
    await waitUntil(() => screen.queryByText(/open failed/) !== null)
    await user.click(screen.getByRole('button', { name: '取消' }))
  })

  it('renders logged-in account metadata, plan labels, expiry, and logout flow', async () => {
    const user = userEvent.setup()
    stubIntervalsAndClipboard()
    let logoutFail = false
    const loggedIn = makeProvider({
      id: 'codex-1',
      name: 'ChatGPT / Codex',
      presetId: 'codex',
      authMode: 'codex-oauth',
      protocol: 'openai-responses',
      baseUrl: 'https://chatgpt.com/backend-api/codex',
      hasKey: true,
      accountMeta: {
        email: 'user@example.com',
        planType: 'plus',
        accountId: 'acct-1',
        expiresAt: Date.now() + 3_600_000,
      },
    })
    const onUpdated = mock(() => {})
    patchApi({
      codexLoginStart: async () => authStart,
      codexLoginStatus: async () => ({ state: 'pending', provider: null, error: null }),
      codexLoginCancel: async () => {},
      codexLogout: async (id: string) => {
        if (logoutFail) throw makeAppError('internal', 'logout failed')
        return makeProvider({ ...loggedIn, id, hasKey: false })
      },
      openExternalUrl: async () => {},
      modelList: async () => [],
    })
    const { rerender } = render(<CodexAuthCard provider={loggedIn} onUpdated={onUpdated} />)
    expect(screen.getByText('user@example.com')).toBeTruthy()
    expect(screen.getByText('已登录')).toBeTruthy()
    expect(screen.getByText('Plus')).toBeTruthy()
    expect(screen.getByText(/有效期至/)).toBeTruthy()

    const plans: Array<[string, string]> = [
      ['pro', 'Pro'],
      ['team', 'Team'],
      ['enterprise', 'Enterprise'],
      ['custom-plan', 'custom-plan'],
    ]
    for (const [planType, label] of plans) {
      rerender(
        <CodexAuthCard
          provider={{ ...loggedIn, accountMeta: { ...loggedIn.accountMeta!, planType } }}
          onUpdated={onUpdated}
        />,
      )
      expect(screen.getByText(label)).toBeTruthy()
    }
    rerender(
      <CodexAuthCard
        provider={{ ...loggedIn, accountMeta: { email: null, planType: null, accountId: null, expiresAt: Number.NaN } }}
        onUpdated={onUpdated}
      />,
    )
    expect(screen.getByText('ChatGPT / Codex 订阅')).toBeTruthy()
    expect(screen.getByText(/使用非公开订阅登录通道/)).toBeTruthy()

    // Re-login uses provider id
    const loginStartCalls: Array<string | null> = []
    patchApi({
      codexLoginStart: async (id?: string | null) => {
        loginStartCalls.push(id ?? null)
        return authStart
      },
    })
    await user.click(screen.getByRole('button', { name: /重新登录/ }))
    await screen.findByText('请在浏览器中完成授权…')
    expect(loginStartCalls).toEqual(['codex-1'])
    await user.click(screen.getByRole('button', { name: '取消' }))

    // Logout cancel then confirm
    await user.click(screen.getByRole('button', { name: /退出登录/ }))
    let dialog = await screen.findByRole('alertdialog', { name: '退出 Codex 登录？' })
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await user.click(screen.getByRole('button', { name: /退出登录/ }))
    dialog = await screen.findByRole('alertdialog', { name: '退出 Codex 登录？' })
    await user.click(within(dialog).getByRole('button', { name: '退出登录' }))
    await waitUntil(() => onUpdated.mock.calls.length === 1)
    expect(store.getState().providers.find((p) => p.id === 'codex-1')?.hasKey).toBe(false)

    // Logout failure
    logoutFail = true
    await user.click(screen.getByRole('button', { name: /退出登录/ }))
    dialog = await screen.findByRole('alertdialog', { name: '退出 Codex 登录？' })
    await user.click(within(dialog).getByRole('button', { name: '退出登录' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent?.includes('logout failed') === true)
  })

  it('cancels login with empty login id without calling cancel API', async () => {
    const user = userEvent.setup()
    stubIntervalsAndClipboard()
    const cancel = mock(async () => {})
    patchApi({
      codexLoginStart: async () => ({ ...authStart, loginId: '' }),
      codexLoginStatus: async () => ({ state: 'pending', provider: null, error: null }),
      codexLoginCancel: cancel,
    })
    render(<CodexAuthCard />)
    await user.click(screen.getByRole('button', { name: /登录…/ }))
    await screen.findByText('请在浏览器中完成授权…')
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(cancel).not.toHaveBeenCalled()
  })
})

describe('StyleEditor fields and StylePreferencesPage', () => {
  function installStyleBackend(options: {
    prefs?: Partial<RuntimePreferences>
    packs?: CustomStylePack[]
    updateReject?: unknown
  } = {}) {
    let prefs: RuntimePreferences = {
      ...structuredClone(DEFAULT_PREFS),
      ...structuredClone(options.prefs ?? {}),
    }
    let packs = structuredClone(options.packs ?? [])
    const updateCalls: unknown[] = []
    const createCalls: unknown[] = []
    const updatePackCalls: unknown[] = []
    patchApi({
      runtimePreferencesGet: async () => structuredClone(prefs),
      runtimePreferencesUpdate: async (patchRaw: unknown) => {
        if (options.updateReject) throw options.updateReject
        const patch = patchRaw as {
          styleProfile?: StyleProfile
          globalInstructions?: string
        }
        updateCalls.push(patch)
        if (patch.styleProfile) prefs = { ...prefs, styleProfile: structuredClone(patch.styleProfile) }
        if (patch.globalInstructions !== undefined) prefs = { ...prefs, globalInstructions: patch.globalInstructions }
        return structuredClone(prefs)
      },
      stylePackList: async () => structuredClone(packs),
      stylePackCreate: async (inputRaw: unknown) => {
        const input = inputRaw as { name: string; description: string; config: StyleConfig }
        createCalls.push(input)
        const pack: CustomStylePack = {
          id: `pack-${packs.length + 1}`,
          name: input.name,
          description: input.description,
          config: structuredClone(input.config),
          createdAt: 1,
          updatedAt: 1,
        }
        packs = [pack, ...packs]
        return structuredClone(pack)
      },
      stylePackUpdate: async (id: string, inputRaw: unknown) => {
        const input = inputRaw as { name: string; description: string; config: StyleConfig }
        updatePackCalls.push({ id, input })
        const idx = packs.findIndex((p) => p.id === id)
        if (idx < 0) throw new Error('not found')
        const updated: CustomStylePack = {
          ...packs[idx]!,
          name: input.name,
          description: input.description,
          config: structuredClone(input.config),
          updatedAt: 2,
        }
        packs = packs.map((p) => (p.id === id ? updated : p))
        return structuredClone(updated)
      },
      stylePackDeleteImpact: async (id: string) => {
        const pack = packs.find((p) => p.id === id)
        const impact: StylePackDeleteImpact = {
          packId: id,
          name: pack?.name ?? '未知',
          usedByGlobal: prefs.styleProfile.activePackId === `custom:${id}`,
          projectNames: ['项目甲', '项目乙'],
        }
        return impact
      },
      stylePackDelete: async (id: string) => {
        packs = packs.filter((p) => p.id !== id)
        return { deletedPackId: id, detachedGlobal: false, detachedProjectCount: 0 }
      },
      projectList: async () => [],
    })
    const ready = Promise.all([store.loadRuntimePreferences(), store.loadStylePacks()])
    return { ready, updateCalls, createCalls, updatePackCalls, getPrefs: () => prefs, getPacks: () => packs }
  }

  function StyleFieldsHarness({
    onChange,
    disabled,
    showExtraNote,
  }: {
    onChange?: (next: StyleConfig) => void
    disabled?: boolean
    showExtraNote?: boolean
  }) {
    const [config, setConfig] = useState<StyleConfig>(structuredClone(DEFAULT_CONFIG))
    return (
      <StyleConfigFields
        config={config}
        onChange={(next) => {
          onChange?.(next)
          setConfig(next)
        }}
        idPrefix="harness"
        showExtraNote={showExtraNote}
        disabled={disabled}
      />
    )
  }

  it('StyleConfigFields updates every control and respects disabled and extra note toggles', async () => {
    const user = userEvent.setup()
    const changes: StyleConfig[] = []
    const { unmount } = render(<StyleFieldsHarness onChange={(next) => changes.push(next)} showExtraNote />)
    await user.click(screen.getByRole('combobox', { name: '语言风格' }))
    let listbox = await screen.findByRole('listbox', { name: '语言风格' })
    await user.click(within(listbox).getByRole('option', { name: /干练直接/ }))
    await user.click(screen.getByRole('combobox', { name: '做事风格' }))
    listbox = await screen.findByRole('listbox', { name: '做事风格' })
    await user.click(within(listbox).getByRole('option', { name: /系统拆解/ }))
    await user.click(screen.getByRole('radio', { name: '精简' }))
    await user.click(screen.getByRole('radio', { name: 'English' }))
    await user.click(screen.getByRole('switch', { name: '结论先行' }))
    await user.click(screen.getByRole('switch', { name: '主动指出盲区与风险' }))
    await user.click(screen.getByRole('radio', { name: '适度' }))
    const textarea = screen.getByLabelText('补充风格说明（可选）')
    await user.type(textarea, '优先表格')
    expect(changes.length).toBeGreaterThanOrEqual(8)
    expect(changes[changes.length - 1]).toMatchObject({
      languageStyle: 'direct',
      workStyle: 'structured',
      responseLength: 'concise',
      replyLanguage: 'en',
      directConclusion: true,
      proactiveCritique: true,
      emojiPolicy: 'moderate',
      extraNote: '优先表格',
    })
    expect(screen.getByText(/4 \/ 500/)).toBeTruthy()
    unmount()

    const disabledChanges: StyleConfig[] = []
    render(<StyleFieldsHarness onChange={(next) => disabledChanges.push(next)} disabled showExtraNote={false} />)
    expect(screen.queryByLabelText('补充风格说明（可选）')).toBeNull()
    await user.click(screen.getByRole('radio', { name: '精简' }))
    expect(disabledChanges).toHaveLength(0)
    fireEvent.change(screen.queryByLabelText('补充风格说明（可选）') ?? document.createElement('textarea'), { target: { value: 'x' } })
  })

  it('selects presets, resets, edits configs, shows preview, and reports save errors', async () => {
    const user = userEvent.setup()
    const backend = installStyleBackend()
    await backend.ready
    const { unmount } = render(<StylePreferencesPage />)
    expect(screen.getByRole('button', { name: '恢复默认' }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: '存为风格包' }).hasAttribute('disabled')).toBe(true)
    const presets = screen.getByRole('group', { name: '内置风格预设' })
    await user.click(within(presets).getByRole('button', { name: /高效搭档/ }))
    await waitUntil(() => store.getState().preferences.styleProfile.activePackId === 'builtin:efficient')
    expect(within(presets).getByRole('button', { name: /高效搭档/ }).getAttribute('aria-pressed')).toBe('true')
    expect(screen.getByRole('button', { name: '恢复默认' }).hasAttribute('disabled')).toBe(false)
    await user.click(screen.getByRole('button', { name: /查看生效提示词预览/ }))
    expect(screen.getByText(/## 全局互动风格偏好/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /高效搭档/ }))
    await user.click(screen.getByRole('button', { name: '恢复默认' }))
    await waitUntil(() => store.getState().preferences.styleProfile.activePackId === null)
    await user.click(within(presets).getByRole('button', { name: /默认平衡/ }))
    await waitUntil(() => backend.updateCalls.length >= 3)
    expect(backend.updateCalls[backend.updateCalls.length - 1]).toEqual({
      styleProfile: { activePackId: null, config: DEFAULT_CONFIG },
    })
    expect(screen.getByText('当前为默认风格，不会向模型注入额外风格指令。')).toBeTruthy()
    unmount()

    // config field change matching builtin and balanced
    const matchBackend = installStyleBackend({
      prefs: { styleProfile: { activePackId: null, config: { ...EFFICIENT_CONFIG, directConclusion: false } } },
    })
    await matchBackend.ready
    const view = render(<StylePreferencesPage />)
    await user.click(screen.getByRole('switch', { name: '结论先行' }))
    await waitUntil(() => store.getState().preferences.styleProfile.activePackId === 'builtin:efficient')
    expect(store.getState().preferences.styleProfile.config).toEqual(EFFICIENT_CONFIG)
    await user.click(screen.getByRole('switch', { name: '结论先行' }))
    await waitUntil(() => store.getState().preferences.styleProfile.activePackId === null)
    view.unmount()

    const failBackend = installStyleBackend({ updateReject: new Error('nope') })
    await failBackend.ready
    render(<StylePreferencesPage />)
    await user.click(within(screen.getByRole('group', { name: '内置风格预设' })).getByRole('button', { name: /深度顾问/ }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '保存风格设置失败，请重试。')
  })

  it('creates and edits custom style packs with validation, apply-on-create, escape/backdrop, and error paths', async () => {
    const user = userEvent.setup()
    const backend = installStyleBackend()
    await backend.ready
    const { unmount } = render(<StylePreferencesPage />)
    // Validation: empty name, then no config changes
    await user.click(screen.getByRole('button', { name: /新建风格包/ }))
    let dialog = await screen.findByRole('dialog', { name: '新建风格包' })
    await user.click(within(dialog).getByRole('button', { name: '保存风格包' }))
    expect(within(dialog).getByRole('alert').textContent).toBe('请填写风格包名称。')
    await user.type(within(dialog).getByLabelText('名称'), '  周报  ')
    expect(within(dialog).queryByRole('alert')).toBeNull()
    await user.click(within(dialog).getByRole('button', { name: '保存风格包' }))
    expect(within(dialog).getByRole('alert').textContent).toBe('请至少调整一项风格设置或填写补充说明。')

    await user.type(within(dialog).getByLabelText('简介（可选）'), ' 每周汇报 ')
    await user.click(within(dialog).getByRole('combobox', { name: '语言风格' }))
    const langList = await screen.findByRole('listbox', { name: '语言风格' })
    await user.click(within(langList).getByRole('option', { name: /专业书面/ }))
    await user.type(within(dialog).getByLabelText('补充风格说明（可选）'), '分三段')
    await user.click(within(dialog).getByRole('button', { name: '保存风格包' }))
    await waitUntil(() => backend.createCalls.length === 1)
    expect(backend.createCalls[0]).toEqual({
      name: '周报',
      description: '每周汇报',
      config: { ...DEFAULT_CONFIG, languageStyle: 'professional', extraNote: '分三段' },
    })
    await waitUntil(() => screen.queryByRole('dialog') === null)
    expect(screen.getByText('周报')).toBeTruthy()

    // Create error + error clearing + cancel/Escape/backdrop close
    patchApi({
      stylePackCreate: async () => {
        throw { kind: 'invalid', message: '名称重复' }
      },
    })
    await user.click(screen.getByRole('button', { name: /新建风格包/ }))
    dialog = await screen.findByRole('dialog', { name: '新建风格包' })
    await user.type(within(dialog).getByLabelText('名称'), '重复包')
    await user.click(within(dialog).getByRole('switch', { name: '结论先行' }))
    await user.click(within(dialog).getByRole('button', { name: '保存风格包' }))
    await waitUntil(() => within(dialog).queryByRole('alert')?.textContent === '名称重复')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('dialog') === null)

    await user.click(screen.getByRole('button', { name: /新建风格包/ }))
    dialog = await screen.findByRole('dialog', { name: '新建风格包' })
    await user.keyboard('{Escape}')
    await waitUntil(() => screen.queryByRole('dialog') === null)
    unmount()

    // freeform extraNote banner and clear
    const noteBackend = installStyleBackend({
      prefs: { styleProfile: { activePackId: null, config: { ...DEFAULT_CONFIG, extraNote: '补充说明' } } },
    })
    await noteBackend.ready
    const noteView = render(<StylePreferencesPage />)
    expect(screen.getByText('当前附带的风格补充说明')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '清除' }))
    await waitUntil(() => screen.queryByText('当前附带的风格补充说明') === null)
    noteView.unmount()

    // active custom pack extraNote -> edit from banner, save applies to pack; backdrop closes
    const activePack: CustomStylePack = {
      id: 'p1',
      name: '我的包',
      description: '简介',
      config: { ...DEFAULT_CONFIG, languageStyle: 'direct', extraNote: '包内说明' },
      createdAt: 0,
      updatedAt: 0,
    }
    const activeBackend = installStyleBackend({
      prefs: { styleProfile: { activePackId: 'custom:p1', config: activePack.config } },
      packs: [activePack],
    })
    await activeBackend.ready
    const activeView = render(<StylePreferencesPage />)
    expect(screen.getByText('来自「我的包」的补充说明')).toBeTruthy()
    expect(screen.getByText('当前使用')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '编辑' }))
    dialog = await screen.findByRole('dialog', { name: '编辑风格包' })
    const nameInput = within(dialog).getByLabelText('名称') as HTMLInputElement
    expect(nameInput.value).toBe('我的包')
    await user.clear(nameInput)
    await user.type(nameInput, '改名包')
    await user.click(within(dialog).getByRole('button', { name: '保存风格包' }))
    await waitUntil(() => activeBackend.updatePackCalls.length === 1)
    expect(activeBackend.updatePackCalls[0]).toMatchObject({
      id: 'p1',
      input: { name: '改名包', description: '简介' },
    })
    await waitUntil(() => screen.queryByRole('dialog') === null)
    await user.click(screen.getAllByRole('button', { name: /改名包/ })[0]!)
    await waitUntil(() => activeBackend.getPrefs().styleProfile.activePackId === 'custom:p1')

    // Edit error path with Error instance and backdrop close on saving=false
    patchApi({
      stylePackUpdate: async () => {
        throw new Error('更新失败')
      },
    })
    await user.click(screen.getByRole('button', { name: '编辑风格包 改名包' }))
    dialog = await screen.findByRole('dialog', { name: '编辑风格包' })
    await user.click(within(dialog).getByRole('switch', { name: '结论先行' }))
    await user.click(within(dialog).getByRole('button', { name: '保存风格包' }))
    await waitUntil(() => within(dialog).queryByRole('alert')?.textContent === '更新失败')
    await user.keyboard('{Escape}')
    await waitUntil(() => screen.queryByRole('dialog') === null)
    activeView.unmount()

    // Apply on create via 存为风格包
    const applyBackend = installStyleBackend({
      prefs: { styleProfile: { activePackId: null, config: { ...DEFAULT_CONFIG, languageStyle: 'warm' } } },
    })
    await applyBackend.ready
    render(<StylePreferencesPage />)
    await user.click(screen.getByRole('button', { name: '存为风格包' }))
    dialog = await screen.findByRole('dialog', { name: '新建风格包' })
    await user.type(within(dialog).getByLabelText('名称'), '常用包')
    await user.click(within(dialog).getByRole('button', { name: '保存风格包' }))
    await waitUntil(() => store.getState().preferences.styleProfile.activePackId === 'custom:pack-1')
    expect(store.getState().preferences.styleProfile.config.languageStyle).toBe('warm')
    await waitUntil(() => screen.queryByRole('dialog') === null)
    // close via backdrop click on next modal
    await user.click(screen.getByRole('button', { name: /新建风格包/ }))
    await screen.findByRole('dialog', { name: '新建风格包' })
    const scrim = document.querySelector('.fixed.inset-0 > [aria-hidden="true"]')
    fireEvent.click(scrim!)
    await waitUntil(() => screen.queryByRole('dialog') === null)
    unmount()
  })

  it('deletes custom packs with impact dialog, cancellation, and error branches', async () => {
    const user = userEvent.setup()
    const pack: CustomStylePack = {
      id: 'p1',
      name: '待删包',
      description: '',
      config: { ...DEFAULT_CONFIG, workStyle: 'structured' },
      createdAt: 0,
      updatedAt: 0,
    }
    const emptyPack: CustomStylePack = {
      id: 'p2',
      name: '空白包',
      description: '',
      config: DEFAULT_CONFIG,
      createdAt: 0,
      updatedAt: 0,
    }
    const backend = installStyleBackend({
      prefs: { styleProfile: { activePackId: 'custom:p1', config: pack.config } },
      packs: [pack, emptyPack],
    })
    await backend.ready
    render(<StylePreferencesPage />)
    expect(screen.getAllByText('系统拆解').length).toBeGreaterThan(0)
    expect(screen.getByText('自定义风格')).toBeTruthy()
    expect(screen.getByText(/我的风格包（2\/30）/)).toBeTruthy()

    // cancel delete
    await user.click(screen.getByRole('button', { name: '删除风格包 待删包' }))
    let dialog = await screen.findByRole('alertdialog', { name: '删除风格包「待删包」？' })
    expect(dialog.textContent).toContain('当前全局风格将保留现有参数并转为自由组合')
    expect(dialog.textContent).toContain('项目甲、项目乙')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // request delete failure
    patchApi({
      stylePackDeleteImpact: async () => {
        throw {}
      },
    })
    await user.click(screen.getByRole('button', { name: '删除风格包 待删包' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '操作失败，请重试。')
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // restore impact and confirm delete failure
    const { loadStyleBackendDeleteImpact } = {
      loadStyleBackendDeleteImpact: async (id: string): Promise<StylePackDeleteImpact> => ({
        packId: id,
        name: '待删包',
        usedByGlobal: false,
        projectNames: [],
      }),
    }
    patchApi({ stylePackDeleteImpact: loadStyleBackendDeleteImpact })
    patchApi({
      stylePackDelete: async () => {
        throw new Error('删除失败')
      },
    })
    await user.click(screen.getByRole('button', { name: '删除风格包 待删包' }))
    dialog = await screen.findByRole('alertdialog', { name: '删除风格包「待删包」？' })
    expect(dialog.textContent).toContain('删除后无法恢复。')
    expect(dialog.textContent).not.toContain('当前全局风格')
    await user.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitUntil(() => screen.queryByRole('alert')?.textContent === '删除失败')
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)

    // successful delete
    patchApi({
      stylePackDeleteImpact: async (id: string) => ({
        packId: id,
        name: '待删包',
        usedByGlobal: true,
        projectNames: [],
      }),
      stylePackDelete: async (id: string) => {
        backend.getPacks().splice(0, backend.getPacks().length, ...backend.getPacks().filter((p) => p.id !== id))
        return { deletedPackId: id, detachedGlobal: true, detachedProjectCount: 0 }
      },
    })
    await user.click(screen.getByRole('button', { name: '删除风格包 待删包' }))
    dialog = await screen.findByRole('alertdialog', { name: '删除风格包「待删包」？' })
    await user.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitUntil(() => screen.queryByText('待删包') === null)
    expect(backend.getPacks().some((p) => p.id === 'p1')).toBe(false)
  })
})
