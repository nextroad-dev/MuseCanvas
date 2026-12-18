import { useEffect, useMemo, useState } from 'react'
import { ArrowsClockwiseIcon, CircleNotchIcon, PlusIcon, TrashIcon, XIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { api } from '@/lib/backend'
import { buttonClass, inputClass } from '@/components/ui/button'
import { controlSquare, iconSize } from '@/components/ui/size'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import type { AppError, Model, Protocol, Provider, RemoteModel } from '@/lib/contract'
import { errorText } from '@/features/chat/chat-pane'
import { removeProvider, setProviderModels, setView, toAppError, upsertProvider, useStore } from '@/state/store'

/** Protocols offered in M1, with the base URL the adapters expect (path appended by the adapter). */
const PROTOCOLS: { id: Protocol; label: string; defaultUrl: string; keyHint: string }[] = [
  { id: 'openai-chat', label: 'OpenAI Chat Completions', defaultUrl: 'https://api.openai.com/v1', keyHint: 'sk-…' },
  { id: 'anthropic', label: 'Anthropic Messages', defaultUrl: 'https://api.anthropic.com/v1', keyHint: 'sk-ant-…' },
]
const protocolInfo = (p: Protocol) => PROTOCOLS.find((x) => x.id === p)

const NO_MODELS: Model[] = []

type Selection = { kind: 'new' } | { kind: 'provider'; id: string }

export function SettingsView() {
  const providers = useStore((s) => s.providers)
  const loaded = useStore((s) => s.providersLoaded)
  const [selection, setSelection] = useState<Selection | null>(null)

  // Default selection: first provider, or the "new provider" form when there are none.
  const current: Selection | null =
    selection?.kind === 'provider' && !providers.some((p) => p.id === selection.id)
      ? null
      : (selection ?? (loaded ? (providers[0] ? { kind: 'provider', id: providers[0].id } : { kind: 'new' }) : null))
  const provider = current?.kind === 'provider' ? providers.find((p) => p.id === current.id) : undefined

  return (
    <section aria-label="设置" className="flex h-full min-w-0 flex-1 flex-col bg-canvas">
      <header className="flex h-(--layout-header) shrink-0 items-center justify-between px-6">
        <h1 className="text-base">设置</h1>
        <button
          type="button"
          onClick={() => setView('chat')}
          aria-label="关闭设置"
          title="返回对话"
          className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
        >
          <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
        </button>
      </header>

      <div className="flex min-h-0 flex-1 gap-6 px-6 pb-6">
        <nav aria-label="模型厂商" className="flex w-settings-nav shrink-0 flex-col gap-1">
          <h2 className="px-3 pb-1 text-overline text-muted-foreground">模型厂商</h2>
          <ul className="flex flex-col gap-0.5">
            {providers.map((p) => {
              const active = current?.kind === 'provider' && current.id === p.id
              return (
                <li key={p.id}>
                  <button
                    type="button"
                    onClick={() => setSelection({ kind: 'provider', id: p.id })}
                    aria-current={active ? 'page' : undefined}
                    className={cn(
                      'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-3 text-left text-sm transition-colors',
                      active ? 'bg-tonal-selected text-foreground' : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                    )}
                  >
                    {active && <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />}
                    <span className="min-w-0 flex-1 truncate">{p.name}</span>
                    <span className="shrink-0 text-xs text-muted-foreground">{p.hasKey ? '' : '未设置 Key'}</span>
                  </button>
                </li>
              )
            })}
          </ul>
          <button
            type="button"
            onClick={() => setSelection({ kind: 'new' })}
            aria-current={current?.kind === 'new' ? 'page' : undefined}
            className={cn(
              'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-3 text-left text-sm transition-colors',
              current?.kind === 'new'
                ? 'bg-tonal-selected text-foreground'
                : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
            )}
          >
            {current?.kind === 'new' && <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />}
            <PlusIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
            添加厂商
          </button>
        </nav>

        <div className="min-w-0 flex-1 overflow-y-auto">
          <div className="flex max-w-form flex-col gap-6 pb-6">
            {current?.kind === 'new' && (
              <ProviderForm key="new" onSaved={(p) => setSelection({ kind: 'provider', id: p.id })} />
            )}
            {provider && (
              <>
                <ProviderForm key={provider.id} provider={provider} onSaved={() => {}} />
                <ModelsSection key={`m-${provider.id}`} provider={provider} />
              </>
            )}
          </div>
        </div>
      </div>
    </section>
  )
}

// ---- provider form

function Field({ label, htmlFor, hint, children }: { label: string; htmlFor: string; hint?: React.ReactNode; children: React.ReactNode }) {
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={htmlFor} className="text-sm font-medium">
        {label}
      </label>
      {children}
      {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
    </div>
  )
}

function KeyBadge({ set }: { set: boolean }) {
  return (
    <span
      className={cn(
        'inline-flex h-(--control-xs) items-center rounded-pill px-2 text-xs font-medium',
        set ? 'bg-success-soft text-success' : 'bg-neutral-soft text-muted-foreground',
      )}
    >
      {set ? '已设置' : '未设置'}
    </span>
  )
}

function ProviderForm({ provider, onSaved }: { provider?: Provider; onSaved: (p: Provider) => void }) {
  const isNew = !provider
  const [name, setName] = useState(provider?.name ?? '')
  const [protocol, setProtocol] = useState<Protocol>(provider?.protocol ?? 'openai-chat')
  const [baseUrl, setBaseUrl] = useState(provider?.baseUrl ?? PROTOCOLS[0].defaultUrl)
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
    apiKey.trim().length > 0
  const valid = name.trim().length > 0 && /^https?:\/\/\S+$/.test(baseUrl.trim())

  useEffect(() => {
    if (!saved) return
    const t = setTimeout(() => setSaved(false), 2000)
    return () => clearTimeout(t)
  }, [saved])

  const changeProtocol = (p: Protocol) => {
    // Swap the base URL only if it is still a stock default (or empty).
    const isDefault = !baseUrl.trim() || PROTOCOLS.some((x) => x.defaultUrl === baseUrl.trim())
    if (isDefault) setBaseUrl(protocolInfo(p)?.defaultUrl ?? '')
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
        p = await api.providerCreate({ name: name.trim(), protocol, baseUrl: baseUrl.trim(), apiKey: key || null })
      } else {
        p = provider
        const patch = {
          ...(name.trim() !== provider.name && { name: name.trim() }),
          ...(protocol !== provider.protocol && { protocol }),
          ...(baseUrl.trim() !== provider.baseUrl && { baseUrl: baseUrl.trim() }),
        }
        if (Object.keys(patch).length > 0) p = await api.providerUpdate(provider.id, patch)
        if (key) p = await api.providerSetKey(provider.id, key)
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

  const ids = `pf-${provider?.id ?? 'new'}`
  return (
    <form
      className="flex flex-col gap-5 rounded-card bg-surface p-6 shadow-soft"
      onSubmit={(e) => {
        e.preventDefault()
        void save()
      }}
    >
      <h2 className="text-subtitle">{isNew ? '添加模型厂商' : provider.name}</h2>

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
          {!info && <option value={protocol}>{protocol}（M1 暂不支持）</option>}
        </select>
      </Field>

      <Field
        label="Base URL"
        htmlFor={`${ids}-url`}
        hint={info ? `默认：${info.defaultUrl}。兼容 OpenAI 的服务可填写其地址（通常以 /v1 结尾）。` : undefined}
      >
        <input
          id={`${ids}-url`}
          value={baseUrl}
          onChange={(e) => setBaseUrl(e.target.value)}
          placeholder={info?.defaultUrl}
          spellCheck={false}
          autoComplete="off"
          className={cn(inputClass, 'font-mono')}
        />
      </Field>

      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <label htmlFor={`${ids}-key`} className="text-sm font-medium">
            API Key
          </label>
          {!isNew && <KeyBadge set={provider.hasKey} />}
          {!isNew && provider.hasKey && (
            <button type="button" onClick={() => void clearKey()} className={buttonClass('dangerGhost', 'sm', 'ml-auto h-(--control-xs) px-2 text-xs')}>
              清除 Key
            </button>
          )}
        </div>
        <input
          id={`${ids}-key`}
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={!isNew && provider.hasKey ? '已设置，输入新的 Key 以替换' : (info?.keyHint ?? '')}
          autoComplete="new-password"
          spellCheck={false}
          className={cn(inputClass, 'font-mono')}
        />
        <p className="text-xs text-muted-foreground">Key 保存在 Windows 凭据管理器中，保存后不会再显示。</p>
      </div>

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
        description={provider ? `「${provider.name}」的配置、已保存的 Key 及其模型都会被删除。` : undefined}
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
    <section aria-label="模型" className="flex flex-col gap-5 rounded-card bg-surface p-6 shadow-soft">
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
