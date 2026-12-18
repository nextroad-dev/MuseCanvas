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
}

/**
 * Installs desktop-native interaction guards:
 * - Suppresses WebView2 default browser context menu outside editable controls / text selections
 * - Prevents accidental file-drop navigation
 * - Binds Ctrl/Cmd+N, Ctrl/Cmd+B, Ctrl/Cmd+,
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

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.isComposing) return
    const mod = e.ctrlKey || e.metaKey
    if (!mod || e.altKey) return

    const key = e.key.toLowerCase()
    if (key === 'n' && !e.shiftKey) {
      e.preventDefault()
      handlers.onNewConversation()
    } else if (key === 'b' && !e.shiftKey) {
      e.preventDefault()
      handlers.onToggleSidebar()
    } else if (e.key === ',' && !e.shiftKey) {
      e.preventDefault()
      handlers.onToggleSettings()
    }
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
