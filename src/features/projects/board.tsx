/**
 * Project-level freeform canvas board (F01): world-coordinate nodes, sticky notes,
 * edges, pan/zoom transform, and marquee selection consent preview for AI handoff.
 */
import { useEffect, useState } from 'react'
import { CheckIcon, PlusIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ProjectBoardSelectionPayload,
  ProjectBoardState,
} from '@/lib/contract'

export function ProjectBoardView({
  projectId,
  onSendSelectionToAi,
}: {
  projectId: string
  onSendSelectionToAi?: (payload: ProjectBoardSelectionPayload) => void
}) {
  const [board, setBoard] = useState<ProjectBoardState>({
    projectId,
    nodes: [],
    edges: [],
    transform: { x: 0, y: 0, scale: 1 },
  })
  const [selectedIds, setSelectedIds] = useState<string[]>([])
  const [preview, setPreview] = useState<ProjectBoardSelectionPayload | null>(null)

  useEffect(() => {
    void api.projectBoardGet(projectId).then(setBoard)
  }, [projectId])

  const addStickyNote = async () => {
    const id = `note-${Date.now()}`
    const next: ProjectBoardState = {
      ...board,
      nodes: [
        ...board.nodes,
        {
          id,
          kind: 'note',
          label: `便签 ${board.nodes.length + 1}`,
          x: 40 + board.nodes.length * 24,
          y: 40 + board.nodes.length * 16,
          width: 180,
          height: 96,
        },
      ],
    }
    const saved = await api.projectBoardSave(next)
    setBoard(saved)
  }

  const previewSelection = async () => {
    if (selectedIds.length === 0) return
    const p = await api.projectBoardBuildAiPreview(projectId, selectedIds)
    setPreview(p)
  }

  return (
    <section aria-label="项目自由画布" className="flex flex-col gap-3 rounded-control border border-border bg-surface p-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium text-foreground">
          项目自由画布 · {board.nodes.length} 节点 · {board.edges.length} 连线 · 缩放 {Math.round(board.transform.scale * 100)}%
        </span>
        <div className="flex items-center gap-1.5">
          <button type="button" onClick={() => void addStickyNote()} className={buttonClass('tonal', 'sm')}>
            <PlusIcon className={iconSize.xs} aria-hidden="true" />
            添加便签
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

      <div className="flex flex-wrap gap-2 rounded-control border border-border bg-tonal/40 p-3">
        {board.nodes.map((node) => {
          const active = selectedIds.includes(node.id)
          return (
            <button
              key={node.id}
              type="button"
              onClick={() =>
                setSelectedIds((prev) =>
                  prev.includes(node.id) ? prev.filter((x) => x !== node.id) : [...prev, node.id],
                )
              }
              className={buttonClass(active ? 'primary' : 'tonal', 'sm')}
            >
              {node.label}
            </button>
          )
        })}
        {board.nodes.length === 0 && (
          <span className="text-muted-foreground">暂无画布节点，可添加便签或拖入项目素材。</span>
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
