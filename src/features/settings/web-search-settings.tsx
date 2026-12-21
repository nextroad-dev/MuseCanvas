import { useEffect, useRef, useState } from 'react'
import { CircleNotchIcon, TrashIcon } from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { PreferenceRow } from '@/components/ui/preference-row'
import { SegmentedControl, type SegmentedOption } from '@/components/ui/segmented-control'
import { Select } from '@/components/ui/select'
import { iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type {
  FetchOverview,
  FetchProviderKind,
  FetchProviderTestPreview,
  FetchStepTarget,
  SearchProviderInfo,
  SearchProviderKind,
  WebSearchMode,
} from '@/lib/contract'
import { toAppError, updateRuntimePreferences, useStore } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import { deriveSearchProviderStatus } from './settings-status'
import { buildPipelineWithReuseToggled } from './tool-providers-settings'

const KIND_META: Record<SearchProviderKind, { label: string; endpoint: string; keyHint: string }> = {
  tavily: { label: 'Tavily', endpoint: 'api.tavily.com', keyHint: 'tvly-…' },
  exa: { label: 'Exa', endpoint: 'api.exa.ai', keyHint: 'exa-…' },
  brave: { label: 'Brave Search', endpoint: 'api.search.brave.com', keyHint: 'BSA…' },
}

const SEARCH_MODE_OPTIONS: readonly SegmentedOption<WebSearchMode>[] = [
  { value: 'off', label: '关闭' },
  { value: 'manual', label: '仅手动' },
  { value: 'model', label: '允许模型' },
]

export function WebSearchOverviewPage({
  providers,
  onOpenProviders,
}: {
  providers: SearchProviderInfo[]
  onOpenProviders: () => void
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

  const changeMode = async (webSearchMode: WebSearchMode) => {
    setError(null)
    const updated = await updateRuntimePreferences({ webSearchMode })
    if (!updated) setError('无法更新，请重试。')
  }

  return (
    <div className="flex flex-1 flex-col gap-5">
      <section aria-label="联网检索" className="settings-card flex flex-col">
        <PreferenceRow title="检索模式">
          <SegmentedControl<WebSearchMode>
            aria-label="检索模式"
            value={preferences.webSearchMode}
            onChange={(next) => void changeMode(next)}
            options={SEARCH_MODE_OPTIONS}
          />
        </PreferenceRow>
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
        <SettingsDrillRow
          data-focus-key="web-search:providers"
          title="管理提供商配置"
          status={providers.length > 0 ? `${providers.length} 个可用` : '去配置'}
          onClick={onOpenProviders}
        />
      </section>

      {error && (
        <div role="alert" className="text-xs text-danger">
          {error}
        </div>
      )}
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
        <div role="alert" className="text-xs text-danger">
          {error}
        </div>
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
  fetchOverview,
  onOverviewChange,
  onUpdated,
  onDeleted,
  onDirtyChange,
}: {
  provider: SearchProviderInfo
  fetchOverview: FetchOverview | null
  onOverviewChange: (next: FetchOverview) => void
  onUpdated: (provider: SearchProviderInfo) => void
  onDeleted: (providerId: string) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  const [name, setName] = useState(provider.name)
  const [savingName, setSavingName] = useState(false)
  const [savingKey, setSavingKey] = useState(false)
  const [savingFetchToggle, setSavingFetchToggle] = useState(false)
  const [testing, setTesting] = useState(false)
  const [testingFetch, setTestingFetch] = useState(false)
  const [testNotice, setTestNotice] = useState<{ ok: boolean; text: string } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [confirmTest, setConfirmTest] = useState(false)
  const [fetchTestPreview, setFetchTestPreview] = useState<FetchProviderTestPreview | null>(null)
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
  const supportsFetch = provider.kind === 'tavily' || provider.kind === 'exa'
  const fetchAdapterKind: FetchProviderKind | null =
    provider.kind === 'exa' ? 'exa' : provider.kind === 'tavily' ? 'tavily' : null
  const reuseCandidate = fetchOverview?.searchCandidates.find((c) => c.sourceId === provider.id)
  const fetchEnabled = Boolean(reuseCandidate?.enabledInPipeline)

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

  const toggleFetchReuse = async (checked: boolean) => {
    if (!fetchAdapterKind || savingFetchToggle) return
    setSavingFetchToggle(true)
    setError(null)
    try {
      const baseOverview = fetchOverview ?? (await api.fetchOverviewGet())
      const target: FetchStepTarget = {
        kind: 'reusedSearchProvider',
        searchProviderId: provider.id,
        adapterKind: fetchAdapterKind,
      }
      const nextSteps = buildPipelineWithReuseToggled(
        baseOverview,
        target,
        'search',
        provider.id,
        checked,
      )
      const updated = await api.fetchPipelineUpdate({
        paidFallbackPolicy: baseOverview.config.paidFallbackPolicy,
        steps: nextSteps,
      })
      onOverviewChange(updated)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSavingFetchToggle(false)
    }
  }

  const openFetchTestPreview = async () => {
    if (!fetchAdapterKind || !provider.hasKey) return
    setError(null)
    setTestNotice(null)
    try {
      const preview = await api.fetchReusedTestPreview({
        kind: 'reusedSearchProvider',
        searchProviderId: provider.id,
        adapterKind: fetchAdapterKind,
      })
      setFetchTestPreview(preview)
    } catch (cause) {
      setError(toAppError(cause).message)
    }
  }

  const runFetchTest = async () => {
    setFetchTestPreview(null)
    if (!fetchAdapterKind || testingFetch || !provider.hasKey) return
    setTestingFetch(true)
    setError(null)
    setTestNotice(null)
    try {
      const res = await api.fetchReusedTest({
        kind: 'reusedSearchProvider',
        searchProviderId: provider.id,
        adapterKind: fetchAdapterKind,
      })
      setTestNotice({
        ok: res.status === 'ok',
        text: `网页抓取：${res.message}`,
      })
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setTestingFetch(false)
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
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-sm font-medium text-foreground">{meta.label}</span>
          <Badge variant="info">搜索</Badge>
          {supportsFetch && <Badge variant="warning">抓取复用</Badge>}
          <Badge variant={st.tone === 'success' ? 'success' : st.tone === 'danger' ? 'danger' : st.tone === 'warning' ? 'warning' : 'neutral'}>
            {st.text}
          </Badge>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={testing || !provider.hasKey}
            onClick={() => setConfirmTest(true)}
            className={buttonClass('tonal', 'sm')}
          >
            {testing && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
            {testing ? '测试中…' : '测试搜索…'}
          </button>
          {supportsFetch && (
            <button
              type="button"
              disabled={testingFetch || !provider.hasKey}
              onClick={() => void openFetchTestPreview()}
              className={buttonClass('tonal', 'sm')}
            >
              {testingFetch && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
              {testingFetch ? '测试中…' : '测试抓取…'}
            </button>
          )}
        </div>
      </div>

      {testNotice && (
        <div role="status" className={cn('text-xs', testNotice.ok ? 'text-success' : 'text-danger')}>
          {testNotice.text}
        </div>
      )}
      {error && (
        <div role="alert" className="text-xs text-danger">
          {error}
        </div>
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
        <PreferenceRow title="设为默认搜索">
          <Switch
            id={`sp-default-${provider.id}`}
            checked={provider.isDefault}
            aria-label="设为默认搜索服务商"
            onCheckedChange={(checked) => void toggleDefault(checked)}
          />
        </PreferenceRow>
        {supportsFetch && (
          <PreferenceRow title="用于网页抓取">
            <Switch
              id={`sp-fetch-reuse-${provider.id}`}
              checked={fetchEnabled}
              disabled={savingFetchToggle || (!fetchEnabled && !provider.hasKey)}
              aria-label="同时用于网页抓取"
              onCheckedChange={(checked) => void toggleFetchReuse(checked)}
            />
          </PreferenceRow>
        )}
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
        open={fetchTestPreview !== null}
        title="测试网页抓取连接？"
        description={
          fetchTestPreview
            ? `将使用「${provider.name}」的共享密钥向 ${fetchTestPreview.endpoint} 发送 1 次 ${fetchTestPreview.testUrl} 提取测试。\n${fetchTestPreview.potentialCostNote}`
            : ''
        }
        confirmLabel="发送测试"
        confirmVariant="primary"
        onCancel={() => setFetchTestPreview(null)}
        onConfirm={() => void runFetchTest()}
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
