import { useEffect, useMemo, useState } from 'react'
import {
  ArrowLeftIcon,
  ArrowsClockwiseIcon,
  CircleNotchIcon,
  PlusIcon,
  SlidersHorizontalIcon,
  TrashIcon,
} from '@phosphor-icons/react'
import { ModelIcon, ProviderIcon } from '@/components/icons/provider-icon'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { controlSquare, iconSize } from '@/components/ui/size'
import { errorText } from '@/features/chat/chat-pane'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type { AppError, Model, Protocol, Provider, RemoteModel } from '@/lib/contract'
import { findPreset, PROVIDER_PRESETS, type ProviderPreset } from '@/lib/presets'
import { removeProvider, setProviderModels, toAppError, upsertProvider, useStore } from '@/state/store'
import { CodexAuthCard } from './codex-auth-card'

const PROTOCOLS: readonly { id: Protocol; label: string; defaultUrl: string; keyHint: string }[] = [
  { id: 'openai-chat', label: 'OpenAI Chat Completions', defaultUrl: 'https://api.openai.com/v1', keyHint: 'sk-…' },
  { id: 'openai-responses', label: 'OpenAI Responses', defaultUrl: 'https://api.openai.com/v1', keyHint: 'sk-…' },
  { id: 'anthropic', label: 'Anthropic Messages', defaultUrl: 'https://api.anthropic.com/v1', keyHint: 'sk-ant-…' },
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
    <section aria-label="添加模型厂商" className="flex flex-col gap-4 rounded-card border border-border bg-surface p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-subtitle">添加模型厂商</h2>
          <p className="mt-1 text-xs text-muted-foreground">选择常用预置厂商快速配置，或添加自定义兼容接口。</p>
        </div>
        <button type="button" onClick={() => setMode({ kind: 'form', preset: null })} className={buttonClass('tonal', 'sm')}>
          <SlidersHorizontalIcon className={iconSize.sm} aria-hidden="true" />
          自定义厂商
        </button>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {PROVIDER_PRESETS.map((preset) => (
          <button
            key={preset.id}
            type="button"
            onClick={() => handleSelectPreset(preset)}
            className="flex items-start gap-3 rounded-card border border-border bg-canvas p-3 text-left motion-press hover:bg-tonal-hover"
          >
            <div className="flex h-(--control-md) w-(--control-md) shrink-0 items-center justify-center rounded-control bg-surface shadow-soft">
              <ProviderIcon presetId={preset.id} protocol={preset.protocol} size="md" />
            </div>
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <span className="truncate text-sm font-medium text-foreground">{preset.name}</span>
                {preset.authMode === 'codex-oauth' && <Badge variant="accent">OAuth</Badge>}
                {preset.protocol === 'gemini' && <Badge variant="neutral">待接入</Badge>}
              </div>
              <p className="mt-1 line-clamp-2 text-xs text-muted-foreground">{preset.description}</p>
            </div>
            <PlusIcon className={cn(iconSize.sm, 'mt-1 shrink-0 text-muted-foreground')} aria-hidden="true" />
          </button>
        ))}
      </div>
    </section>
  )
}

export function ProviderDetailPanel({ provider }: { provider: Provider }) {
  const isCodex = provider.authMode === 'codex-oauth'

  return (
    <div className="flex flex-col gap-6">
      {isCodex && <CodexAuthCard key={`codex-${provider.id}`} provider={provider} />}
      <ProviderForm key={provider.id} provider={provider} onSaved={() => {}} />
      <ModelsSection key={`m-${provider.id}`} provider={provider} />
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

  const info = protocolInfo(protocol)
  const dirty =
    isNew ||
    name.trim() !== provider.name ||
    protocol !== provider.protocol ||
    baseUrl.trim() !== provider.baseUrl ||
    (!isCodex && apiKey.trim().length > 0)
  const valid = name.trim().length > 0 && /^https?:\/\/\S+$/.test(baseUrl.trim())

  useEffect(() => {
    if (!saved) return
    const t = window.setTimeout(() => setSaved(false), 2000)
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

  const save = async () => {
    if (!valid || busy) return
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
        })
      } else {
        p = provider
        const patch = {
          ...(name.trim() !== provider.name && { name: name.trim() }),
          ...(protocol !== provider.protocol && { protocol }),
          ...(baseUrl.trim() !== provider.baseUrl && { baseUrl: baseUrl.trim() }),
        }
        if (Object.keys(patch).length > 0) p = await api.providerUpdate(provider.id, patch)
        if (!isCodex && key) p = await api.providerSetKey(provider.id, key)
      }
      setName(p.name)
      setProtocol(p.protocol)
      setBaseUrl(p.baseUrl)
      setApiKey('')
      upsertProvider(p)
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
    } catch (e) {
      setError(toAppError(e))
    }
  }

  const ids = `pf-${provider?.id ?? preset?.id ?? 'new'}`
  const status = provider ? providerStatusLabel(provider) : null

  return (
    <form
      className="flex flex-col gap-4 rounded-card border border-border bg-surface p-4"
      onSubmit={(e) => {
        e.preventDefault()
        void save()
      }}
    >
      <div className="flex items-center gap-3">
        <div className="flex h-(--control-md) w-(--control-md) shrink-0 items-center justify-center rounded-control bg-tonal">
          <ProviderIcon presetId={provider?.presetId ?? preset?.id} protocol={protocol} size="md" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="truncate text-subtitle">{isNew ? (preset ? preset.name : '自定义模型厂商') : provider.name}</h2>
            {status && <Badge variant={status.active ? 'success' : 'neutral'}>{status.text}</Badge>}
          </div>
          {resolvedPreset && <p className="mt-0.5 text-xs text-muted-foreground">{resolvedPreset.description}</p>}
        </div>
      </div>

      <Field label="名称" htmlFor={`${ids}-name`}>
        <input
          id={`${ids}-name`}
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="例如：OpenAI、DeepSeek、公司网关"
          autoComplete="off"
          className={inputClass}
        />
      </Field>

      <Field label="协议" htmlFor={`${ids}-protocol`}>
        <select
          id={`${ids}-protocol`}
          value={protocol}
          onChange={(e) => changeProtocol(e.target.value as Protocol)}
          className={inputClass}
        >
          {PROTOCOLS.map((p) => (
            <option key={p.id} value={p.id}>
              {p.label}
            </option>
          ))}
          {protocol === 'gemini' && <option value="gemini">Google Gemini（协议待接入）</option>}
          {!info && protocol !== 'gemini' && <option value={protocol}>{protocol}（暂不支持）</option>}
        </select>
      </Field>

      <Field
        label="Base URL"
        htmlFor={`${ids}-url`}
        hint={
          info
            ? `默认：${resolvedPreset?.baseUrl ?? info.defaultUrl}。兼容 OpenAI 的服务可填写其地址（通常以 /v1 结尾）。`
            : undefined
        }
      >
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
                清除 Key
              </button>
            )}
          </div>
          <input
            id={`${ids}-key`}
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            placeholder={
              !isNew && provider.hasKey ? '已设置，输入新的 Key 以替换' : (resolvedPreset?.keyHint ?? info?.keyHint ?? '')
            }
            autoComplete="new-password"
            spellCheck={false}
            className={cn(inputClass, 'font-mono')}
          />
          <p className="text-xs text-muted-foreground">Key 保存在操作系统安全凭据存储中，保存后不会再显示。</p>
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

function ModelsSection({ provider }: { provider: Provider }) {
  const models = useStore((s) => s.models[provider.id]) ?? NO_MODELS
  const [remote, setRemote] = useState<RemoteModel[] | null>(null)
  const [checked, setChecked] = useState<Set<string>>(new Set())
  const [fetching, setFetching] = useState(false)
  const [manual, setManual] = useState('')
  const [error, setError] = useState<AppError | null>(null)

  const existing = useMemo(() => new Set(models.map((m) => m.remoteId)), [models])
  const candidates = useMemo(() => (remote ?? []).filter((r) => !existing.has(r.remoteId)), [remote, existing])

  const fetchModels = async () => {
    setFetching(true)
    setError(null)
    try {
      const list = await api.providerFetchModels(provider.id)
      setRemote(list)
      setChecked(new Set())
    } catch (e) {
      setError(toAppError(e))
    } finally {
      setFetching(false)
    }
  }

  const add = async (items: { remoteId: string; name?: string }[]) => {
    setError(null)
    const added: Model[] = []
    for (const it of items) {
      try {
        added.push(await api.modelAdd(provider.id, it.remoteId, it.name))
      } catch (e) {
        setError(toAppError(e))
      }
    }
    if (added.length) setProviderModels(provider.id, (list) => [...list, ...added])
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

  return (
    <section aria-label="模型" className="flex flex-col gap-4 rounded-card border border-border bg-surface p-4">
      <div className="flex items-center justify-between gap-3">
        <h2 className="text-subtitle">模型</h2>
        <button type="button" onClick={() => void fetchModels()} disabled={fetching} className={buttonClass('tonal', 'sm')}>
          {fetching ? (
            <CircleNotchIcon className={cn(iconSize.sm, 'motion-spin')} aria-hidden="true" />
          ) : (
            <ArrowsClockwiseIcon className={iconSize.sm} aria-hidden="true" />
          )}
          拉取模型列表
        </button>
      </div>

      {models.length === 0 ? (
        <p className="text-sm text-muted-foreground">还没有添加模型。可以从厂商拉取列表，或在下方手动填写模型 ID。</p>
      ) : (
        <ul className="-mx-2 flex flex-col">
          {models.map((m) => (
            <li key={m.id} className="group flex h-(--control-md) items-center gap-3 rounded-control px-2 hover:bg-surface-hover">
              <ModelIcon remoteId={m.remoteId} presetId={provider.presetId} protocol={provider.protocol} size="sm" />
              <span className="min-w-0 truncate text-sm">{m.name}</span>
              {m.name !== m.remoteId && <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{m.remoteId}</span>}
              <button
                type="button"
                onClick={() => void remove(m)}
                aria-label={`删除模型 ${m.name}`}
                title="删除模型"
                className={cn(
                  'ml-auto inline-flex items-center justify-center rounded-control text-muted-foreground motion-press hover:bg-danger-soft hover:text-danger',
                  controlSquare.sm,
                )}
              >
                <TrashIcon className={iconSize.sm} aria-hidden="true" />
              </button>
            </li>
          ))}
        </ul>
      )}

      {remote && (
        <div className="flex flex-col gap-2 rounded-card bg-canvas p-4">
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
            <p className="text-sm text-muted-foreground">拉取到的模型都已添加。</p>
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
                    <ModelIcon remoteId={c.remoteId} presetId={provider.presetId} protocol={provider.protocol} size="sm" />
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
            <button type="button" onClick={() => void addChecked()} disabled={checked.size === 0} className={buttonClass('primary', 'sm')}>
              添加所选（{checked.size}）
            </button>
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="rounded-control bg-danger-soft px-3 py-2 text-sm text-danger">
          {errorText(error)}
          {error.kind !== 'invalid' && '。拉取失败时可以在下方手动添加模型 ID。'}
        </p>
      )}

      <form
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
          <button type="submit" disabled={!manual.trim()} className={buttonClass('tonal')}>
            添加
          </button>
        </div>
      </form>
    </section>
  )
}
