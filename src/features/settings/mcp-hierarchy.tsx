import { useEffect, useRef, useState } from 'react'
import { PlusIcon, TrashIcon } from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { PreferenceRow } from '@/components/ui/preference-row'
import { Select } from '@/components/ui/select'
import { iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type { McpServerInfo, McpServerInput } from '@/lib/contract'
import { bumpCapabilitiesRevision, refreshAvailableTools, toAppError, updateRuntimePreferences, useStore } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import { deriveMcpServerStatus } from './settings-status'

function emptyMcpInput(): McpServerInput {
  return {
    id: null,
    name: '',
    transport: 'stdio',
    enabled: true,
    command: '',
    args: [],
    workingDirectory: null,
    environmentVariables: [],
    url: null,
    allowPrivateNetwork: false,
  }
}

function inputFromServer(server: McpServerInfo): McpServerInput {
  return {
    id: server.config.id,
    name: server.config.name,
    transport: server.config.transport,
    enabled: server.config.enabled,
    command: server.config.command,
    args: server.config.args,
    workingDirectory: server.config.workingDirectory,
    environmentVariables: server.config.environmentVariables,
    url: server.config.url,
    allowPrivateNetwork: server.config.allowPrivateNetwork,
  }
}

function transportLabel(transport: McpServerInput['transport']): string {
  return transport === 'stdio' ? '本机进程' : 'HTTP'
}

export function McpListPage({
  servers,
  onAdd,
  onSelect,
}: {
  servers: McpServerInfo[]
  onAdd: () => void
  onSelect: (serverId: string) => void
}) {
  const allowedTools = useStore((s) => s.preferences.allowedTools)

  if (servers.length === 0) {
    return (
      <div className="flex w-full flex-1 flex-col items-center justify-center gap-3 text-center">
        <span className="text-sm text-muted-foreground">尚未添加 MCP 服务</span>
        <button type="button" onClick={onAdd} className={buttonClass('primary', 'sm')}>
          <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          添加服务
        </button>
      </div>
    )
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex justify-end">
        <button type="button" onClick={onAdd} className={buttonClass('tonal', 'sm')}>
          <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          添加服务
        </button>
      </div>
      <div className="flex flex-col border-t border-border">
        {servers.map((server) => {
          const st = deriveMcpServerStatus(server, allowedTools)
          return (
            <SettingsDrillRow
              key={server.config.id}
              data-focus-key={`mcp:${server.config.id}`}
              title={server.config.name}
              status={
                <span
                  className={cn(
                    st.tone === 'success' && 'text-success',
                    st.tone === 'warning' && 'text-warning',
                    st.tone === 'danger' && 'text-danger',
                    st.tone === 'neutral' && 'text-muted-foreground',
                  )}
                >
                  {st.text}
                </span>
              }
              onClick={() => onSelect(server.config.id)}
            />
          )
        })}
      </div>
    </div>
  )
}

export function McpNewPage({
  onSaved,
  onDirtyChange,
}: {
  onSaved: (server: McpServerInfo) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  return <McpConfigForm initial={emptyMcpInput()} argsInitial="" envInitial="" isNew onSaved={onSaved} onDirtyChange={onDirtyChange} />
}

export function McpDetailPage({
  server,
  onOpenConfig,
  onOpenCredentials,
  onOpenTools,
  onUpdated,
  onDeleted,
}: {
  server: McpServerInfo
  onOpenConfig: () => void
  onOpenCredentials: () => void
  onOpenTools: () => void
  onUpdated: (server: McpServerInfo) => void
  onDeleted: (serverId: string) => void
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [deleteOpen, setDeleteOpen] = useState(false)
  const preferences = useStore((s) => s.preferences)

  const credNames = server.config.transport === 'stdio'
    ? server.config.environmentVariables
    : ['httpBearer']
  const configuredCount = credNames.filter((name) => server.configuredCredentials.includes(name)).length
  const allowedCount = server.tools.filter(
    (t) => t.registryName && preferences.allowedTools.includes(t.registryName),
  ).length
  const st = deriveMcpServerStatus(server, preferences.allowedTools)

  const toggleConnection = async () => {
    setBusy(true)
    setError(null)
    try {
      const updated = server.connected
        ? await api.mcpServerDisconnect(server.config.id)
        : await api.mcpServerConnect(server.config.id)
      onUpdated(updated)
      await refreshAvailableTools()
      bumpCapabilitiesRevision()
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setBusy(false)
    }
  }

  const remove = async () => {
    setBusy(true)
    setError(null)
    try {
      await api.mcpServerRemove(server.config.id)
      setDeleteOpen(false)
      onDeleted(server.config.id)
      await refreshAvailableTools()
      bumpCapabilitiesRevision()
    } catch (cause) {
      setError(toAppError(cause).message)
      setDeleteOpen(false)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border pb-4">
        <div className="flex items-center gap-2">
          <Badge variant={st.tone === 'success' ? 'success' : st.tone === 'warning' ? 'warning' : 'neutral'}>
            {st.text}
          </Badge>
          <span className="text-xs text-muted-foreground">{transportLabel(server.config.transport)}</span>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <button type="button" disabled={busy} onClick={() => void toggleConnection()} className={buttonClass('primary', 'sm')}>
            {busy ? '处理中…' : server.connected ? '断开' : '连接'}
          </button>
          {server.connected && (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setBusy(true)
                setError(null)
                void api
                  .mcpServerDisconnect(server.config.id)
                  .then(() => api.mcpServerConnect(server.config.id))
                  .then(async (updated) => {
                    onUpdated(updated)
                    await refreshAvailableTools()
                  })
                  .catch((cause) => setError(toAppError(cause).message))
                  .finally(() => setBusy(false))
              }}
              className={buttonClass('tonal', 'sm')}
            >
              刷新工具
            </button>
          )}
        </div>
      </div>

      {error && <div role="alert" className="text-xs text-danger">{error}</div>}
      {server.statusMessage && !error && (
        <div className="text-xs text-muted-foreground">{server.statusMessage}</div>
      )}

      <div className="flex flex-col">
        <SettingsDrillRow
          data-focus-key={`mcp:${server.config.id}:config`}
          title="连接配置"
          onClick={onOpenConfig}
        />
        <SettingsDrillRow
          data-focus-key={`mcp:${server.config.id}:credentials`}
          title="凭据管理"
          status={credNames.length === 0 ? '无需凭据' : `${configuredCount}/${credNames.length} 已配置`}
          onClick={onOpenCredentials}
        />
        <SettingsDrillRow
          data-focus-key={`mcp:${server.config.id}:tools`}
          title="已发现工具"
          status={server.tools.length === 0 ? '未发现' : `已允许 ${allowedCount}/${server.tools.length}`}
          onClick={onOpenTools}
        />
      </div>

      <div className="flex justify-end border-t border-border pt-4">
        <button type="button" disabled={busy} onClick={() => setDeleteOpen(true)} className={buttonClass('dangerGhost', 'sm')}>
          <TrashIcon className={iconSize.sm} aria-hidden="true" />
          删除服务
        </button>
      </div>

      <ConfirmDialog
        open={deleteOpen}
        title="删除 MCP 服务？"
        description={`将删除「${server.config.name}」及其凭据。`}
        confirmLabel="删除"
        confirmVariant="danger"
        onCancel={() => setDeleteOpen(false)}
        onConfirm={() => void remove()}
      />
    </div>
  )
}

export function McpConfigPage({
  server,
  onSaved,
  onDirtyChange,
}: {
  server: McpServerInfo
  onSaved: (server: McpServerInfo) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  return (
    <McpConfigForm
      initial={inputFromServer(server)}
      argsInitial={server.config.args.join('\n')}
      envInitial={server.config.environmentVariables.join('\n')}
      isNew={false}
      onSaved={onSaved}
      onDirtyChange={onDirtyChange}
    />
  )
}

function McpConfigForm({
  initial,
  argsInitial,
  envInitial,
  isNew,
  onSaved,
  onDirtyChange,
}: {
  initial: McpServerInput
  argsInitial: string
  envInitial: string
  isNew: boolean
  onSaved: (server: McpServerInfo) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  const [form, setForm] = useState<McpServerInput>(initial)
  const [argsText, setArgsText] = useState(argsInitial)
  const [envText, setEnvText] = useState(envInitial)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const dirty =
    form.name !== initial.name ||
    form.transport !== initial.transport ||
    form.enabled !== initial.enabled ||
    (form.command ?? '') !== (initial.command ?? '') ||
    (form.workingDirectory ?? '') !== (initial.workingDirectory ?? '') ||
    (form.url ?? '') !== (initial.url ?? '') ||
    form.allowPrivateNetwork !== initial.allowPrivateNetwork ||
    argsText !== argsInitial ||
    envText !== envInitial

  useEffect(() => {
    onDirtyChange?.(dirty)
    return () => onDirtyChange?.(false)
  }, [dirty, onDirtyChange])

  const update = (patch: Partial<McpServerInput>) => setForm((current) => ({ ...current, ...patch }))

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      const payload: McpServerInput = {
        ...form,
        name: form.name.trim(),
        args: argsText.split(/\r?\n/).map((line) => line.trim()).filter(Boolean),
        environmentVariables: envText.split(/\r?\n/).map((line) => line.trim()).filter(Boolean),
        command: form.transport === 'stdio' ? (form.command?.trim() || null) : null,
        workingDirectory: form.transport === 'stdio' ? (form.workingDirectory?.trim() || null) : null,
        url: form.transport === 'streamableHttp' ? (form.url?.trim() || null) : null,
      }
      const saved = await api.mcpServerSave(payload)
      onDirtyChange?.(false)
      onSaved(saved)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setBusy(false)
    }
  }

  return (
    <form className="flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
      <Field label="名称" htmlFor="mcp-name">
        <input id="mcp-name" value={form.name} maxLength={80} onChange={(e) => update({ name: e.target.value })} className={inputClass} />
      </Field>
      <div className="flex flex-wrap items-end gap-4">
        <Field label="连接方式" htmlFor="mcp-transport">
          <Select
            id="mcp-transport"
            value={form.transport}
            options={[
              { value: 'stdio', label: '本机进程' },
              { value: 'streamableHttp', label: 'HTTP' },
            ]}
            onChange={(next) => update({ transport: next === 'streamableHttp' ? 'streamableHttp' : 'stdio' })}
            variant="field"
          />
        </Field>
        <label htmlFor="mcp-enabled-switch" className="inline-flex cursor-pointer items-center gap-2 pb-2 text-sm text-foreground">
          <Switch
            id="mcp-enabled-switch"
            checked={form.enabled}
            aria-label="启用"
            onCheckedChange={(checked) => update({ enabled: checked })}
          />
          启用
        </label>
      </div>

      {form.transport === 'stdio' ? (
        <>
          <Field label="可执行文件路径" htmlFor="mcp-command">
            <input id="mcp-command" value={form.command ?? ''} onChange={(e) => update({ command: e.target.value })} className={inputClass} placeholder="C:\\Tools\\my-mcp.exe" />
          </Field>
          <Field label="参数（每行一个）" htmlFor="mcp-args">
            <textarea id="mcp-args" value={argsText} onChange={(e) => setArgsText(e.target.value)} rows={3} className="w-full resize-y rounded-control border border-border-control bg-surface px-3 py-2 text-sm text-foreground outline-none focus:border-border-focus" />
          </Field>
          <Field label="工作目录（可选）" htmlFor="mcp-cwd">
            <input id="mcp-cwd" value={form.workingDirectory ?? ''} onChange={(e) => update({ workingDirectory: e.target.value })} className={inputClass} />
          </Field>
          <Field label="环境变量名（每行一个）" htmlFor="mcp-env">
            <textarea id="mcp-env" value={envText} onChange={(e) => setEnvText(e.target.value)} rows={3} className="w-full resize-y rounded-control border border-border-control bg-surface px-3 py-2 font-mono text-sm text-foreground outline-none focus:border-border-focus" placeholder="API_TOKEN" />
          </Field>
        </>
      ) : (
        <>
          <Field label="服务 URL" htmlFor="mcp-url">
            <input id="mcp-url" value={form.url ?? ''} onChange={(e) => update({ url: e.target.value })} className={inputClass} placeholder="https://mcp.example.com/mcp" />
          </Field>
          <PreferenceRow title="允许回环或私网地址">
            <Switch
              id="mcp-private-net-switch"
              checked={form.allowPrivateNetwork}
              aria-label="允许回环或私网地址"
              onCheckedChange={(checked) => update({ allowPrivateNetwork: checked })}
            />
          </PreferenceRow>
        </>
      )}

      {error && <div role="alert" className="text-xs text-danger">{error}</div>}
      <div className="flex justify-end">
        <button type="submit" disabled={busy || !form.name.trim()} className={buttonClass('primary', 'sm')}>
          {busy ? '保存中…' : isNew ? '添加' : '保存'}
        </button>
      </div>
    </form>
  )
}

export function McpCredentialsPage({
  server,
  onUpdated,
}: {
  server: McpServerInfo
  onUpdated: (server: McpServerInfo) => void
}) {
  const inputRefs = useRef<Record<string, HTMLInputElement | null>>({})
  const [busyName, setBusyName] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)

  const credNames = server.config.transport === 'stdio'
    ? server.config.environmentVariables
    : ['httpBearer']

  const refresh = async () => {
    const list = await api.mcpServerList()
    const found = list.find((item) => item.config.id === server.config.id)
    if (found) onUpdated(found)
  }

  const saveCred = async (name: string) => {
    const input = inputRefs.current[name]
    const secret = input?.value ?? ''
    if (!secret.trim()) {
      setError(`请输入「${name}」的值。`)
      return
    }
    setBusyName(name)
    setError(null)
    try {
      await api.mcpServerSetCredential(server.config.id, name, secret)
      if (input) input.value = ''
      await refresh()
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setBusyName(null)
    }
  }

  const clearCred = async (name: string) => {
    setBusyName(name)
    setError(null)
    try {
      await api.mcpServerClearCredential(server.config.id, name)
      if (inputRefs.current[name]) inputRefs.current[name]!.value = ''
      await refresh()
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setBusyName(null)
    }
  }

  if (credNames.length === 0) {
    return (
      <div className="flex w-full flex-1 flex-col items-center justify-center text-center">
        <span className="text-sm text-muted-foreground">
          未声明环境变量。可在「连接配置」中添加。
        </span>
      </div>
    )
  }

  return (
    <div className="flex flex-col gap-4">
      {credNames.map((name) => {
        const configured = server.configuredCredentials.includes(name)
        return (
          <form
            key={name}
            className="flex flex-wrap items-end gap-2 border-b border-border pb-4 last:border-b-0"
            onSubmit={(e) => { e.preventDefault(); void saveCred(name) }}
          >
            <label className="min-w-0 flex-1 text-sm">
              <span className="mb-1 block text-muted-foreground">
                <span className="font-mono text-foreground">{name}</span> · {configured ? '已配置' : '未配置'}
              </span>
              <input
                ref={(el) => { inputRefs.current[name] = el }}
                id={`mcp-cred-${name}`}
                type="password"
                autoComplete="new-password"
                placeholder={configured ? '输入新值以替换' : '输入凭据值'}
                className={inputClass}
              />
            </label>
            <button type="submit" disabled={busyName === name} className={buttonClass('tonal', 'sm')}>
              {busyName === name ? '保存中…' : '保存'}
            </button>
            {configured && (
              <button type="button" disabled={busyName === name} onClick={() => void clearCred(name)} className={buttonClass('ghost', 'sm')}>
                清除
              </button>
            )}
          </form>
        )
      })}
      {error && <div role="alert" className="text-xs text-danger">{error}</div>}
    </div>
  )
}

export function McpToolsPage({
  server,
  onUpdated,
}: {
  server: McpServerInfo
  onUpdated?: (server: McpServerInfo) => void
}) {
  const preferences = useStore((s) => s.preferences)
  const [connecting, setConnecting] = useState(false)
  const [connectError, setConnectError] = useState<string | null>(null)

  const connectNow = async () => {
    if (connecting) return
    setConnecting(true)
    setConnectError(null)
    try {
      const updated = await api.mcpServerConnect(server.config.id)
      onUpdated?.(updated)
      await refreshAvailableTools()
      bumpCapabilitiesRevision()
    } catch (cause) {
      setConnectError(toAppError(cause).message)
    } finally {
      setConnecting(false)
    }
  }

  if (server.tools.length === 0) {
    return (
      <div className="flex w-full flex-1 flex-col items-center justify-center gap-3 text-center">
        <span className="text-sm text-muted-foreground">
          {server.connected ? '暂无可用工具' : '尚未连接'}
        </span>
        {!server.connected && (
          <button
            type="button"
            disabled={connecting}
            onClick={() => void connectNow()}
            className={buttonClass('primary', 'sm')}
          >
            {connecting ? '连接中…' : '连接'}
          </button>
        )}
        {connectError && <div role="alert" className="text-xs text-danger">{connectError}</div>}
      </div>
    )
  }

  const toggleTool = (registryName: string, enabled: boolean) => {
    const next = enabled
      ? [...new Set([...preferences.allowedTools, registryName])]
      : preferences.allowedTools.filter((item) => item !== registryName)
    void updateRuntimePreferences({ allowedTools: next })
  }

  return (
    <div className="flex flex-col border-t border-border">
      {server.tools.map((tool) => {
        const allowed = Boolean(tool.registryName && preferences.allowedTools.includes(tool.registryName))
        const switchId = `mcp-tool-${tool.registryName ?? tool.name}`
        return (
          <PreferenceRow key={tool.registryName ?? tool.name} title={tool.title ?? tool.name}>
            <div className="flex items-center gap-2">
              {!tool.supported && (
                <span title={tool.unsupportedReason ?? undefined}>
                  <Badge variant="neutral">不支持</Badge>
                </span>
              )}
              <Switch
                id={switchId}
                checked={allowed}
                disabled={!tool.supported || !tool.registryName}
                aria-label={`允许工具 ${tool.name}`}
                onCheckedChange={(checked) => {
                  if (tool.registryName) toggleTool(tool.registryName, checked)
                }}
              />
            </div>
          </PreferenceRow>
        )
      })}
    </div>
  )
}
