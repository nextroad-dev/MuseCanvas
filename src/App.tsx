import { useCallback, useEffect, useRef, useState } from 'react'
import { ResizeHandle } from '@/components/ui/resize-handle'
import { ArtifactPanel } from '@/features/artifact/artifact-panel'
import { ChatPane } from '@/features/chat/chat-pane'
import { Sidebar } from '@/features/sidebar/sidebar'
import { demoConversations } from '@/data/demo'
import type { Conversation } from '@/types'

const SPLIT_STORAGE_KEY = 'muse-split'
const DEFAULT_RATIO = 0.5
const MIN_CHAT_PX = 360
const MIN_PANEL_PX = 320

function loadSplits(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem(SPLIT_STORAGE_KEY) ?? '{}')
  } catch {
    return {}
  }
}

export function App() {
  const [conversations, setConversations] = useState<Conversation[]>(demoConversations)
  const [activeId, setActiveId] = useState(demoConversations[0].id)
  const [collapsed, setCollapsed] = useState(false)
  const [panelOpen, setPanelOpen] = useState<Record<string, boolean>>({})
  const [activeArtifact, setActiveArtifact] = useState<Record<string, string>>({})
  const [splits, setSplits] = useState<Record<string, number>>(loadSplits)
  const mainRef = useRef<HTMLDivElement>(null)

  const conversation = conversations.find((c) => c.id === activeId) ?? conversations[0]
  const hasArtifacts = conversation.artifacts.length > 0
  // The panel exists only when the conversation has artifacts; it can be closed and reopened.
  const showPanel = hasArtifacts && panelOpen[conversation.id] !== false
  const ratio = splits[conversation.id] ?? DEFAULT_RATIO

  useEffect(() => {
    localStorage.setItem(SPLIT_STORAGE_KEY, JSON.stringify(splits))
  }, [splits])

  const onResize = useCallback(
    (x: number, width: number) => {
      const clamped = Math.min(Math.max(x, MIN_CHAT_PX), width - MIN_PANEL_PX)
      setSplits((s) => ({ ...s, [conversation.id]: 1 - clamped / width }))
    },
    [conversation.id],
  )

  const openArtifact = (id: string) => {
    setActiveArtifact((s) => ({ ...s, [conversation.id]: id }))
    setPanelOpen((s) => ({ ...s, [conversation.id]: true }))
  }

  const newConversation = () => {
    const c: Conversation = { id: `c-${Date.now()}`, title: '新会话', messages: [], artifacts: [] }
    setConversations((list) => [c, ...list])
    setActiveId(c.id)
  }

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-canvas text-foreground">
      <Sidebar
        conversations={conversations}
        activeId={conversation.id}
        collapsed={collapsed}
        onSelect={setActiveId}
        onToggle={() => setCollapsed((v) => !v)}
        onNew={newConversation}
      />
      <div ref={mainRef} className="flex min-w-0 flex-1">
        <ChatPane conversation={conversation} onOpenArtifact={openArtifact} />
        {showPanel && (
          <>
            <ResizeHandle containerRef={mainRef} onResize={onResize} />
            <ArtifactPanel
              key={conversation.id}
              artifacts={conversation.artifacts}
              activeId={activeArtifact[conversation.id] ?? conversation.artifacts[0].id}
              onSelect={(id) => setActiveArtifact((s) => ({ ...s, [conversation.id]: id }))}
              onClose={() => setPanelOpen((s) => ({ ...s, [conversation.id]: false }))}
              style={{ width: `${ratio * 100}%`, minWidth: MIN_PANEL_PX }}
            />
          </>
        )}
      </div>
    </div>
  )
}
