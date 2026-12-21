import { useEffect, useState } from 'react'
import { ArrowsClockwiseIcon, PlusIcon } from '@/components/icons/muse'
import { ProviderIcon } from '@/components/icons/provider-icon'
import { buttonClass } from '@/components/ui/button'
import { PreferenceRow } from '@/components/ui/preference-row'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import type { CapabilityCatalogStatus } from '@/lib/contract'
import {
  bumpCapabilitiesRevision,
  toAppError,
  useStore,
} from '@/state/store'
import { providerStatusLabel } from './providers-settings'
import { SettingsDrillRow } from './settings-drill-row'

export function ModelsOverview({
  onAddModel,
  onOpenProviders,
}: {
  onAddModel: () => void
  onOpenProviders: () => void
}) {
  const providers = useStore((s) => s.providers)
  const capabilitiesRevision = useStore((s) => s.capabilitiesRevision)
  const [catalogStatus, setCatalogStatus] = useState<CapabilityCatalogStatus | null>(null)
  const [syncingCatalog, setSyncingCatalog] = useState(false)
  const [catalogError, setCatalogError] = useState<string | null>(null)

  useEffect(() => {
    let active = true
    void api.capabilityCatalogStatus().then(
      (status) => { if (active) setCatalogStatus(status) },
      () => { if (active) setCatalogStatus(null) },
    )
    return () => { active = false }
  }, [capabilitiesRevision])

  const syncCatalog = async () => {
    if (syncingCatalog) return
    setSyncingCatalog(true)
    setCatalogError(null)
    try {
      const next = await api.capabilityCatalogSync()
      setCatalogStatus(next)
      bumpCapabilitiesRevision()
    } catch (err) {
      setCatalogError(toAppError(err).message)
    } finally {
      setSyncingCatalog(false)
    }
  }

  return (
    <section aria-label="模型" className="settings-card flex flex-col">
      <SettingsDrillRow
        data-focus-key="models:add"
        title="添加模型"
        status="从厂商获取或手动添加"
        onClick={onAddModel}
      />
      <SettingsDrillRow
        data-focus-key="models:providers"
        title="模型厂商"
        status={providers.length > 0 ? `${providers.length} 家` : '未添加'}
        onClick={onOpenProviders}
      />
      <PreferenceRow title="模型能力库">
        <div className="flex items-center gap-2.5">
          {catalogStatus && catalogStatus.entryCount > 0 && (
            <span className="text-xs text-muted-foreground tabular-nums">
              已缓存 {catalogStatus.entryCount.toLocaleString()} 条
            </span>
          )}
          <button
            type="button"
            disabled={syncingCatalog}
            onClick={() => void syncCatalog()}
            className={buttonClass('tonal', 'sm')}
          >
            <ArrowsClockwiseIcon className={cn(iconSize.xs, syncingCatalog && 'motion-spin')} aria-hidden="true" />
            <span>{syncingCatalog ? '更新中…' : catalogStatus && catalogStatus.entryCount > 0 ? '更新能力库' : '拉取能力库'}</span>
          </button>
        </div>
      </PreferenceRow>
      {catalogError && (
        <div role="alert" className="border-b border-border py-2.5 text-xs text-danger last:border-b-0">
          {catalogError}
        </div>
      )}
    </section>
  )
}

export function ProvidersListPage({
  onAddProvider,
  onSelectProvider,
}: {
  onAddProvider: () => void
  onSelectProvider: (providerId: string) => void
}) {
  const providers = useStore((s) => s.providers)
  const models = useStore((s) => s.models)

  if (providers.length === 0) {
    return (
      <div className="flex w-full flex-1 flex-col items-center justify-center gap-3 text-center">
        <p className="text-sm text-muted-foreground">尚未添加模型厂商</p>
        <button type="button" onClick={onAddProvider} className={buttonClass('primary', 'sm')}>
          <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          添加厂商
        </button>
      </div>
    )
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex justify-end">
        <button type="button" onClick={onAddProvider} className={buttonClass('tonal', 'sm')}>
          <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          添加厂商
        </button>
      </div>
      <div className="flex flex-col border-t border-border">
        {providers.map((p) => {
          const status = providerStatusLabel(p)
          const count = models[p.id]?.length ?? 0
          const statusText = count > 0 ? `${status.text} · ${count} 个模型` : status.text
          return (
            <SettingsDrillRow
              key={p.id}
              data-focus-key={`provider:${p.id}`}
              title={p.name}
              icon={<ProviderIcon presetId={p.presetId} protocol={p.protocol} size="sm" />}
              status={
                <span className={cn(status.active ? 'text-success' : 'text-muted-foreground')}>
                  {statusText}
                </span>
              }
              onClick={() => onSelectProvider(p.id)}
            />
          )
        })}
      </div>
    </div>
  )
}
