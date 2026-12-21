/**
 * Workbook Sheet Artifact renderer & pivot/filter toolbar (E03 & E04).
 */
import { useMemo, useState } from 'react'
import { TableIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { ArtifactDocument, SheetQueryResult, SheetWorkbookSpec } from '@/lib/contract'

export function SheetArtifactView({ artifact }: { artifact: ArtifactDocument }) {
  const workbook = useMemo<SheetWorkbookSpec | null>(() => {
    try {
      return JSON.parse(artifact.content) as SheetWorkbookSpec
    } catch {
      return null
    }
  }, [artifact.content])

  const [activeSheet, setActiveSheet] = useState(0)
  const [pivotResult, setPivotResult] = useState<SheetQueryResult | null>(null)
  const tab = workbook?.sheets?.[activeSheet] ?? null
  const rows = tab?.cells ?? workbook?.cells ?? []

  const runQuickPivot = async () => {
    const res = await api.sheetQueryPivot(artifact.conversationId, artifact.id, {
      sheetName: tab?.name ?? null,
      filters: [],
      pivot: { groupBy: 0, valueColumn: Math.min(2, (rows[0]?.length ?? 1) - 1), agg: 'sum' },
    })
    setPivotResult(res)
  }

  return (
    <div className="flex h-full flex-col gap-3 overflow-auto bg-surface p-4 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-2">
        <div className="flex items-center gap-2">
          <TableIcon className={iconSize.sm} aria-hidden="true" />
          <span className="font-medium text-foreground">{artifact.title}</span>
          {workbook?.sheets?.map((s, idx) => (
            <button
              key={s.name}
              type="button"
              onClick={() => setActiveSheet(idx)}
              className={buttonClass(idx === activeSheet ? 'primary' : 'ghost', 'sm')}
            >
              {s.name}
            </button>
          ))}
        </div>
        <button type="button" onClick={() => void runQuickPivot()} className={buttonClass('tonal', 'sm')}>
          分组透视汇总
        </button>
      </div>

      <div className="min-h-0 flex-1 overflow-auto rounded-control border border-border">
        <table className="w-full border-collapse text-left">
          <tbody>
            {rows.map((row, ri) => (
              <tr key={ri} className={ri === 0 ? 'border-b border-border bg-tonal font-medium' : 'border-b border-border/60'}>
                {row.map((cell, ci) => (
                  <td key={ci} className="px-2.5 py-1.5 text-foreground">
                    {cell}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {pivotResult && (
        <div className="rounded-control border border-border bg-tonal/50 p-2.5">
          <div className="font-medium text-foreground">透视总计：{pivotResult.total}</div>
          <div className="mt-1 flex flex-wrap gap-2 text-muted-foreground">
            {pivotResult.pivotRows.map((r) => (
              <span key={r.groupKey} className="rounded-pill bg-surface px-2 py-0.5">
                {r.groupKey}: {r.value} ({r.count})
              </span>
            ))}
          </div>
        </div>
      )}
    </div>
  )
}
