import { useEffect, useMemo, useRef, useState } from 'react'
import { CaretDownIcon, CheckIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { iconSize } from '@/components/ui/size'
import type { Model, Provider } from '@/lib/contract'

const PROTOCOL_LABEL: Record<string, string> = {
  'openai-chat': 'OpenAI',
  'openai-responses': 'OpenAI',
  anthropic: 'Anthropic',
  gemini: 'Gemini',
}

interface ModelPickerProps {
  groups: { provider: Provider; models: Model[] }[]
  value: string | null
  onChange: (id: string) => void
}

/** Composer model menu, grouped by provider. */
export function ModelPicker({ groups, value, onChange }: ModelPickerProps) {
  const [open, setOpen] = useState(false)
  const rootRef = useRef<HTMLDivElement>(null)
  const current = useMemo(() => groups.flatMap((g) => g.models).find((m) => m.id === value), [groups, value])

  useEffect(() => {
    if (!open) return
    const onDown = (e: MouseEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setOpen(false)
    }
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false)
    window.addEventListener('mousedown', onDown)
    window.addEventListener('keydown', onKey)
    return () => {
      window.removeEventListener('mousedown', onDown)
      window.removeEventListener('keydown', onKey)
    }
  }, [open])

  return (
    <div ref={rootRef} className="relative">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label="选择模型"
        className="inline-flex h-(--control-sm) max-w-64 items-center gap-1 rounded-control px-2 text-sm text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground"
      >
        <span className="truncate">{current?.name ?? '选择模型'}</span>
        <CaretDownIcon className={cn(iconSize.xs, 'shrink-0')} aria-hidden="true" />
      </button>
      {open && (
        <div
          role="listbox"
          aria-label="模型"
          className="motion-menu absolute bottom-full left-0 z-dropdown mb-2 max-h-80 w-72 overflow-y-auto rounded-popover bg-surface p-1 shadow-dropdown"
        >
          {groups.map(({ provider, models }) => (
            <div key={provider.id} role="group" aria-label={provider.name} className="py-1">
              <div className="px-3 py-1 text-overline text-muted-foreground uppercase">
                {provider.name}
                <span className="ml-1 normal-case">· {PROTOCOL_LABEL[provider.protocol] ?? provider.protocol}</span>
              </div>
              {models.map((m) => {
                const selected = m.id === value
                return (
                  <button
                    key={m.id}
                    type="button"
                    role="option"
                    aria-selected={selected}
                    onClick={() => {
                      onChange(m.id)
                      setOpen(false)
                    }}
                    className={cn(
                      'relative flex h-(--control-sm) w-full items-center gap-2 rounded-control px-3 text-left text-sm transition-colors',
                      selected ? 'bg-tonal-selected text-foreground' : 'text-foreground hover:bg-tonal-hover',
                    )}
                  >
                    {selected && <span aria-hidden="true" className="absolute inset-y-1.5 left-0 w-[3px] rounded-pill bg-primary" />}
                    <span className="min-w-0 flex-1 truncate">{m.name}</span>
                    {m.name !== m.remoteId && <span className="truncate text-xs text-muted-foreground">{m.remoteId}</span>}
                    {selected && <CheckIcon className={cn(iconSize.xs, 'shrink-0')} aria-hidden="true" />}
                  </button>
                )
              })}
            </div>
          ))}
        </div>
      )}
    </div>
  )
}
