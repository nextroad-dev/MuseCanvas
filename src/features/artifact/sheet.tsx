/**
 * Workbook Sheet Artifact renderer & pivot/filter toolbar (E03 & E04).
 */
import { useEffect, useMemo, useState } from 'react'
import { TableIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ArtifactDocument,
  ArtifactSummary,
  ChartDataBinding,
  SheetQueryResult,
  SheetWorkbookSpec,
} from '@/lib/contract'

export function SheetArtifactView({
  artifact,
  onUpdated,
}: {
  artifact: ArtifactDocument
  onUpdated?: (doc: ArtifactDocument) => void
}) {
  const workbook = useMemo<SheetWorkbookSpec | null>(() => {
    try {
      return JSON.parse(artifact.content) as SheetWorkbookSpec
    } catch {
      return null
    }
  }, [artifact.content])

  const [activeSheet, setActiveSheet] = useState(0)
  const [pivotResult, setPivotResult] = useState<SheetQueryResult | null>(null)
  const [pyScript, setPyScript] = useState('')
  const [pyResult, setPyResult] = useState<Record<string, unknown> | null>(null)
  const [binding, setBinding] = useState<ChartDataBinding | null>(null)
  const [chartArtifacts, setChartArtifacts] = useState<ArtifactSummary[]>([])
  const [chartTargetId, setChartTargetId] = useState('')
  const [bindRange, setBindRange] = useState('A1:Z100')
  const [importCsv, setImportCsv] = useState('')
  const [importOpen, setImportOpen] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  const tab = workbook?.sheets?.[activeSheet] ?? null
  const rows = tab?.cells ?? workbook?.cells ?? []

  useEffect(() => {
    let cancelled = false
    void api
      .artifactList(artifact.conversationId)
      .then((list) => {
        if (cancelled) return
        const charts = list.filter((item) => item.type === 'chart' && item.id !== artifact.id)
        setChartArtifacts(charts)
        setChartTargetId((current) =>
          current && charts.some((c) => c.id === current) ? current : charts[0]?.id ?? '',
        )
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [artifact.conversationId, artifact.id])

  const runQuickPivot = async () => {
    const res = await api.sheetQueryPivot(artifact.conversationId, artifact.id, {
      sheetName: tab?.name ?? null,
      filters: [],
      pivot: { groupBy: 0, valueColumn: Math.min(2, (rows[0]?.length ?? 1) - 1), agg: 'sum' },
    })
    setPivotResult(res)
  }

  const handleCellBlur = async (ri: number, ci: number, nextVal: string) => {
    if (!workbook) return
    const nextSheets = workbook.sheets.map((s, idx) =>
      idx === activeSheet
        ? {
            ...s,
            cells: s.cells.map((r, rIdx) =>
              rIdx === ri ? r.map((c, cIdx) => (cIdx === ci ? nextVal : c)) : r,
            ),
          }
        : s,
    )
    const updated = await api.sheetUpdateCells(
      artifact.conversationId,
      artifact.id,
      artifact.versionId,
      { ...workbook, sheets: nextSheets },
    )
    onUpdated?.(updated)
    setNotice('已保存表格修改')
  }

  const handleImportCsv = async () => {
    if (!importCsv.trim()) return
    const doc = await api.sheetImportFile(
      artifact.conversationId,
      `${artifact.title} (导入)`,
      'csv',
      importCsv,
    )
    setImportCsv('')
    setImportOpen(false)
    onUpdated?.(doc)
    setNotice('已导入 CSV/XLSX 工作簿')
  }

  const handleExportSheet = async (format: 'csv' | 'xlsx') => {
    try {
      const picked = await api.artifactPickExportPath(`${artifact.title}.${format}`, format)
      if (!picked?.path) return
      const res = await api.sheetExportFile(
        artifact.conversationId,
        artifact.id,
        picked.path,
        format,
        picked.overwriteConfirmed,
      )
      setNotice(
        res.warnings.length > 0
          ? `已导出 ${format.toUpperCase()} 至 ${res.path}（提示：${res.warnings.join('；')}）`
          : `已导出 ${format.toUpperCase()} 至 ${res.path}`,
      )
    } catch (e) {
      setNotice(e instanceof Error ? e.message : '表格导出失败')
    }
  }

  const handleRunPython = async () => {
    if (!pyScript.trim()) return
    const res = await api.sheetRunPythonAnalysis(
      artifact.conversationId,
      artifact.id,
      'A1:Z100',
      pyScript,
      { sheetName: tab?.name ?? null, filters: [], pivot: null },
    )
    setPyResult(res)
  }

  const handleBindChart = async () => {
    if (!chartTargetId) {
      setNotice('请先在当前会话创建一个图表作品，再绑定数据源')
      return
    }
    const scriptHash = typeof pyResult?.scriptHash === 'string' ? pyResult.scriptHash : 'sheet-direct'
    try {
      const bound = await api.chartBindDataset(
        chartTargetId,
        artifact.id,
        artifact.versionId,
        bindRange.trim() || 'A1:Z100',
        scriptHash,
        { x: 'col0', y: 'col1' },
      )
      setBinding(bound)
      setNotice(`已绑定图表数据源 (v=${bound.datasetVersion})`)
    } catch (e) {
      setNotice(e instanceof Error ? e.message : '绑定图表数据源失败')
    }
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
        <div className="flex flex-wrap items-center gap-1.5">
          <button type="button" onClick={() => setImportOpen((v) => !v)} className={buttonClass('ghost', 'sm')}>
            导入 CSV
          </button>
          <button type="button" onClick={() => void handleExportSheet('csv')} className={buttonClass('ghost', 'sm')}>
            导出 CSV
          </button>
          <button type="button" onClick={() => void handleExportSheet('xlsx')} className={buttonClass('ghost', 'sm')}>
            导出 XLSX
          </button>
          <select
            aria-label="绑定目标图表作品"
            value={chartTargetId}
            onChange={(e) => setChartTargetId(e.target.value)}
            className="rounded-control border border-border bg-surface px-1.5 py-1 text-4xs text-foreground"
          >
            <option value="">{chartArtifacts.length === 0 ? '当前会话暂无图表作品' : '选择目标图表…'}</option>
            {chartArtifacts.map((chart) => (
              <option key={chart.id} value={chart.id}>
                {chart.title}
              </option>
            ))}
          </select>
          <input
            type="text"
            value={bindRange}
            onChange={(e) => setBindRange(e.target.value)}
            aria-label="图表数据源范围"
            placeholder="A1:C10"
            className="w-20 rounded-control border border-border bg-surface px-1.5 py-1 text-4xs text-foreground"
          />
          <button
            type="button"
            disabled={!chartTargetId}
            onClick={() => void handleBindChart()}
            className={buttonClass('tonal', 'sm')}
          >
            绑定图表
          </button>
          <button type="button" onClick={() => void runQuickPivot()} className={buttonClass('tonal', 'sm')}>
            分组透视汇总
          </button>
        </div>
      </div>

      {notice && (
        <div role="status" className="rounded-control bg-tonal/60 px-2.5 py-1.5 text-muted-foreground">
          {notice}
        </div>
      )}

      {importOpen && (
        <div className="flex flex-col gap-1.5 rounded-control border border-border bg-tonal/40 p-2">
          <textarea
            rows={3}
            value={importCsv}
            onChange={(e) => setImportCsv(e.target.value)}
            placeholder="粘贴 CSV 内容导入工作簿…"
            className="rounded-control border border-border bg-surface p-2 font-mono text-foreground"
          />
          <div className="flex justify-end gap-1.5">
            <button type="button" onClick={() => setImportOpen(false)} className={buttonClass('ghost', 'sm')}>
              取消
            </button>
            <button type="button" onClick={() => void handleImportCsv()} className={buttonClass('primary', 'sm')}>
              确认导入
            </button>
          </div>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-auto rounded-control border border-border">
        <table className="w-full border-collapse text-left">
          <tbody>
            {rows.map((row, ri) => (
              <tr key={ri} className={ri === 0 ? 'border-b border-border bg-tonal font-medium' : 'border-b border-border/60'}>
                {row.map((cell, ci) => (
                  <td key={ci} className="px-2.5 py-1.5 text-foreground">
                    <input
                      key={`${activeSheet}:${artifact.versionId}:${ri}:${ci}:${cell}`}
                      type="text"
                      defaultValue={cell}
                      aria-label={`单元格 ${ri + 1}-${ci + 1}`}
                      onBlur={(e) => {
                        if (e.target.value !== cell) {
                          void handleCellBlur(ri, ci, e.target.value)
                        }
                      }}
                      className="w-full min-w-16 bg-transparent text-foreground focus:outline-none"
                    />
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <div className="flex flex-wrap items-center gap-2 rounded-control border border-border/70 bg-tonal/40 p-2">
        <input
          type="text"
          value={pyScript}
          onChange={(e) => setPyScript(e.target.value)}
          placeholder="输入 Python 分析代码（授权隔离运行，不改原表）"
          className="min-w-0 flex-1 rounded-control border border-border bg-surface px-2 py-1 font-mono text-foreground"
        />
        <button
          type="button"
          disabled={!pyScript.trim()}
          onClick={() => void handleRunPython()}
          className={buttonClass('tonal', 'sm')}
        >
          Python 分析
        </button>
      </div>

      {pyResult && (
        <div className="rounded-control border border-border bg-tonal/50 p-2 text-muted-foreground">
          Python 聚合输出：{JSON.stringify(pyResult)}
        </div>
      )}

      {binding && (
        <div className="rounded-control border border-border bg-tonal/40 p-2 text-muted-foreground">
          图表数据绑定：{binding.id} · 范围 {binding.range} · 状态 {binding.stale ? '需重算' : '最新'}
        </div>
      )}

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
