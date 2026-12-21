import { useState } from 'react'
import { CircleNotchIcon, MagnifyingGlassIcon, XIcon } from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { cn } from '@/lib/cn'
import type { SearchProviderInfo, SourceBindingView } from '@/lib/contract'
import { previewUnsupportedFilters, snippetBasisLabel, warningLabel } from './citation-utils'

const UNSUPPORTED_FILTER_LABEL: Record<string, string> = {
  language: '语言筛选',
  filterByLanguage: '严格语言过滤',
}

export interface ManualSearchParams {
  providerId: string
  query: string
  language: string | null
  timeRange: 'day' | 'week' | 'month' | 'year' | null
  maxResults: number
  strictLanguageFilter: boolean
}

export interface ManualSearchAttachPanelProps {
  providers: readonly SearchProviderInfo[]
  defaultProviderId: string | null
  searching: boolean
  results: readonly SourceBindingView[]
  attachedIds: ReadonlySet<string>
  error?: string | null
  onSearch: (params: ManualSearchParams) => void
  onCancel?: () => void
  onToggleAttach: (source: SourceBindingView) => void
  onRemoveAttached: (sourceId: string) => void
  className?: string
}

/**
 * Manual search preview & explicit per-result attach selector.
 * Works even when the active chat model lacks tool-calling capability.
 */
export function ManualSearchAttachPanel({
  providers,
  defaultProviderId,
  searching,
  results,
  attachedIds,
  error = null,
  onSearch,
  onCancel,
  onToggleAttach,
  onRemoveAttached,
  className,
}: ManualSearchAttachPanelProps) {
  const [providerId, setProviderId] = useState(defaultProviderId ?? providers[0]?.id ?? '')
  const [query, setQuery] = useState('')
  const [language, setLanguage] = useState<string>('')
  const [timeRange, setTimeRange] = useState<string>('')
  const [maxResults, setMaxResults] = useState<number>(5)
  const [strictLanguageFilter, setStrictLanguageFilter] = useState(false)

  const selectedProvider = providers.find((p) => p.id === providerId) ?? null
  const unsupported = selectedProvider
    ? previewUnsupportedFilters(selectedProvider.kind, language || null, strictLanguageFilter)
    : []

  const submit = (e: React.FormEvent) => {
    e.preventDefault()
    const trimmed = query.trim()
    if (!trimmed || !selectedProvider || searching) return
    onSearch({
      providerId: selectedProvider.id,
      query: trimmed,
      language: language || null,
      timeRange: (timeRange || null) as ManualSearchParams['timeRange'],
      maxResults,
      strictLanguageFilter,
    })
  }

  return (
    <section
      aria-label="手动联网检索"
      className={cn('flex flex-col gap-3 rounded-card border border-border bg-surface p-3', className)}
    >
      <form className="flex flex-col gap-2.5" onSubmit={submit}>
        <div className="flex flex-wrap items-center gap-2">
          <Select
            aria-label="本次搜索服务商"
            value={providerId}
            options={providers.map((p) => ({
              value: p.id,
              label: p.hasKey ? p.name : `${p.name}（未配置密钥）`,
            }))}
            onChange={setProviderId}
            variant="field"
            className="w-44"
          />
          <input
            value={query}
            maxLength={512}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索公开网页…"
            className={cn(inputClass, 'min-w-48 flex-1')}
          />
          {searching ? (
            <button type="button" onClick={onCancel} className={buttonClass('tonal', 'sm')}>
              <CircleNotchIcon className={cn(iconSize.xs, 'motion-spin')} aria-hidden="true" />
              取消
            </button>
          ) : (
            <button
              type="submit"
              disabled={!query.trim() || !selectedProvider || !selectedProvider.hasKey}
              className={buttonClass('primary', 'sm')}
            >
              <MagnifyingGlassIcon className={iconSize.xs} aria-hidden="true" />
              搜索
            </button>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
          <Select
            aria-label="语言偏好"
            value={language}
            options={[
              { value: '', label: '语言：不限' },
              { value: 'zh-cn', label: '中文（简体）' },
              { value: 'zh-tw', label: '中文（繁体）' },
              { value: 'en', label: 'English' },
            ]}
            onChange={setLanguage}
            variant="field"
            className="w-36"
          />
          <Select
            aria-label="时间范围"
            value={timeRange}
            options={[
              { value: '', label: '时间：不限' },
              { value: 'day', label: '最近 1 天' },
              { value: 'week', label: '最近 1 周' },
              { value: 'month', label: '最近 1 月' },
              { value: 'year', label: '最近 1 年' },
            ]}
            onChange={setTimeRange}
            variant="field"
            className="w-32"
          />
          <Select
            aria-label="返回条数"
            value={String(maxResults)}
            options={[1, 2, 3, 4, 5].map((n) => ({ value: String(n), label: `最多 ${n} 条` }))}
            onChange={(v) => setMaxResults(Number(v))}
            variant="field"
            className="w-28"
          />
          {selectedProvider?.kind === 'tavily' && (
            <label className="inline-flex items-center gap-2">
              <Switch
                checked={strictLanguageFilter}
                aria-label="严格语言过滤"
                onCheckedChange={setStrictLanguageFilter}
              />
              <span>严格语言过滤</span>
            </label>
          )}
        </div>

        {unsupported.length > 0 && (
          <p className="rounded-control border border-warning-border bg-warning-soft px-2.5 py-1.5 text-xs text-warning">
            所选服务不支持以下筛选条件：{unsupported.map((key) => UNSUPPORTED_FILTER_LABEL[key] ?? key).join('、')}
          </p>
        )}
      </form>

      {error && (
        <p role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-xs text-danger">
          {error}
        </p>
      )}

      {attachedIds.size > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 border-t border-border pt-2">
          <span className="text-xs text-muted-foreground">已选来源：</span>
          {results
            .filter((r) => attachedIds.has(r.snapshot.id))
            .map((r) => (
              <span
                key={r.snapshot.id}
                className="inline-flex items-center gap-1 rounded-pill border border-border bg-tonal px-2 py-0.5 text-xs text-foreground"
              >
                <span className="font-mono">{r.localLabel}</span>
                <span className="max-w-36 truncate">{r.snapshot.title}</span>
                <button
                  type="button"
                  aria-label={`移除 ${r.localLabel}`}
                  onClick={() => onRemoveAttached(r.snapshot.id)}
                  className="text-muted-foreground hover:text-foreground"
                >
                  <XIcon className={iconSize.xs} aria-hidden="true" />
                </button>
              </span>
            ))}
        </div>
      )}

      {results.length > 0 && (
        <ul className="flex flex-col gap-2 border-t border-border pt-2">
          {results.map((item) => {
            const checked = attachedIds.has(item.snapshot.id)
            return (
              <li
                key={item.snapshot.id}
                className="flex items-start gap-2.5 rounded-control border border-border bg-canvas p-2.5 text-xs"
              >
                <input
                  type="checkbox"
                  checked={checked}
                  aria-label={`附加来源 ${item.localLabel}`}
                  onChange={() => onToggleAttach(item)}
                  className="mt-0.5"
                />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-mono font-medium text-foreground">{item.localLabel}</span>
                    <span className="truncate font-medium text-foreground">{item.snapshot.title}</span>
                    <Badge variant={item.snapshot.supportsFacts ? 'neutral' : 'warning'}>
                      {snippetBasisLabel(item.snapshot.snippetBasis)}
                    </Badge>
                  </div>
                  <p className="mt-0.5 text-muted-foreground">
                    {item.snapshot.domain ?? '未知域名'} · {item.snapshot.publishedAt ?? '日期未知'}
                  </p>
                  {item.snapshot.snippet && (
                    <p className="mt-1 line-clamp-2 text-foreground select-text">{item.snapshot.snippet}</p>
                  )}
                  {item.snapshot.warnings.length > 0 && (
                    <div className="mt-1 flex flex-wrap gap-1">
                      {item.snapshot.warnings.map((w) => (
                        <Badge key={w} variant="warning">{warningLabel(w)}</Badge>
                      ))}
                    </div>
                  )}
                </div>
              </li>
            )
          })}
        </ul>
      )}
    </section>
  )
}
