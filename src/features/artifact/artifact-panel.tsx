import { useState } from 'react'
import { XIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { controlSquare, iconSize } from '@/components/ui/size'
import type { Artifact } from '@/types'

type View = 'preview' | 'source' | 'history'

const views: { id: View; label: string }[] = [
  { id: 'preview', label: '预览' },
  { id: 'source', label: '源码' },
  { id: 'history', label: '历史' },
]

interface ArtifactPanelProps {
  artifacts: Artifact[]
  activeId: string
  onSelect: (id: string) => void
  onClose: () => void
  style?: React.CSSProperties
}

export function ArtifactPanel({ artifacts, activeId, onSelect, onClose, style }: ArtifactPanelProps) {
  const [view, setView] = useState<View>('preview')
  const active = artifacts.find((a) => a.id === activeId) ?? artifacts[0]

  return (
    <section aria-label="Artifact" style={style} className="flex h-full min-w-0 shrink-0 flex-col border-l border-border bg-surface">
      <header className="flex h-(--layout-header) shrink-0 items-center gap-2 border-b border-border px-3">
        <div role="tablist" aria-label="Artifact 列表" className="flex min-w-0 flex-1 gap-1 overflow-x-auto">
          {artifacts.map((a) => (
            <button
              key={a.id}
              role="tab"
              type="button"
              aria-selected={a.id === active.id}
              onClick={() => onSelect(a.id)}
              className={cn(
                'h-(--control-sm) shrink-0 truncate rounded-control px-3 text-sm transition-colors',
                a.id === active.id
                  ? 'bg-tonal-selected font-medium text-foreground'
                  : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
              )}
            >
              {a.title}
            </button>
          ))}
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label="关闭面板"
          className={cn(
            'inline-flex items-center justify-center rounded-control text-muted-foreground',
            'hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active motion-press',
            controlSquare.sm,
          )}
        >
          <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
        </button>
      </header>

      <div role="tablist" aria-label="视图" className="flex gap-4 px-4">
        {views.map((v) => (
          <button
            key={v.id}
            role="tab"
            type="button"
            aria-selected={view === v.id}
            onClick={() => setView(v.id)}
            className={cn(
              'relative pb-2 text-sm transition-colors',
              view === v.id ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
            )}
          >
            {v.label}
            {view === v.id && <span aria-hidden="true" className="absolute inset-x-0 bottom-0 h-0.5 rounded-pill bg-primary" />}
          </button>
        ))}
      </div>

      <div className="min-h-0 flex-1 overflow-auto bg-canvas select-text">
        {view === 'preview' && <ArtifactPreview artifact={active} />}
        {view === 'source' && (
          <pre className="m-0 p-4 font-mono text-sm whitespace-pre-wrap">{active.content}</pre>
        )}
        {view === 'history' && <p className="p-4 text-sm text-muted-foreground">版本历史将在 M2 实现。</p>}
      </div>
    </section>
  )
}

function ArtifactPreview({ artifact }: { artifact: Artifact }) {
  if (artifact.type === 'html' || artifact.type === 'svg') {
    // Isolated: no scripts, no same-origin access. Hardened further in M2.
    return (
      <iframe
        title={artifact.title}
        sandbox=""
        srcDoc={artifact.content}
        className="h-full w-full border-0 bg-surface"
      />
    )
  }
  return <pre className="m-0 p-4 font-sans text-base whitespace-pre-wrap">{artifact.content}</pre>
}
