import { useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowDownIcon,
  ArrowsDownUpIcon,
  ArrowUpIcon,
  CircleNotchIcon,
  TrashIcon,
  XIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { PreferenceRow } from '@/components/ui/preference-row'
import { Select } from '@/components/ui/select'
import { controlSquare, iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type {
  FetchCostTier,
  FetchOverview,
  FetchPaidFallbackPolicy,
  FetchPipelineStep,
  FetchProviderInfo,
  FetchProviderKind,
  FetchProviderTestPreview,
  FetchStepTarget,
} from '@/lib/contract'
import { toAppError } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import {
  deriveFetchProviderStatus,
  fetchCostTierLabel,
  fetchCostTierVariant,
} from './settings-status'

export interface FetchKindMeta {
  label: string
  group: 'AI 原生' | '国内直连' | '边缘渲染' | '自托管'
  endpointHint: string
  keyHint: string
  keyLabel: string
  supportsBaseUrl?: boolean
  requiresBaseUrl?: boolean
  baseUrlPlaceholder?: string
  requiresAccountId?: boolean
  allowsOptionalAuth?: boolean
  costHint: string
}

export const FETCH_KIND_META: Record<FetchProviderKind, FetchKindMeta> = {
  firecrawl: {
    label: 'Firecrawl',
    group: 'AI 原生',
    endpointHint: 'api.firecrawl.dev/v2/scrape',
    keyHint: 'fc-…',
    keyLabel: 'API Key',
    supportsBaseUrl: true,
    baseUrlPlaceholder: '留空使用官方云端，或填自托管地址如 http://localhost:3002',
    costHint: '免费 1,000 credits/月；填本机自托管地址自动识别为免费本地。',
  },
  jina: {
    label: 'Jina Reader',
    group: 'AI 原生',
    endpointHint: 'r.jina.ai',
    keyHint: 'jina_…',
    keyLabel: 'API Key（可选）',
    allowsOptionalAuth: true,
    costHint: '支持无密钥免费模式（20 RPM/IP）；免费 Key 含 10M tokens（仅限非商用 CC-BY-NC）。',
  },
  tavily: {
    label: 'Tavily Extract',
    group: 'AI 原生',
    endpointHint: 'api.tavily.com/extract',
    keyHint: 'tvly-…',
    keyLabel: 'API Key',
    costHint: '默认 basic（5 页 = 1 credit），Agent 可按需传 extractDepth="advanced"（5 页 = 2 credits）。',
  },
  exa: {
    label: 'Exa Contents',
    group: 'AI 原生',
    endpointHint: 'api.exa.ai/contents',
    keyHint: 'exa-…',
    keyLabel: 'API Key',
    costHint: '仅提取 text（约 $1/千页）。',
  },
  spider: {
    label: 'Spider.cloud',
    group: 'AI 原生',
    endpointHint: 'api.spider.cloud/scrape',
    keyHint: 'sk-…',
    keyLabel: 'API Key',
    costHint: 'Rust 引擎按量计费（$5 起充值且余额永不过期）。',
  },
  olostep: {
    label: 'Olostep',
    group: 'AI 原生',
    endpointHint: 'api.olostep.com/v1/scrapes',
    keyHint: 'olostep_…',
    keyLabel: 'API Key',
    costHint: '试用 500 次成功请求，内置住宅代理与 JS 渲染。',
  },
  parallel: {
    label: 'Parallel Extract',
    group: 'AI 原生',
    endpointHint: 'api.parallel.ai/v1/extract',
    keyHint: 'par_…',
    keyLabel: 'API Key',
    costHint: '支持网页与 PDF 转 Markdown，按请求计费。',
  },
  zhipu: {
    label: '智谱 Web Reader',
    group: '国内直连',
    endpointHint: 'open.bigmodel.cn/api/paas/v4/reader',
    keyHint: 'zhipu-api-key…',
    keyLabel: 'API Key',
    costHint: '国内直连，支持网页与文档解析。',
  },
  unifuncs: {
    label: 'UniFuncs Web Reader',
    group: '国内直连',
    endpointHint: 'api.unifuncs.com/api/web-reader/read',
    keyHint: 'sk-…',
    keyLabel: 'API Key',
    costHint: '国内直连，约 ¥0.06/次（缓存命中 ¥0.012/次）。',
  },
  cloudflare: {
    label: 'Cloudflare Browser Rendering',
    group: '边缘渲染',
    endpointHint: 'api.cloudflare.com/.../browser-run/markdown',
    keyHint: 'Cloudflare API Token',
    keyLabel: 'API Token',
    requiresAccountId: true,
    costHint: '每日 10 分钟免费浏览器时长，超额按 $0.09/小时计费（保守归入独立付费档位；需 Browser Run - Edit 权限）。',
  },
  crawl4ai: {
    label: 'Crawl4AI（自托管）',
    group: '自托管',
    endpointHint: '{Base URL}/md',
    keyHint: 'CRAWL4AI_API_TOKEN（可选）',
    keyLabel: 'API Token（可选）',
    supportsBaseUrl: true,
    requiresBaseUrl: true,
    baseUrlPlaceholder: 'http://localhost:11235',
    allowsOptionalAuth: true,
    costHint: '开源自托管 Playwright 服务；填本机/局域网地址归为免费本地。',
  },
}

const FETCH_KIND_OPTIONS: { value: FetchProviderKind; label: string }[] = [
  { value: 'firecrawl', label: 'AI 原生 · Firecrawl' },
  { value: 'jina', label: 'AI 原生 · Jina Reader' },
  { value: 'tavily', label: 'AI 原生 · Tavily Extract' },
  { value: 'exa', label: 'AI 原生 · Exa Contents' },
  { value: 'spider', label: 'AI 原生 · Spider.cloud' },
  { value: 'olostep', label: 'AI 原生 · Olostep' },
  { value: 'parallel', label: 'AI 原生 · Parallel Extract' },
  { value: 'zhipu', label: '国内直连 · 智谱 Web Reader' },
  { value: 'unifuncs', label: '国内直连 · UniFuncs Web Reader' },
  { value: 'cloudflare', label: '边缘渲染 · Cloudflare Browser Rendering' },
  { value: 'crawl4ai', label: '自托管 · Crawl4AI' },
]

const COST_TIER_ORDER: Record<FetchCostTier, number> = {
  freeLocal: 0,
  freeRemote: 1,
  reusedQuota: 2,
  paidApi: 3,
}

function isLocalUrl(raw: string): boolean {
  return /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\]|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|[^./]+(?::\d+)?(?:\/|$))/i.test(
    raw.trim(),
  )
}

export function sameFetchStepTarget(a: FetchStepTarget, b: FetchStepTarget): boolean {
  if (a.kind !== b.kind) return false
  switch (a.kind) {
    case 'localHttp':
    case 'localBrowser':
      return true
    case 'reusedModelProvider':
      return b.kind === 'reusedModelProvider' && a.providerId === b.providerId && a.adapterKind === b.adapterKind
    case 'reusedSearchProvider':
      return b.kind === 'reusedSearchProvider' && a.searchProviderId === b.searchProviderId && a.adapterKind === b.adapterKind
    case 'fetchProvider':
      return b.kind === 'fetchProvider' && a.fetchProviderId === b.fetchProviderId
  }
}

export interface ResolvedStepMeta {
  title: string
  sourceLabel: string
  costTier: FetchCostTier
  warning: string | null
  removable: boolean
}

export function resolveFetchStepMeta(step: FetchPipelineStep, overview: FetchOverview): ResolvedStepMeta {
  switch (step.target.kind) {
    case 'localHttp':
      return {
        title: '本地静态抓取',
        sourceLabel: '本地',
        costTier: 'freeLocal',
        warning: null,
        removable: false,
      }
    case 'localBrowser':
      return {
        title: '本地内部浏览器',
        sourceLabel: '本地',
        costTier: 'freeLocal',
        warning: null,
        removable: false,
      }
    case 'reusedModelProvider': {
      const target = step.target
      const cand = overview.modelCandidates.find((c) => c.sourceId === target.providerId)
      return {
        title: cand ? `${cand.sourceName} · ${FETCH_KIND_META[target.adapterKind].label}` : FETCH_KIND_META[target.adapterKind].label,
        sourceLabel: '模型复用',
        costTier: 'reusedQuota',
        warning: cand ? cand.unavailableReason : '原模型厂商已删除',
        removable: true,
      }
    }
    case 'reusedSearchProvider': {
      const target = step.target
      const cand = overview.searchCandidates.find((c) => c.sourceId === target.searchProviderId)
      return {
        title: cand ? `${cand.sourceName} · ${FETCH_KIND_META[target.adapterKind].label}` : FETCH_KIND_META[target.adapterKind].label,
        sourceLabel: '搜索 · 抓取共享',
        costTier: 'reusedQuota',
        warning: cand ? cand.unavailableReason : '原提供商已删除',
        removable: true,
      }
    }
    case 'fetchProvider': {
      const target = step.target
      const fp = overview.fetchProviders.find((f) => f.id === target.fetchProviderId)
      if (!fp) {
        return {
          title: '已删除的提供商',
          sourceLabel: '独立抓取',
          costTier: 'paidApi',
          warning: '该服务已删除',
          removable: true,
        }
      }
      return {
        title: fp.name,
        sourceLabel: '独立抓取',
        costTier: fp.costTier,
        warning: !fp.hasKey && !fp.authOptional ? '缺少密钥' : null,
        removable: true,
      }
    }
  }
}

export function WebFetchOverviewPage({
  overview,
  onOverviewChange,
  onOpenProviders,
}: {
  overview: FetchOverview | null
  onOverviewChange: (next: FetchOverview) => void
  onOpenProviders: () => void
}) {
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const commitPipeline = async (nextSteps: FetchPipelineStep[], nextPolicy?: FetchPaidFallbackPolicy) => {
    if (!overview || saving) return
    setSaving(true)
    setError(null)
    try {
      const updated = await api.fetchPipelineUpdate({
        paidFallbackPolicy: nextPolicy ?? overview.config.paidFallbackPolicy,
        steps: nextSteps,
      })
      onOverviewChange(updated)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSaving(false)
    }
  }

  const moveStep = (index: number, delta: -1 | 1) => {
    if (!overview) return
    const nextIdx = index + delta
    if (nextIdx < 0 || nextIdx >= overview.config.steps.length) return
    const next = [...overview.config.steps]
    const [item] = next.splice(index, 1)
    next.splice(nextIdx, 0, item)
    void commitPipeline(next)
  }

  const toggleStep = (index: number, enabled: boolean) => {
    if (!overview) return
    const next = overview.config.steps.map((s, idx) => (idx === index ? { ...s, enabled } : s))
    void commitPipeline(next)
  }

  const removeStep = (index: number) => {
    if (!overview) return
    const next = overview.config.steps.filter((_, idx) => idx !== index)
    void commitPipeline(next)
  }

  const sortStepsByCost = () => {
    if (!overview) return
    const indexed = overview.config.steps.map((step, idx) => ({
      step,
      idx,
      rank: COST_TIER_ORDER[resolveFetchStepMeta(step, overview).costTier],
    }))
    indexed.sort((a, b) => a.rank - b.rank || a.idx - b.idx)
    void commitPipeline(indexed.map((x) => x.step))
  }

  if (!overview) {
    return (
      <div className="flex flex-1 items-center justify-center py-8 text-sm text-muted-foreground">
        正在加载网页抓取配置…
      </div>
    )
  }

  return (
    <div className="flex flex-1 flex-col gap-5">
      <section aria-label="抓取策略" className="settings-card flex flex-col">
        <PreferenceRow title="付费与云端回退策略">
          <Select
            id="fetch-paid-policy"
            aria-label="付费与云端回退策略"
            value={overview.config.paidFallbackPolicy}
            options={[
              { value: 'askBeforePaid', label: '付费/云端前询问确认' },
              { value: 'autoFallback', label: '按顺序自动回退' },
              { value: 'localOnly', label: '仅使用免费本地' },
            ]}
            onChange={(next) =>
              void commitPipeline(overview.config.steps, next as FetchPaidFallbackPolicy)
            }
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-56"
          />
        </PreferenceRow>
        <SettingsDrillRow
          data-focus-key="web-fetch:providers"
          title="管理提供商配置"
          status={`${overview.fetchProviders.length + overview.modelCandidates.length + overview.searchCandidates.length} 项`}
          onClick={onOpenProviders}
        />
      </section>

      {error && (
        <div role="alert" className="text-xs text-danger">
          {error}
        </div>
      )}

      <section aria-label="自定义抓取顺序" className="flex flex-col gap-3 border-t border-border pt-4">
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-sm font-medium text-foreground">自定义抓取顺序</h2>
          <button
            type="button"
            disabled={saving || overview.config.steps.length < 2}
            onClick={sortStepsByCost}
            className={buttonClass('tonal', 'sm')}
          >
            <ArrowsDownUpIcon className={iconSize.xs} aria-hidden="true" />
            按费用排序
          </button>
        </div>

        <div className="flex flex-col divide-y divide-border rounded-control border border-border bg-surface/50">
          {overview.config.steps.map((step, index) => {
            const meta = resolveFetchStepMeta(step, overview)
            const blockedByLocalOnly =
              overview.config.paidFallbackPolicy === 'localOnly' && meta.costTier !== 'freeLocal'
            return (
              <div
                key={step.id}
                className={cn(
                  'flex items-center justify-between gap-3 px-3.5 py-2.5',
                  (!step.enabled || blockedByLocalOnly) && 'opacity-65',
                )}
              >
                <div className="flex min-w-0 flex-1 items-center gap-2.5">
                  <span className="w-4 shrink-0 text-center text-xs font-medium text-muted-foreground tabular-nums">
                    {index + 1}
                  </span>
                  <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                    <span className="truncate text-sm font-medium text-foreground">
                      {meta.title}
                    </span>
                    <Badge variant="neutral">{meta.sourceLabel}</Badge>
                    <Badge variant={fetchCostTierVariant(meta.costTier)}>
                      {fetchCostTierLabel(meta.costTier)}
                    </Badge>
                    {meta.warning && <Badge variant="warning">{meta.warning}</Badge>}
                    {!meta.warning && blockedByLocalOnly && <Badge variant="neutral">已暂停</Badge>}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    disabled={saving || index === 0}
                    onClick={() => moveStep(index, -1)}
                    aria-label={`将 ${meta.title} 上移`}
                    title="上移"
                    className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
                  >
                    <ArrowUpIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    disabled={saving || index === overview.config.steps.length - 1}
                    onClick={() => moveStep(index, 1)}
                    aria-label={`将 ${meta.title} 下移`}
                    title="下移"
                    className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
                  >
                    <ArrowDownIcon className={iconSize.xs} aria-hidden="true" />
                  </button>
                  {meta.removable && (
                    <button
                      type="button"
                      disabled={saving}
                      onClick={() => removeStep(index)}
                      aria-label={`从抓取顺序移除 ${meta.title}`}
                      title="移出顺序"
                      className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
                    >
                      <XIcon className={iconSize.xs} aria-hidden="true" />
                    </button>
                  )}
                  <div className="pl-1">
                    <Switch
                      id={`fetch-step-toggle-${step.id}`}
                      checked={step.enabled}
                      disabled={saving}
                      aria-label={`启用 ${meta.title}`}
                      onCheckedChange={(checked) => toggleStep(index, checked)}
                    />
                  </div>
                </div>
              </div>
            )
          })}
        </div>
      </section>
    </div>
  )
}

export function WebFetchNewPage({
  onSaved,
  onDirtyChange,
}: {
  onSaved: (provider: FetchProviderInfo) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  const [kind, setKind] = useState<FetchProviderKind>('firecrawl')
  const [name, setName] = useState('')
  const [apiKey, setApiKey] = useState('')
  const [baseUrl, setBaseUrl] = useState('')
  const [accountId, setAccountId] = useState('')
  const [authOptional, setAuthOptional] = useState(false)
  const [addToPipeline, setAddToPipeline] = useState(true)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const meta = FETCH_KIND_META[kind]
  const canToggleOptionalAuth = useMemo(() => {
    if (meta.allowsOptionalAuth) return true
    if (kind === 'firecrawl' && isLocalUrl(baseUrl)) return true
    return false
  }, [kind, meta.allowsOptionalAuth, baseUrl])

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

  const handleKindChange = (next: FetchProviderKind) => {
    setKind(next)
    setError(null)
    setAuthOptional(next === 'jina' || next === 'crawl4ai')
    if (next === 'crawl4ai' && !baseUrl.trim()) {
      setBaseUrl('http://localhost:11235')
    } else if (!FETCH_KIND_META[next].supportsBaseUrl) {
      setBaseUrl('')
    }
    if (!FETCH_KIND_META[next].requiresAccountId) {
      setAccountId('')
    }
  }

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (meta.requiresBaseUrl && !baseUrl.trim()) {
      setError('请填写服务地址 (Base URL)。')
      return
    }
    if (meta.requiresAccountId && !accountId.trim()) {
      setError('请填写 Cloudflare Account ID。')
      return
    }
    if (!effectiveOptionalAuth && !apiKey.trim()) {
      setError(`请输入 ${meta.keyLabel}。`)
      return
    }
    setBusy(true)
    setError(null)
    try {
      const created = await api.fetchProviderCreate({
        kind,
        name: name.trim() || meta.label,
        apiKey: apiKey.trim() || null,
        baseUrl: meta.supportsBaseUrl ? baseUrl.trim() || null : null,
        accountId: meta.requiresAccountId ? accountId.trim() || null : null,
        authOptional: effectiveOptionalAuth,
        addToPipeline,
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
      <Field label="检索提供商类型" htmlFor="fp-kind">
        <Select
          id="fp-kind"
          value={kind}
          options={FETCH_KIND_OPTIONS}
          onChange={(next) => handleKindChange(next as FetchProviderKind)}
          variant="field"
        />
      </Field>

      <div className="rounded-control bg-tonal px-3 py-2 text-xs text-muted-foreground">
        端点：{meta.endpointHint} · {meta.costHint}
      </div>

      <Field label="显示名称" htmlFor="fp-name">
        <input
          id="fp-name"
          value={name}
          maxLength={64}
          onChange={(e) => setName(e.target.value)}
          placeholder={meta.label}
          autoComplete="off"
          className={inputClass}
        />
      </Field>

      {meta.supportsBaseUrl && (
        <Field label={meta.requiresBaseUrl ? '服务地址 (Base URL)' : '自定义地址（可选，用于自托管）'} htmlFor="fp-base-url">
          <input
            id="fp-base-url"
            value={baseUrl}
            maxLength={512}
            onChange={(e) => setBaseUrl(e.target.value)}
            placeholder={meta.baseUrlPlaceholder}
            autoComplete="off"
            spellCheck={false}
            className={cn(inputClass, 'font-mono')}
          />
        </Field>
      )}

      {meta.requiresAccountId && (
        <Field label="Cloudflare Account ID" htmlFor="fp-account-id">
          <input
            id="fp-account-id"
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
            id="fp-auth-optional"
            checked={authOptional}
            aria-label="允许无密钥模式"
            onCheckedChange={setAuthOptional}
          />
        </PreferenceRow>
      )}

      <Field label={meta.keyLabel} htmlFor="fp-key">
        <input
          id="fp-key"
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={effectiveOptionalAuth ? `${meta.keyHint}（可留空）` : meta.keyHint}
          autoComplete="new-password"
          spellCheck={false}
          className={cn(inputClass, 'font-mono')}
        />
      </Field>

      <PreferenceRow title="创建后加入自定义抓取顺序">
        <Switch
          id="fp-add-pipeline"
          checked={addToPipeline}
          aria-label="创建后加入自定义抓取顺序"
          onCheckedChange={setAddToPipeline}
        />
      </PreferenceRow>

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

export function WebFetchDetailPage({
  provider,
  onUpdated,
  onDeleted,
  onDirtyChange,
}: {
  provider: FetchProviderInfo
  onUpdated: (provider: FetchProviderInfo) => void
  onDeleted: (providerId: string) => void
  onDirtyChange?: (dirty: boolean) => void
}) {
  const meta = FETCH_KIND_META[provider.kind]
  const [name, setName] = useState(provider.name)
  const [baseUrl, setBaseUrl] = useState(provider.baseUrl ?? '')
  const [accountId, setAccountId] = useState(provider.accountId ?? '')
  const [authOptional, setAuthOptional] = useState(provider.authOptional)
  const [savingMeta, setSavingMeta] = useState(false)
  const [savingKey, setSavingKey] = useState(false)
  const [testing, setTesting] = useState(false)
  const [testNotice, setTestNotice] = useState<{ ok: boolean; text: string } | null>(null)
  const [testPreview, setTestPreview] = useState<FetchProviderTestPreview | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const keyInputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    setName(provider.name)
    setBaseUrl(provider.baseUrl ?? '')
    setAccountId(provider.accountId ?? '')
    setAuthOptional(provider.authOptional)
  }, [provider.id, provider.name, provider.baseUrl, provider.accountId, provider.authOptional])

  const canToggleOptionalAuth =
    Boolean(meta.allowsOptionalAuth) || (provider.kind === 'firecrawl' && isLocalUrl(baseUrl))

  const dirty =
    name.trim() !== provider.name ||
    baseUrl.trim() !== (provider.baseUrl ?? '') ||
    accountId.trim() !== (provider.accountId ?? '') ||
    authOptional !== provider.authOptional

  useEffect(() => {
    onDirtyChange?.(dirty)
    return () => onDirtyChange?.(false)
  }, [dirty, onDirtyChange])

  const st = deriveFetchProviderStatus(provider)

  const saveDetails = async () => {
    if (savingMeta || !dirty || !name.trim()) return
    setSavingMeta(true)
    setError(null)
    try {
      const updated = await api.fetchProviderUpdate({
        id: provider.id,
        name: name.trim(),
        baseUrl: meta.supportsBaseUrl ? baseUrl.trim() || undefined : undefined,
        clearBaseUrl: Boolean(meta.supportsBaseUrl && !baseUrl.trim() && provider.baseUrl),
        accountId: meta.requiresAccountId ? accountId.trim() || undefined : undefined,
        clearAccountId: Boolean(meta.requiresAccountId && !accountId.trim() && provider.accountId),
        authOptional: canToggleOptionalAuth ? authOptional : false,
      })
      onUpdated(updated)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSavingMeta(false)
    }
  }

  const saveKey = async () => {
    const input = keyInputRef.current
    const val = input?.value ?? ''
    if (!val.trim()) {
      setError(`请输入新的 ${meta.keyLabel}。`)
      return
    }
    setSavingKey(true)
    setError(null)
    try {
      const updated = await api.fetchProviderSetKey(provider.id, val)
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
      const updated = await api.fetchProviderClearKey(provider.id)
      if (keyInputRef.current) keyInputRef.current.value = ''
      onUpdated(updated)
      setTestNotice(null)
    } catch (cause) {
      setError(toAppError(cause).message)
    } finally {
      setSavingKey(false)
    }
  }

  const openTestPreview = async () => {
    setError(null)
    setTestNotice(null)
    try {
      const preview = await api.fetchProviderTestPreview(provider.id)
      setTestPreview(preview)
    } catch (cause) {
      setError(toAppError(cause).message)
    }
  }

  const runTest = async () => {
    setTestPreview(null)
    if (testing) return
    setTesting(true)
    setError(null)
    setTestNotice(null)
    try {
      const res = await api.fetchProviderTest(provider.id)
      if (res.provider) onUpdated(res.provider)
      setTestNotice({
        ok: res.status === 'ok',
        text: res.message,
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
      await api.fetchProviderDelete(provider.id)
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
          <Badge variant={fetchCostTierVariant(provider.costTier)}>
            {fetchCostTierLabel(provider.costTier)}
          </Badge>
          <Badge
            variant={
              st.tone === 'success'
                ? 'success'
                : st.tone === 'danger'
                  ? 'danger'
                  : st.tone === 'warning'
                    ? 'warning'
                    : 'neutral'
            }
          >
            {st.text}
          </Badge>
        </div>
        <button
          type="button"
          disabled={testing || (!provider.hasKey && !provider.authOptional)}
          onClick={() => void openTestPreview()}
          className={buttonClass('tonal', 'sm')}
        >
          {testing && <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />}
          {testing ? '测试中…' : '测试连接…'}
        </button>
      </div>

      <div className="text-xs text-muted-foreground">{meta.costHint}</div>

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
        <Field label="名称" htmlFor={`fp-rename-${provider.id}`}>
          <input
            id={`fp-rename-${provider.id}`}
            value={name}
            maxLength={64}
            onChange={(e) => setName(e.target.value)}
            className={inputClass}
          />
        </Field>

        {meta.supportsBaseUrl && (
          <Field label={meta.requiresBaseUrl ? '服务地址 (Base URL)' : '自定义地址（可选）'} htmlFor={`fp-url-${provider.id}`}>
            <input
              id={`fp-url-${provider.id}`}
              value={baseUrl}
              maxLength={512}
              onChange={(e) => setBaseUrl(e.target.value)}
              placeholder={meta.baseUrlPlaceholder}
              spellCheck={false}
              className={cn(inputClass, 'font-mono')}
            />
          </Field>
        )}

        {meta.requiresAccountId && (
          <Field label="Cloudflare Account ID" htmlFor={`fp-acc-${provider.id}`}>
            <input
              id={`fp-acc-${provider.id}`}
              value={accountId}
              maxLength={64}
              onChange={(e) => setAccountId(e.target.value)}
              spellCheck={false}
              className={cn(inputClass, 'font-mono')}
            />
          </Field>
        )}

        {canToggleOptionalAuth && (
          <PreferenceRow title="允许无密钥模式">
            <Switch
              id={`fp-opt-${provider.id}`}
              checked={authOptional}
              aria-label="允许无密钥模式"
              onCheckedChange={setAuthOptional}
            />
          </PreferenceRow>
        )}

        <div className="flex justify-end">
          <button
            type="button"
            disabled={savingMeta || !dirty || !name.trim()}
            onClick={() => void saveDetails()}
            className={buttonClass('tonal', 'sm')}
          >
            {savingMeta ? '保存中…' : '保存更改'}
          </button>
        </div>
      </section>

      <section aria-label={meta.keyLabel} className="flex flex-col gap-3 border-t border-border pt-4">
        <form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault()
            void saveKey()
          }}
        >
          <label className="min-w-0 flex-1 text-sm">
            <span className="mb-1 block font-medium text-foreground">{meta.keyLabel}</span>
            <input
              ref={keyInputRef}
              id={`fp-key-${provider.id}`}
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
            <button
              type="button"
              disabled={savingKey}
              onClick={() => void clearKey()}
              className={buttonClass('ghost', 'sm')}
            >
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
        open={testPreview !== null}
        title="测试网页抓取连接？"
        description={
          testPreview
            ? `将向「${testPreview.providerName}」（${testPreview.endpoint}）发送 1 次 ${testPreview.testUrl} 抓取测试。\n${testPreview.potentialCostNote}`
            : ''
        }
        confirmLabel="发送测试"
        confirmVariant="primary"
        onCancel={() => setTestPreview(null)}
        onConfirm={() => void runTest()}
      />

      <ConfirmDialog
        open={confirmDelete}
        title="删除检索提供商？"
        description={`将删除「${provider.name}」及其安全存储中的密钥，并同步从自定义抓取顺序中移除。`}
        confirmLabel="删除"
        confirmVariant="danger"
        onCancel={() => setConfirmDelete(false)}
        onConfirm={() => void remove()}
      />
    </div>
  )
}
