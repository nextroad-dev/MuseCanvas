import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  createBackupWorkflow,
  type BackupWorkflowApi,
} from '@/features/settings/backup-controller'
import { BackupSettings } from '@/features/settings/backup-settings'
import { memoryStatusLabel } from '@/features/settings/personalization-settings'
import {
  capabilityStateLabel,
  deriveMcpOverviewStatus,
  deriveMcpServerStatus,
  deriveWebSearchOverviewStatus,
} from '@/features/settings/settings-status'
import type {
  BackupExportResult,
  BackupManifest,
  BackupPreview,
  BackupRestoreResult,
  McpServerInfo,
  SearchProviderInfo,
} from '@/lib/contract'

function makeManifest(overrides: Partial<BackupManifest> = {}): BackupManifest {
  return {
    formatVersion: 1,
    appVersion: '0.1.0',
    schemaVersion: 9,
    createdAt: Date.UTC(2026, 11, 19, 3, 0, 0),
    includesPrivateHistory: true,
    fileProtectionNote: '未加密本地归档',
    excludedCategories: ['credentials', 'oauthTokens'],
    counts: {
      projects: 1,
      conversations: 3,
      messages: 12,
      artifacts: 2,
      artifactVersions: 4,
      assets: 1,
      researchRuns: 0,
      searchBatches: 0,
      sourceSnapshots: 0,
      searchProviders: 1,
    },
    files: [],
    ...overrides,
  }
}

function makePreview(path: string, hash = 'a'.repeat(64)): BackupPreview {
  return {
    archivePath: path,
    archiveSha256: hash,
    manifest: makeManifest(),
    integrityOk: true,
    foreignKeysOk: true,
    migrationsNeeded: false,
    warnings: [],
    reconfigureNotices: [
      { kind: 'modelProvider', id: 'p1', name: 'OpenAI', message: '请重新填写密钥' },
    ],
  }
}

function makeExportResult(path: string): BackupExportResult {
  return {
    path,
    sizeBytes: 4096,
    sha256: 'b'.repeat(64),
    manifest: makeManifest(),
  }
}

function makeRestoreResult(path: string): BackupRestoreResult {
  return {
    restoredFromPath: path,
    safetyBackupPath: 'D:\\隔离备份\\rollback',
    counts: makeManifest().counts,
    schemaVersion: 9,
    reconfigureNotices: [],
    warnings: [],
  }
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

function makeApi(overrides: Partial<BackupWorkflowApi> = {}): BackupWorkflowApi {
  return {
    backupPickExportPath: async () => null,
    backupPickRestorePath: async () => null,
    backupExport: async (destinationPath) => makeExportResult(destinationPath),
    backupInspectArchive: async (archivePath) => makePreview(archivePath),
    backupRestoreConfirm: async (archivePath) => makeRestoreResult(archivePath),
    ...overrides,
  }
}

describe('backup workflow interactions', () => {
  it('cancelling export dialog has zero side effects and never opens path fallback', async () => {
    let exportCalls = 0
    const wf = createBackupWorkflow(
      makeApi({
        backupPickExportPath: async () => null,
        backupExport: async (p) => {
          exportCalls += 1
          return makeExportResult(p)
        },
      }),
      { onState: () => {} },
    )
    await wf.startExportPick()
    expect(exportCalls).toBe(0)
    expect(wf.getState().exportFallbackAvailable).toBe(false)
    expect(wf.getState().exportFallbackOpen).toBe(false)
    expect(wf.getState().exportError).toBeNull()
  })

  it('handles Chinese/space paths and prevents silent overwrite until confirmed', async () => {
    const targetPath = 'D:\\备份 目录\\季度 复盘.zip'
    const calls: { path: string; allowOverwrite?: boolean }[] = []
    const wf = createBackupWorkflow(
      makeApi({
        backupExport: async (p, allowOverwrite) => {
          calls.push({ path: p, allowOverwrite })
          if (!allowOverwrite) {
            throw { kind: 'invalid', message: '目标文件已存在，请确认覆盖或更改文件名' }
          }
          return makeExportResult(p)
        },
      }),
      { onState: () => {} },
    )
    await wf.runExportManual(targetPath)
    expect(calls).toEqual([{ path: targetPath, allowOverwrite: false }])
    expect(wf.getState().pendingOverwritePath).toBe(targetPath)
    expect(wf.getState().exportResult).toBeNull()

    await wf.confirmOverwrite()
    expect(calls).toEqual([
      { path: targetPath, allowOverwrite: false },
      { path: targetPath, allowOverwrite: true },
    ])
    expect(wf.getState().pendingOverwritePath).toBeNull()
    expect(wf.getState().exportResult?.path).toBe(targetPath)
  })

  it('exposes manual path fallback only when native dialog fails', async () => {
    const wf = createBackupWorkflow(
      makeApi({
        backupPickExportPath: async () => {
          throw { kind: 'internal', message: '系统文件选择器当前不可用' }
        },
      }),
      { onState: () => {} },
    )
    await wf.startExportPick()
    expect(wf.getState().exportFallbackAvailable).toBe(true)
    expect(wf.getState().exportError).toContain('输入路径')
  })

  it('cancelling restore picker clears stale preview and never inspects', async () => {
    let inspectCalls = 0
    const wf = createBackupWorkflow(
      makeApi({
        backupPickRestorePath: async () => 'D:\\备份\\旧.zip',
        backupInspectArchive: async (p) => {
          inspectCalls += 1
          return makePreview(p)
        },
      }),
      { onState: () => {} },
    )
    await wf.startRestorePick()
    expect(wf.getState().preview?.archivePath).toBe('D:\\备份\\旧.zip')
    expect(inspectCalls).toBe(1)

    const cancelWfApi = makeApi({
      backupPickRestorePath: async () => null,
      backupInspectArchive: async (p) => {
        inspectCalls += 1
        return makePreview(p)
      },
    })
    const wfCancel = createBackupWorkflow(cancelWfApi, { onState: () => {} })
    await wfCancel.inspectPath('D:\\备份\\旧.zip')
    expect(wfCancel.getState().preview).not.toBeNull()
    const before = inspectCalls
    await wfCancel.startRestorePick()
    expect(inspectCalls).toBe(before)
    expect(wfCancel.getState().preview).toBeNull()
    expect(wfCancel.getState().restoreConfirmOpen).toBe(false)
  })

  it('ignores stale async inspect response when user switches files', async () => {
    const first = deferred<BackupPreview>()
    const second = deferred<BackupPreview>()
    let call = 0
    const wf = createBackupWorkflow(
      makeApi({
        backupInspectArchive: () => {
          call += 1
          return call === 1 ? first.promise : second.promise
        },
      }),
      { onState: () => {} },
    )
    const p1 = wf.inspectPath('D:\\备份\\第一个.zip')
    const p2 = wf.inspectPath('D:\\备份\\第二个.zip')
    second.resolve(makePreview('D:\\备份\\第二个.zip', 'c'.repeat(64)))
    await p2
    first.resolve(makePreview('D:\\备份\\第一个.zip', 'd'.repeat(64)))
    await p1
    expect(wf.getState().preview?.archivePath).toBe('D:\\备份\\第二个.zip')
    expect(wf.getState().preview?.archiveSha256).toBe('c'.repeat(64))
  })

  it('blocks restore on corrupt archive and prevents double-submit during restore', async () => {
    const corruptWf = createBackupWorkflow(
      makeApi({
        backupInspectArchive: async () => {
          throw { kind: 'invalid', message: 'backup archive CRC-32 mismatch' }
        },
      }),
      { onState: () => {} },
    )
    await corruptWf.inspectPath('D:\\备份\\损坏.zip')
    expect(corruptWf.getState().preview).toBeNull()
    expect(corruptWf.getState().restoreError).toContain('损坏')

    const gate = deferred<BackupRestoreResult>()
    let submitCount = 0
    let restoredCalled = 0
    const wf = createBackupWorkflow(
      makeApi({
        backupRestoreConfirm: () => {
          submitCount += 1
          return gate.promise
        },
      }),
      {
        onState: () => {},
        onRestored: () => { restoredCalled += 1 },
      },
    )
    await wf.inspectPath('D:\\备份\\正常.zip')
    // Must not submit without opening final confirmation
    await wf.confirmRestore()
    expect(submitCount).toBe(0)

    wf.openRestoreConfirm()
    wf.cancelRestoreConfirm()
    await wf.confirmRestore()
    expect(submitCount).toBe(0)

    wf.openRestoreConfirm()
    const run1 = wf.confirmRestore()
    const run2 = wf.confirmRestore()
    expect(submitCount).toBe(1)
    gate.resolve(makeRestoreResult('D:\\备份\\正常.zip'))
    await Promise.all([run1, run2])
    expect(restoredCalled).toBe(1)
    expect(wf.getState().preview).toBeNull()
    expect(wf.getState().restoreResult).not.toBeNull()
  })
})

describe('settings UI static hygiene & status derivation', () => {
  it('renders backup home with unified settings-card, clean export/restore rows, no p tags, no path input, and no verification records', () => {
    const html = renderToStaticMarkup(createElement(BackupSettings, { api: makeApi() }))
    expect(html).toContain('settings-card')
    expect(html).toContain('导出备份')
    expect(html).toContain('导出备份…')
    expect(html).toContain('恢复备份')
    expect(html).toContain('选择备份文件…')
    expect(html).not.toContain('未加密')
    expect(html).not.toMatch(/<p[\s>]/i)
    expect(html).not.toContain('<input')
    expect(html).not.toContain('SQLite')
    expect(html).not.toContain('SHA-256')
    expect(html).not.toContain('能力验证证据')
    expect(html).not.toContain('验证记录')

    const backupSrc = readFileSync('src/features/settings/backup-settings.tsx', 'utf8')
    expect(backupSrc).not.toMatch(/<p[\s>]/i)
  })

  it('removes tool verification UI while preserving text output test with billing hint and catalog sync', () => {
    const providerSrc = readFileSync('src/features/settings/providers-settings.tsx', 'utf8')
    expect(providerSrc).toContain('测试文本输出（可能计费）')
    expect(providerSrc).toContain('api.modelProbe(')
    expect(providerSrc).toContain('未知 · 可尝试')
    expect(providerSrc).not.toContain('modelProbeTools')
    expect(providerSrc).not.toContain('modelProbeCancel')
    expect(providerSrc).not.toContain('验证工具调用能力')

    const modelsSrc = readFileSync('src/features/settings/models-settings.tsx', 'utf8')
    expect(modelsSrc).toContain('capabilityCatalogSync')
    expect(modelsSrc).not.toContain('默认模型')
    expect(modelsSrc).toContain('添加模型')
    expect(modelsSrc).not.toContain('验证记录')
    expect(modelsSrc).not.toContain('capabilityEvidenceSummary')
  })

  it('derives dynamic memory on/off state and removes context length from personalization UI', () => {
    expect(memoryStatusLabel(true)).toBe('已开启')
    expect(memoryStatusLabel(false)).toBe('已关闭')
    expect(memoryStatusLabel(null)).toBeUndefined()

    const personalizationSrc = readFileSync('src/features/settings/personalization-settings.tsx', 'utf8')
    expect(personalizationSrc).toContain('风格偏好')
    expect(personalizationSrc).toContain('自定义指令')
    expect(personalizationSrc).toContain('长期记忆')
    expect(personalizationSrc).toContain('memoryStatusLabel(memoryEnabled)')
    expect(personalizationSrc).toContain('思考摘要')
    expect(personalizationSrc).not.toContain('智能记忆')
    expect(personalizationSrc).not.toContain('上下文长度')
    expect(personalizationSrc).not.toContain('ContextBudgetPage')

    const modalSrc = readFileSync('src/features/settings/settings-modal.tsx', 'utf8')
    expect(modalSrc).toContain('api.smartSettings()')
    expect(modalSrc).toContain("window.addEventListener('smart-refresh'")
    expect(modalSrc).not.toContain('ContextBudgetPage')
    expect(modalSrc).not.toContain("page: 'budget'")
    expect(modalSrc).not.toContain('上下文长度')
  })

  it('distinguishes model capability, search, and MCP states', () => {
    expect(capabilityStateLabel('unknown')).toBe('未知')
    expect(capabilityStateLabel('unsupported')).toBe('不支持')
    expect(capabilityStateLabel('supported')).toBe('已支持')


    const spNoKey: SearchProviderInfo = {
      id: 'sp1',
      kind: 'exa',
      name: 'Exa',
      revision: 1,
      hasKey: false,
      isDefault: true,
      lastTestAt: null,
      lastTestStatus: null,
      lastTestError: null,
      createdAt: 0,
      updatedAt: 0,
    }
    expect(deriveWebSearchOverviewStatus({ webSearchMode: 'off', defaultSearchProviderId: null, toolsEnabled: false }, []).text).toBe('已关闭')
    expect(deriveWebSearchOverviewStatus({ webSearchMode: 'manual', defaultSearchProviderId: null, toolsEnabled: false }, []).text).toBe('未配置')
    expect(deriveWebSearchOverviewStatus({ webSearchMode: 'manual', defaultSearchProviderId: 'sp1', toolsEnabled: false }, [spNoKey]).text).toBe('Exa · 缺少密钥')
    expect(deriveWebSearchOverviewStatus({ webSearchMode: 'model', defaultSearchProviderId: 'sp1', toolsEnabled: false }, [{ ...spNoKey, hasKey: true }]).text).toBe('Exa · 需开启工具')

    const mcpBase: McpServerInfo = {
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
      tools: [],
      configuredCredentials: [],
      statusMessage: null,
    }
    expect(deriveMcpOverviewStatus([], { toolsEnabled: true, allowedTools: [] }).text).toBe('未配置')
    expect(deriveMcpOverviewStatus([{ ...mcpBase, config: { ...mcpBase.config, enabled: false } }], { toolsEnabled: true, allowedTools: [] }).text).toBe('已关闭')
    expect(deriveMcpOverviewStatus([mcpBase], { toolsEnabled: true, allowedTools: [] }).text).toBe('未连接')
    expect(deriveMcpServerStatus({ ...mcpBase, connected: true, tools: [{ name: 'read', title: 'Read', description: '', registryName: 'mcp.m1.read', supported: true, unsupportedReason: null }] }, []).text).toBe('已连接 · 未启用工具')
  })

  it('centers all empty states vertically and horizontally inside the settings modal', () => {
    const fullCenter = 'className="flex w-full flex-1 flex-col items-center justify-center gap-3 text-center"'

    const mcpSrc = readFileSync('src/features/settings/mcp-hierarchy.tsx', 'utf8')
    expect(mcpSrc).toContain(fullCenter)
    expect(mcpSrc).toContain('className="flex w-full flex-1 flex-col items-center justify-center text-center"')
    expect(mcpSrc).not.toContain('flex flex-col items-start gap-3 py-2')

    const modelsSrc = readFileSync('src/features/settings/models-settings.tsx', 'utf8')
    expect(modelsSrc).toContain(fullCenter)
    expect(modelsSrc).not.toContain('flex flex-col items-start gap-3 py-4')

    const providersSrc = readFileSync('src/features/settings/providers-settings.tsx', 'utf8')
    expect(providersSrc).toContain(fullCenter)
    expect(providersSrc).not.toContain('flex flex-col items-start gap-3')
    expect(providersSrc).toContain('className="flex flex-1 items-center justify-center py-8 text-center"')
    expect(providersSrc).toContain('className="py-4 text-center text-sm text-muted-foreground"')

    const searchSrc = readFileSync('src/features/settings/web-search-settings.tsx', 'utf8')
    expect(searchSrc).toContain('className="flex flex-1 flex-col gap-5"')
    expect(searchSrc).toContain('管理提供商配置')

    const memorySrc = readFileSync('src/features/settings/memory-settings.tsx', 'utf8')
    expect(memorySrc).toContain('className="flex flex-1 flex-col gap-4"')
    expect(memorySrc).toContain('className="flex flex-1 flex-col"')
    expect(memorySrc).toContain('className="flex flex-1 items-center justify-center px-6 py-8 text-center"')

    const modalSrc = readFileSync('src/features/settings/settings-modal.tsx', 'utf8')
    expect(modalSrc).toContain(
      'className="flex min-h-0 flex-1 flex-col overflow-x-hidden overflow-y-auto px-6 py-6"',
    )
    expect(modalSrc).toContain(
      "effectiveRoute.top === 'tools' && effectiveRoute.page === 'mcp' && mcpServers.length === 0",
    )
    expect(modalSrc).toContain(
      "(effectiveRoute.page === 'providers' || effectiveRoute.page === 'add')",
    )
    expect(modalSrc).toContain("cn('flex grow shrink-0 flex-col gap-6', isCenteredEmpty ? 'pb-0' : 'pb-8')")
  })

  it('keeps settings preference rows and tools overview free of option description <p> tags', () => {
    const settingsOptionFiles = [
      'src/features/settings/appearance-settings.tsx',
      'src/features/settings/backup-settings.tsx',
      'src/features/settings/personalization-settings.tsx',
      'src/features/settings/style-editor.tsx',
      'src/features/settings/memory-settings.tsx',
      'src/features/settings/models-settings.tsx',
      'src/features/settings/tools-settings.tsx',
      'src/features/settings/tool-providers-settings.tsx',
      'src/features/settings/web-search-settings.tsx',
      'src/features/settings/web-fetch-settings.tsx',
      'src/features/settings/mcp-hierarchy.tsx',
    ]

    for (const file of settingsOptionFiles) {
      const src = readFileSync(file, 'utf8')
      const rowMatches = src.matchAll(/<(?:PreferenceRow|SettingsDrillRow)\b[\s\S]*?>/g)
      for (const match of rowMatches) {
        expect(match[0], `${file} should not pass description to settings rows`).not.toMatch(
          /\bdescription=/,
        )
      }
    }

    for (const toolsFile of [
      'src/features/settings/tools-settings.tsx',
      'src/features/settings/tool-providers-settings.tsx',
      'src/features/settings/web-search-settings.tsx',
      'src/features/settings/web-fetch-settings.tsx',
      'src/features/settings/mcp-hierarchy.tsx',
    ]) {
      const src = readFileSync(toolsFile, 'utf8')
      expect(src, `${toolsFile} must not contain <p> tags`).not.toMatch(/<p[\s>]/i)
    }

    const personalizationSrc = readFileSync('src/features/settings/personalization-settings.tsx', 'utf8')
    expect(personalizationSrc).not.toContain('hint="用于之后发送的消息。"')

    const modelsSrc = readFileSync('src/features/settings/models-settings.tsx', 'utf8')
    expect(modelsSrc).toContain('role="alert"')
    expect(modelsSrc).toContain('已缓存 {catalogStatus.entryCount.toLocaleString()} 条')

    const mcpSrc = readFileSync('src/features/settings/mcp-hierarchy.tsx', 'utf8')
    expect(mcpSrc).not.toContain('开启后每次调用仍需单独授权。')
    expect(mcpSrc).toContain('<Badge variant="neutral">不支持</Badge>')
  })

  it('denying overwrite confirmation never replaces existing file', async () => {
    const calls: boolean[] = []
    const wf = createBackupWorkflow(
      makeApi({
        backupExport: async (p, allowOverwrite) => {
          calls.push(Boolean(allowOverwrite))
          if (!allowOverwrite) throw { kind: 'invalid', message: '目标文件已存在，请确认覆盖或更改文件名' }
          return makeExportResult(p)
        },
      }),
      { onState: () => {} },
    )
    await wf.runExportManual('D:\\备份\\已存在.zip')
    expect(wf.getState().pendingOverwritePath).toBe('D:\\备份\\已存在.zip')
    wf.cancelOverwrite()
    await wf.confirmOverwrite()
    expect(calls).toEqual([false])
    expect(wf.getState().exportResult).toBeNull()
  })
})
