import { useState } from 'react'
import { PaletteIcon, PlugsConnectedIcon, PlusIcon, XIcon } from '@phosphor-icons/react'
import { ProviderIcon } from '@/components/icons/provider-icon'
import { buttonClass } from '@/components/ui/button'
import { controlSquare, iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { setView, useStore } from '@/state/store'
import { AppearanceSettings } from './appearance-settings'
import { NewProviderPanel, ProviderDetailPanel, providerStatusLabel } from './providers-settings'

type Selection =
  | { kind: 'appearance' }
  | { kind: 'new' }
  | { kind: 'provider'; id: string }

export function SettingsView() {
  const providers = useStore((s) => s.providers)
  const [selection, setSelection] = useState<Selection>({ kind: 'appearance' })

  const current: Selection =
    selection.kind === 'provider' && !providers.some((p) => p.id === selection.id)
      ? providers[0]
        ? { kind: 'provider', id: providers[0].id }
        : { kind: 'new' }
      : selection

  const provider = current.kind === 'provider' ? providers.find((p) => p.id === current.id) : undefined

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
        <nav aria-label="设置导航" className="flex w-settings-nav shrink-0 flex-col gap-5 overflow-y-auto">
          {/* Group 1: 外观 */}
          <div className="flex flex-col gap-1">
            <h2 className="flex items-center gap-1.5 px-3 pb-1 text-overline text-muted-foreground">
              <PaletteIcon className={iconSize.xs} aria-hidden="true" />
              外观
            </h2>
            <button
              type="button"
              onClick={() => setSelection({ kind: 'appearance' })}
              aria-current={current.kind === 'appearance' ? 'page' : undefined}
              className={cn(
                'relative flex h-(--control-md) w-full items-center gap-2.5 rounded-control px-3 text-left text-sm transition-colors',
                current.kind === 'appearance'
                  ? 'bg-tonal-selected text-foreground'
                  : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
              )}
            >
              {current.kind === 'appearance' && (
                <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />
              )}
              <PaletteIcon className={iconSize.sm} aria-hidden="true" />
              <span className="min-w-0 flex-1 truncate">外观与阅读</span>
            </button>
          </div>

          {/* Group 2: 模型厂商 */}
          <div className="flex flex-col gap-1">
            <h2 className="flex items-center gap-1.5 px-3 pb-1 text-overline text-muted-foreground">
              <PlugsConnectedIcon className={iconSize.xs} aria-hidden="true" />
              模型厂商
            </h2>
            <ul className="flex flex-col gap-0.5">
              {providers.map((p) => {
                const active = current.kind === 'provider' && current.id === p.id
                const status = providerStatusLabel(p)
                return (
                  <li key={p.id}>
                    <button
                      type="button"
                      onClick={() => setSelection({ kind: 'provider', id: p.id })}
                      aria-current={active ? 'page' : undefined}
                      className={cn(
                        'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-3 text-left text-sm transition-colors',
                        active
                          ? 'bg-tonal-selected text-foreground'
                          : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                      )}
                    >
                      {active && (
                        <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />
                      )}
                      <ProviderIcon presetId={p.presetId} protocol={p.protocol} size="sm" />
                      <span className="min-w-0 flex-1 truncate">{p.name}</span>
                      <span className={cn('shrink-0 text-xs', status.active ? 'text-success' : 'text-muted-foreground')}>
                        {status.text}
                      </span>
                    </button>
                  </li>
                )
              })}
            </ul>
            <button
              type="button"
              onClick={() => setSelection({ kind: 'new' })}
              aria-current={current.kind === 'new' ? 'page' : undefined}
              className={cn(
                'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-3 text-left text-sm transition-colors',
                current.kind === 'new'
                  ? 'bg-tonal-selected text-foreground'
                  : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
              )}
            >
              {current.kind === 'new' && (
                <span aria-hidden="true" className="absolute inset-y-2 left-0 w-[3px] rounded-pill bg-primary" />
              )}
              <PlusIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
              添加厂商
            </button>
          </div>
        </nav>

        <div className="min-w-0 flex-1 overflow-y-auto">
          <div className="flex max-w-form flex-col gap-6 pb-6">
            {current.kind === 'appearance' && <AppearanceSettings />}
            {current.kind === 'new' && (
              <NewProviderPanel
                onSaved={(p) => setSelection({ kind: 'provider', id: p.id })}
                onSelectExisting={(id) => setSelection({ kind: 'provider', id })}
              />
            )}
            {provider && <ProviderDetailPanel provider={provider} />}
          </div>
        </div>
      </div>
    </section>
  )
}
