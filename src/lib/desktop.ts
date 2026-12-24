import type { ShortcutBinding } from './contract'

export function normalizeShortcutChord(chord: string): string {
  return chord.trim().toLowerCase().replace(/(^|\+)ctrl(?=\+)/g, '$1mod')
}

export function isTauriDesktop(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable) return true
  return target.closest('input, textarea, [contenteditable="true"]') !== null
}

export interface DesktopShortcutHandlers {
  onNewConversation: () => void
  onToggleSidebar: () => void
  onToggleSettings: () => void
  /** Optional persisted shortcut bindings; when provided, custom rebinding replaces default chords. */
  getBindings?: () => ShortcutBinding[]
}

function formatEventChord(e: KeyboardEvent): string | null {
  if (e.isComposing || e.keyCode === 229) return null
  const key = e.key
  if (!key || key === 'Control' || key === 'Shift' || key === 'Alt' || key === 'Meta') return null
  const parts: string[] = []
  if (e.ctrlKey || e.metaKey) parts.push('Mod')
  if (e.altKey) parts.push('Alt')
  if (e.shiftKey) parts.push('Shift')
  parts.push(key.length === 1 ? key.toUpperCase() : key)
  return parts.join('+')
}

/**
 * Installs desktop-native interaction guards:
 * - Suppresses WebView2 default browser context menu outside editable controls / text selections
 * - Prevents accidental file-drop navigation
 * - Dispatches desktop shortcuts from the persisted binding table (rebound old chords stop firing)
 */
export function installDesktopGuards(handlers: DesktopShortcutHandlers): () => void {
  const onContextMenu = (e: MouseEvent) => {
    if (isEditableTarget(e.target)) return
    const selected = window.getSelection()?.toString().trim() ?? ''
    if (selected.length > 0) return
    e.preventDefault()
  }

  const preventDrop = (e: DragEvent) => {
    e.preventDefault()
  }

  const resolveChord = (commandId: string, defaultChord: string): string => {
    const saved = handlers.getBindings?.().find((b) => b.commandId === commandId)
    return (saved?.chord ?? defaultChord).trim()
  }

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.isComposing || e.keyCode === 229) return
    const chord = formatEventChord(e)
    if (!chord) return

    const commands: Array<{ id: string; defaultChord: string; run: () => void }> = [
      { id: 'chat.new', defaultChord: 'Mod+N', run: handlers.onNewConversation },
      { id: 'sidebar.toggle', defaultChord: 'Mod+B', run: handlers.onToggleSidebar },
      { id: 'settings.open', defaultChord: 'Mod+,', run: handlers.onToggleSettings },
    ]
    const matched = commands.find(
      (cmd) => normalizeShortcutChord(resolveChord(cmd.id, cmd.defaultChord)) === normalizeShortcutChord(chord),
    )
    if (!matched) return
    e.preventDefault()
    matched.run()
  }

  window.addEventListener('contextmenu', onContextMenu)
  window.addEventListener('dragover', preventDrop)
  window.addEventListener('drop', preventDrop)
  window.addEventListener('keydown', onKeyDown)

  return () => {
    window.removeEventListener('contextmenu', onContextMenu)
    window.removeEventListener('dragover', preventDrop)
    window.removeEventListener('drop', preventDrop)
    window.removeEventListener('keydown', onKeyDown)
  }
}
