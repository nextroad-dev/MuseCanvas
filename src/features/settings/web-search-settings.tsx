import { useEffect, useRef, useState } from 'react'
import { CircleNotchIcon, PlusIcon, TrashIcon } from '@/components/icons/muse'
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
import type {
  SearchProviderInfo,
  SearchProviderKind,
} from '@/lib/contract'
import { toAppError, updateRuntimePreferences, useStore } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import { deriveSearchProviderStatus } from './settings-status'

const KIND_META: Record<SearchProviderKind, { label: string; endpoint: string; keyHint: string }> = {
  tavily: { label: 'Tavily', endpoint: 'api.tavily.com', keyHint: 'tvly-…' },
  exa: { label: 'Exa', endpoint: 'api.exa.ai', keyHint: 'exa-…' },
  brave: { label: 'Brave Search', endpoint: 'api.search.brave.com', keyHint: 'BSA…' },
}

export function WebSearchOverviewPage({
  providers,
  onAddProvider,
  onSelectProvider,
}: {
  providers: SearchProviderInfo[]
  onAddProvider: () => void
  onSelectProvider: (providerId: string) => void
}) {
  const preferences = useStore((s) => s.preferences)
  const [error, setError] = useState<string | null>(null)

  const changeDefault = async (providerId: string) => {
    setError(null)
    const updated = providerId
      ? await updateRuntimePreferences({ defaultSearchProviderId: providerId })
      : await updateRuntimePreferences({ clearDefaultSearchProvider: true })
    if (!updated) setError('无法更新，请重试。')
  }

  return (
    <div className="flex flex-1 flex-col gap-5">
      <section aria-label="检索策略">
        <PreferenceRow title="默认服务商">
          <Select
            id="default-search-provider"
            aria-label="默认搜索服务商"
            value={preferences.defaultSearchProviderId ?? ''}
            options={[
              { value: '', label: '未选择' },
              ...providers.map((sp) => ({
                value: sp.id,
                label: sp.hasKey ? sp.name : `${sp.name}（缺少密钥）`,
              })),
            ]}
            onChange={(next) => void changeDefault(next)}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-56"
          />
        </PreferenceRow>
      </section>

      {error && (
        <p role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}

      <section aria-label="搜索服务" className="flex flex-1 flex-col gap-3 border-t border-border pt-4">
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-sm font-medium text-foreground">搜索服务</h2>
          <button type="button" onClick={onAddProvider} className={buttonClass('tonal', 'sm')}>
            <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
            添加服务
          </button>
        </div>

        {providers.length === 0 ? (
          <div className="flex flex-1 items-center justify-center py-8 text-center">
            <p className="text-sm text-muted-foreground">尚未添加搜索服务</p>
          </div>
        ) : (
          <div className="flex flex-col border-t border-border">
            {providers.map((sp) => {
              const st = deriveSearchProviderStatus(sp)
              return (
                <SettingsDrillRow
                  key={sp.id}
                  data-focus-key={`search:${sp.id}`}
                  title={sp.name}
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
                  onClick={() => onSelectProvider(sp.id)}
                />
              )
            })}
          </div>
        )}
      </section>
    </div>
  )
}

export function WebSearchNewPage({
  hasExisting,
  onSaved,
  onDirtyChange,
}: {
  hasExisting: boolean
  onSaved: (provider: SearchProviderInfo) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  const [kind, setKind] = useState<SearchProviderKind>('exa')
  const [name, setName] = useState('')
  const [apiKey, setApiKey] = useState('')
  const [setDefault, setSetDefault] = useState(!hasExisting)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const dirty = name.trim().length > 0 || apiKey.trim().length > 0
  useEffect(() => {
    onDirtyChange?.(dirty)
    return () => onDirtyChange?.(false)
  }, [dirty, onDirtyChange])

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    const trimmedKey = apiKey.trim()
    if (!trimmedKey) {
      setError('请输入 API Key。')
      return
    }
    setBusy(true)
    setError(null)
    try {
      const created = await api.searchProviderCreate({
        kind,
        name: name.trim() || KIND_META[kind].label,
        apiKey: trimmedKey,
        setDefault,
      })
      setApiKey('')
      onDirtyChange?.(false)
      onSaved(created)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setBusy(false)
    }
  }

  return (
    <form className="flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
      <Field label="服务商" htmlFor="sp-kind">
        <Select
          id="sp-kind"
          value={kind}
          options={[
            { value: 'tavily', label: 'Tavily' },
            { value: 'exa', label: 'Exa' },
            { value: 'brave', label: 'Brave Search' },
          ]}
          onChange={(next) => setKind(next as SearchProviderKind)}
          variant="field"
        />
      </Field>
      <Field label="名称" htmlFor="sp-name">
        <input
          id="sp-name"
          value={name}
          maxLength={64}
          onChange={(e) => setName(e.target.value)}
          placeholder={KIND_META[kind].label}
          autoComplete="off"
          className={inputClass}
        />
      </Field>
      <Field label="API Key" htmlFor="sp-key">
        <input
          id="sp-key"
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={KIND_META[kind].keyHint}
          autoComplete="new-password"
          spellCheck={false}
          className={cn(inputClass, 'font-mono')}
        />
      </Field>
      <PreferenceRow title="设为默认">
        <Switch
          id="sp-set-default"
          checked={setDefault}
          aria-label="设为默认服务商"
          onCheckedChange={setSetDefault}
        />
      </PreferenceRow>

      {error && (
        <p role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <button type="submit" disabled={busy || !apiKey.trim()} className={buttonClass('primary', 'sm')}>
          {busy && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
          {busy ? '添加中…' : '添加'}
        </button>
      </div>
    </form>
  )
}

export function WebSearchDetailPage({
  provider,
  onUpdated,
  onDeleted,
  onDirtyChange,
}: {
  provider: SearchProviderInfo
  onUpdated: (provider: SearchProviderInfo) => void
  onDeleted: (providerId: string) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  const [name, setName] = useState(provider.name)
  const [savingName, setSavingName] = useState(false)
  const [savingKey, setSavingKey] = useState(false)
  const [testing, setTesting] = useState(false)
  const [testNotice, setTestNotice] = useState<{ ok: boolean; text: string } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [confirmTest, setConfirmTest] = useState(false)
  const keyInputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    setName(provider.name)
  }, [provider.id, provider.name])

  const dirty = name.trim() !== provider.name
  useEffect(() => {
    onDirtyChange?.(dirty)
    return () => onDirtyChange?.(false)
  }, [dirty, onDirtyChange])

  const meta = KIND_META[provider.kind]
  const st = deriveSearchProviderStatus(provider)

  const saveName = async () => {
    const trimmed = name.trim()
    if (!trimmed || trimmed === provider.name || savingName) return
    setSavingName(true)
    setError(null)
    try {
      const updated = await api.searchProviderUpdate({ id: provider.id, name: trimmed })
      onUpdated(updated)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSavingName(false)
    }
  }

  const toggleDefault = async (checked: boolean) => {
    setError(null)
    try {
      const updated = await api.searchProviderUpdate({ id: provider.id, setDefault: checked })
      onUpdated(updated)
    } catch (cause) {
      setError(toAppError(cause).message)
    }
  }

  const saveKey = async () => {
    const input = keyInputRef.current
    const val = input?.value ?? ''
    if (!val.trim()) {
      setError('请输入新的 API Key。')
      return
    }
    setSavingKey(true)
    setError(null)
    try {
      const updated = await api.searchProviderSetKey(provider.id, val)
      if (input) input.value = ''
      onUpdated(updated)
      setTestNotice(null)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSavingKey(false)
    }
  }

  const clearKey = async () => {
    setSavingKey(true)
    setError(null)
    try {
      const updated = await api.searchProviderClearKey(provider.id)
      if (keyInputRef.current) keyInputRef.current.value = ''
      onUpdated(updated)
      setTestNotice(null)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSavingKey(false)
    }
  }

  const runTest = async () => {
    setConfirmTest(false)
    if (testing || !provider.hasKey) return
    setTesting(true)
    setError(null)
    setTestNotice(null)
    try {
      const res = await api.searchProviderTest(provider.id)
      onUpdated(res.provider)
      setTestNotice({
        ok: res.status === 'ok',
        text: res.status === 'ok' ? '连接成功' : res.message || '连接失败，请检查密钥',
      })
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setTesting(false)
    }
  }

  const remove = async () => {
    setConfirmDelete(false)
    setError(null)
    try {
      await api.searchProviderDelete(provider.id)
      onDeleted(provider.id)
    } catch (cause) {
      setError(toAppError(cause).message)
    }
  }

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-4">
        <div className="flex items-center gap-2">
          <span className="text-sm font-medium text-foreground">{meta.label}</span>
          <Badge variant={st.tone === 'success' ? 'success' : st.tone === 'danger' ? 'danger' : st.tone === 'warning' ? 'warning' : 'neutral'}>
            {st.text}
          </Badge>
        </div>
        <button
          type="button"
          disabled={testing || !provider.hasKey}
          onClick={() => setConfirmTest(true)}
          className={buttonClass('tonal', 'sm')}
        >
          {testing && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
          {testing ? '测试中…' : '测试连接…'}
        </button>
      </div>

      {testNotice && (
        <p role="status" className={cn('text-xs', testNotice.ok ? 'text-success' : 'text-danger')}>
          {testNotice.text}
        </p>
      )}
      {error && (
        <p role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}

      <section className="flex flex-col gap-3">
        <div className="flex items-end gap-2">
          <div className="min-w-0 flex-1">
            <Field label="名称" htmlFor={`sp-rename-${provider.id}`}>
              <input
                id={`sp-rename-${provider.id}`}
                value={name}
                maxLength={64}
                onChange={(e) => setName(e.target.value)}
                className={inputClass}
              />
            </Field>
          </div>
          <button
            type="button"
            disabled={savingName || !name.trim() || !dirty}
            onClick={() => void saveName()}
            className={buttonClass('tonal', 'sm')}
          >
            {savingName ? '保存中…' : '保存'}
          </button>
        </div>
        <PreferenceRow title="设为默认">
          <Switch
            id={`sp-default-${provider.id}`}
            checked={provider.isDefault}
            aria-label="设为默认服务商"
            onCheckedChange={(checked) => void toggleDefault(checked)}
          />
        </PreferenceRow>
      </section>

      <section aria-label="API Key" className="flex flex-col gap-3 border-t border-border pt-4">
        <form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(e) => { e.preventDefault(); void saveKey() }}
        >
          <label className="min-w-0 flex-1 text-sm">
            <span className="mb-1 block font-medium text-foreground">API Key</span>
            <input
              ref={keyInputRef}
              id={`sp-key-${provider.id}`}
              name="apiKey"
              type="password"
              autoComplete="new-password"
              placeholder={provider.hasKey ? '已设置，输入新密钥以替换' : meta.keyHint}
              className={cn(inputClass, 'font-mono')}
            />
          </label>
          <button type="submit" disabled={savingKey} className={buttonClass('tonal', 'sm')}>
            {savingKey ? '保存中…' : '保存'}
          </button>
          {provider.hasKey && (
            <button type="button" disabled={savingKey} onClick={() => void clearKey()} className={buttonClass('ghost', 'sm')}>
              清除
            </button>
          )}
        </form>
      </section>

      <div className="flex justify-end border-t border-border pt-4">
        <button type="button" onClick={() => setConfirmDelete(true)} className={buttonClass('dangerGhost', 'sm')}>
          <TrashIcon className={iconSize.xs} aria-hidden="true" />
          删除服务
        </button>
      </div>

      <ConfirmDialog
        open={confirmTest}
        title="测试搜索连接？"
        description={`将向「${provider.name}」（${meta.endpoint}）发送 1 次测试请求，可能消耗 1 次搜索额度。`}
        confirmLabel="发送测试"
        confirmVariant="primary"
        onCancel={() => setConfirmTest(false)}
        onConfirm={() => void runTest()}
      />

      <ConfirmDialog
        open={confirmDelete}
        title="删除搜索服务？"
        description={
          provider.isDefault
            ? `将删除「${provider.name}」及其密钥，并清空默认服务商。历史来源记录会保留。`
            : `将删除「${provider.name}」及其密钥。历史来源记录会保留。`
        }
        confirmLabel="删除"
        confirmVariant="danger"
        onCancel={() => setConfirmDelete(false)}
        onConfirm={() => void remove()}
      />
    </div>
  )
}
