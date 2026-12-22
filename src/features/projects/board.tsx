/**
 * Project-level freeform canvas board (F01): true world-coordinate nodes, sticky notes,
 * project assets, interactive SVG edges, pan/zoom transform, marquee drag selection,
 * and explicit consent preview for handing ONLY selected items to AI.
 */
import { useEffect, useRef, useState } from 'react'
import { CheckIcon, PlusIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ProjectBoardSelectionPayload,
  ProjectBoardState,
} from '@/lib/contract'

function emptyBoard(projectId: string): ProjectBoardState {
  return {
    projectId,
    nodes: [],
    edges: [],
    transform: { x: 0, y: 0, scale: 1 },
  }
}

export function ProjectBoardView({
  projectId,
  onSendSelectionToAi,
}: {
  projectId: string
  onSendSelectionToAi?: (payload: ProjectBoardSelectionPayload) => void
}) {
  const [board, setBoard] = useState<ProjectBoardState>(() => emptyBoard(projectId))
  const [selectedIds, setSelectedIds] = useState<string[]>([])
  const [connectMode, setConnectMode] = useState(false)
  const [connectFrom, setConnectFrom] = useState<string | null>(null)
  const [marquee, setMarquee] = useState<{ x0: number; y0: number; x1: number; y1: number } | null>(null)
  const [preview, setPreview] = useState<ProjectBoardSelectionPayload | null>(null)
  const [error, setError] = useState<string | null>(null)
  const canvasRef = useRef<HTMLDivElement>(null)
  const projectIdRef = useRef(projectId)
  projectIdRef.current = projectId
  const loadSeqRef = useRef(0)
  const previewSeqRef = useRef(0)

  useEffect(() => {
    const seq = ++loadSeqRef.current
    previewSeqRef.current += 1
    // Reset every piece of project-scoped UI state immediately so the previous project's
    // selection/preview/connection mode can never leak into the new project.
    setBoard(emptyBoard(projectId))
    setSelectedIds([])
    setConnectMode(false)
    setConnectFrom(null)
    setMarquee(null)
    setPreview(null)
    setError(null)
    let cancelled = false
    void api
      .projectBoardGet(projectId)
      .then((loaded) => {
        if (cancelled || seq !== loadSeqRef.current || loaded.projectId !== projectId) return
        setBoard({ ...loaded, projectId })
      })
      .catch((e) => {
        if (!cancelled && seq === loadSeqRef.current) {
          setError(e instanceof Error ? e.message : '加载项目画布失败')
        }
      })
    return () => {
      cancelled = true
    }
  }, [projectId])

  const persistBoard = async (next: ProjectBoardState) => {
    if (next.projectId !== projectId || projectIdRef.current !== projectId) return
    setError(null)
    setBoard(next)
    try {
      const saved = await api.projectBoardSave(next)
      if (projectIdRef.current !== projectId || saved.projectId !== projectId) return
      setBoard(saved)
    } catch (e) {
      if (projectIdRef.current === projectId) {
        setError(e instanceof Error ? e.message : '保存项目画布失败')
      }
    }
  }

  const addNode = async (kind: 'note' | 'asset') => {
    if (board.projectId !== projectId) return
    const id = `${kind}-${Date.now()}`
    const idx = board.nodes.length
    const next: ProjectBoardState = {
      ...board,
      projectId,
      nodes: [
        ...board.nodes,
        {
          id,
          kind,
          label: kind === 'note' ? `便签 ${idx + 1}` : `素材卡片 ${idx + 1}`,
          x: 32 + (idx % 4) * 190,
          y: 32 + Math.floor(idx / 4) * 116,
          width: 164,
          height: 88,
        },
      ],
    }
    await persistBoard(next)
  }

  const adjustZoom = async (delta: number) => {
    const nextScale = Math.max(0.5, Math.min(2, Number((board.transform.scale + delta).toFixed(2))))
    await persistBoard({ ...board, transform: { ...board.transform, scale: nextScale } })
  }

  const panBoard = async (dx: number, dy: number) => {
    await persistBoard({
      ...board,
      transform: { ...board.transform, x: board.transform.x + dx, y: board.transform.y + dy },
    })
  }

  const handleNodeClick = async (nodeId: string) => {
    if (connectMode) {
      if (!connectFrom) {
        setConnectFrom(nodeId)
        return
      }
      if (connectFrom !== nodeId) {
        const edgeId = `edge-${connectFrom}-${nodeId}-${Date.now()}`
        const next: ProjectBoardState = {
          ...board,
          edges: [...board.edges, { id: edgeId, fromId: connectFrom, toId: nodeId, label: '关联' }],
        }
        setConnectFrom(null)
        await persistBoard(next)
      } else {
        setConnectFrom(null)
      }
      return
    }
    setSelectedIds((prev) =>
      prev.includes(nodeId) ? prev.filter((x) => x !== nodeId) : [...prev, nodeId],
    )
  }

  const handleCanvasMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.target !== canvasRef.current) return
    const rect = canvasRef.current.getBoundingClientRect()
    const x = (e.clientX - rect.left - board.transform.x) / board.transform.scale
    const y = (e.clientY - rect.top - board.transform.y) / board.transform.scale
    setMarquee({ x0: x, y0: y, x1: x, y1: y })
  }

  const handleCanvasMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!marquee || !canvasRef.current) return
    const rect = canvasRef.current.getBoundingClientRect()
    const x = (e.clientX - rect.left - board.transform.x) / board.transform.scale
    const y = (e.clientY - rect.top - board.transform.y) / board.transform.scale
    setMarquee((m) => (m ? { ...m, x1: x, y1: y } : null))
  }

  const handleCanvasMouseUp = () => {
    if (!marquee) return
    const minX = Math.min(marquee.x0, marquee.x1)
    const maxX = Math.max(marquee.x0, marquee.x1)
    const minY = Math.min(marquee.y0, marquee.y1)
    const maxY = Math.max(marquee.y0, marquee.y1)
    if (maxX - minX > 6 || maxY - minY > 6) {
      const hit = board.nodes
        .filter((n) => n.x + n.width >= minX && n.x <= maxX && n.y + n.height >= minY && n.y <= maxY)
        .map((n) => n.id)
      setSelectedIds(hit)
    }
    setMarquee(null)
  }

  const previewSelection = async () => {
    if (selectedIds.length === 0) return
    const seq = ++previewSeqRef.current
    const targetProjectId = projectId
    setError(null)
    try {
      const p = await api.projectBoardBuildAiPreview(targetProjectId, selectedIds)
      if (seq !== previewSeqRef.current || projectIdRef.current !== targetProjectId) return
      setPreview(p)
    } catch (e) {
      if (seq === previewSeqRef.current && projectIdRef.current === targetProjectId) {
        setError(e instanceof Error ? e.message : '生成画布交 AI 预览失败')
      }
    }
  }

  return (
    <section aria-label="项目自由画布" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-3 text-xs">
      {error && (
        <div role="alert" className="rounded-control bg-danger-soft px-2.5 py-1.5 text-danger">
          {error}
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium text-foreground">
          项目自由画布 · {board.nodes.length} 节点 · {board.edges.length} 连线 · 缩放 {Math.round(board.transform.scale * 100)}%
        </span>
        <div className="flex flex-wrap items-center gap-1.5">
          <button type="button" onClick={() => void addNode('note')} className={buttonClass('tonal', 'sm')}>
            <PlusIcon className={iconSize.xs} aria-hidden="true" />
            添加便签
          </button>
          <button type="button" onClick={() => void addNode('asset')} className={buttonClass('tonal', 'sm')}>
            <PlusIcon className={iconSize.xs} aria-hidden="true" />
            添加素材
          </button>
          <button
            type="button"
            onClick={() => {
              setConnectMode((v) => !v)
              setConnectFrom(null)
            }}
            className={buttonClass(connectMode ? 'primary' : 'ghost', 'sm')}
          >
            {connectMode ? (connectFrom ? '请点目标节点…' : '连线模式 (开)') : '连线'}
          </button>
          <button type="button" onClick={() => void adjustZoom(0.15)} className={buttonClass('ghost', 'sm')}>
            放大
          </button>
          <button type="button" onClick={() => void adjustZoom(-0.15)} className={buttonClass('ghost', 'sm')}>
            缩小
          </button>
          <button type="button" onClick={() => void panBoard(40, 0)} className={buttonClass('ghost', 'sm')}>
            平移
          </button>
          <button
            type="button"
            disabled={selectedIds.length === 0}
            onClick={() => void previewSelection()}
            className={buttonClass('primary', 'sm')}
          >
            预览所选 ({selectedIds.length}) 交 AI
          </button>
        </div>
      </div>

      <div
        ref={canvasRef}
        aria-label="世界坐标画布区域"
        onMouseDown={handleCanvasMouseDown}
        onMouseMove={handleCanvasMouseMove}
        onMouseUp={handleCanvasMouseUp}
        className="relative h-72 overflow-hidden rounded-control border border-border bg-tonal/40 select-none"
      >
        <div
          style={{
            transform: `translate(${board.transform.x}px, ${board.transform.y}px) scale(${board.transform.scale})`,
            transformOrigin: '0 0',
          }}
          className="pointer-events-none relative h-full w-full"
        >
          <div className="pointer-events-none absolute inset-0 h-full w-full overflow-visible">
            {board.edges.map((edge) => {
              const src = board.nodes.find((n) => n.id === edge.fromId)
              const dst = board.nodes.find((n) => n.id === edge.toId)
              if (!src || !dst) return null
              const x1 = src.x + src.width / 2
              const y1 = src.y + src.height / 2
              const x2 = dst.x + dst.width / 2
              const y2 = dst.y + dst.height / 2
              const dx = x2 - x1
              const dy = y2 - y1
              const length = Math.hypot(dx, dy)
              const angle = Math.atan2(dy, dx)
              return (
                <div
                  key={edge.id}
                  style={{
                    left: `${x1}px`,
                    top: `${y1}px`,
                    width: `${length}px`,
                    height: '1.5px',
                    transformOrigin: '0 50%',
                    transform: `rotate(${angle}rad)`,
                  }}
                  className="pointer-events-none absolute bg-muted-foreground/70"
                />
              )
            })}
          </div>
          {board.nodes.map((node) => {
            const active = selectedIds.includes(node.id)
            return (
              <button
                key={node.id}
                type="button"
                onClick={(e) => {
                  e.stopPropagation()
                  void handleNodeClick(node.id)
                }}
                style={{
                  left: `${node.x}px`,
                  top: `${node.y}px`,
                  width: `${node.width}px`,
                  height: `${node.height}px`,
                }}
                className={`pointer-events-auto absolute flex flex-col items-start justify-between rounded-control border p-2 text-left shadow-soft ${
                  active
                    ? 'border-border-focus bg-tonal-selected text-foreground'
                    : 'border-border bg-surface text-foreground hover:bg-surface-hover'
                }`}
              >
                <span className="text-2xs text-muted-foreground">
                  {node.kind === 'note' ? '便签' : '素材'} ({Math.round(node.x)},{Math.round(node.y)})
                </span>
                <span className="font-medium">{node.label}</span>
              </button>
            )
          })}
          {marquee && (
            <div
              style={{
                left: `${Math.min(marquee.x0, marquee.x1)}px`,
                top: `${Math.min(marquee.y0, marquee.y1)}px`,
                width: `${Math.abs(marquee.x1 - marquee.x0)}px`,
                height: `${Math.abs(marquee.y1 - marquee.y0)}px`,
              }}
              className="pointer-events-none absolute border border-border-focus bg-accent-soft/40"
            />
          )}
        </div>
        {board.nodes.length === 0 && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center text-muted-foreground">
            拖拽框选节点，或点击上方添加便签、素材与连线。
          </div>
        )}
      </div>

      {preview && (
        <div className="flex items-center justify-between gap-2 rounded-control border border-border bg-accent-soft px-3 py-2 text-accent-strong dark:text-accent">
          <span>已预览框选的 {preview.previewItems.length} 项内容，确认授权后仅发送选中项。</span>
          {onSendSelectionToAi && (
            <button
              type="button"
              onClick={() => onSendSelectionToAi(preview)}
              className={buttonClass('primary', 'sm')}
            >
              <CheckIcon className={iconSize.xs} aria-hidden="true" />
              授权发送
            </button>
          )}
        </div>
      )}
    </section>
  )
}
