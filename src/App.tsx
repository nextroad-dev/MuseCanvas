import { useCallback, useEffect, useRef, useState } from 'react'
import { ResizeHandle } from '@/components/ui/resize-handle'
import { ArtifactPanel } from '@/features/artifact/artifact-panel'
import { ChatPane } from '@/features/chat/chat-pane'
import { SettingsView } from '@/features/settings/settings-view'
import { Sidebar } from '@/features/sidebar/sidebar'
import { initAppearance } from '@/lib/appearance'
import { loadConversations, loadProviders, useStore } from '@/state/store'
import type { Artifact } from '@/types'

const SPLIT_STORAGE_KEY = 'muse-split'
const DEFAULT_RATIO = 0.5
const MIN_CHAT_PX = 360
const MIN_PANEL_PX = 320

/** Artifacts arrive in M2; until then every conversation has none and the panel stays hidden. */
const NO_ARTIFACTS: Artifact[] = []

function loadSplits(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem(SPLIT_STORAGE_KEY) ?? '{}')
  } catch {
    return {}
  }
}

export function App() {
  const view = useStore((s) => s.view)
  const activeId = useStore((s) => s.activeId)
  const [collapsed, setCollapsed] = useState(false)
  const [panelOpen, setPanelOpen] = useState<Record<string, boolean>>({})
  const [activeArtifact, setActiveArtifact] = useState<Record<string, string>>({})
  const [splits, setSplits] = useState<Record<string, number>>(loadSplits)
  const mainRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    void initAppearance()
    void loadConversations()
    void loadProviders()
  }, [])

  const key = activeId ?? 'none'
  const artifacts = NO_ARTIFACTS
  // The panel exists only when the conversation has artifacts; it can be closed and reopened.
  const showPanel = view === 'chat' && artifacts.length > 0 && panelOpen[key] !== false
  const ratio = splits[key] ?? DEFAULT_RATIO

  useEffect(() => {
    localStorage.setItem(SPLIT_STORAGE_KEY, JSON.stringify(splits))
  }, [splits])

  const onResize = useCallback(
    (x: number, width: number) => {
      const clamped = Math.min(Math.max(x, MIN_CHAT_PX), width - MIN_PANEL_PX)
      setSplits((s) => ({ ...s, [key]: 1 - clamped / width }))
    },
    [key],
  )

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-canvas text-foreground">
      <Sidebar collapsed={collapsed} onToggle={() => setCollapsed((v) => !v)} />
      <div ref={mainRef} className="flex min-w-0 flex-1">
        {view === 'settings' ? (
          <SettingsView />
        ) : (
          <>
            <ChatPane />
            {showPanel && (
              <>
                <ResizeHandle containerRef={mainRef} onResize={onResize} />
                <ArtifactPanel
                  key={key}
                  artifacts={artifacts}
                  activeId={activeArtifact[key] ?? artifacts[0].id}
                  onSelect={(id) => setActiveArtifact((s) => ({ ...s, [key]: id }))}
                  onClose={() => setPanelOpen((s) => ({ ...s, [key]: false }))}
                  style={{ width: `${ratio * 100}%`, minWidth: MIN_PANEL_PX }}
                />
              </>
            )}
          </>
        )}
      </div>
    </div>
  )
}
