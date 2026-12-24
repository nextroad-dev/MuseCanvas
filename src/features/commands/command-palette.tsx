import { useEffect, useMemo, useRef, useState } from 'react'
import { MagnifyingGlassIcon, XIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { controlSquare, iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import { normalizeShortcutChord } from '@/lib/desktop'
import type { ArtifactSummary, ShortcutBinding } from '@/lib/contract'

export interface CommandPaletteAction {
  id: string
  label: string
  category: string
  defaultChord: string
  onRun: () => void
}

export interface CommandPaletteProps {
  open: boolean
  actions: CommandPaletteAction[]
  artifacts: ArtifactSummary[]
  onOpenArtifact: (artifactId: string) => void
  onClose: () => void
}

export function formatKeyEventChord(e: KeyboardEvent): string | null {
  if (e.isComposing || e.keyCode === 229) return null
  const key = e.key
  if (key === 'Control' || key === 'Shift' || key === 'Alt' || key === 'Meta') return null
  const parts: string[] = []
  if (e.ctrlKey || e.metaKey) parts.push('Mod')
  if (e.altKey) parts.push('Alt')
  if (e.shiftKey) parts.push('Shift')
  parts.push(key.length === 1 ? key.toUpperCase() : key)
  return parts.join('+')
}

export function CommandPalette({
  open,
  actions,
  artifacts,
  onOpenArtifact,
  onClose,
}: CommandPaletteProps) {
  const [query, setQuery] = useState('')
  const [bindings, setBindings] = useState<ShortcutBinding[]>([])
  const [rebindingId, setRebindingId] = useState<string | null>(null)
  const [previousBindings, setPreviousBindings] = useState<ShortcutBinding[] | null>(null)
  const [conflictMsg, setConflictMsg] = useState<string | null>(null)
  const inputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    if (!open) {
      setQuery('')
      setRebindingId(null)
      setConflictMsg(null)
      return
    }
    void api.shortcutBindingsGet().then(setBindings).catch(() => {})
    requestAnimationFrame(() => inputRef.current?.focus())
  }, [open])

  const chordFor = (commandId: string, fallback: string) =>
    bindings.find((b) => b.commandId === commandId)?.chord ?? fallback

  const filteredActions = useMemo(() => {
    const q = query.trim().toLowerCase()
    if (!q) return actions
    return actions.filter(
      (a) => a.label.toLowerCase().includes(q) || a.category.toLowerCase().includes(q),
    )
  }, [actions, query])

  const filteredArtifacts = useMemo(() => {
    const q = query.trim().toLowerCase()
    if (!q) return artifacts.slice(0, 6)
    return artifacts.filter((a) => a.title.toLowerCase().includes(q))
  }, [artifacts, query])

  useEffect(() => {
    if (!open) return
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return
      if (rebindingId) {
        e.preventDefault()
        e.stopPropagation()
        if (e.key === 'Escape') {
          setRebindingId(null)
          return
        }
        const nextChord = formatKeyEventChord(e)
        if (!nextChord) return
        const prev = bindings
        const savedConflict = prev.find(
          (b) => b.commandId !== rebindingId && b.chord.toLowerCase() === nextChord.toLowerCase(),
        )
        // Detect conflicts against other actions' effective default chords as well as saved bindings.
        const defaultConflict = actions
          .filter((act) => act.id !== rebindingId)
          .map((act) => ({
            commandId: act.id,
            chord: prev.find((b) => b.commandId === act.id)?.chord ?? act.defaultChord,
          }))
          .find((item) => normalizeShortcutChord(item.chord) === normalizeShortcutChord(nextChord))
        const existingConflict = savedConflict
          ? { commandId: savedConflict.commandId, chord: savedConflict.chord }
          : defaultConflict
        const updated: ShortcutBinding[] = [
          ...prev.filter((b) => b.commandId !== rebindingId),
          {
            commandId: rebindingId,
            scope: 'global',
            chord: nextChord,
            conflictWith: existingConflict?.commandId ?? null,
          },
        ]
        if (existingConflict && !prev.some((b) => b.commandId === existingConflict.commandId)) {
          updated.push({
            commandId: existingConflict.commandId,
            scope: 'global',
            chord: existingConflict.chord,
            conflictWith: rebindingId,
          })
        }
        setPreviousBindings(prev)
        setBindings(updated)
        setRebindingId(null)
        setConflictMsg(
          existingConflict
            ? `快捷键 ${nextChord} 与「${existingConflict.commandId}」冲突，可撤销。`
            : null,
        )
        void api
          .shortcutBindingsSet(updated)
          .then((saved) => {
            setBindings(saved)
            window.dispatchEvent(new CustomEvent('muse:shortcuts-updated', { detail: saved }))
          })
          .catch(() => {})
        return
      }
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onClose()
      }
    }
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [open, rebindingId, bindings, actions, onClose])

  const handleUndoConflict = () => {
    if (!previousBindings) return
    const restored = previousBindings
    setBindings(restored)
    setPreviousBindings(null)
    setConflictMsg(null)
    void api
      .shortcutBindingsSet(restored)
      .then((saved) => {
        window.dispatchEvent(new CustomEvent('muse:shortcuts-updated', { detail: saved }))
      })
      .catch(() => {})
  }

  return (
    <AnimatedModalShell open={open} onBackdropClick={onClose} containerClassName="items-start pt-20 p-4">
      <div
        role="dialog"
        aria-modal="true"
        aria-label="命令面板"
        className="flex w-[min(560px,100%)] flex-col overflow-hidden rounded-panel border border-border bg-surface shadow-command"
      >
        <div className="flex items-center gap-2 border-b border-border px-3 py-2">
          <MagnifyingGlassIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索命令、作品或重绑快捷键…"
            aria-label="搜索命令或作品"
            className={cn(inputClass, 'h-8 flex-1 border-0 bg-transparent px-1 text-sm shadow-none')}
          />
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭命令面板"
            className={cn(buttonClass('ghost', 'sm'), controlSquare.xs, 'px-0')}
          >
            <XIcon className={iconSize.xs} aria-hidden="true" />
          </button>
        </div>

        {conflictMsg && (
          <div
            role="alert"
            className="flex items-center justify-between gap-2 border-b border-warning-border bg-warning-soft px-3 py-2 text-xs text-warning"
          >
            <span>{conflictMsg}</span>
            <button type="button" onClick={handleUndoConflict} className={buttonClass('tonal', 'sm', 'h-6 px-2 text-xs')}>
              撤销重绑
            </button>
          </div>
        )}

        <div className="max-h-80 overflow-y-auto p-2">
          {filteredArtifacts.length > 0 && (
            <div className="mb-2">
              <div className="px-2 py-1 text-xs font-medium text-muted-foreground">当前会话作品</div>
              {filteredArtifacts.map((art) => (
                <button
                  key={art.id}
                  type="button"
                  onClick={() => {
                    onOpenArtifact(art.id)
                    onClose()
                  }}
                  className="flex w-full items-center justify-between rounded-control px-2.5 py-1.5 text-left text-sm text-foreground hover:bg-tonal-hover"
                >
                  <span className="truncate">{art.title}</span>
                  <span className="text-xs text-muted-foreground">{art.type}</span>
                </button>
              ))}
            </div>
          )}

          <div>
            <div className="px-2 py-1 text-xs font-medium text-muted-foreground">命令与快捷键</div>
            {filteredActions.map((act) => (
              <div
                key={act.id}
                className="flex items-center justify-between gap-2 rounded-control px-2.5 py-1.5 text-sm hover:bg-tonal-hover"
              >
                <button
                  type="button"
                  onClick={() => {
                    act.onRun()
                    onClose()
                  }}
                  className="flex min-w-0 flex-1 items-center gap-2 text-left text-foreground"
                >
                  <span className="truncate">{act.label}</span>
                  <span className="text-xs text-muted-foreground">{act.category}</span>
                </button>
                <button
                  type="button"
                  onClick={() => setRebindingId(act.id)}
                  className="shrink-0 rounded-sm border border-border bg-tonal px-2 py-0.5 font-mono text-xs text-muted-foreground hover:text-foreground"
                >
                  {rebindingId === act.id ? '请按下新快捷键…' : chordFor(act.id, act.defaultChord)}
                </button>
              </div>
            ))}
          </div>
        </div>
      </div>
    </AnimatedModalShell>
  )
}
