import { useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { BrainIcon, ArrowUUpLeftIcon } from '@/components/icons/muse'
import { listen } from '@tauri-apps/api/event'
import { api, usingMock } from '@/lib/backend'
import { createConversation, openSettings, useStore } from '@/state/store'
import type { MemoryChange } from '@/lib/contract'
import { MEMORY_CATEGORY_LABELS } from '@/features/settings/memory-settings'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'

let rows: MemoryChange[] = []
const listeners = new Set<() => void>()
function subscribe(fn: () => void) {
  listeners.add(fn)
  return () => { listeners.delete(fn) }
}
function publish(next: MemoryChange[]) {
  rows = next
  listeners.forEach(fn => fn())
}
export function refreshMemory() {
  window.dispatchEvent(new Event('smart-refresh'))
}

export function useSessionMemory() {
  const session = useStore(s => s.activeId)
  const [privateIds, setPrivateIds] = useState<string[]>([])
  const [error, setError] = useState(false)
  useEffect(() => {
    let disposed = false
    let revision = 0
    publish([])
    const reload = async () => {
      const current = ++revision
      try {
        const prefs = await api.smartSettings()
        const changes = session && !prefs.privateSessions.includes(session) ? await api.memoryChanges(session) : []
        if (!disposed && current === revision) {
          setPrivateIds(prefs.privateSessions)
          publish(changes)
        }
      } catch { if (!disposed && current === revision) publish([]) }
    }
    const stop = usingMock ? undefined : listen('memory-changed', refreshMemory)
    window.addEventListener('smart-refresh', reload)
    void reload()
    return () => {
      disposed = true
      window.removeEventListener('smart-refresh', reload)
      void stop?.then(unlisten => unlisten())
    }
  }, [session])
  const hidden = !!session && privateIds.includes(session)
  async function toggle() {
    try {
      const target = session ?? (await createConversation())?.id
      if (!target) { setError(true); return }
      const prefs = await api.smartSettings(target, !hidden)
      setPrivateIds(prefs.privateSessions)
      setError(false)
      refreshMemory()
    } catch { setError(true) }
  }
  return { hidden, toggle, error }
}

export function MemoryPill({ messageId }: { messageId: string }) {
  const all = useSyncExternalStore(subscribe, () => rows)
  const changes = all.filter(c => c.messageId === messageId)
  const [open, setOpen] = useState(false)
  const [below, setBelow] = useState(false)
  const [pinned, setPinned] = useState(false)
  const [error, setError] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open) return
    const close = (e: PointerEvent) => {
      if (e.target instanceof Node && !root.current?.contains(e.target)) {
        setOpen(false)
        setPinned(false)
      }
    }
    document.addEventListener('pointerdown', close)
    return () => document.removeEventListener('pointerdown', close)
  }, [open])
  function position() {
    const anchor = root.current
    const pane = anchor?.closest('.scroll-fade-top')
    if (!pane || !anchor) return
    const bounds = pane.getBoundingClientRect()
    const rect = anchor.getBoundingClientRect()
    setBelow(rect.top - bounds.top < bounds.bottom - rect.bottom)
  }
  if (!changes.length) return null
  return <div ref={root} className="relative ml-auto text-xs motion-safe:animate-[memory-in_200ms_ease-out]"
    onMouseEnter={() => { position(); setOpen(true) }} onMouseLeave={() => { if (!pinned) setOpen(false) }}
    onKeyDown={e => { if (e.key === 'Escape') { setOpen(false); setPinned(false) } }}
    onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget)) { setOpen(false); setPinned(false) } }}>
    <button type="button" aria-expanded={open}
      className="inline-flex items-center gap-1 rounded-pill bg-tonal px-2 py-1 text-muted-foreground hover:bg-tonal-hover hover:text-foreground"
      onClick={() => { position(); setOpen(!pinned); setPinned(!pinned) }}>
      <BrainIcon className={iconSize.sm} />
      {changes.length === 1 && !changes[0]?.updated ? '已记住偏好' : `已更新 ${changes.length} 条记忆`}
    </button>
    {open && <div className={`absolute right-0 z-dropdown w-72 max-w-[75vw] ${below ? 'top-full pt-1' : 'bottom-full pb-1'}`}>
      <div className="max-h-[40vh] space-y-2 overflow-auto rounded-panel border border-border bg-surface p-3 text-foreground shadow-lg">
        {changes.map(({memory, updated}) => <div key={memory.id} className="space-y-1 border-b border-border pb-2">
          <div className="flex items-center justify-between text-muted-foreground">
            <span>{MEMORY_CATEGORY_LABELS[memory.category]}{updated && ' · 已更新原有偏好'}</span>
            <button className={buttonClass('ghost','sm')} onClick={async () => {
              try { await api.memoryUndo(messageId, memory.id); refreshMemory() }
              catch { setError(true) }
            }}><ArrowUUpLeftIcon className={iconSize.xs} />撤销</button>
          </div>
          <p className="break-words leading-relaxed">{memory.content}</p>
        </div>)}
        {error && <p role="alert">无法撤销，请检查记忆是否已被修改。</p>}
        <button className={buttonClass('ghost','sm')} onClick={() => { setOpen(false); setPinned(false); openSettings('memory') }}>管理全部记忆</button>
      </div>
    </div>}
  </div>
}
