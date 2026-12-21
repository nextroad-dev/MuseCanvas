import { useEffect, useMemo, useState } from 'react'
import { CircleNotchIcon, PlusIcon } from '@/components/icons/muse'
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
  FetchCostTier,
  FetchOverview,
  FetchPipelineStep,
  FetchProviderInfo,
  FetchProviderKind,
  FetchProviderTestPreview,
  FetchReusableCandidate,
  FetchStepTarget,
  SearchProviderInfo,
  SearchProviderKind,
} from '@/lib/contract'
import { toAppError } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import {
  deriveFetchProviderStatus,
  deriveSearchProviderStatus,
  fetchCostTierLabel,
  fetchCostTierVariant,
} from './settings-status'
import { FETCH_KIND_META, resolveFetchStepMeta, sameFetchStepTarget } from './web-fetch-settings'

const COST_TIER_ORDER: Record<FetchCostTier, number> = {
  freeLocal: 0,
  freeRemote: 1,
  reusedQuota: 2,
  paidApi: 3,
}

export type UnifiedToolProviderKind =
  | 'tavily'
  | 'exa'
  | 'brave'
  | 'firecrawl'
  | 'jina'
  | 'zhipu'
  | 'unifuncs'
  | 'spider'
  | 'olostep'
  | 'parallel'
  | 'cloudflare'
  | 'crawl4ai'

const UNIFIED_PROVIDER_OPTIONS: { value: UnifiedToolProviderKind; label: string }[] = [
  { value: 'exa', label: '搜索 + 抓取 · Exa' },
  { value: 'tavily', label: '搜索 + 抓取 · Tavily' },
  { value: 'brave', label: '仅搜索 · Brave Search' },
  { value: 'firecrawl', label: '抓取 · Firecrawl' },
  { value: 'jina', label: '抓取 · Jina Reader' },
  { value: 'zhipu', label: '抓取 · 智谱 Web Reader' },
  { value: 'unifuncs', label: '抓取 · UniFuncs Web Reader' },
  { value: 'spider', label: '抓取 · Spider.cloud' },
  { value: 'olostep', label: '抓取 · Olostep' },
  { value: 'parallel', label: '抓取 · Parallel Extract' },
  { value: 'cloudflare', label: '抓取 · Cloudflare Browser Rendering' },
  { value: 'crawl4ai', label: '抓取 · Crawl4AI（自托管）' },
]

const SEARCH_KIND_META: Record<SearchProviderKind, { label: string; keyHint: string; hint: string; supportsFetch: boolean }> = {
  exa: {
    label: 'Exa',
    keyHint: 'exa-…',
    hint: '同一 API Key 可同时用于「联网检索」和「网页抓取」（仅提取 text，约 $1/千页）。',
    supportsFetch: true,
  },
  tavily: {
    label: 'Tavily',
    keyHint: 'tvly-…',
    hint: '同一 API Key 可同时用于「联网检索」和「网页抓取」（默认 basic，Agent 可按需选 advanced）。',
    supportsFetch: true,
  },
  brave: {
    label: 'Brave Search',
    keyHint: 'BSA…',
    hint: '用于「联网检索」（api.search.brave.com）。',
    supportsFetch: false,
  },
}

function isSearchBasedKind(kind: UnifiedToolProviderKind): kind is SearchProviderKind {
  return kind === 'tavily' || kind === 'exa' || kind === 'brave'
}

function isLocalUrl(raw: string): boolean {
  return /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\]|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|[^./]+(?::\d+)?(?:\/|$))/i.test(
    raw.trim(),
  )
}

export function buildPipelineWithReuseToggled(
  overview: FetchOverview,
  target: FetchStepTarget,
  stepIdPrefix: 'model' | 'search',
  sourceId: string,
  enabled: boolean,
): FetchPipelineStep[] {
  const existingIdx = overview.config.steps.findIndex((s) => sameFetchStepTarget(s.target, target))
  if (existingIdx >= 0) {
    return overview.config.steps.map((s, idx) =>
      idx === existingIdx ? { ...s, enabled } : s,
    )
  }
  if (!enabled) return overview.config.steps
  const newStep: FetchPipelineStep = {
    id: `${stepIdPrefix}-${sourceId}`,
    target,
    enabled: true,
  }
  const next = [...overview.config.steps]
  const insertAfter = next.reduce((last, step, idx) => {
    const tier = resolveFetchStepMeta(step, overview).costTier
    return COST_TIER_ORDER[tier] <= COST_TIER_ORDER.reusedQuota ? idx : last
  }, -1)
  next.splice(insertAfter + 1, 0, newStep)
  return next
}

export function ToolProvidersOverviewPage({
  searchProviders,
  fetchOverview,
  onOverviewChange,
  onOpenModelProviders,
  onAddProvider,
  onSelectSearchProvider,
  onSelectFetchProvider,
}: {
  searchProviders: SearchProviderInfo[]
  fetchOverview: FetchOverview | null
  onOverviewChange: (next: FetchOverview) => void
  onOpenModelProviders: () => void
  onAddProvider: () => void
  onSelectSearchProvider: (searchProviderId: string) => void
  onSelectFetchProvider: (fetchProviderId: string) => void
}) {
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [testingTarget, setTestingTarget] = useState<string | null>(null)
  const [testNotice, setTestNotice] = useState<{ ok: boolean; text: string } | null>(null)
  const [reusedPreview, setReusedPreview] = useState<{
    target: FetchStepTarget
    preview: FetchProviderTestPreview
  } | null>(null)

  const modelCandidates = fetchOverview?.modelCandidates ?? []
  const searchCandidates = fetchOverview?.searchCandidates ?? []
  const fetchProviders = fetchOverview?.fetchProviders ?? []
  const totalCount = modelCandidates.length + searchProviders.length + fetchProviders.length

  const toggleModelReuse = async (cand: FetchReusableCandidate, checked: boolean) => {
    if (!fetchOverview || saving) return
    const target: FetchStepTarget = {
      kind: 'reusedModelProvider',
      providerId: cand.sourceId,
      adapterKind: cand.adapterKind,
    }
    const nextSteps = buildPipelineWithReuseToggled(fetchOverview, target, 'model', cand.sourceId, checked)
    setSaving(true)
    setError(null)
    try {
      const updated = await api.fetchPipelineUpdate({
        paidFallbackPolicy: fetchOverview.config.paidFallbackPolicy,
        steps: nextSteps,
      })
      onOverviewChange(updated)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSaving(false)
    }
  }

  const previewModelTest = async (cand: FetchReusableCandidate) => {
    const target: FetchStepTarget = {
      kind: 'reusedModelProvider',
      providerId: cand.sourceId,
      adapterKind: cand.adapterKind,
    }
    setError(null)
    setTestNotice(null)
    try {
      const preview = await api.fetchReusedTestPreview(target)
      setReusedPreview({ target, preview })
    } catch (cause) {
      setError(toAppError(cause).message)
    }
  }

  const runReusedTest = async () => {
    const pending = reusedPreview
    setReusedPreview(null)
    if (!pending) return
    const key = pending.target.kind === 'reusedModelProvider' ? pending.target.providerId : ''
    setTestingTarget(key)
    setError(null)
    setTestNotice(null)
    try {
      const res = await api.fetchReusedTest(pending.target)
      setTestNotice({
        ok: res.status === 'ok',
        text: `${pending.preview.providerName}：${res.message}`,
      })
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setTestingTarget(null)
    }
  }

  if (totalCount === 0) {
    return (
      <div className="flex w-full flex-1 flex-col items-center justify-center gap-3 text-center">
        <span className="text-sm text-muted-foreground">尚未添加提供商</span>
        <button type="button" onClick={onAddProvider} className={buttonClass('primary', 'sm')}>
          <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          添加提供商
        </button>
      </div>
    )
  }

  return (
    <div className="flex flex-1 flex-col gap-4">
      <div className="flex items-center justify-between gap-2">
        <button type="button" onClick={onOpenModelProviders} className={buttonClass('ghost', 'sm')}>
          管理模型厂商
        </button>
        <button type="button" onClick={onAddProvider} className={buttonClass('tonal', 'sm')}>
          <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          添加提供商
        </button>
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

      <div className="flex flex-col border-t border-border">
        {/* 搜索 + 抓取混合提供商（Tavily / Exa / Brave） */}
        {searchProviders.map((sp) => {
          const st = deriveSearchProviderStatus(sp)
          const reuseCand = searchCandidates.find((c) => c.sourceId === sp.id)
          const supportsFetch = sp.kind === 'tavily' || sp.kind === 'exa'
          return (
            <SettingsDrillRow
              key={`sp:${sp.id}`}
              data-focus-key={`search:${sp.id}`}
              title={sp.name}
              status={
                <span className="inline-flex flex-wrap items-center justify-end gap-1.5">
                  <Badge variant="info">搜索</Badge>
                  {supportsFetch && (
                    <Badge variant={reuseCand?.enabledInPipeline ? 'success' : 'neutral'}>
                      {reuseCand?.enabledInPipeline ? '抓取已启用' : '支持抓取'}
                    </Badge>
                  )}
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
                </span>
              }
              onClick={() => onSelectSearchProvider(sp.id)}
            />
          )
        })}

        {/* 独立抓取提供商（Firecrawl / Jina / Cloudflare / Crawl4AI / 智谱 / UniFuncs / Spider / Olostep / Parallel） */}
        {fetchProviders.map((fp) => {
          const st = deriveFetchProviderStatus(fp)
          return (
            <SettingsDrillRow
              key={`fp:${fp.id}`}
              data-focus-key={`fetch:${fp.id}`}
              title={fp.name}
              status={
                <span className="inline-flex flex-wrap items-center justify-end gap-1.5">
                  <Badge variant="neutral">抓取</Badge>
                  <Badge variant={fetchCostTierVariant(fp.costTier)}>
                    {fetchCostTierLabel(fp.costTier)}
                  </Badge>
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
                </span>
              }
              onClick={() => onSelectFetchProvider(fp.id)}
            />
          )
        })}

        {/* 来自「模型厂商」的可复用接入提供商（如智谱 AI） */}
        {modelCandidates.map((cand) => (
          <div
            key={`model:${cand.sourceId}`}
            className="flex items-center justify-between gap-3 border-b border-border py-3 last:border-b-0"
          >
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
              <span className="truncate text-sm font-medium text-foreground">
                {cand.sourceName}
              </span>
              <Badge variant="accent">模型复用</Badge>
              <Badge variant="neutral">抓取</Badge>
              <Badge variant="warning">复用额度</Badge>
              {cand.unavailableReason && <Badge variant="warning">{cand.unavailableReason}</Badge>}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <button
                type="button"
                disabled={!cand.available || testingTarget === cand.sourceId}
                onClick={() => void previewModelTest(cand)}
                className={buttonClass('ghost', 'sm')}
              >
                {testingTarget === cand.sourceId && (
                  <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />
                )}
                测试
              </button>
              <Switch
                id={`reuse-model-${cand.sourceId}`}
                checked={cand.enabledInPipeline}
                disabled={saving || (!cand.enabledInPipeline && !cand.available)}
                aria-label={`复用 ${cand.sourceName} 抓取网页`}
                onCheckedChange={(checked) => void toggleModelReuse(cand, checked)}
              />
            </div>
          </div>
        ))}
      </div>

      <ConfirmDialog
        open={reusedPreview !== null}
        title="测试复用抓取连接？"
        description={
          reusedPreview
            ? `将向「${reusedPreview.preview.providerName}」（${reusedPreview.preview.endpoint}）发送 1 次 ${reusedPreview.preview.testUrl} 抓取测试。\n${reusedPreview.preview.potentialCostNote}`
            : ''
        }
        confirmLabel="发送测试"
        confirmVariant="primary"
        onCancel={() => setReusedPreview(null)}
        onConfirm={() => void runReusedTest()}
      />
    </div>
  )
}

export function ToolProviderNewPage({
  hasExistingSearch,
  fetchOverview,
  onSavedSearch,
  onSavedFetch,
  onDirtyChange,
}: {
  hasExistingSearch: boolean
  fetchOverview: FetchOverview | null
  onSavedSearch: (provider: SearchProviderInfo) => void
  onSavedFetch: (provider: FetchProviderInfo) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  const [kind, setKind] = useState<UnifiedToolProviderKind>('exa')
  const [name, setName] = useState('')
  const [apiKey, setApiKey] = useState('')
  const [baseUrl, setBaseUrl] = useState('')
  const [accountId, setAccountId] = useState('')
  const [authOptional, setAuthOptional] = useState(false)
  const [setDefaultSearch, setSetDefaultSearch] = useState(!hasExistingSearch)
  const [addToFetchPipeline, setAddToFetchPipeline] = useState(true)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const searchMode = isSearchBasedKind(kind)
  const searchMeta = searchMode ? SEARCH_KIND_META[kind] : null
  const fetchMeta = !searchMode ? FETCH_KIND_META[kind] : null

  const canToggleOptionalAuth = useMemo(() => {
    if (searchMode || !fetchMeta) return false
    if (fetchMeta.allowsOptionalAuth) return true
    if (kind === 'firecrawl' && isLocalUrl(baseUrl)) return true
    return false
  }, [searchMode, fetchMeta, kind, baseUrl])

  const effectiveOptionalAuth = canToggleOptionalAuth && authOptional

  const dirty =
    name.trim().length > 0 ||
    apiKey.trim().length > 0 ||
    baseUrl.trim().length > 0 ||
    accountId.trim().length > 0

  useEffect(() => {
    onDirtyChange?.(dirty)
    return () => onDirtyChange?.(false)
  }, [dirty, onDirtyChange])

  const handleKindChange = (next: UnifiedToolProviderKind) => {
    setKind(next)
    setError(null)
    if (isSearchBasedKind(next)) {
      setAuthOptional(false)
      setBaseUrl('')
      setAccountId('')
      setAddToFetchPipeline(SEARCH_KIND_META[next].supportsFetch)
      return
    }
    const fm = FETCH_KIND_META[next]
    setAuthOptional(next === 'jina' || next === 'crawl4ai')
    setAddToFetchPipeline(true)
    if (next === 'crawl4ai' && !baseUrl.trim()) {
      setBaseUrl('http://localhost:11235')
    } else if (!fm.supportsBaseUrl) {
      setBaseUrl('')
    }
    if (!fm.requiresAccountId) {
      setAccountId('')
    }
  }

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (searchMode) {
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
          name: name.trim() || SEARCH_KIND_META[kind].label,
          apiKey: trimmedKey,
          setDefault: setDefaultSearch,
        })
        if (SEARCH_KIND_META[kind].supportsFetch && addToFetchPipeline) {
          const latestOverview = fetchOverview ?? (await api.fetchOverviewGet())
          const adapterKind: FetchProviderKind = kind === 'exa' ? 'exa' : 'tavily'
          const nextSteps = buildPipelineWithReuseToggled(
            latestOverview,
            { kind: 'reusedSearchProvider', searchProviderId: created.id, adapterKind },
            'search',
            created.id,
            true,
          )
          await api.fetchPipelineUpdate({
            paidFallbackPolicy: latestOverview.config.paidFallbackPolicy,
            steps: nextSteps,
          })
        }
        setApiKey('')
        onDirtyChange?.(false)
        onSavedSearch(created)
      } catch (cause) {
        setError(toAppError(cause).message)
      } finally {
        setBusy(false)
      }
      return
    }

    if (!fetchMeta) return
    if (fetchMeta.requiresBaseUrl && !baseUrl.trim()) {
      setError('请填写服务地址 (Base URL)。')
      return
    }
    if (fetchMeta.requiresAccountId && !accountId.trim()) {
      setError('请填写 Cloudflare Account ID。')
      return
    }
    if (!effectiveOptionalAuth && !apiKey.trim()) {
      setError(`请输入 ${fetchMeta.keyLabel}。`)
      return
    }
    setBusy(true)
    setError(null)
    try {
      const created = await api.fetchProviderCreate({
        kind,
        name: name.trim() || fetchMeta.label,
        apiKey: apiKey.trim() || null,
        baseUrl: fetchMeta.supportsBaseUrl ? baseUrl.trim() || null : null,
        accountId: fetchMeta.requiresAccountId ? accountId.trim() || null : null,
        authOptional: effectiveOptionalAuth,
        addToPipeline: addToFetchPipeline,
      })
      setApiKey('')
      onDirtyChange?.(false)
      onSavedFetch(created)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setBusy(false)
    }
  }

  const keyLabel = searchMode ? 'API Key' : (fetchMeta?.keyLabel ?? 'API Key')
  const keyHint = searchMode ? (searchMeta?.keyHint ?? '') : (fetchMeta?.keyHint ?? '')
  const defaultPlaceholder = searchMode ? (searchMeta?.label ?? '') : (fetchMeta?.label ?? '')

  return (
    <form className="flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
      <Field label="提供商" htmlFor="tp-kind">
        <Select
          id="tp-kind"
          value={kind}
          options={UNIFIED_PROVIDER_OPTIONS}
          onChange={(next) => handleKindChange(next as UnifiedToolProviderKind)}
          variant="field"
        />
      </Field>

      <div className="rounded-control bg-tonal px-3 py-2 text-xs text-muted-foreground">
        {searchMode
          ? searchMeta?.hint
          : `端点：${fetchMeta?.endpointHint} · ${fetchMeta?.costHint}`}
      </div>

      <Field label="名称" htmlFor="tp-name">
        <input
          id="tp-name"
          value={name}
          maxLength={64}
          onChange={(e) => setName(e.target.value)}
          placeholder={defaultPlaceholder}
          autoComplete="off"
          className={inputClass}
        />
      </Field>

      {!searchMode && fetchMeta?.supportsBaseUrl && (
        <Field
          label={fetchMeta.requiresBaseUrl ? '服务地址 (Base URL)' : '自定义地址（可选，用于自托管）'}
          htmlFor="tp-base-url"
        >
          <input
            id="tp-base-url"
            value={baseUrl}
            maxLength={512}
            onChange={(e) => setBaseUrl(e.target.value)}
            placeholder={fetchMeta.baseUrlPlaceholder}
            autoComplete="off"
            spellCheck={false}
            className={cn(inputClass, 'font-mono')}
          />
        </Field>
      )}

      {!searchMode && fetchMeta?.requiresAccountId && (
        <Field label="Cloudflare Account ID" htmlFor="tp-account-id">
          <input
            id="tp-account-id"
            value={accountId}
            maxLength={64}
            onChange={(e) => setAccountId(e.target.value)}
            placeholder="例如 1a2b3c4d5e6f…"
            autoComplete="off"
            spellCheck={false}
            className={cn(inputClass, 'font-mono')}
          />
        </Field>
      )}

      {canToggleOptionalAuth && (
        <PreferenceRow title="允许无密钥模式">
          <Switch
            id="tp-auth-optional"
            checked={authOptional}
            aria-label="允许无密钥模式"
            onCheckedChange={setAuthOptional}
          />
        </PreferenceRow>
      )}

      <Field label={keyLabel} htmlFor="tp-key">
        <input
          id="tp-key"
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={effectiveOptionalAuth ? `${keyHint}（可留空）` : keyHint}
          autoComplete="new-password"
          spellCheck={false}
          className={cn(inputClass, 'font-mono')}
        />
      </Field>

      {searchMode && (
        <PreferenceRow title="设为默认搜索服务商">
          <Switch
            id="tp-default-search"
            checked={setDefaultSearch}
            aria-label="设为默认搜索服务商"
            onCheckedChange={setSetDefaultSearch}
          />
        </PreferenceRow>
      )}

      {(!searchMode || searchMeta?.supportsFetch) && (
        <PreferenceRow title="加入网页抓取顺序">
          <Switch
            id="tp-add-fetch"
            checked={addToFetchPipeline}
            aria-label="加入网页抓取顺序"
            onCheckedChange={setAddToFetchPipeline}
          />
        </PreferenceRow>
      )}

      {error && (
        <div role="alert" className="text-xs text-danger">
          {error}
        </div>
      )}

      <div className="flex justify-end gap-2">
        <button
          type="submit"
          disabled={busy || (!effectiveOptionalAuth && !apiKey.trim())}
          className={buttonClass('primary', 'sm')}
        >
          {busy && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
          {busy ? '添加中…' : '添加'}
        </button>
      </div>
    </form>
  )
}
