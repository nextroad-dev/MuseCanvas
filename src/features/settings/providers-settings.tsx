import { useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowLeftIcon,
  ArrowsClockwiseIcon,
  CaretRightIcon,
  CircleNotchIcon,
  PlusIcon,
  SlidersHorizontalIcon,
  TrashIcon,
} from '@/components/icons/muse'
import { ModelIcon, ProviderIcon } from '@/components/icons/provider-icon'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { Select } from '@/components/ui/select'
import { controlSquare, iconSize } from '@/components/ui/size'
import { errorText } from '@/features/chat/chat-pane'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type {
  AppError,
  CapabilitySource,
  FeatureState,
  Model,
  ModelCapabilities,
  ModelProbeResult,
  ModelSyncStatus,
  Protocol,
  Provider,
  RemoteModel,
  ToolAvailability,
} from '@/lib/contract'
import { findPreset, PROVIDER_PRESETS, type ProviderPreset } from '@/lib/presets'
import {
  bumpCapabilitiesRevision,
  removeProvider,
  setProviderModels,
  toAppError,
  upsertProvider,
  useStore,
} from '@/state/store'
import { CodexAuthCard } from './codex-auth-card'
import { formatTimestampZh } from './backup-helpers'
import { capabilityStateLabel, featureStateTone } from './settings-status'

const PROTOCOLS: readonly { id: Protocol; label: string; defaultUrl: string; keyHint: string }[] = [
  { id: 'openai-chat', label: 'OpenAI Chat 兼容', defaultUrl: 'https://api.openai.com/v1', keyHint: 'sk-…' },
  { id: 'openai-responses', label: 'OpenAI Responses', defaultUrl: 'https://api.openai.com/v1', keyHint: 'sk-…' },
  { id: 'anthropic', label: 'Anthropic Messages', defaultUrl: 'https://api.anthropic.com/v1', keyHint: 'sk-ant-…' },
  { id: 'gemini', label: 'Google Gemini', defaultUrl: 'https://generativelanguage.googleapis.com/v1beta', keyHint: 'AIza…' },
]

const protocolInfo = (p: Protocol) => PROTOCOLS.find((x) => x.id === p)

const NO_MODELS: Model[] = []

export function providerStatusLabel(provider: Provider): { text: string; active: boolean } {
  if (provider.authMode === 'codex-oauth') {
    return provider.hasKey ? { text: 'Codex 已登录', active: true } : { text: '未登录', active: false }
  }
  return provider.hasKey ? { text: '已设置', active: true } : { text: '未设置 Key', active: false }
}

type NewProviderMode =
  | { kind: 'grid' }
  | { kind: 'codex' }
  | { kind: 'form'; preset: ProviderPreset | null }

export function NewProviderPanel({
  onSaved,
  onSelectExisting,
}: {
  onSaved: (p: Provider) => void
  onSelectExisting: (id: string) => void
}) {
  const providers = useStore((s) => s.providers)
  const [mode, setMode] = useState<NewProviderMode>({ kind: 'grid' })

  const handleSelectPreset = (preset: ProviderPreset) => {
    if (preset.authMode === 'codex-oauth') {
      const existingCodex = providers.find((p) => p.authMode === 'codex-oauth' || p.presetId === preset.id)
      if (existingCodex) {
        onSelectExisting(existingCodex.id)
        return
      }
      setMode({ kind: 'codex' })
      return
    }
    setMode({ kind: 'form', preset })
  }

  if (mode.kind === 'codex') {
    return (
      <div className="flex flex-col gap-4">
        <div>
          <button type="button" onClick={() => setMode({ kind: 'grid' })} className={buttonClass('ghost', 'sm')}>
            <ArrowLeftIcon className={iconSize.sm} aria-hidden="true" />
            返回厂商列表
          </button>
        </div>
        <CodexAuthCard onAuthenticated={onSaved} />
      </div>
    )
  }

  if (mode.kind === 'form') {
    return (
      <div className="flex flex-col gap-4">
        <div>
          <button type="button" onClick={() => setMode({ kind: 'grid' })} className={buttonClass('ghost', 'sm')}>
            <ArrowLeftIcon className={iconSize.sm} aria-hidden="true" />
            返回厂商列表
          </button>
        </div>
        <ProviderForm key={mode.preset?.id ?? 'custom'} preset={mode.preset ?? undefined} onSaved={onSaved} />
      </div>
    )
  }

  return (
    <section aria-label="添加模型厂商" className="flex flex-col gap-4">
      <div className="flex justify-end">
        <button type="button" onClick={() => setMode({ kind: 'form', preset: null })} className={buttonClass('tonal', 'sm')}>
          <SlidersHorizontalIcon className={iconSize.sm} aria-hidden="true" />
          自定义厂商
        </button>
      </div>

      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        {PROVIDER_PRESETS.map((preset) => (
          <button
            key={preset.id}
            type="button"
            onClick={() => handleSelectPreset(preset)}
            className="flex items-center gap-3 rounded-control border border-border bg-canvas px-3 py-2.5 text-left motion-press hover:bg-tonal-hover"
          >
            <ProviderIcon presetId={preset.id} protocol={preset.protocol} size="sm" />
            <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">{preset.name}</span>
            {preset.authMode === 'codex-oauth' && <Badge variant="accent">订阅</Badge>}
            <PlusIcon className={cn(iconSize.xs, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
          </button>
        ))}
      </div>
    </section>
  )
}

export function ProviderDetailPanel({ provider, onAdd }: { provider: Provider; onAdd: () => void }) {
  const isCodex = provider.authMode === 'codex-oauth'

  return (
    <div className="flex flex-col divide-y divide-border">
      {isCodex && (
        <div className="pb-6">
          <CodexAuthCard key={`codex-${provider.id}`} provider={provider} />
        </div>
      )}
      <div className="py-6 first:pt-0">
        <ProviderForm key={provider.id} provider={provider} onSaved={() => {}} />
      </div>
      <div className="pt-6">
        <ModelsSection key={`m-${provider.id}`} provider={provider} onAdd={onAdd} />
      </div>
    </div>
  )
}

// ---- provider form

function ProviderForm({
  provider,
  preset,
  onSaved,
}: {
  provider?: Provider
  preset?: ProviderPreset
  onSaved: (p: Provider) => void
}) {
  const isNew = !provider
  const isCodex = provider?.authMode === 'codex-oauth' || preset?.authMode === 'codex-oauth'
  const resolvedPreset = preset ?? findPreset(provider?.presetId)

  const [name, setName] = useState(provider?.name ?? preset?.name ?? '')
  const [protocol, setProtocol] = useState<Protocol>(provider?.protocol ?? preset?.protocol ?? 'openai-chat')
  const [baseUrl, setBaseUrl] = useState(provider?.baseUrl ?? preset?.baseUrl ?? PROTOCOLS[0].defaultUrl)
  const [apiKey, setApiKey] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<AppError | null>(null)
  const [saved, setSaved] = useState(false)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [confirmEndpoint, setConfirmEndpoint] = useState(false)

  const info = protocolInfo(protocol)
  const dirty =
    isNew ||
    name.trim() !== provider.name ||
    protocol !== provider.protocol ||
    baseUrl.trim() !== provider.baseUrl ||
    (!isCodex && apiKey.trim().length > 0)
  const endpoint = (() => {
    try {
      const value = new URL(baseUrl.trim())
      return ['http:', 'https:'].includes(value.protocol) && !value.username && !value.password && !value.search && !value.hash ? value : null
    } catch { return null }
  })()
  const valid = name.trim().length > 0 && Boolean(endpoint)

  useEffect(() => {
    if (!saved) return
    const t = window.setTimeout(setSaved, 2000, false)
    return () => window.clearTimeout(t)
  }, [saved])

  const changeProtocol = (p: Protocol) => {
    const isDefault =
      !baseUrl.trim() ||
      PROTOCOLS.some((x) => x.defaultUrl === baseUrl.trim()) ||
      PROVIDER_PRESETS.some((x) => x.baseUrl === baseUrl.trim())
    if (isDefault) {
      const nextDefault = protocolInfo(p)?.defaultUrl
      if (nextDefault) setBaseUrl(nextDefault)
    }
    setProtocol(p)
  }

  const save = async (endpointConfirmed = false) => {
    if (!valid || busy) return
    const nextUrl = endpoint
    if (!nextUrl) return
    const local = ['localhost', '127.0.0.1', '[::1]'].includes(nextUrl.hostname)
    let changesOrigin = false
    try { changesOrigin = Boolean(provider && new URL(provider.baseUrl).origin !== nextUrl.origin) } catch { changesOrigin = Boolean(provider) }
    if (!endpointConfirmed && ((nextUrl.protocol === 'http:' && !local) || (provider?.hasKey && changesOrigin))) {
      setConfirmEndpoint(true)
      return
    }
    setConfirmEndpoint(false)
    setBusy(true)
    setError(null)
    try {
      const key = apiKey.trim()
      let p: Provider
      if (isNew) {
        p = await api.providerCreate({
          name: name.trim(),
          protocol,
          baseUrl: baseUrl.trim(),
          presetId: preset?.id ?? null,
          authMode: preset?.authMode ?? 'api-key',
          apiKey: isCodex ? null : key || null,
        }, endpointConfirmed)
      } else {
        p = provider
        const patch = {
          ...(name.trim() !== provider.name && { name: name.trim() }),
          ...(protocol !== provider.protocol && { protocol }),
          ...(baseUrl.trim() !== provider.baseUrl && { baseUrl: baseUrl.trim() }),
        }
        if (Object.keys(patch).length > 0) p = await api.providerUpdate(provider.id, patch, endpointConfirmed)
        if (!isCodex && key) p = await api.providerSetKey(provider.id, key, endpointConfirmed)
      }
      setName(p.name)
      setProtocol(p.protocol)
      setBaseUrl(p.baseUrl)
      setApiKey('')
      upsertProvider(p)
      bumpCapabilitiesRevision()
      setSaved(true)
      onSaved(p)
    } catch (e) {
      setError(toAppError(e))
    } finally {
      setBusy(false)
    }
  }

  const clearKey = async () => {
    if (!provider) return
    setError(null)
    try {
      upsertProvider(await api.providerClearKey(provider.id))
      bumpCapabilitiesRevision()
    } catch (e) {
      setError(toAppError(e))
    }
  }

  const remove = async () => {
    if (!provider) return
    setConfirmDelete(false)
    try {
      await api.providerDelete(provider.id)
      removeProvider(provider.id)
      bumpCapabilitiesRevision()
    } catch (e) {
      setError(toAppError(e))
    }
  }

  const ids = `pf-${provider?.id ?? preset?.id ?? 'new'}`

  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault()
        void save()
      }}
    >
      <Field label="名称" htmlFor={`${ids}-name`}>
        <input
          id={`${ids}-name`}
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="例如：OpenAI、DeepSeek"
          autoComplete="off"
          className={inputClass}
        />
      </Field>

      <Field label="接口类型" htmlFor={`${ids}-protocol`}>
        <Select
          id={`${ids}-protocol`}
          value={protocol}
          options={[
            ...PROTOCOLS.map((p) => ({ value: p.id, label: p.label })),
            ...(!info ? [{ value: protocol, label: `${protocol}（不支持）` }] : []),
          ]}
          onChange={(next) => changeProtocol(next as Protocol)}
          variant="field"
        />
      </Field>

      <Field label="服务地址" htmlFor={`${ids}-url`}>
        <input
          id={`${ids}-url`}
          value={baseUrl}
          onChange={(e) => setBaseUrl(e.target.value)}
          placeholder={resolvedPreset?.baseUrl ?? info?.defaultUrl}
          spellCheck={false}
          autoComplete="off"
          className={cn(inputClass, 'font-mono')}
        />
      </Field>

      {!isCodex && (
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <label htmlFor={`${ids}-key`} className="text-sm font-medium">
              API Key
            </label>
            {!isNew && <Badge variant={provider.hasKey ? 'success' : 'neutral'}>{provider.hasKey ? '已设置' : '未设置'}</Badge>}
            {!isNew && provider.hasKey && (
              <button
                type="button"
                onClick={() => void clearKey()}
                className={buttonClass('dangerGhost', 'sm', 'ml-auto h-(--control-xs) px-2 text-xs')}
              >
                清除
              </button>
            )}
          </div>
          <input
            id={`${ids}-key`}
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            placeholder={
              !isNew && provider.hasKey ? '已设置，输入新 Key 以替换' : (resolvedPreset?.keyHint ?? info?.keyHint ?? '')
            }
            autoComplete="new-password"
            spellCheck={false}
            className={cn(inputClass, 'font-mono')}
          />
        </div>
      )}

      {error && (
        <p role="alert" className="rounded-control bg-danger-soft px-3 py-2 text-sm text-danger">
          {errorText(error)}
        </p>
      )}

      <div className="flex items-center gap-2">
        <button type="submit" disabled={!valid || !dirty || busy} className={buttonClass('primary')}>
          {busy && <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin')} aria-hidden="true" />}
          {isNew ? '添加' : '保存'}
        </button>
        {saved && (
          <span role="status" className="text-sm text-success">
            已保存
          </span>
        )}
        {!isNew && (
          <button type="button" onClick={() => setConfirmDelete(true)} className={buttonClass('dangerGhost', 'md', 'ml-auto')}>
            <TrashIcon className={iconSize.sm} aria-hidden="true" />
            删除厂商
          </button>
        )}
      </div>

      <ConfirmDialog
        open={confirmEndpoint}
        title="确认模型连接地址？"
        confirmLabel="确认连接"
        confirmVariant="primary"
        description={'保存后，请求内容与凭据将发送到 ' + baseUrl.trim() + '。远程 HTTP 连接以明文传输，请仅连接你信任的地址。'}
        onCancel={() => setConfirmEndpoint(false)}
        onConfirm={() => void save(true)}
      />
      <ConfirmDialog
        open={confirmDelete}
        title="删除模型厂商？"
        description={provider ? `「${provider.name}」的配置、已保存的凭据及其模型都会被删除。` : undefined}
        onCancel={() => setConfirmDelete(false)}
        onConfirm={() => void remove()}
      />
    </form>
  )
}

// ---- models

export function AddModelPage({ initialId, onNew }: { initialId?: string; onNew: () => void }) {
  const providers = useStore((s) => s.providers)
  const [id, setId] = useState(initialId ?? '')
  const provider = providers.find((p) => p.id === id)
  if (!providers.length) {
    return (
      <div className="flex w-full flex-1 flex-col items-center justify-center gap-3 text-center">
        <p className="text-sm text-muted-foreground">请先添加模型厂商，再获取或手动添加模型。</p>
        <button type="button" className={buttonClass('primary')} onClick={onNew}>添加模型厂商</button>
      </div>
    )
  }
  return (
    <div className="flex flex-col gap-6">
      <Field label="模型厂商" htmlFor="model-provider">
        <Select
          id="model-provider"
          value={provider?.id ?? ''}
          options={providers.map((p) => ({ value: p.id, label: p.name }))}
          placeholder="选择模型厂商"
          onChange={setId}
          variant="field"
        />
      </Field>
      {provider && <ModelsSection key={provider.id} provider={provider} />}
    </div>
  )
}

function ModelsSection({ provider, onAdd }: { provider: Provider; onAdd?: () => void }) {
  const adding = !onAdd
  const [saving, setSaving] = useState(false)
  const models = useStore((s) => s.models[provider.id]) ?? NO_MODELS
  const [remote, setRemote] = useState<RemoteModel[] | null>(null)
  const [syncStatus, setSyncStatus] = useState<ModelSyncStatus | null>(null)
  const [syncVersion, setSyncVersion] = useState(0)
  const [checked, setChecked] = useState<Set<string>>(new Set())
  const [fetching, setFetching] = useState(false)
  const [manual, setManual] = useState('')
  const [error, setError] = useState<AppError | null>(null)
  const [expandedModelId, setExpandedModelId] = useState<string | null>(null)
  const [refreshNotice, setRefreshNotice] = useState<string | null>(null)
  const fetchGenRef = useRef(0)

  const accountId = provider.accountMeta?.accountId ?? ''

  useEffect(() => {
    let active = true
    const gen = ++fetchGenRef.current
    setSyncStatus(null)
    setRemote(null)
    setRefreshNotice(null)
    setError(null)
    setExpandedModelId(null)
    void api.providerSyncStatus(provider.id).then(
      (status) => {
        if (active && fetchGenRef.current === gen) setSyncStatus(status)
      },
      () => {},
    )
    return () => { active = false }
  }, [provider.id, accountId])

  const existing = useMemo(() => new Set(models.map((m) => m.remoteId)), [models])
  const candidates = useMemo(() => (remote ?? []).filter((r) => !existing.has(r.remoteId)), [remote, existing])

  const fetchModels = async () => {
    const gen = ++fetchGenRef.current
    setFetching(true)
    setError(null)
    setRefreshNotice(null)
    try {
      const list = await api.providerFetchModels(provider.id)
      if (fetchGenRef.current !== gen) return
      setRemote(list)
      setChecked(new Set())
      setSyncVersion((v) => v + 1)
      bumpCapabilitiesRevision()
      setRefreshNotice(`已同步 ${list.length} 个模型`)
      void api.providerSyncStatus(provider.id).then(
        (status) => { if (fetchGenRef.current === gen) setSyncStatus(status) },
        () => {},
      )
    } catch (e) {
      if (fetchGenRef.current !== gen) return
      setError(toAppError(e))
      void api.providerSyncStatus(provider.id).then(
        (status) => { if (fetchGenRef.current === gen) setSyncStatus(status) },
        () => {},
      )
    } finally {
      if (fetchGenRef.current === gen) setFetching(false)
    }
  }

  const add = async (items: { remoteId: string; name?: string }[]) => {
    setError(null)
    if (saving) return false
    setSaving(true)
    setRefreshNotice(null)
    const added: Model[] = []
    for (const it of items) {
      try {
        added.push(await api.modelAdd(provider.id, it.remoteId, it.name))
      } catch (e) {
        setError(toAppError(e))
      }
    }
    setSaving(false)
    if (added.length) {
      setProviderModels(provider.id, (list) => [...list, ...added])
      setRefreshNotice(`已添加 ${added.length} 个模型`)
      setChecked((prev) => {
        const next = new Set(prev)
        for (const model of added) next.delete(model.remoteId)
        return next
      })
    }
    return added.length === items.length
  }

  const addChecked = async () => {
    const items = candidates.filter((c) => checked.has(c.remoteId)).map((c) => ({ remoteId: c.remoteId, name: c.name }))
    if (items.length && (await add(items))) setChecked(new Set())
  }

  const addManual = async () => {
    const id = manual.trim()
    if (!id) return
    if (existing.has(id)) {
      setError({ kind: 'invalid', message: `模型 ${id} 已存在` })
      return
    }
    if (await add([{ remoteId: id }])) setManual('')
  }

  const remove = async (m: Model) => {
    setError(null)
    try {
      await api.modelDelete(m.id)
      setProviderModels(provider.id, (list) => list.filter((x) => x.id !== m.id))
      if (expandedModelId === m.id) setExpandedModelId(null)
      bumpCapabilitiesRevision()
    } catch (e) {
      setError(toAppError(e))
    }
  }

  const toggle = (id: string) =>
    setChecked((s) => {
      const next = new Set(s)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })

  const syncLabel = (() => {
    if (!syncStatus) return null
    if (syncStatus.source === 'remote' && syncStatus.lastSyncedAt) {
      const timeText = formatTimestampZh(syncStatus.lastSyncedAt)
      return syncStatus.stale
        ? `上次同步 ${timeText}（已过期）`
        : `上次同步 ${timeText}`
    }
    if (syncStatus.source === 'preset') {
      return '预置列表'
    }
    return null
  })()

  return (
    <section aria-label="模型" className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-baseline gap-2">
          <h2 className="text-subtitle">{adding ? '从厂商获取' : '已添加模型'}</h2>
          {syncLabel && (
            <span className={cn('text-xs', syncStatus?.stale ? 'text-warning' : 'text-muted-foreground')}>
              {syncLabel}
            </span>
          )}
        </div>
        {onAdd && <button type="button" className={buttonClass('primary', 'sm')} onClick={onAdd}>添加模型</button>}
        <button type="button" onClick={() => void fetchModels()} disabled={fetching || saving} className={buttonClass('tonal', 'sm')}>
          {fetching ? (
            <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin')} aria-hidden="true" />
          ) : (
            <ArrowsClockwiseIcon className={iconSize.sm} aria-hidden="true" />
          )}
          {adding ? '获取模型' : '刷新模型'}
        </button>
      </div>

      {refreshNotice && (
        <p role="status" className="text-xs text-success">
          {refreshNotice}
        </p>
      )}

      {!adding && (models.length === 0 ? (
        <div className="flex flex-1 items-center justify-center py-8 text-center">
          <p className="text-sm text-muted-foreground">尚未添加模型</p>
        </div>
      ) : (
        <ul className="-mx-2 flex flex-col">
          {models.map((m) => (
            <li key={m.id} className="group rounded-control px-2 hover:bg-tonal-hover">
              <div className="flex h-(--control-md) items-center gap-3">
                <ModelIcon
                  remoteId={m.remoteId}
                  modelName={m.name}
                  presetId={provider.presetId}
                  protocol={provider.protocol}
                  size="sm"
                />
                <span className="min-w-0 truncate text-sm">{m.name}</span>
                {m.name !== m.remoteId && <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{m.remoteId}</span>}
                <button
                  type="button"
                  onClick={() => setExpandedModelId((current) => current === m.id ? null : m.id)}
                  aria-expanded={expandedModelId === m.id}
                  aria-label={`查看模型能力 ${m.name}`}
                  className={cn(buttonClass('ghost', 'sm'), 'ml-auto h-(--control-sm) px-2 text-xs')}
                >
                  能力
                </button>
                <button
                  type="button"
                  onClick={() => void remove(m)}
                  aria-label={`删除模型 ${m.name}`}
                  title="删除模型"
                  className={cn(
                    'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press hover:bg-danger-soft hover:text-danger',
                    controlSquare.sm,
                  )}
                >
                  <TrashIcon className={iconSize.sm} aria-hidden="true" />
                </button>
              </div>
              {expandedModelId === m.id && (
                <ModelCapabilitiesPanel
                  key={`${m.id}:${accountId}:${provider.protocol}:${provider.baseUrl}`}
                  model={m}
                  provider={provider}
                  syncVersion={syncVersion}
                  onRefreshRequested={() => void fetchModels()}
                  refreshing={fetching}
                />
              )}
            </li>
          ))}
        </ul>
      ))}

      {adding && remote && (
        <div className="flex flex-col gap-2 rounded-control bg-canvas p-3.5">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-sm font-medium">可添加的模型（{candidates.length}）</h3>
            {candidates.length > 0 && (
              <button
                type="button"
                onClick={() =>
                  setChecked(checked.size === candidates.length ? new Set() : new Set(candidates.map((c) => c.remoteId)))
                }
                className="text-xs text-muted-foreground hover:text-foreground"
              >
                {checked.size === candidates.length ? '取消全选' : '全选'}
              </button>
            )}
          </div>
          {candidates.length === 0 ? (
            <p className="py-4 text-center text-sm text-muted-foreground">{remote.length ? '拉取到的模型都已添加。' : '厂商未返回模型，可手动添加。'}</p>
          ) : (
            <ul className="flex max-h-64 flex-col overflow-y-auto">
              {candidates.map((c) => (
                <li key={c.remoteId}>
                  <label className="flex h-(--control-sm) cursor-pointer items-center gap-3 rounded-control px-2 text-sm hover:bg-tonal-hover">
                    <input
                      type="checkbox"
                      checked={checked.has(c.remoteId)}
                      onChange={() => toggle(c.remoteId)}
                      className="h-(--icon-sm) w-(--icon-sm) accent-primary"
                    />
                    <ModelIcon
                      remoteId={c.remoteId}
                      modelName={c.name}
                      presetId={provider.presetId}
                      protocol={provider.protocol}
                      size="sm"
                    />
                    <span className="min-w-0 truncate">{c.name}</span>
                    {c.name !== c.remoteId && <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{c.remoteId}</span>}
                  </label>
                </li>
              ))}
            </ul>
          )}
          <div className="flex justify-end gap-2 pt-1">
            <button type="button" onClick={() => setRemote(null)} className={buttonClass('ghost', 'sm')}>
              收起
            </button>
            <button type="button" onClick={() => void addChecked()} disabled={saving || fetching || checked.size === 0} className={buttonClass('primary', 'sm')}>
              添加所选（{checked.size}）
            </button>
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="text-xs text-danger">
          {errorText(error)}
        </p>
      )}

      {adding && <form
        className="flex flex-col gap-1.5"
        onSubmit={(e) => {
          e.preventDefault()
          void addManual()
        }}
      >
        <label htmlFor={`manual-${provider.id}`} className="text-sm font-medium">
          手动添加
        </label>
        <div className="flex gap-2">
          <input
            id={`manual-${provider.id}`}
            value={manual}
            onChange={(e) => setManual(e.target.value)}
            placeholder={provider.protocol === 'anthropic' ? '模型 ID，例如 claude-sonnet-4-20250514' : '模型 ID，例如 gpt-4o'}
            spellCheck={false}
            autoComplete="off"
            className={cn(inputClass, 'font-mono')}
          />
          <button type="submit" disabled={saving || fetching || !manual.trim()} className={buttonClass('tonal')}>
            添加
          </button>
        </div>
      </form>}
    </section>
  )
}

const OFFICIAL_CODEX_BASE_URL = 'https://chatgpt.com/backend-api/codex'

const SOURCE_LABEL: Record<CapabilitySource, string> = {
  officialRule: '官方规则',
  providerMetadata: '厂商元数据',
  thirdPartyCatalog: '模型能力库',
  protocolDefault: '协议默认',
  unknown: '暂无',
}

function badgeVariantForFeature(state: FeatureState): BadgeVariant {
  return featureStateTone(state)
}

function normalizeEndpointUrl(url: string): string {
  return url.trim().replace(/\/+$/, '').toLowerCase()
}

function ModelCapabilitiesPanel({
  model,
  provider,
  syncVersion,
  onRefreshRequested,
  refreshing,
}: {
  model: Model
  provider: Provider
  syncVersion: number
  onRefreshRequested: () => void
  refreshing: boolean
}) {
  const preferences = useStore((s) => s.preferences)
  const searchProviders = useStore((s) => s.searchProviders)
  const capabilitiesRevision = useStore((s) => s.capabilitiesRevision)
  const [capabilities, setCapabilities] = useState<ModelCapabilities | null>(null)
  const [availability, setAvailability] = useState<ToolAvailability | null>(null)
  const [probe, setProbe] = useState<ModelProbeResult | null>(null)
  const [probeThinkingId, setProbeThinkingId] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<AppError | null>(null)
  const reqGenRef = useRef(0)
  const mountedRef = useRef(true)

  const accountId = provider.accountMeta?.accountId ?? ''
  const isCodex = provider.authMode === 'codex-oauth'
  const isCodexEndpointValid = !isCodex || (
    provider.protocol === 'openai-responses'
    && normalizeEndpointUrl(provider.baseUrl) === OFFICIAL_CODEX_BASE_URL
  )

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])

  useEffect(() => {
    let current = true
    const gen = ++reqGenRef.current
    setError(null)
    void Promise.all([
      api.modelCapabilities(model.id),
      api.chatToolAvailability(model.id).catch(() => null),
    ]).then(
      ([caps, avail]) => {
        if (!current || !mountedRef.current || reqGenRef.current !== gen) return
        setCapabilities(caps)
        if (avail) setAvailability(avail)
      },
      (reason: unknown) => {
        if (current && mountedRef.current && reqGenRef.current === gen) setError(toAppError(reason))
      },
    )
    return () => {
      current = false
    }
  }, [model.id, accountId, syncVersion, preferences, searchProviders, capabilitiesRevision])

  const selectedThinking = capabilities?.thinkingOptions.find((option) => option.id === probeThinkingId)
  const runProbe = async () => {
    if (busy || isCodex) return
    setBusy(true)
    setError(null)
    setProbe(null)
    try {
      const result = await api.modelProbe(model.id, selectedThinking?.setting ?? null)
      if (mountedRef.current) setProbe(result)
    } catch (reason) {
      if (mountedRef.current) setError(toAppError(reason))
    } finally {
      if (mountedRef.current) setBusy(false)
    }
  }

  const capabilityRows = capabilities
    ? [
        {
          key: 'chat',
          label: '对话',
          badge: capabilities.isChatModel === 'supported' ? '已支持' : '不支持',
          variant: (capabilities.isChatModel === 'supported' ? 'success' : 'neutral') as BadgeVariant,
        },
        {
          key: 'thinking',
          label: '思考等级',
          badge: capabilities.thinkingOptions.length > 0
            ? capabilities.thinkingOptions.map((o) => o.label).join(' / ')
            : capabilities.details.thinking.state === 'supported'
              ? '内置开启'
              : capabilities.details.thinking.state === 'unsupported'
                ? '不支持'
                : '未知',
          variant: (capabilities.thinkingOptions.length > 0 || capabilities.details.thinking.state === 'supported'
            ? 'success'
            : capabilities.details.thinking.state === 'unsupported'
              ? 'neutral'
              : 'warning') as BadgeVariant,
        },
        {
          key: 'tools',
          label: '工具调用',
          badge: capabilities.isChatModel === 'unsupported'
            ? '不支持'
            : capabilities.toolCalling === 'unknown'
              ? '未知 · 可尝试'
              : capabilityStateLabel(capabilities.toolCalling),
          variant: (capabilities.isChatModel === 'unsupported' || capabilities.toolCalling === 'unsupported'
            ? 'neutral'
            : capabilities.toolCalling === 'supported'
              ? 'success'
              : 'warning') as BadgeVariant,
        },
        {
          key: 'context',
          label: '上下文窗口',
          badge: capabilities.contextTokens ? `${capabilities.contextTokens.toLocaleString()} tokens` : '未知',
          variant: (capabilities.contextTokens ? 'neutral' : 'warning') as BadgeVariant,
        },
        {
          key: 'output',
          label: '最大输出',
          badge: capabilities.maxOutputTokens ? `${capabilities.maxOutputTokens.toLocaleString()} tokens` : '未知',
          variant: (capabilities.maxOutputTokens ? 'neutral' : 'warning') as BadgeVariant,
        },
      ]
    : []

  const featureRows = [
    {
      key: 'artifact',
      label: 'Artifact',
      status: availability?.artifactStatus ?? null,
    },
    {
      key: 'webSearch',
      label: '联网检索',
      status: availability?.webSearchStatus ?? null,
    },
    {
      key: 'mcp',
      label: 'MCP',
      status: availability?.mcpStatus ?? null,
    },
  ]

  const rawRows = capabilities
    ? [
        { label: '流式输出', detail: capabilities.details.streaming },
        { label: '系统指令', detail: capabilities.details.systemInstruction },
        { label: '工具调用', detail: capabilities.details.toolCalling },
        {
          label: '图像输入（视觉）',
          detail: capabilities.details.vision ?? {
            state: capabilities.vision ?? 'unknown',
            source: 'unknown' as const,
            reason: '未提供图像输入能力详情；默认不发送图像。',
          },
        },
        { label: '温度参数', detail: capabilities.details.temperature },
        { label: '思考控制', detail: capabilities.details.thinking },
      ]
    : []

  return (
    <div className="mb-2 flex flex-col gap-3 rounded-control border border-border bg-canvas p-3.5">
      {capabilities ? (
        <>
          {capabilities.isChatModel === 'unsupported' && (
            <p role="alert" className="text-xs text-warning">
              非对话模型，不支持对话或工具调用。
            </p>
          )}
          {isCodex && !isCodexEndpointValid && (
            <p role="alert" className="text-xs text-warning">
              当前地址非官方 Codex 端点，为保护订阅凭据请使用官方地址。
            </p>
          )}
          {isCodex && isCodexEndpointValid && !provider.hasKey && (
            <p className="text-xs text-warning">
              请先登录 ChatGPT / Codex 账号。
            </p>
          )}
          {capabilities.refreshError && (
            <p role="alert" className="text-xs text-warning">
              刷新失败：{capabilities.refreshError}
            </p>
          )}

          {/* Section 1: Model capabilities */}
          <dl className="flex flex-col divide-y divide-border text-xs">
            {capabilityRows.map((row) => (
              <div
                key={row.key}
                className="flex flex-wrap items-center justify-between gap-2 py-2 first:pt-0 last:pb-0"
              >
                <dt className="font-medium text-foreground">{row.label}</dt>
                <dd className="m-0 flex shrink-0 items-center gap-2">
                  <Badge variant={row.variant}>{row.badge}</Badge>
                </dd>
              </div>
            ))}
          </dl>

          {/* Section 2: Current available features */}
          <div className="flex flex-col gap-1 border-t border-border pt-2.5">
            <h4 className="text-xs font-medium text-muted-foreground">当前可用功能</h4>
            <dl className="flex flex-col divide-y divide-border text-xs">
              {featureRows.map((row) => (
                <div
                  key={row.key}
                  className="flex flex-wrap items-center justify-between gap-2 py-2 last:pb-0"
                >
                  <dt className="font-medium text-foreground">{row.label}</dt>
                  <dd className="m-0 flex shrink-0 items-center gap-2">
                    <Badge variant={row.status ? badgeVariantForFeature(row.status.state) : 'neutral'}>
                      {row.status?.label ?? '读取中'}
                    </Badge>
                  </dd>
                </div>
              ))}
            </dl>
          </div>

          {/* Section 3: Single details disclosure for technical metadata & diagnostics */}
          <details className="group border-t border-border pt-2.5 text-xs">
            <summary className="flex cursor-pointer list-none items-center gap-1 font-medium text-muted-foreground hover:text-foreground">
              <CaretRightIcon className={cn(iconSize.xs, 'transition-transform group-open:rotate-90')} aria-hidden="true" />
              详细信息
            </summary>
            <div className="mt-2.5 flex flex-col gap-2.5">
              <dl className="flex flex-col gap-1.5">
                {rawRows.map((row) => (
                  <div key={row.label} className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <dt className="font-medium text-foreground">{row.label}</dt>
                      <dd className="m-0 text-muted-foreground">{row.detail.reason}</dd>
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {row.detail.source !== 'unknown' && (
                        <span className="text-muted-foreground">{SOURCE_LABEL[row.detail.source]}</span>
                      )}
                      <Badge variant={row.detail.state === 'supported' ? 'success' : row.detail.state === 'unsupported' ? 'neutral' : 'warning'}>
                        {capabilityStateLabel(row.detail.state)}
                      </Badge>
                    </div>
                  </div>
                ))}
              </dl>
              <p className="text-muted-foreground">
                接口：{provider.protocol} · 认证：{isCodex ? 'Codex 订阅' : 'API Key'} · 规则 {capabilities.ruleVersion}
                {capabilities.metadataFetchedAt ? ` · 同步于 ${formatTimestampZh(capabilities.metadataFetchedAt)}` : ''}
              </p>
              <p className="font-mono text-muted-foreground">{model.remoteId}</p>
              <p className="text-muted-foreground">{capabilities.evidence}</p>
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <button
                  type="button"
                  onClick={onRefreshRequested}
                  disabled={refreshing}
                  className={buttonClass('ghost', 'sm', 'h-(--control-xs) px-2 text-xs')}
                >
                  <ArrowsClockwiseIcon className={cn(iconSize.xs, refreshing && 'motion-spin')} aria-hidden="true" />
                  刷新元数据
                </button>
                {!isCodex && capabilities.thinkingOptions.length > 0 && (
                  <Select
                    aria-label={`思考控制测试档位 ${model.name}`}
                    value={probeThinkingId}
                    options={[
                      { value: '', label: '默认档位' },
                      ...capabilities.thinkingOptions.map((option) => ({ value: option.id, label: option.label })),
                    ]}
                    onChange={(next) => setProbeThinkingId(next)}
                    variant="compact"
                    menuWidth="auto"
                    className="min-w-28"
                  />
                )}
                {!isCodex && (
                  <button
                    type="button"
                    onClick={() => void runProbe()}
                    disabled={busy}
                    className={buttonClass('tonal', 'sm', 'h-(--control-xs) px-2 text-xs')}
                  >
                    {busy && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
                    测试文本输出（可能计费）
                  </button>
                )}
              </div>
            </div>
          </details>

          {probe && (
            <p role="status" className="text-xs text-foreground">
              {probe.requestAccepted ? '请求已接受' : '请求未接受'} · {probe.responseTextObserved ? '收到输出' : '未收到输出'} · {probe.durationMs} ms
            </p>
          )}
        </>
      ) : (
        <p role={error ? 'alert' : 'status'} className="text-xs text-muted-foreground">
          {error ? errorText(error) : '正在读取…'}
        </p>
      )}
      {error && capabilities && <p role="alert" className="text-xs text-danger">{errorText(error)}</p>}
    </div>
  )
}
