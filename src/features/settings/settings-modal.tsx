import { useEffect, useState } from 'react'
import { PaletteIcon, PlugsConnectedIcon, PlusIcon, XIcon } from '@phosphor-icons/react'
import { ProviderIcon } from '@/components/icons/provider-icon'
import { buttonClass } from '@/components/ui/button'
import { controlSquare, iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { closeSettings, useStore } from '@/state/store'
import { AppearanceSettings } from './appearance-settings'
import { NewProviderPanel, ProviderDetailPanel, providerStatusLabel } from './providers-settings'

type Selection =
  | { kind: 'appearance' }
  | { kind: 'new' }
  | { kind: 'provider'; id: string }

export function SettingsModal() {
  const open = useStore((s) => s.settingsOpen)
  const providers = useStore((s) => s.providers)
  const [selection, setSelection] = useState<Selection>({ kind: 'appearance' })

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      // Let nested alertdialogs (e.g. ConfirmDialog) handle Escape first.
      if (document.querySelector('[role="alertdialog"]')) return
      closeSettings()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open])

  if (!open) return null

  const current: Selection =
    selection.kind === 'provider' && !providers.some((p) => p.id === selection.id)
      ? providers[0]
        ? { kind: 'provider', id: providers[0].id }
        : { kind: 'new' }
      : selection

  const provider = current.kind === 'provider' ? providers.find((p) => p.id === current.id) : undefined
  const headerTitle =
    current.kind === 'appearance'
      ? '外观与阅读'
      : current.kind === 'new'
        ? '添加模型厂商'
        : (provider?.name ?? '模型厂商')

  return (
    <div className="fixed inset-0 z-modal flex items-center justify-center p-6 select-none">
      <div
        aria-hidden="true"
        onClick={closeSettings}
        className="motion-fade-in absolute inset-0 bg-overlay opacity-(--opacity-overlay)"
      />
      <section
        role="dialog"
        aria-modal="true"
        aria-label="设置"
        className="motion-dialog-in relative flex h-[min(660px,calc(100vh-72px))] w-[min(920px,calc(100vw-48px))] overflow-hidden rounded-panel border border-border bg-canvas shadow-modal"
      >
        {/* Left navigation rail */}
        <nav
          aria-label="设置导航"
          className="flex w-settings-nav shrink-0 flex-col gap-4 overflow-y-auto border-r border-border bg-tonal p-2.5"
        >
          <div className="flex items-center justify-between px-2 pt-0.5">
            <span className="text-xs font-medium text-foreground">设置</span>
            <span className="font-mono text-[11px] text-muted-foreground">Esc</span>
          </div>

          <div className="flex flex-col gap-0.5">
            <h2 className="flex items-center gap-1.5 px-2.5 pb-1 text-overline text-muted-foreground">
              <PaletteIcon className={iconSize.xs} aria-hidden="true" />
              外观
            </h2>
            <button
              type="button"
              onClick={() => setSelection({ kind: 'appearance' })}
              aria-current={current.kind === 'appearance' ? 'page' : undefined}
              className={cn(
                'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-2.5 text-left text-xs transition-colors',
                current.kind === 'appearance'
                  ? 'bg-tonal-selected font-medium text-foreground'
                  : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
              )}
            >
              {current.kind === 'appearance' && (
                <span aria-hidden="true" className="absolute inset-y-1.5 left-0 w-[3px] rounded-pill bg-primary" />
              )}
              <PaletteIcon className={iconSize.sm} aria-hidden="true" />
              <span className="min-w-0 flex-1 truncate">外观与阅读</span>
            </button>
          </div>

          <div className="flex flex-col gap-0.5">
            <h2 className="flex items-center gap-1.5 px-2.5 pb-1 text-overline text-muted-foreground">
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
                        'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-2.5 text-left text-xs transition-colors',
                        active
                          ? 'bg-tonal-selected font-medium text-foreground'
                          : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                      )}
                    >
                      {active && (
                        <span aria-hidden="true" className="absolute inset-y-1.5 left-0 w-[3px] rounded-pill bg-primary" />
                      )}
                      <ProviderIcon presetId={p.presetId} protocol={p.protocol} size="sm" />
                      <span className="min-w-0 flex-1 truncate">{p.name}</span>
                      <span className={cn('shrink-0 text-[11px]', status.active ? 'text-success' : 'text-muted-foreground')}>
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
                'relative flex h-(--control-md) w-full items-center gap-2 rounded-control px-2.5 text-left text-xs transition-colors',
                current.kind === 'new'
                  ? 'bg-tonal-selected font-medium text-foreground'
                  : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
              )}
            >
              {current.kind === 'new' && (
                <span aria-hidden="true" className="absolute inset-y-1.5 left-0 w-[3px] rounded-pill bg-primary" />
              )}
              <PlusIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
              添加厂商
            </button>
          </div>
        </nav>

        {/* Right content pane */}
        <div className="flex min-w-0 flex-1 flex-col bg-canvas">
          <header className="flex h-(--layout-header) shrink-0 items-center justify-between border-b border-border px-5">
            <h1 className="truncate text-sm font-medium text-foreground">{headerTitle}</h1>
            <button
              type="button"
              onClick={closeSettings}
              aria-label="关闭设置"
              title="关闭 (Esc)"
              className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
            >
              <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
            </button>
          </header>

          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            <div className="flex flex-col gap-5 pb-4">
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
    </div>
  )
}
