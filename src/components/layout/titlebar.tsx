import { useEffect, useState } from 'react'
import { CopySimpleIcon, MinusIcon, SquareIcon, XIcon } from '@phosphor-icons/react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { isTauriDesktop } from '@/lib/desktop'
import { isStreaming, useStore } from '@/state/store'

const captionButton =
  'inline-flex h-full w-11 items-center justify-center text-muted-foreground transition-colors'

export function Titlebar() {
  const activeId = useStore((s) => s.activeId)
  const conversation = useStore((s) => s.conversations.find((c) => c.id === s.activeId))
  const streaming = useStore((s) => isStreaming(s, activeId))
  const [maximized, setMaximized] = useState(false)
  const inTauri = isTauriDesktop()

  useEffect(() => {
    if (!inTauri) return
    const win = getCurrentWindow()
    let active = true
    let unlisten: (() => void) | undefined

    void win.isMaximized().then((m) => {
      if (active) setMaximized(m)
    })

    void win
      .onResized(() => {
        void win.isMaximized().then((m) => {
          if (active) setMaximized(m)
        })
      })
      .then((fn) => {
        if (active) unlisten = fn
        else fn()
      })

    return () => {
      active = false
      unlisten?.()
    }
  }, [inTauri])

  const minimize = () => {
    if (!inTauri) return
    void getCurrentWindow().minimize()
  }

  const toggleMaximize = () => {
    if (!inTauri) return
    void getCurrentWindow().toggleMaximize()
  }

  const closeWindow = () => {
    if (!inTauri) return
    void getCurrentWindow().close()
  }

  return (
    <header
      data-tauri-drag-region
      className="flex h-(--layout-titlebar) shrink-0 items-center border-b border-border bg-tonal select-none"
    >
      {/* Left-aligned draggable title region */}
      <div data-tauri-drag-region className="flex h-full min-w-0 flex-1 items-center gap-2 pl-4 pr-3">
        <span className="pointer-events-none truncate text-xs font-medium text-foreground">
          {conversation?.title ?? '新会话'}
        </span>
        {streaming && (
          <span
            aria-label="正在生成"
            title="正在生成"
            className="pointer-events-none h-1.5 w-1.5 shrink-0 animate-pulse rounded-pill bg-accent"
          />
        )}
      </div>

      {/* Right native-proportioned window caption controls (Tauri desktop only) */}
      {inTauri && (
        <div className="flex h-full shrink-0 items-center">
          <button
            type="button"
            onClick={minimize}
            aria-label="最小化"
            title="最小化"
            className={cn(captionButton, 'hover:bg-tonal-hover hover:text-foreground')}
          >
            <MinusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={toggleMaximize}
            aria-label={maximized ? '还原窗口' : '最大化'}
            title={maximized ? '还原' : '最大化'}
            className={cn(captionButton, 'hover:bg-tonal-hover hover:text-foreground')}
          >
            {maximized ? (
              <CopySimpleIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
            ) : (
              <SquareIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
            )}
          </button>
          <button
            type="button"
            onClick={closeWindow}
            aria-label="关闭窗口"
            title="关闭"
            className={cn(captionButton, 'hover:bg-danger hover:text-on-danger')}
          >
            <XIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
          </button>
        </div>
      )}
    </header>
  )
}
