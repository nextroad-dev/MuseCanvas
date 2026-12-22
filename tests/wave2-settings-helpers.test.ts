import { describe, expect, it } from 'bun:test'
import {
  capabilitySourceLabel,
  capabilityStateLabel,
  deriveFetchProviderStatus,
  deriveMcpOverviewStatus,
  deriveMcpServerStatus,
  deriveSearchProviderStatus,
  deriveToolProvidersOverviewStatus,
  deriveWebFetchOverviewStatus,
  deriveWebSearchOverviewStatus,
  featureStateTone,
  fetchCostTierLabel,
  fetchCostTierVariant,
} from '@/features/settings/settings-status'
import {
  buildPrivacyDisclosureSummary,
  buildRestoreConfirmGuard,
  extractFileName,
  formatBackupBytes,
  formatBackupCountsSummary,
  formatBackupError,
  formatDefaultBackupFileName,
  formatExcludedCategory,
  formatProtectionNote,
  formatReconfigureSummary,
  formatTimestampZh,
  isFileExistsError,
  validateBackupPathInput,
} from '@/features/settings/backup-helpers'
import {
  createBackupWorkflow,
  initialBackupWorkflowState,
  type BackupWorkflowApi,
  type BackupWorkflowState,
} from '@/features/settings/backup-controller'
import {
  BUILTIN_STYLE_PRESETS,
  DEFAULT_STYLE_CONFIG,
  describeStyleConfigTags,
  findBuiltinPreset,
  formatStyleSummary,
  isDefaultStyleConfig,
  matchBuiltinPresetId,
  renderStylePreview,
  resolvePackConfig,
  resolveProjectStyleConfig,
  styleConfigEquals,
} from '@/features/settings/style-editor'
import {
  formatMemoriesPreview,
  MAX_MEMORIES,
  MAX_MEMORY_CHARS,
  normalizeMemoryCategory,
} from '@/features/settings/memory-settings'
import type {
  AppError,
  BackupExportResult,
  BackupManifest,
  BackupPreview,
  BackupReconfigureNotice,
  BackupRestoreResult,
  FetchOverview,
  FetchProviderInfo,
  FetchReusableCandidate,
  McpServerInfo,
  SearchProviderInfo,
  StyleConfig,
  UserMemory,
} from '@/lib/contract'

function makeAppError(kind: AppError['kind'], message: string): AppError {
  return { kind, message }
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
    connected: false,
    protocolVersion: null,
    configuredCredentials: [],
    tools: [],
    statusMessage: null,
    ...overrides,
  }
}

const baseOverview: FetchOverview = {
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

const sampleStyleConfig: StyleConfig = {
  languageStyle: 'professional',
  workStyle: 'structured',
  responseLength: 'concise',
  replyLanguage: 'zhCn',
  directConclusion: true,
  proactiveCritique: true,
  emojiPolicy: 'minimal',
  extraNote: '按进展/风险/下周计划三段呈现',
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
    counts: {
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
    },
    files: [],
  }
}

function makeExportResult(path: string): BackupExportResult {
  return { path, sizeBytes: 1024, sha256: 'a'.repeat(64), manifest: makeManifest() }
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

function makeRestoreResult(path: string): BackupRestoreResult {
  return {
    restoredFromPath: path,
    safetyBackupPath: 'D:\\safety.zip',
    counts: makeManifest().counts,
    schemaVersion: 5,
    reconfigureNotices: [],
    warnings: [],
  }
}

function makeWorkflowApi(overrides: Partial<BackupWorkflowApi> = {}): BackupWorkflowApi {
  return {
    backupPickExportPath: async () => null,
    backupPickRestorePath: async () => null,
    backupExport: async (p) => makeExportResult(p),
    backupInspectArchive: async (p) => makePreview(p),
    backupRestoreConfirm: async (p) => makeRestoreResult(p),
    ...overrides,
  }
}

describe('settings-status exhaustive helpers', () => {
  it('labels every capability source and state', () => {
    expect(capabilityStateLabel('supported')).toBe('已支持')
    expect(capabilityStateLabel('unsupported')).toBe('不支持')
    expect(capabilityStateLabel('unknown')).toBe('未知')
    expect(capabilitySourceLabel('officialRule')).toBe('官方规则')
    expect(capabilitySourceLabel('providerMetadata')).toBe('厂商接口')
    expect(capabilitySourceLabel('thirdPartyCatalog')).toBe('模型能力库')
    expect(capabilitySourceLabel('protocolDefault')).toBe('协议默认')
    expect(capabilitySourceLabel('unknown')).toBe('未知')
  })

  it('maps every feature state tone', () => {
    expect(featureStateTone('available')).toBe('success')
    expect(featureStateTone('manualOnly')).toBe('info')
    expect(featureStateTone('disabled')).toBe('neutral')
    expect(featureStateTone('unsupported')).toBe('neutral')
    expect(featureStateTone('needsSetup')).toBe('warning')
    expect(featureStateTone('disconnected')).toBe('warning')
    expect(featureStateTone('noEnabledTools')).toBe('warning')
  })

  it('derives web search overview status across all combinations', () => {
    const withKey = makeSearchProvider({ hasKey: true, isDefault: true })
    expect(
      deriveWebSearchOverviewStatus({ webSearchMode: 'off', defaultSearchProviderId: null, toolsEnabled: true }, []),
    ).toEqual({ text: '已关闭', tone: 'neutral' })
    expect(
      deriveWebSearchOverviewStatus({ webSearchMode: 'manual', defaultSearchProviderId: null, toolsEnabled: true }, []),
    ).toEqual({ text: '未配置', tone: 'warning' })
    expect(
      deriveWebSearchOverviewStatus({ webSearchMode: 'manual', defaultSearchProviderId: 'missing', toolsEnabled: true }, [withKey]),
    ).toEqual({ text: '未选默认', tone: 'warning' })
    expect(
      deriveWebSearchOverviewStatus(
        { webSearchMode: 'manual', defaultSearchProviderId: 'sp1', toolsEnabled: true },
        [makeSearchProvider({ hasKey: false })],
      ),
    ).toEqual({ text: 'Exa · 缺少密钥', tone: 'warning' })
    expect(
      deriveWebSearchOverviewStatus(
        { webSearchMode: 'model', defaultSearchProviderId: 'sp1', toolsEnabled: false },
        [withKey],
      ),
    ).toEqual({ text: 'Exa · 需开启工具', tone: 'warning' })
    expect(
      deriveWebSearchOverviewStatus(
        { webSearchMode: 'manual', defaultSearchProviderId: 'sp1', toolsEnabled: false },
        [withKey],
      ),
    ).toEqual({ text: 'Exa', tone: 'success' })
  })

  it('derives search provider status across every test outcome', () => {
    expect(deriveSearchProviderStatus(makeSearchProvider({ hasKey: false }))).toEqual({ text: '缺少密钥', tone: 'warning' })
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'ok' }))).toEqual({ text: '可用', tone: 'success' })
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'ok', isDefault: true }))).toEqual({ text: '默认 · 可用', tone: 'success' })
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'authFailed' }))).toEqual({ text: '认证失败', tone: 'danger' })
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'rateLimited' }))).toEqual({ text: '已限流', tone: 'warning' })
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'error' }))).toEqual({ text: '连接失败', tone: 'danger' })
    expect(deriveSearchProviderStatus(makeSearchProvider({}))).toEqual({ text: '已配置', tone: 'neutral' })
    expect(deriveSearchProviderStatus(makeSearchProvider({ isDefault: true }))).toEqual({ text: '默认', tone: 'neutral' })
  })

  it('labels and styles fetch cost tiers and derives fetch overview status', () => {
    expect(fetchCostTierLabel('freeLocal')).toBe('免费 · 本地')
    expect(fetchCostTierLabel('freeRemote')).toBe('免费 · 云端限额')
    expect(fetchCostTierLabel('reusedQuota')).toBe('复用额度')
    expect(fetchCostTierLabel('paidApi')).toBe('独立付费')
    expect(fetchCostTierVariant('freeLocal')).toBe('success')
    expect(fetchCostTierVariant('freeRemote')).toBe('info')
    expect(fetchCostTierVariant('reusedQuota')).toBe('warning')
    expect(fetchCostTierVariant('paidApi')).toBe('neutral')

    expect(deriveWebFetchOverviewStatus(null)).toEqual({ text: '本地优先', tone: 'neutral' })
    expect(
      deriveWebFetchOverviewStatus({
        ...baseOverview,
        config: { ...baseOverview.config, steps: baseOverview.config.steps.map((s) => ({ ...s, enabled: false })) },
      }),
    ).toEqual({ text: '已全部停用', tone: 'warning' })
    expect(
      deriveWebFetchOverviewStatus({
        ...baseOverview,
        config: { ...baseOverview.config, paidFallbackPolicy: 'localOnly' },
      }),
    ).toEqual({ text: '仅免费本地', tone: 'neutral' })
    expect(deriveWebFetchOverviewStatus(baseOverview)).toEqual({ text: '本地优先', tone: 'success' })
    const withRemote: FetchOverview = {
      ...baseOverview,
      config: {
        ...baseOverview.config,
        steps: [
          ...baseOverview.config.steps,
          { id: 'remote', target: { kind: 'fetchProvider', fetchProviderId: 'fp1' }, enabled: true },
        ],
      },
    }
    expect(deriveWebFetchOverviewStatus(withRemote)).toEqual({ text: '已启用 3 个源', tone: 'success' })
  })

  it('derives tool providers and fetch provider status', () => {
    expect(deriveToolProvidersOverviewStatus([], null)).toEqual({ text: '未配置', tone: 'neutral' })
    expect(deriveToolProvidersOverviewStatus([makeSearchProvider()], null)).toEqual({ text: '已配置 1 项', tone: 'success' })
    const fp = makeFetchProvider()
    const modelCand: FetchReusableCandidate = {
      sourceCategory: 'modelProvider',
      sourceId: 'p1',
      sourceName: 'OpenAI',
      adapterKind: 'firecrawl',
      hasKey: true,
      available: true,
      unavailableReason: null,
      costTier: 'reusedQuota',
      stepId: null,
      enabledInPipeline: false,
    }
    expect(
      deriveToolProvidersOverviewStatus([], {
        ...baseOverview,
        modelCandidates: [modelCand],
        fetchProviders: [fp],
      }),
    ).toEqual({ text: '已配置 2 项', tone: 'success' })

    expect(deriveFetchProviderStatus(makeFetchProvider({ hasKey: false }))).toEqual({ text: '缺少密钥', tone: 'warning' })
    expect(deriveFetchProviderStatus(makeFetchProvider({ hasKey: false, authOptional: true }))).toEqual({ text: '无密钥模式', tone: 'neutral' })
    expect(deriveFetchProviderStatus(makeFetchProvider({ hasKey: true }))).toEqual({ text: '已配置', tone: 'neutral' })
    expect(deriveFetchProviderStatus(makeFetchProvider({ lastTestStatus: 'ok' }))).toEqual({ text: '可用', tone: 'success' })
    expect(deriveFetchProviderStatus(makeFetchProvider({ lastTestStatus: 'authFailed' }))).toEqual({ text: '认证失败', tone: 'danger' })
    expect(deriveFetchProviderStatus(makeFetchProvider({ lastTestStatus: 'rateLimited' }))).toEqual({ text: '已限流', tone: 'warning' })
    expect(deriveFetchProviderStatus(makeFetchProvider({ lastTestStatus: 'error' }))).toEqual({ text: '连接失败', tone: 'danger' })
  })

  it('derives MCP overview and server status across all states', () => {
    const prefs = { toolsEnabled: true, allowedTools: [] as string[] }
    expect(deriveMcpOverviewStatus([], prefs)).toEqual({ text: '未配置', tone: 'neutral' })
    const disabled = makeMcpServer({ config: { ...makeMcpServer().config, enabled: false } })
    expect(deriveMcpOverviewStatus([disabled], prefs)).toEqual({ text: '已关闭', tone: 'neutral' })
    const connected = makeMcpServer({
      connected: true,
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
    })
    expect(deriveMcpOverviewStatus([makeMcpServer()], prefs)).toEqual({ text: '未连接', tone: 'warning' })
    expect(deriveMcpOverviewStatus([connected], prefs)).toEqual({ text: '未启用工具', tone: 'warning' })
    expect(deriveMcpOverviewStatus([connected], { ...prefs, allowedTools: ['mcp.m1.read'] })).toEqual({
      text: '已连接 · 1 个',
      tone: 'success',
    })
    expect(deriveMcpOverviewStatus([connected, connected], { ...prefs, allowedTools: ['mcp.m1.read'] }).text).toBe('已连接 · 2 个')

    expect(deriveMcpServerStatus(disabled, [])).toEqual({ text: '已关闭', tone: 'neutral' })
    expect(deriveMcpServerStatus(makeMcpServer(), [])).toEqual({ text: '未连接', tone: 'neutral' })
    expect(deriveMcpServerStatus(makeMcpServer({ connected: true }), [])).toEqual({ text: '已连接', tone: 'success' })
    expect(deriveMcpServerStatus(connected, [])).toEqual({ text: '已连接 · 未启用工具', tone: 'warning' })
    expect(deriveMcpServerStatus(connected, ['mcp.m1.read'])).toEqual({ text: '已连接 · 1/1', tone: 'success' })
  })
})

describe('backup-helpers exhaustive helpers', () => {
  it('formats categories, protection notes, file names, and timestamps', () => {
    expect(formatExcludedCategory('credentials')).toBe('API Key 与凭据')
    expect(formatExcludedCategory('oauthTokens')).toBe('OAuth 令牌')
    expect(formatExcludedCategory('unknownCategory')).toBe('unknownCategory')
    expect(formatProtectionNote('   ')).toBe('未加密本地归档（依赖操作系统文件权限保护）')
    expect(formatProtectionNote('  自定义说明  ')).toBe('自定义说明')
    expect(formatDefaultBackupFileName(new Date(2026, 0, 5, 3, 4))).toBe('MuseCanvas-2026-01-05.zip')
    expect(formatDefaultBackupFileName(new Date(2026, 11, 31))).toBe('MuseCanvas-2026-12-31.zip')
    expect(formatTimestampZh(0)).toBe('未知时间')
    expect(formatTimestampZh(-5)).toBe('未知时间')
    expect(formatTimestampZh(Number.NaN)).toBe('未知时间')
    expect(formatTimestampZh(new Date(2026, 0, 2, 3, 4).getTime())).toBe('2026-01-02 03:04')
  })

  it('extracts file names and formats byte sizes across units', () => {
    expect(extractFileName('')).toBe('')
    expect(extractFileName('   ')).toBe('')
    expect(extractFileName('D:\\备份\\我的备份.zip')).toBe('我的备份.zip')
    expect(extractFileName('/tmp/backup.zip')).toBe('backup.zip')
    expect(extractFileName('D:/dir/')).toBe('D:/dir/')
    expect(formatBackupBytes(Number.NaN)).toBe('0 B')
    expect(formatBackupBytes(-1)).toBe('0 B')
    expect(formatBackupBytes(0)).toBe('0 B')
    expect(formatBackupBytes(1023.4)).toBe('1023 B')
    expect(formatBackupBytes(1536)).toBe('1.5 KiB')
    expect(formatBackupBytes(1024 * 1024 * 2)).toBe('2.00 MiB')
    expect(formatBackupBytes(1024 * 1024 * 1024 * 3)).toBe('3.00 GiB')
  })

  it('validates path input and summarizes counts and reconfigure notices', () => {
    expect(validateBackupPathInput('   ')).toBe('请输入有效的本地文件路径')
    expect(validateBackupPathInput('a\0b')).toBe('文件路径包含非法字符')
    expect(validateBackupPathInput('D:\\dir/')).toBe('请指定具体的备份文件名，而非目录')
    expect(validateBackupPathInput('D:\\dir\\')).toBe('请指定具体的备份文件名，而非目录')
    expect(validateBackupPathInput('  D:\\ok.zip  ')).toBeNull()
    expect(buildPrivacyDisclosureSummary()).toContain('不包含 API Key')

    expect(formatBackupCountsSummary(null)).toBe('')
    expect(formatBackupCountsSummary(undefined)).toBe('')
    expect(formatBackupCountsSummary({ projects: 1.9, conversations: -1, messages: Number.NaN, artifacts: 2, assets: 3 })).toBe(
      '项目 1 · 作品 2 · 资料 3',
    )

    expect(formatReconfigureSummary(null)).toEqual([])
    expect(formatReconfigureSummary([])).toEqual([])
    const notices: BackupReconfigureNotice[] = [
      { kind: 'modelProvider', id: '1', name: 'OpenAI', message: '需要重新登录' },
      { kind: 'modelProvider', id: '2', name: 'DeepSeek', message: '需要更新地址' },
      { kind: 'searchProvider', id: '3', name: 'Exa', message: '' },
      { kind: 'fetchProvider', id: '4', name: 'Firecrawl', message: '' },
      { kind: 'mcpServer', id: '5', name: 'Files', message: '' },
    ]
    expect(formatReconfigureSummary(notices)).toEqual([
      'OpenAI（需重新登录）',
      'DeepSeek（需重新配置密钥或登录）',
      'Exa（需重新填写密钥）',
      'Firecrawl（需重新填写抓取密钥）',
      'Files（需检查配置并手动连接）',
    ])
  })

  it('classifies errors and formats user-facing backup messages', () => {
    expect(isFileExistsError(makeAppError('invalid', '目标文件已存在'))).toBe(true)
    expect(isFileExistsError(new Error('File already exists'))).toBe(true)
    expect(isFileExistsError('已存在同名文件')).toBe(true)
    expect(isFileExistsError(null)).toBe(false)
    expect(isFileExistsError(42)).toBe(false)

    expect(formatBackupError(makeAppError('invalid', '  '))).toBe('操作失败，请重试。')
    expect(formatBackupError(null)).toBe('操作失败，请重试。')
    expect(formatBackupError('file not found')).toBe('未找到所选备份文件，请重新选择。')
    expect(formatBackupError(new Error('changed after preview'))).toBe('备份文件在校验后发生变更，请重新选择并校验。')
    expect(formatBackupError('CRC mismatch')).toBe('备份文件已损坏或不受支持，请选择有效的 MuseCanvas 备份文件。')
    expect(formatBackupError('schema version too high')).toBe('该备份文件由更高版本生成，请先更新应用后再恢复。')
    expect(formatBackupError('foreign key check failed')).toBe('备份数据校验未通过，无法恢复。')
    expect(formatBackupError('permission denied')).toBe('无法读写所选路径，请检查访问权限或更换目录后重试。')
    expect(formatBackupError('dialog unavailable')).toBe('系统文件选择器当前不可用，请改用手动输入路径。')
    expect(formatBackupError('  custom failure  ')).toBe('custom failure')
    expect(formatBackupError(123)).toBe('123')
  })

  it('guards restore confirmation against every precondition', () => {
    const valid = {
      archiveSha256: 'a'.repeat(64),
      integrityOk: true,
      foreignKeysOk: true,
      confirmed: true,
    }
    expect(buildRestoreConfirmGuard({ ...valid, submitting: true })).toEqual({
      canRestore: false,
      reason: '正在执行恢复，请勿重复提交',
    })
    expect(buildRestoreConfirmGuard({ ...valid, archiveSha256: 'xyz' }).reason).toBe('备份校验值无效，请重新选择文件')
    expect(buildRestoreConfirmGuard({ ...valid, integrityOk: false }).reason).toBe('备份校验未通过，无法恢复')
    expect(buildRestoreConfirmGuard({ ...valid, foreignKeysOk: false }).reason).toBe('备份校验未通过，无法恢复')
    expect(buildRestoreConfirmGuard({ ...valid, confirmed: false }).reason).toBe('请先确认覆盖当前数据')
    expect(buildRestoreConfirmGuard(valid)).toEqual({ canRestore: true, reason: null })
  })
})

describe('backup controller remaining branches', () => {
  it('validates manual export paths and formats non-overwrite errors', async () => {
    const exportCalls: string[] = []
    const states: BackupWorkflowState[] = []
    const wf = createBackupWorkflow(
      makeWorkflowApi({
        backupExport: async (p) => {
          exportCalls.push(p)
          throw makeAppError('invalid', 'permission denied')
        },
      }),
      { onState: (s) => states.push(s) },
    )
    await wf.runExportManual('   ')
    expect(wf.getState().exportError).toBe('请输入有效的本地文件路径')
    expect(wf.getState().exportResult).toBeNull()
    await wf.runExportManual('C:\\dir\\')
    expect(wf.getState().exportError).toBe('请指定具体的备份文件名，而非目录')
    expect(exportCalls).toEqual([])

    await wf.runExportManual('C:\\out.zip')
    expect(exportCalls).toEqual(['C:\\out.zip'])
    expect(wf.getState().pendingOverwritePath).toBeNull()
    expect(wf.getState().exportError).toContain('无法读写所选路径')
    expect(states.length).toBeGreaterThan(0)
  })

  it('passes overwriteConfirmed through native picker and formats dialog errors', async () => {
    const exportCalls: Array<[string, boolean | undefined]> = []
    const wf = createBackupWorkflow(
      makeWorkflowApi({
        backupPickExportPath: async () => ({ path: 'D:\\already.zip', overwriteConfirmed: true }),
        backupExport: async (p, allow) => {
          exportCalls.push([p, allow])
          return makeExportResult(p)
        },
      }),
      { onState: () => {}, now: () => new Date(2026, 4, 6) },
    )
    await wf.startExportPick()
    expect(exportCalls).toEqual([['D:\\already.zip', true]])
    expect(wf.getState().exportResult?.path).toBe('D:\\already.zip')

    const failed = createBackupWorkflow(
      makeWorkflowApi({
        backupPickExportPath: async () => {
          throw 'dialog unavailable'
        },
      }),
      { onState: () => {} },
    )
    await failed.startExportPick()
    expect(failed.getState().exportFallbackAvailable).toBe(true)
    expect(failed.getState().exportError).toContain('手动输入路径')
  })

  it('retries export using last path, picker, and guards busy state', async () => {
    let pickCalls = 0
    const wf = createBackupWorkflow(
      makeWorkflowApi({
        backupPickExportPath: async () => {
          pickCalls += 1
          return null
        },
      }),
      { onState: () => {} },
    )
    await wf.retryExport()
    expect(pickCalls).toBe(1)

    let exportCalls = 0
    let resolvePending: ((r: BackupExportResult) => void) | undefined
    const pending = new Promise<BackupExportResult>((resolve) => {
      resolvePending = resolve
    })
    const exportWf = createBackupWorkflow(
      makeWorkflowApi({
        backupExport: async (p) => {
          exportCalls += 1
          if (exportCalls === 1) throw makeAppError('internal', 'temporary failure')
          if (exportCalls === 2) return pending
          return makeExportResult(p)
        },
      }),
      { onState: () => {} },
    )
    await exportWf.runExportManual('D:\\retry.zip')
    expect(exportWf.getState().exportError).toBe('temporary failure')
    expect(exportWf.getState().exportLastPath).toBe('D:\\retry.zip')
    const retry = exportWf.retryExport()
    expect(exportWf.getState().exportBusy).toBe(true)
    await exportWf.retryExport()
    expect(exportCalls).toBe(2)
    resolvePending?.(makeExportResult('D:\\retry.zip'))
    await retry
    expect(exportWf.getState().exportBusy).toBe(false)
    expect(exportWf.getState().exportResult?.path).toBe('D:\\retry.zip')

    const selectionWf = createBackupWorkflow(
      makeWorkflowApi({
        backupPickExportPath: async () => ({ path: 'D:\\picked.zip', overwriteConfirmed: false }),
      }),
      { onState: () => {} },
    )
    await selectionWf.retryExport()
    expect(selectionWf.getState().exportLastPath).toBe('D:\\picked.zip')
  })

  it('validates inspect input, exposes restore fallback, and clears restore selection', async () => {
    const inspectCalls: string[] = []
    const wf = createBackupWorkflow(
      makeWorkflowApi({
        backupInspectArchive: async (p) => {
          inspectCalls.push(p)
          return makePreview(p)
        },
      }),
      { onState: () => {} },
    )
    await wf.inspectPath('   ')
    expect(wf.getState().restoreError).toBe('请输入有效的本地文件路径')
    expect(wf.getState().preview).toBeNull()
    expect(inspectCalls).toEqual([])

    await wf.inspectPath('D:\\good.zip')
    expect(wf.getState().preview?.archivePath).toBe('D:\\good.zip')
    wf.clearRestoreSelection()
    expect(wf.getState().preview).toBeNull()
    expect(wf.getState().restoreError).toBeNull()

    const fallbackWf = createBackupWorkflow(
      makeWorkflowApi({
        backupPickRestorePath: async () => {
          throw 'dialog unavailable'
        },
      }),
      { onState: () => {} },
    )
    await fallbackWf.startRestorePick()
    expect(fallbackWf.getState().restoreFallbackAvailable).toBe(true)
    expect(fallbackWf.getState().restoreError).toContain('手动输入路径')
    fallbackWf.openRestoreFallback()
    expect(fallbackWf.getState().restoreFallbackOpen).toBe(true)
    fallbackWf.closeRestoreFallback()
    expect(fallbackWf.getState().restoreFallbackOpen).toBe(false)
    fallbackWf.openExportFallback()
    expect(fallbackWf.getState().exportFallbackOpen).toBe(true)
    fallbackWf.closeExportFallback()
    expect(fallbackWf.getState().exportFallbackOpen).toBe(false)
  })

  it('guards confirm restore preconditions and reports restore failures', async () => {
    let preview = makePreview('D:\\mutated.zip')
    const restoreCalls: Array<[string, string]> = []
    const wf = createBackupWorkflow(
      makeWorkflowApi({
        backupInspectArchive: async (p) => {
          preview = makePreview(p)
          return preview
        },
        backupRestoreConfirm: async (p, hash) => {
          restoreCalls.push([p, hash])
          if (p === 'D:\\fail.zip') throw makeAppError('internal', 'restore exploded')
          return makeRestoreResult(p)
        },
      }),
      { onState: () => {} },
    )
    await wf.confirmRestore()
    expect(restoreCalls).toEqual([])

    await wf.inspectPath('D:\\mutated.zip')
    wf.openRestoreConfirm()
    preview.archiveSha256 = 'not-a-sha'
    await wf.confirmRestore()
    expect(wf.getState().restoreConfirmOpen).toBe(false)
    expect(wf.getState().restoreError).toBe('备份校验值无效，请重新选择文件')
    expect(restoreCalls).toEqual([])

    await wf.inspectPath('D:\\fail.zip')
    wf.openRestoreConfirm()
    await wf.confirmRestore()
    expect(restoreCalls.length).toBe(1)
    expect(wf.getState().restoreBusy).toBe(false)
    expect(wf.getState().restoreError).toBe('restore exploded')
    expect(wf.getState().restoreResult).toBeNull()
  })

  it('guards restore picker while busy, and ignores emits after dispose', async () => {
    let resolveRestore: ((r: BackupRestoreResult) => void) | undefined
    const pending = new Promise<BackupRestoreResult>((resolve) => {
      resolveRestore = resolve
    })
    let pickCalls = 0
    const states: BackupWorkflowState[] = []
    const wf = createBackupWorkflow(
      makeWorkflowApi({
        backupPickRestorePath: async () => {
          pickCalls += 1
          return 'D:\\a.zip'
        },
        backupRestoreConfirm: () => pending,
      }),
      { onState: (s) => states.push(s) },
    )
    await wf.inspectPath('D:\\a.zip')
    wf.openRestoreConfirm()
    const submit = wf.confirmRestore()
    expect(wf.getState().restoreBusy).toBe(true)
    await wf.startRestorePick()
    expect(pickCalls).toBe(0)
    wf.dispose()
    resolveRestore?.(makeRestoreResult('D:\\a.zip'))
    await submit
    const before = states.length
    wf.openExportFallback()
    expect(states.length).toBe(before)
    expect(initialBackupWorkflowState().exportBusy).toBe(false)
  })
})

describe('style-editor pure helpers exhaustive', () => {
  it('checks default config and equality across each field', () => {
    expect(isDefaultStyleConfig(DEFAULT_STYLE_CONFIG)).toBe(true)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, languageStyle: 'direct' })).toBe(false)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, workStyle: 'structured' })).toBe(false)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, responseLength: 'detailed' })).toBe(false)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, replyLanguage: 'en' })).toBe(false)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, directConclusion: true })).toBe(false)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, proactiveCritique: true })).toBe(false)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, emojiPolicy: 'moderate' })).toBe(false)
    expect(isDefaultStyleConfig({ ...DEFAULT_STYLE_CONFIG, extraNote: '  note  ' })).toBe(false)

    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, extraNote: '   ' })).toBe(true)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, languageStyle: 'warm' })).toBe(false)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, workStyle: 'actionFirst' })).toBe(false)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, responseLength: 'concise' })).toBe(false)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, replyLanguage: 'zhCn' })).toBe(false)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, directConclusion: true })).toBe(false)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, proactiveCritique: true })).toBe(false)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, emojiPolicy: 'minimal' })).toBe(false)
    expect(styleConfigEquals(DEFAULT_STYLE_CONFIG, { ...DEFAULT_STYLE_CONFIG, extraNote: 'x' })).toBe(false)
  })

  it('finds and matches builtin presets', () => {
    expect(findBuiltinPreset(null)).toBeNull()
    expect(findBuiltinPreset(undefined)).toBeNull()
    expect(findBuiltinPreset('missing')).toBeNull()
    expect(findBuiltinPreset('builtin:balanced')?.name).toBe('默认平衡')
    expect(matchBuiltinPresetId(DEFAULT_STYLE_CONFIG)).toBe('builtin:balanced')
    for (const preset of BUILTIN_STYLE_PRESETS) {
      expect(matchBuiltinPresetId(preset.config)).toBe(preset.id)
    }
    expect(matchBuiltinPresetId({ ...DEFAULT_STYLE_CONFIG, extraNote: 'custom' })).toBeNull()
  })

  it('describes tags and formats style summaries for packs and freeform configs', () => {
    expect(describeStyleConfigTags(DEFAULT_STYLE_CONFIG)).toEqual([])
    expect(describeStyleConfigTags(sampleStyleConfig)).toEqual([
      '专业书面',
      '系统拆解',
      '精简',
      '简体中文',
      '结论先行',
      '主动纠偏',
      '少用 Emoji',
      '含补充说明',
    ])
    expect(describeStyleConfigTags({ ...DEFAULT_STYLE_CONFIG, languageStyle: 'candid', emojiPolicy: 'moderate' })).toEqual([
      '直率犀利',
      '适度 Emoji',
    ])

    const customPack = {
      id: 'p1',
      name: '周报包',
      description: '',
      config: sampleStyleConfig,
      createdAt: 0,
      updatedAt: 0,
    }
    expect(
      formatStyleSummary({ activePackId: 'builtin:balanced', config: DEFAULT_STYLE_CONFIG }, []),
    ).toBe('默认')
    expect(
      formatStyleSummary({ activePackId: 'builtin:efficient', config: DEFAULT_STYLE_CONFIG }, []),
    ).toBe('高效搭档')
    expect(
      formatStyleSummary({ activePackId: 'custom:p1', config: DEFAULT_STYLE_CONFIG }, [customPack]),
    ).toBe('周报包')
    expect(
      formatStyleSummary({ activePackId: 'custom:missing', config: DEFAULT_STYLE_CONFIG }, [customPack]),
    ).toBe('默认')
    expect(
      formatStyleSummary({ activePackId: 'unknown-pack', config: DEFAULT_STYLE_CONFIG }, []),
    ).toBe('默认')
    expect(formatStyleSummary({ activePackId: null, config: DEFAULT_STYLE_CONFIG }, [])).toBe('默认')
    expect(
      formatStyleSummary(
        { activePackId: null, config: { ...DEFAULT_STYLE_CONFIG, languageStyle: 'direct' } },
        [],
      ),
    ).toBe('干练直接')
    expect(
      formatStyleSummary(
        {
          activePackId: null,
          config: { ...DEFAULT_STYLE_CONFIG, languageStyle: 'direct', workStyle: 'structured' },
        },
        [],
      ),
    ).toBe('干练直接 · 系统拆解')
    expect(formatStyleSummary({ activePackId: null, config: sampleStyleConfig }, [])).toBe(
      '专业书面 · 系统拆解 等 8 项',
    )
  })

  it('resolves pack and project configs with fallbacks', () => {
    const pack = {
      id: 'p1',
      name: 'Pack',
      description: '',
      config: sampleStyleConfig,
      createdAt: 0,
      updatedAt: 0,
    }
    const fallback: StyleConfig = { ...DEFAULT_STYLE_CONFIG, languageStyle: 'warm' }
    expect(resolvePackConfig('builtin:efficient', []).workStyle).toBe('actionFirst')
    expect(resolvePackConfig('custom:p1', [pack]).languageStyle).toBe('professional')
    expect(resolvePackConfig('custom:missing', [pack], fallback)).toEqual(fallback)
    expect(resolvePackConfig('unknown', [pack], fallback)).toEqual(fallback)
    expect(resolvePackConfig('unknown', [])).toEqual(DEFAULT_STYLE_CONFIG)

    const global = { activePackId: null, config: DEFAULT_STYLE_CONFIG }
    expect(resolveProjectStyleConfig(null, global, [])).toEqual({ source: 'global', config: DEFAULT_STYLE_CONFIG })
    expect(resolveProjectStyleConfig(null, { activePackId: 'builtin:efficient', config: DEFAULT_STYLE_CONFIG }, [])).toEqual({
      source: 'global',
      config: BUILTIN_STYLE_PRESETS.find((p) => p.id === 'builtin:efficient')!.config,
    })
    expect(resolveProjectStyleConfig(null, { activePackId: 'custom:p1', config: DEFAULT_STYLE_CONFIG }, [pack])).toEqual({
      source: 'global',
      config: pack.config,
    })
    expect(
      resolveProjectStyleConfig(
        { mode: 'pack', packId: 'custom:p1', snapshot: DEFAULT_STYLE_CONFIG },
        global,
        [pack],
      ),
    ).toEqual({ source: 'project', config: pack.config })
    expect(
      resolveProjectStyleConfig(
        { mode: 'pack', packId: 'missing', snapshot: fallback },
        global,
        [],
      ),
    ).toEqual({ source: 'project', config: fallback })
    expect(
      resolveProjectStyleConfig({ mode: 'custom', config: sampleStyleConfig }, global, []),
    ).toEqual({ source: 'project', config: sampleStyleConfig })
  })

  it('renders style prompt previews for every dimension branch', () => {
    expect(renderStylePreview(DEFAULT_STYLE_CONFIG)).toBeNull()
    const full = renderStylePreview(
      {
        ...sampleStyleConfig,
        extraNote: '第一行\n  第二行  \n\n第三行',
      },
      'global',
    )
    expect(full).toContain('## 全局互动风格偏好')
    expect(full).toContain('语言风格：专业书面')
    expect(full).toContain('做事风格：系统拆解')
    expect(full).toContain('回复详略：精简')
    expect(full).toContain('默认回复语言：简体中文')
    expect(full).toContain('结论先行')
    expect(full).toContain('主动纠偏')
    expect(full).toContain('表情符号：尽量不使用 Emoji')
    expect(full).toContain('补充偏好：第一行；第二行；第三行')

    const cases: Array<[Partial<StyleConfig>, string]> = [
      [{ languageStyle: 'direct' }, '语言风格：干练直接'],
      [{ languageStyle: 'warm' }, '语言风格：温和亲切'],
      [{ languageStyle: 'candid' }, '语言风格：直率犀利'],
      [{ languageStyle: 'expressive' }, '语言风格：生动启发'],
      [{ workStyle: 'actionFirst' }, '做事风格：直接交付'],
      [{ workStyle: 'clarifyFirst' }, '做事风格：先对齐再执行'],
      [{ workStyle: 'exploratory' }, '做事风格：发散共创'],
      [{ responseLength: 'detailed' }, '回复详略：详尽'],
      [{ replyLanguage: 'en' }, '默认回复语言：English'],
      [{ emojiPolicy: 'moderate' }, '表情符号：可在标题或重点提示处克制点缀少量 Emoji'],
    ]
    for (const [patch, needle] of cases) {
      const text = renderStylePreview({ ...DEFAULT_STYLE_CONFIG, ...patch }, 'project')!
      expect(text).toContain('## 项目互动风格偏好')
      expect(text).toContain(needle)
    }
    const whitespaceNote = renderStylePreview(
      { ...DEFAULT_STYLE_CONFIG, languageStyle: 'direct', extraNote: '   \n  ' },
      'global',
    )!
    expect(whitespaceNote).not.toContain('补充偏好')
  })
})

describe('memory pure helpers exhaustive', () => {
  it('normalizes every category into one of four display dimensions', () => {
    expect(normalizeMemoryCategory('creative_style')).toBe('creative_style')
    expect(normalizeMemoryCategory('style')).toBe('creative_style')
    expect(normalizeMemoryCategory('workflow_format')).toBe('workflow_format')
    expect(normalizeMemoryCategory('language')).toBe('workflow_format')
    expect(normalizeMemoryCategory('preference')).toBe('workflow_format')
    expect(normalizeMemoryCategory('profile_context')).toBe('profile_context')
    expect(normalizeMemoryCategory('name')).toBe('profile_context')
    expect(normalizeMemoryCategory('constraints')).toBe('constraints')
  })

  it('builds the prompt preview which sorts and skips empty content', () => {
    expect(MAX_MEMORIES).toBe(30)
    expect(MAX_MEMORY_CHARS).toBe(200)
    expect(formatMemoriesPreview([])).toBeNull()
    const blank: UserMemory = {
      id: 'blank',
      category: 'creative_style',
      content: '   ',
      enabled: true,
      sendToModel: true,
      hitCount: 0,
      sourceSessionId: null,
      sourceSessionTitle: null,
      sourceConversationId: null,
      createdAt: 0,
      updatedAt: 0,
    }
    expect(formatMemoriesPreview([blank])).toBeNull()
    const items: UserMemory[] = [
      { ...blank, id: 'a', category: 'language', content: '低命中\r\n第二行', hitCount: 1, updatedAt: 10 },
      { ...blank, id: 'b', category: 'preference', content: '高命中', hitCount: 5, updatedAt: 5 },
      { ...blank, id: 'c', category: 'name', content: '称呼', hitCount: 0, updatedAt: 20 },
      { ...blank, id: 'd', category: 'constraints', content: '约束', hitCount: 0, updatedAt: 20 },
      { ...blank, id: 'e', category: 'style', content: '创意', hitCount: 2, updatedAt: 1 },
    ]
    const preview = formatMemoriesPreview(items)!
    expect(preview.startsWith('用户记忆摘要')).toBe(true)
    expect(preview).toContain('创作与审美 · 创意')
    expect(preview).toContain('研究与格式 · 高命中 低命中 第二行')
    expect(preview).toContain('个人与项目 · 称呼')
    expect(preview).toContain('禁忌与约束 · 约束')
  })
})
