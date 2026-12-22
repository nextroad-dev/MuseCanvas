import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { StrictMode } from 'react'
import { act, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { BackupSettings, type BackupSettingsApi } from '@/features/settings/backup-settings'
import { MemorySettings, type MemorySettingsApi } from '@/features/settings/memory-settings'
import { AppearanceSettings } from '@/features/settings/appearance-settings'
import { DEFAULT_APPEARANCE, getAppearance, resetAppearance } from '@/lib/appearance'
import type {
  BackupCounts,
  BackupExportResult,
  BackupManifest,
  BackupPreview,
  BackupReconfigureNotice,
  BackupRestoreResult,
  BackupSavePathSelection,
  MemoryCategory,
  SmartSettings,
  UserMemory,
  UserMemoryInput,
  UserMemoryPatch,
} from '@/lib/contract'

async function waitUntil(check: () => boolean, timeout = 3000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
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

const RECONFIGURE_NOTICES: BackupReconfigureNotice[] = [
  { kind: 'modelProvider', id: 'prov-1', name: 'OpenAI', message: '需要重新登录' },
  { kind: 'searchProvider', id: 'search-1', name: '搜索服务', message: '需要重新填写密钥' },
]

function makeManifest(overrides: Partial<BackupManifest> = {}): BackupManifest {
  return {
    formatVersion: 1,
    appVersion: '0.0.2',
    schemaVersion: 5,
    createdAt: new Date(2026, 0, 2, 3, 4).getTime(),
    includesPrivateHistory: true,
    fileProtectionNote: '',
    excludedCategories: ['credentials', 'userMemories'],
    counts: BACKUP_COUNTS,
    files: [],
    ...overrides,
  }
}

function makeExportResult(path = 'D:\\备份\\我的备份.zip'): BackupExportResult {
  return {
    path,
    sizeBytes: 1536,
    sha256: 'b'.repeat(64),
    manifest: makeManifest(),
  }
}

function makePreview(overrides: Partial<BackupPreview> = {}): BackupPreview {
  return {
    archivePath: 'D:\\备份\\恢复源.zip',
    archiveSha256: 'a'.repeat(64),
    manifest: makeManifest(),
    integrityOk: true,
    foreignKeysOk: true,
    migrationsNeeded: false,
    warnings: ['恢复后会覆盖当前设置'],
    reconfigureNotices: RECONFIGURE_NOTICES,
    ...overrides,
  }
}

function makeRestoreResult(overrides: Partial<BackupRestoreResult> = {}): BackupRestoreResult {
  return {
    restoredFromPath: 'D:\\备份\\恢复源.zip',
    safetyBackupPath: 'D:\\备份\\安全备份.zip',
    counts: BACKUP_COUNTS,
    schemaVersion: 5,
    reconfigureNotices: RECONFIGURE_NOTICES,
    warnings: [],
    ...overrides,
  }
}

function makeBackupApi(overrides: Partial<BackupSettingsApi> = {}): BackupSettingsApi {
  return {
    backupPickExportPath: mock(async (): Promise<BackupSavePathSelection | null> => null),
    backupPickRestorePath: mock(async (): Promise<string | null> => null),
    backupExport: mock(async (path: string): Promise<BackupExportResult> => makeExportResult(path)),
    backupInspectArchive: mock(async (): Promise<BackupPreview> => makePreview()),
    backupRestoreConfirm: mock(async (): Promise<BackupRestoreResult> => makeRestoreResult()),
    ...overrides,
  }
}

describe('BackupSettings', () => {
  it('exports through the native picker, passes the default file name, and shows the result summary', async () => {
    const user = userEvent.setup()
    const pickExport = mock(
      async (_defaultName?: string | null): Promise<BackupSavePathSelection | null> => ({
        path: 'D:\\备份\\我的备份.zip',
        overwriteConfirmed: false,
      }),
    )
    const exportArchive = mock(
      async (path: string, _allowOverwrite?: boolean): Promise<BackupExportResult> => makeExportResult(path),
    )
    const api = makeBackupApi({
      backupPickExportPath: pickExport,
      backupExport: exportArchive,
    })

    render(<BackupSettings api={api} />)
    await user.click(screen.getByRole('button', { name: '导出备份…' }))
    await waitUntil(() => screen.queryByText('备份导出完成') !== null)

    expect(pickExport).toHaveBeenCalledTimes(1)
    expect(pickExport.mock.calls[0]?.[0]).toMatch(/^MuseCanvas-\d{4}-\d{2}-\d{2}\.zip$/)
    expect(exportArchive).toHaveBeenCalledWith('D:\\备份\\我的备份.zip', false)

    const status = screen.getByRole('status')
    expect(status.textContent).toContain('我的备份.zip · 1.5 KiB')
    expect(status.textContent).toContain('保存路径：D:\\备份\\我的备份.zip')
    expect(status.textContent).toContain('包含内容：项目 1 · 会话 2 · 消息 3 · 作品 4 · 资料 5')
    expect(status.textContent).toContain('未包含项：API Key 与凭据、长期记忆（个人偏好）')
  })

  it('asks for overwrite confirmation when the destination exists and retries with allowOverwrite', async () => {
    const user = userEvent.setup()
    const pickExport = mock(
      async (): Promise<BackupSavePathSelection | null> => ({
        path: 'D:\\备份\\已有文件.zip',
        overwriteConfirmed: false,
      }),
    )
    const exportArchive = mock(
      async (path: string, allowOverwrite?: boolean): Promise<BackupExportResult> => {
        if (!allowOverwrite) {
          throw { kind: 'invalid', message: '目标文件已存在' }
        }
        return makeExportResult(path)
      },
    )
    const api = makeBackupApi({
      backupPickExportPath: pickExport,
      backupExport: exportArchive,
    })

    render(<BackupSettings api={api} />)
    await user.click(screen.getByRole('button', { name: '导出备份…' }))

    const dialog = await screen.findByRole('alertdialog', { name: '确认覆盖已有文件' })
    expect(dialog.textContent).toContain('目标文件「已有文件.zip」已存在')
    expect(exportArchive).toHaveBeenCalledTimes(1)

    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(exportArchive).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('button', { name: '导出备份…' }))
    const confirmDialog = await screen.findByRole('alertdialog', { name: '确认覆盖已有文件' })
    await user.click(within(confirmDialog).getByRole('button', { name: '覆盖文件' }))
    await waitUntil(() => screen.queryByText('备份导出完成') !== null)

    expect(exportArchive).toHaveBeenCalledTimes(3)
    expect(exportArchive.mock.calls[0]?.[1]).toBe(false)
    expect(exportArchive.mock.calls[1]?.[1]).toBe(false)
    expect(exportArchive.mock.calls[2]?.[1]).toBe(true)
  })

  it('offers manual path entry when the native export dialog is unavailable', async () => {
    const user = userEvent.setup()
    const pickExport = mock(async (): Promise<BackupSavePathSelection | null> => {
      throw new Error('dialog unavailable')
    })
    const exportArchive = mock(
      async (path: string): Promise<BackupExportResult> => makeExportResult(path),
    )
    const api = makeBackupApi({
      backupPickExportPath: pickExport,
      backupExport: exportArchive,
    })

    render(<BackupSettings api={api} />)
    await user.click(screen.getByRole('button', { name: '导出备份…' }))
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('系统文件选择器当前不可用，请改用手动输入路径。')

    await user.click(screen.getByRole('button', { name: '手动输入路径' }))
    const input = screen.getByLabelText('备份文件保存路径')
    const submit = screen.getByRole('button', { name: '导出' })
    expect(submit.hasAttribute('disabled')).toBe(true)

    await user.type(input, 'C:\\备份\\手动.zip')
    expect(submit.hasAttribute('disabled')).toBe(false)
    await user.click(submit)
    await waitUntil(() => screen.queryByText('备份导出完成') !== null)
    expect(exportArchive).toHaveBeenCalledWith('C:\\备份\\手动.zip', false)
  })

  it('inspects a selected backup, confirms restore, and reports restored counts and reconfigure notices', async () => {
    const user = userEvent.setup()
    const pickRestore = mock(async (): Promise<string | null> => 'D:\\备份\\恢复源.zip')
    const inspectArchive = mock(async (): Promise<BackupPreview> => makePreview())
    const restoreConfirm = mock(
      async (): Promise<BackupRestoreResult> => makeRestoreResult(),
    )
    const onRestored = mock((_result: BackupRestoreResult) => {})
    const api = makeBackupApi({
      backupPickRestorePath: pickRestore,
      backupInspectArchive: inspectArchive,
      backupRestoreConfirm: restoreConfirm,
    })

    render(<BackupSettings api={api} onRestored={onRestored} />)
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await waitUntil(() => screen.queryByRole('button', { name: '恢复备份…' }) !== null)

    expect(pickRestore).toHaveBeenCalledTimes(1)
    expect(inspectArchive).toHaveBeenCalledWith('D:\\备份\\恢复源.zip')
    expect(screen.getByText('恢复源.zip')).toBeTruthy()
    expect(screen.getByText(/项目 1 · 会话 2 · 消息 3 · 作品 4 · 资料 5/)).toBeTruthy()
    expect(screen.getByText('恢复后会覆盖当前设置')).toBeTruthy()
    expect(screen.getByText('恢复后需重新配置：OpenAI（需重新登录）；搜索服务（需重新填写密钥）')).toBeTruthy()

    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    expect(dialog.textContent).toContain('此操作将使用所选备份覆盖当前本地数据')
    expect(within(dialog).getByText(/OpenAI/)).toBeTruthy()
    expect(within(dialog).getByText(/搜索服务/)).toBeTruthy()

    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(restoreConfirm).not.toHaveBeenCalled()

    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const confirmDialog = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(confirmDialog).getByRole('button', { name: '确认恢复' }))
    await waitUntil(() => screen.queryByText('备份恢复完成') !== null)

    expect(restoreConfirm).toHaveBeenCalledTimes(1)
    expect(restoreConfirm.mock.calls[0]?.[0]).toBe('D:\\备份\\恢复源.zip')
    expect(restoreConfirm.mock.calls[0]?.[1]).toBe('a'.repeat(64))
    expect(onRestored).toHaveBeenCalledTimes(1)
    expect(onRestored.mock.calls[0]?.[0]?.safetyBackupPath).toBe('D:\\备份\\安全备份.zip')
    const status = screen.getByRole('status')
    expect(status.textContent).toContain('共有 2 项服务需重新登录或重新配置密钥。')
    expect(status.textContent).toContain('恢复前安全备份路径：D:\\备份\\安全备份.zip')
    expect(status.textContent).toContain('项目 1 · 会话 2 · 消息 3 · 作品 4 · 资料 5')
  })

  it('blocks restore when archive integrity validation fails', async () => {
    const user = userEvent.setup()
    const api = makeBackupApi({
      backupPickRestorePath: mock(async (): Promise<string | null> => 'D:\\备份\\损坏.zip'),
      backupInspectArchive: mock(
        async (): Promise<BackupPreview> => makePreview({ integrityOk: false, foreignKeysOk: false }),
      ),
    })

    render(<BackupSettings api={api} />)
    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('备份校验未通过，无法恢复')
    expect(screen.queryByRole('button', { name: '恢复备份…' }) === null).toBe(true)
  })

  it('replaces and disposes the workflow when the api prop changes so stale async results are ignored', async () => {
    const user = userEvent.setup()
    let resolveOldExport: ((result: BackupExportResult) => void) | undefined
    const oldResult = new Promise<BackupExportResult>((resolve) => {
      resolveOldExport = resolve
    })
    const oldPickExport = mock(
      async (): Promise<BackupSavePathSelection | null> => ({
        path: 'D:\\备份\\旧.zip',
        overwriteConfirmed: false,
      }),
    )
    const oldExport = mock(
      (_path: string, _allowOverwrite?: boolean): Promise<BackupExportResult> => oldResult,
    )
    const oldApi = makeBackupApi({
      backupPickExportPath: oldPickExport,
      backupExport: oldExport,
    })

    const newPickExport = mock(
      async (): Promise<BackupSavePathSelection | null> => ({
        path: 'D:\\备份\\新.zip',
        overwriteConfirmed: false,
      }),
    )
    const newExport = mock(
      async (path: string, _allowOverwrite?: boolean): Promise<BackupExportResult> =>
        makeExportResult(path),
    )
    const newApi = makeBackupApi({
      backupPickExportPath: newPickExport,
      backupExport: newExport,
    })

    const { rerender } = render(<BackupSettings api={oldApi} />)
    await user.click(screen.getByRole('button', { name: '导出备份…' }))
    await waitUntil(() => oldExport.mock.calls.length === 1)
    expect(screen.getByRole('button', { name: '正在导出…' }).hasAttribute('disabled')).toBe(true)

    rerender(<BackupSettings api={newApi} />)
    await waitUntil(() => screen.queryByRole('button', { name: '导出备份…' }) !== null)
    expect(screen.queryByText('备份导出完成') === null).toBe(true)

    resolveOldExport?.(makeExportResult('D:\\备份\\旧.zip'))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
    })
    expect(screen.queryByText('备份导出完成') === null).toBe(true)
    expect(screen.getByRole('button', { name: '导出备份…' }).hasAttribute('disabled')).toBe(false)

    await user.click(screen.getByRole('button', { name: '导出备份…' }))
    await waitUntil(() => screen.queryByText('备份导出完成') !== null)
    expect(newPickExport).toHaveBeenCalledTimes(1)
    expect(newExport).toHaveBeenCalledWith('D:\\备份\\新.zip', false)
    expect(oldExport).toHaveBeenCalledTimes(1)
  })

  it('keeps export and restore interactions live under StrictMode double effect invocation', async () => {
    const user = userEvent.setup()
    const pickExport = mock(
      async (): Promise<BackupSavePathSelection | null> => ({
        path: 'D:\\备份\\严格模式.zip',
        overwriteConfirmed: false,
      }),
    )
    const exportArchive = mock(
      async (path: string): Promise<BackupExportResult> => makeExportResult(path),
    )
    const pickRestore = mock(async (): Promise<string | null> => 'D:\\备份\\恢复源.zip')
    const inspectArchive = mock(async (): Promise<BackupPreview> => makePreview())
    const restoreConfirm = mock(async (): Promise<BackupRestoreResult> => makeRestoreResult())
    const onRestored = mock((_result: BackupRestoreResult) => {})
    const api = makeBackupApi({
      backupPickExportPath: pickExport,
      backupExport: exportArchive,
      backupPickRestorePath: pickRestore,
      backupInspectArchive: inspectArchive,
      backupRestoreConfirm: restoreConfirm,
    })

    render(
      <StrictMode>
        <BackupSettings api={api} onRestored={onRestored} />
      </StrictMode>,
    )

    await user.click(screen.getByRole('button', { name: '导出备份…' }))
    await waitUntil(() => screen.queryByText('备份导出完成') !== null)
    expect(pickExport).toHaveBeenCalledTimes(1)
    expect(exportArchive).toHaveBeenCalledTimes(1)
    expect(exportArchive).toHaveBeenCalledWith('D:\\备份\\严格模式.zip', false)

    await user.click(screen.getByRole('button', { name: '选择备份文件…' }))
    await waitUntil(() => screen.queryByRole('button', { name: '恢复备份…' }) !== null)
    expect(pickRestore).toHaveBeenCalledTimes(1)
    expect(inspectArchive).toHaveBeenCalledWith('D:\\备份\\恢复源.zip')
    await user.click(screen.getByRole('button', { name: '恢复备份…' }))
    const dialog = await screen.findByRole('alertdialog', { name: '确认恢复备份' })
    await user.click(within(dialog).getByRole('button', { name: '确认恢复' }))
    await waitUntil(() => screen.queryByText('备份恢复完成') !== null)
    expect(restoreConfirm).toHaveBeenCalledTimes(1)
    expect(restoreConfirm).toHaveBeenCalledWith('D:\\备份\\恢复源.zip', 'a'.repeat(64))
    expect(onRestored).toHaveBeenCalledTimes(1)
  })
})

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

function makeMemoryApi(initial: UserMemory[]): {
  api: MemorySettingsApi
  current: () => UserMemory[]
} {
  let items = [...initial]
  const api: MemorySettingsApi = {
    smartSettings: mock(
      async (_session?: string | null, value?: boolean | null): Promise<SmartSettings> => ({
        enabled: value ?? true,
        privateSessions: [],
      }),
    ) as unknown as MemorySettingsApi['smartSettings'],
    memoryList: mock(async (): Promise<UserMemory[]> => [...items]),
    memoryCreate: mock(async (input: UserMemoryInput): Promise<UserMemory> => {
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
    memoryUpdate: mock(async (patch: UserMemoryPatch): Promise<UserMemory> => {
      const existing = items.find((item) => item.id === patch.id)
      if (!existing) throw new Error('memory not found')
      const updated: UserMemory = {
        ...existing,
        category: (patch.category ?? existing.category) as MemoryCategory,
        content: patch.content ?? existing.content,
        updatedAt: Date.now(),
      }
      items = items.map((item) => (item.id === updated.id ? updated : item))
      return updated
    }),
    memoryDelete: mock(async (id: string): Promise<void> => {
      items = items.filter((item) => item.id !== id)
    }),
    memoryClearAll: mock(async (): Promise<number> => {
      const count = items.length
      items = []
      return count
    }),
  }
  return { api, current: () => items }
}

describe('MemorySettings', () => {
  it('loads memories, shows summary, filters by search/category, and toggles long-term memory', async () => {
    const user = userEvent.setup()
    const initial = [
      makeMemory(),
      makeMemory({
        id: 'mem-2',
        category: 'constraints',
        content: '避免使用荧光色',
        sourceSessionTitle: null,
        hitCount: 2,
        updatedAt: Date.now() - 120_000,
      }),
      makeMemory({
        id: 'mem-3',
        category: 'workflow_format',
        content: '研究结论附上来源',
        sourceSessionTitle: '竞品分析',
        hitCount: 1,
        updatedAt: Date.now() - 180_000,
      }),
    ]
    const { api } = makeMemoryApi(initial)
    render(<MemorySettings api={api} />)

    expect(screen.getByText('正在加载记忆…')).toBeTruthy()
    await waitUntil(() => screen.queryByText('已保存记忆（3 / 30）') !== null)
    expect(screen.getByText('AI 眼中的你')).toBeTruthy()
    expect(screen.getByText(/开启长期记忆后，普通会话会按当前问题将相关摘要注入系统提示词/)).toBeTruthy()

    const memorySwitch = screen.getByRole('switch', { name: '开启长期记忆' })
    expect(memorySwitch.getAttribute('aria-checked')).toBe('true')

    // The "AI 眼中的你" summary also renders memory text; scope item assertions
    // to the saved-memories list so filtering is tested precisely.
    const list = screen.getByRole('list')
    expect(within(list).getByText('偏好水彩风格')).toBeTruthy()
    expect(within(list).getByText('避免使用荧光色')).toBeTruthy()
    expect(within(list).getByText(/学自「海报设计」/)).toBeTruthy()
    expect(within(list).getByText(/手动补充 · .*印证 2 次/)).toBeTruthy()

    const search = screen.getByRole('searchbox', { name: '搜索记忆' })
    await user.type(search, '水彩')
    expect(within(screen.getByRole('list')).getByText('偏好水彩风格')).toBeTruthy()
    expect(within(screen.getByRole('list')).queryByText('避免使用荧光色') === null).toBe(true)

    await user.clear(search)
    await user.type(search, '不存在的关键词')
    expect(screen.getByText('没有匹配的记忆')).toBeTruthy()

    await user.clear(search)
    await user.click(screen.getByRole('button', { name: '禁忌与约束' }))
    expect(screen.getByRole('button', { name: '禁忌与约束' }).getAttribute('aria-pressed')).toBe('true')
    expect(within(screen.getByRole('list')).getByText('避免使用荧光色')).toBeTruthy()
    expect(within(screen.getByRole('list')).queryByText('偏好水彩风格') === null).toBe(true)

    await user.click(screen.getByRole('button', { name: '全部' }))
    expect(within(screen.getByRole('list')).getByText('偏好水彩风格')).toBeTruthy()

    await user.click(memorySwitch)
    await waitUntil(() => memorySwitch.getAttribute('aria-checked') === 'false')
    expect(api.smartSettings).toHaveBeenCalledWith(null, false)
    expect(api.smartSettings).toHaveBeenLastCalledWith(null, false)
  })

  it('adds, edits, deletes, and clears memories through the injected API', async () => {
    const user = userEvent.setup()
    const initial = [
      makeMemory(),
      makeMemory({
        id: 'mem-2',
        category: 'constraints',
        content: '避免使用荧光色',
        sourceSessionTitle: null,
        hitCount: 2,
      }),
    ]
    const { api, current } = makeMemoryApi(initial)
    const onChanged = mock(() => {})
    render(<MemorySettings api={api} onChanged={onChanged} />)
    await waitUntil(() => screen.queryByText('已保存记忆（2 / 30）') !== null)

    // Add
    await user.click(screen.getByRole('button', { name: /手动补充/ }))
    const addInput = screen.getByLabelText('新增记忆')
    const addButton = screen.getByRole('button', { name: /添加/ })
    expect(addButton.hasAttribute('disabled')).toBe(true)
    await user.type(addInput, '默认用中文回答')
    await user.click(addButton)
    await waitUntil(() => current().length === 3 && screen.queryByText('默认用中文回答') !== null)
    expect(api.memoryCreate).toHaveBeenCalledWith({
      category: 'creative_style',
      content: '默认用中文回答',
      enabled: true,
      sendToModel: true,
    })
    expect(screen.queryByLabelText('新增记忆') === null).toBe(true)

    // Edit content and category
    await user.click(screen.getByRole('button', { name: '编辑记忆：偏好水彩风格' }))
    const editInput = screen.getByLabelText('编辑记忆内容')
    await user.clear(editInput)
    await user.type(editInput, '偏好油画风格')
    await user.click(screen.getByRole('combobox', { name: '编辑记忆分类' }))
    const listbox = await screen.findByRole('listbox', { name: '编辑记忆分类' })
    await user.click(within(listbox).getByRole('option', { name: '禁忌与约束' }))
    await user.click(screen.getByRole('button', { name: /^保存$/ }))
    await waitUntil(() => screen.queryByText('偏好油画风格') !== null)
    expect(api.memoryUpdate).toHaveBeenCalledWith({
      id: 'mem-1',
      category: 'constraints',
      content: '偏好油画风格',
    })
    expect(onChanged).toHaveBeenCalled()

    // Delete
    await user.click(screen.getByRole('button', { name: '删除记忆：偏好油画风格' }))
    await waitUntil(() => current().length === 2 && screen.queryByText('偏好油画风格') === null)
    expect(api.memoryDelete).toHaveBeenCalledWith('mem-1')

    // Clear all with confirmation dialog
    await user.click(screen.getByRole('button', { name: '清空全部' }))
    const dialog = await screen.findByRole('alertdialog', { name: '清空全部记忆？' })
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    expect(api.memoryClearAll).not.toHaveBeenCalled()

    await user.click(screen.getByRole('button', { name: '清空全部' }))
    const confirmDialog = await screen.findByRole('alertdialog', { name: '清空全部记忆？' })
    await user.click(within(confirmDialog).getByRole('button', { name: '清空' }))
    await waitUntil(() => screen.queryByText(/开启长期记忆后，无需手动填写/) !== null)
    expect(api.memoryClearAll).toHaveBeenCalledTimes(1)
    expect(current().length).toBe(0)
    expect(screen.queryByText('已保存记忆（0 / 30）')).toBeTruthy()
  })
})

describe('AppearanceSettings', () => {
  beforeEach(async () => {
    await act(async () => {
      await resetAppearance()
    })
  })

  afterEach(async () => {
    await act(async () => {
      await resetAppearance()
    })
  })

  it('updates theme, palette and resets to defaults via the appearance store', async () => {
    const user = userEvent.setup()
    render(<AppearanceSettings />)

    const section = screen.getByRole('region', { name: '界面偏好' })
    const themeGroup = within(section).getByRole('radiogroup', { name: '主题模式' })
    expect(within(themeGroup).getByRole('radio', { name: '跟随系统' }).getAttribute('aria-checked')).toBe('true')

    const resetButton = screen.getByRole('button', { name: /恢复默认/ })
    expect(resetButton.hasAttribute('disabled')).toBe(true)

    await user.click(within(themeGroup).getByRole('radio', { name: '深色' }))
    await waitUntil(() => getAppearance().theme === 'dark')
    expect(within(themeGroup).getByRole('radio', { name: '深色' }).getAttribute('aria-checked')).toBe('true')
    expect(document.documentElement.dataset.theme).toBe('dark')
    expect(resetButton.hasAttribute('disabled')).toBe(false)

    await user.click(within(section).getByRole('combobox', { name: '色彩预设' }))
    const paletteList = await screen.findByRole('listbox', { name: '色彩预设' })
    await user.click(within(paletteList).getByRole('option', { name: '柔暖羊皮' }))
    await waitUntil(() => getAppearance().palette === 'warm')
    expect(document.documentElement.dataset.palette).toBe('warm')
    expect(within(section).getByRole('combobox', { name: '色彩预设' }).textContent).toContain('柔暖羊皮')

    await user.click(resetButton)
    await waitUntil(
      () => JSON.stringify(getAppearance()) === JSON.stringify(DEFAULT_APPEARANCE),
    )
    expect(within(themeGroup).getByRole('radio', { name: '跟随系统' }).getAttribute('aria-checked')).toBe('true')
    expect(document.documentElement.dataset.theme).toBe('light')
    expect(resetButton.hasAttribute('disabled')).toBe(true)
  })
})
