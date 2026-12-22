/**
 * Version comparison modal for comparing ANY two versions of an Artifact.
 * - Text / Markdown / Code / HTML / SVG: line-by-line unified diff.
 * - Composition: structural diff indexed by stable node ID (`added` / `removed` / `modified`).
 * - Chart: field-level diff table derived cleanly from validated JSON.
 * - Visual types (`html`, `svg`, `chart`, `composition`): side-by-side or toggle preview via
 *   `ArtifactRenderer` (preserving empty `sandbox=""` + strict CSP — never hoisting untrusted DOM).
 * - Restoring an old version always creates a new version (history remains read-only).
 */
import { useEffect, useMemo, useRef, useState } from 'react'
import { motion } from 'motion/react'
import { ArrowCounterClockwiseIcon, ColumnsIcon, SwapIcon, XIcon } from '@/components/icons/muse'
import { cn } from '@/lib/cn'
import { dialogPanelVariants } from '@/lib/motion'
import { buttonClass } from '@/components/ui/button'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { OverlayPortalProvider } from '@/components/ui/overlay-portal'
import { SegmentedControl } from '@/components/ui/segmented-control'
import { Select } from '@/components/ui/select'
import { controlSquare, iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type {
  ArtifactDiff,
  ArtifactDocument,
  ArtifactMultiCompareResult,
  ArtifactNodeDiff,
  ArtifactVersion,
} from '@/lib/contract'
import { ArtifactRenderer } from './artifact-renderer'
import {
  buildMultiCompareScope,
  isMultiCompareCurrent,
  multiCompareScopeKey,
} from './version-compare-helpers'

export type CompareViewMode = 'visual' | 'structure' | 'lines'

export interface VersionCompareModalProps {
  open: boolean
  artifactTitle: string
  versions: ArtifactVersion[]
  fromVersionId: string
  toVersionId: string
  compareIds?: string[]
  fromDoc: ArtifactDocument | null
  toDoc: ArtifactDocument | null
  diff: ArtifactDiff | null
  loading: boolean
  error: string | null
  currentVersionId: string
  reverting: boolean
  onChangeFromVersion: (versionId: string) => void
  onChangeToVersion: (versionId: string) => void
  onRestoreVersion: (versionId: string) => Promise<void>
  onClose: () => void
}

const NODE_STATUS_META: Record<ArtifactNodeDiff['kind'], { label: string; className: string }> = {
  added: { label: '新增', className: 'bg-success-soft text-success' },
  removed: { label: '删除', className: 'bg-danger-soft text-danger' },
  modified: { label: '修改', className: 'bg-warning-soft text-warning' },
  unchanged: { label: '未变', className: 'bg-tonal text-muted-foreground' },
}

function computeChartFieldDiffs(
  fromContent: string,
  toContent: string,
): Array<{ field: string; beforeValue: string; afterValue: string }> {
  try {
    const a: unknown = JSON.parse(fromContent)
    const b: unknown = JSON.parse(toContent)
    if (typeof a !== 'object' || a === null || Array.isArray(a)) return []
    if (typeof b !== 'object' || b === null || Array.isArray(b)) return []
    const oa = a as Record<string, unknown>
    const ob = b as Record<string, unknown>
    const keys = Array.from(new Set([...Object.keys(oa), ...Object.keys(ob)])).sort()
    const rows: Array<{ field: string; beforeValue: string; afterValue: string }> = []
    for (const key of keys) {
      const sa = key in oa ? JSON.stringify(oa[key]) : '—'
      const sb = key in ob ? JSON.stringify(ob[key]) : '—'
      if (sa !== sb) {
        rows.push({ field: key, beforeValue: sa, afterValue: sb })
      }
    }
    return rows
  } catch {
    return []
  }
}

export function VersionCompareModal({
  open,
  artifactTitle,
  versions,
  fromVersionId,
  toVersionId,
  compareIds,
  fromDoc,
  toDoc,
  diff,
  loading,
  error,
  currentVersionId,
  reverting,
  onChangeFromVersion,
  onChangeToVersion,
  onRestoreVersion,
  onClose,
}: VersionCompareModalProps) {
  const [portalEl, setPortalEl] = useState<HTMLDivElement | null>(null)
  const artifactType = diff?.artifactType ?? toDoc?.type ?? fromDoc?.type ?? 'markdown'
  const isVisual =
    artifactType === 'html' ||
    artifactType === 'svg' ||
    artifactType === 'chart' ||
    artifactType === 'composition'
  const hasStructure = artifactType === 'composition' || artifactType === 'chart'

  const defaultMode: CompareViewMode = isVisual ? 'visual' : 'lines'
  const [viewMode, setViewMode] = useState<CompareViewMode>(defaultMode)
  const [visualLayout, setVisualLayout] = useState<'sideBySide' | 'toggle'>('sideBySide')
  const [toggleSide, setToggleSide] = useState<'from' | 'to'>('to')
  const [showUnchangedNodes, setShowUnchangedNodes] = useState(false)
  const [multiCompare, setMultiCompare] = useState<ArtifactMultiCompareResult | null>(null)
  const [multiBusy, setMultiBusy] = useState(false)
  const multiRequestSeqRef = useRef(0)

  const artifactId = toDoc?.id ?? fromDoc?.id ?? null
  const multiScope = useMemo(
    () => buildMultiCompareScope({ artifactId, baseVersionId: fromVersionId, versions }),
    [artifactId, fromVersionId, versions],
  )
  const multiScopeKey = multiCompareScopeKey(multiScope)

  // A03: multi-compare results are tied to one artifact + base version. Changing
  // the base artifact/version (or closing the modal) invalidates old results and
  // cancels any in-flight response from the previous base.
  useEffect(() => {
    multiRequestSeqRef.current += 1
    setMultiCompare(null)
    setMultiBusy(false)
  }, [multiScopeKey, open])

  const visibleMultiCompare = isMultiCompareCurrent(multiCompare, multiScope) ? multiCompare : null

  const handleRunMultiCompare = async () => {
    const scope = multiScope
    const convId = toDoc?.conversationId ?? fromDoc?.conversationId
    if (!scope || !convId) return
    const seq = ++multiRequestSeqRef.current
    setMultiBusy(true)
    try {
      const res = await api.artifactCompareMulti(convId, scope.artifactId, scope.baseVersionId, scope.targets)
      if (seq !== multiRequestSeqRef.current) return
      setMultiCompare(isMultiCompareCurrent(res, scope) ? res : null)
    } catch {
      if (seq === multiRequestSeqRef.current) setMultiCompare(null)
    } finally {
      if (seq === multiRequestSeqRef.current) setMultiBusy(false)
    }
  }

  useEffect(() => {
    if (open) {
      setViewMode(isVisual ? 'visual' : 'lines')
    }
  }, [open, isVisual])

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onClose()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [open, onClose])

  const modeOptions = useMemo(() => {
    const opts: Array<{ value: CompareViewMode; label: string }> = []
    if (isVisual) opts.push({ value: 'visual', label: '预览对比' })
    if (hasStructure) opts.push({ value: 'structure', label: '结构变更' })
    opts.push({ value: 'lines', label: '源码对比' })
    return opts
  }, [isVisual, hasStructure])

  const lineCounts = useMemo(() => {
    if (!diff) return { added: 0, removed: 0 }
    let added = 0
    let removed = 0
    for (const line of diff.lines) {
      if (line.kind === 'added') added += 1
      else if (line.kind === 'removed') removed += 1
    }
    return { added, removed }
  }, [diff])

  const visibleNodeDiffs = useMemo(() => {
    if (!diff) return []
    return showUnchangedNodes ? diff.nodes : diff.nodes.filter((n) => n.kind !== 'unchanged')
  }, [diff, showUnchangedNodes])

  const chartDiffs = useMemo(() => {
    if (!diff || artifactType !== 'chart') return []
    return computeChartFieldDiffs(diff.fromContent, diff.toContent)
  }, [diff, artifactType])

  const activeCompareIds = useMemo(
    () => (compareIds && compareIds.length > 0 ? compareIds : [toVersionId]),
    [compareIds, toVersionId],
  )
  const fromVer = versions.find((v) => v.id === fromVersionId)
  const toVer = versions.find((v) => v.id === toVersionId)
  const canRestoreFrom = !!fromVer && fromVer.id !== currentVersionId
  const titleChanged = !!diff && diff.fromTitle !== diff.toTitle

  return (
    <AnimatedModalShell open={open} onBackdropClick={onClose} containerClassName="p-4">
      <motion.div
        role="dialog"
        aria-modal="true"
        aria-label="版本对比"
        variants={dialogPanelVariants}
        className="relative flex h-[min(86vh,820px)] w-[min(1180px,100%)] flex-col overflow-hidden rounded-panel border border-border bg-surface shadow-modal"
      >
        <OverlayPortalProvider container={portalEl}>
        <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-2.5">
          <div className="flex min-w-0 items-center gap-2">
            <h2 className="truncate text-module text-foreground">版本对比 · {artifactTitle}</h2>
            {diff && (
              <span className="shrink-0 font-mono text-xs text-muted-foreground tabular-nums">
                +{lineCounts.added} / -{lineCounts.removed}
              </span>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <span>基准</span>
              <Select<string>
                aria-label="基准版本"
                variant="compact"
                value={fromVersionId}
                onChange={onChangeFromVersion}
                options={versions.map((v) => ({
                  value: v.id,
                  label: `v${v.versionNumber}${v.label ? ` · ${v.label}` : ''}${v.branchId ? ' [分支]' : ''}${v.id === currentVersionId ? ' (当前)' : ''}`,
                }))}
              />
            </div>
            {activeCompareIds.length > 1 && (
              <span className="rounded-pill bg-tonal px-2 py-0.5 text-xs text-muted-foreground">
                多方案对比 ({activeCompareIds.length})
              </span>
            )}
            <span className="text-xs text-muted-foreground">→</span>
            <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <span>目标</span>
              <Select<string>
                aria-label="目标版本"
                variant="compact"
                value={toVersionId}
                onChange={onChangeToVersion}
                options={versions.map((v) => ({
                  value: v.id,
                  label: `v${v.versionNumber}${v.label ? ` · ${v.label}` : ''}${v.branchId ? ' [分支]' : ''}${v.id === currentVersionId ? ' (当前)' : ''}`,
                }))}
              />
            </div>
            {versions.length >= 2 && (
              <button
                type="button"
                disabled={multiBusy}
                onClick={() => void handleRunMultiCompare()}
                className={buttonClass('tonal', 'sm')}
              >
                {multiBusy ? '对比中…' : '多方案对比'}
              </button>
            )}
            <SegmentedControl<CompareViewMode>
              aria-label="对比视图模式"
              value={viewMode}
              onChange={setViewMode}
              options={modeOptions}
            />
            {canRestoreFrom && fromVer && (
              <button
                type="button"
                disabled={reverting}
                onClick={() => void onRestoreVersion(fromVer.id)}
                className={buttonClass('primary', 'sm')}
              >
                <ArrowCounterClockwiseIcon className={iconSize.xs} aria-hidden="true" />
                {reverting ? '恢复中…' : `恢复 v${fromVer.versionNumber}`}
              </button>
            )}
            <button
              type="button"
              onClick={onClose}
              aria-label="关闭版本对比"
              className={cn(
                'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground',
                controlSquare.xs,
              )}
            >
              <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
            </button>
          </div>
        </header>

        {titleChanged && diff && (
          <div className="shrink-0 border-b border-border bg-tonal px-4 py-1.5 text-xs text-foreground">
            标题变化：<span className="line-through text-muted-foreground">{diff.fromTitle}</span>
            {' → '}
            <span className="font-medium">{diff.toTitle}</span>
          </div>
        )}

        {visibleMultiCompare && visibleMultiCompare.diffs.length > 0 && (
          <div className="shrink-0 border-b border-border bg-tonal/60 px-4 py-2 text-xs">
            <div className="mb-1 flex items-center justify-between">
              <span className="font-medium text-foreground">
                多方案同看结果（基准 {visibleMultiCompare.baseVersionId} · 共 {visibleMultiCompare.diffs.length} 案）
              </span>
              <button
                type="button"
                onClick={() => setMultiCompare(null)}
                className="text-muted-foreground hover:text-foreground"
              >
                收起
              </button>
            </div>
            <div className="flex flex-wrap gap-2">
              {visibleMultiCompare.diffs.map((cmp, idx) => (
                <div key={idx} className="rounded-control border border-border bg-surface px-2.5 py-1 text-foreground">
                  <span className="font-medium">{cmp.toTitle}</span>
                  <span className="ml-1.5 text-muted-foreground">
                    {cmp.identical ? '一致' : `${cmp.lines.filter((l) => l.kind !== 'context').length} 行变更`}
                  </span>
                </div>
              ))}
            </div>
          </div>
        )}

        <div className="min-h-0 flex-1 overflow-auto bg-canvas p-4 select-text">
          {loading ? (
            <div className="flex h-full items-center justify-center text-sm text-muted-foreground" aria-busy="true">
              正在计算差异…
            </div>
          ) : error ? (
            <div role="alert" className="rounded-control bg-danger-soft px-4 py-3 text-xs text-danger">
              {error}
            </div>
          ) : viewMode === 'visual' && isVisual && fromDoc && toDoc ? (
            <div className="flex h-full flex-col gap-3">
              <div className="flex shrink-0 items-center justify-end gap-2">
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => setVisualLayout('sideBySide')}
                    aria-pressed={visualLayout === 'sideBySide'}
                    className={buttonClass(visualLayout === 'sideBySide' ? 'tonal' : 'ghost', 'sm')}
                  >
                    <ColumnsIcon className={iconSize.xs} aria-hidden="true" />
                    并排
                  </button>
                  <button
                    type="button"
                    onClick={() => setVisualLayout('toggle')}
                    aria-pressed={visualLayout === 'toggle'}
                    className={buttonClass(visualLayout === 'toggle' ? 'tonal' : 'ghost', 'sm')}
                  >
                    <SwapIcon className={iconSize.xs} aria-hidden="true" />
                    切换
                  </button>
                  {visualLayout === 'toggle' && (
                    <SegmentedControl<'from' | 'to'>
                      aria-label="切换显示版本"
                      value={toggleSide}
                      onChange={setToggleSide}
                      options={[
                        { value: 'from', label: `v${fromDoc.versionNumber}` },
                        { value: 'to', label: `v${toDoc.versionNumber}` },
                      ]}
                    />
                  )}
                </div>
              </div>
              {visualLayout === 'sideBySide' ? (
                <div className="grid min-h-0 flex-1 grid-cols-1 gap-3 md:grid-cols-2">
                  <div className="flex min-h-[300px] flex-col overflow-hidden rounded-control border border-border bg-surface">
                    <div className="shrink-0 border-b border-border bg-tonal px-3 py-1.5 font-mono text-xs text-muted-foreground">
                      v{fromDoc.versionNumber} · {fromDoc.title}
                    </div>
                    <div className="min-h-0 flex-1 overflow-auto">
                      <ArtifactRenderer artifact={fromDoc} />
                    </div>
                  </div>
                  <div className="flex min-h-[300px] flex-col overflow-hidden rounded-control border border-border bg-surface">
                    <div className="shrink-0 border-b border-border bg-tonal px-3 py-1.5 font-mono text-xs text-muted-foreground">
                      v{toDoc.versionNumber} · {toDoc.title}
                    </div>
                    <div className="min-h-0 flex-1 overflow-auto">
                      <ArtifactRenderer artifact={toDoc} />
                    </div>
                  </div>
                </div>
              ) : (
                <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-control border border-border bg-surface">
                  <div className="shrink-0 border-b border-border bg-tonal px-3 py-1.5 font-mono text-xs text-muted-foreground">
                    正在显示 v{toggleSide === 'from' ? fromDoc.versionNumber : toDoc.versionNumber} ·{' '}
                    {toggleSide === 'from' ? fromDoc.title : toDoc.title}
                  </div>
                  <div className="min-h-0 flex-1 overflow-auto">
                    <ArtifactRenderer artifact={toggleSide === 'from' ? fromDoc : toDoc} />
                  </div>
                </div>
              )}
            </div>
          ) : viewMode === 'structure' && diff ? (
            artifactType === 'composition' ? (
              <div className="flex flex-col gap-3">
                <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
                  <span>显示 {visibleNodeDiffs.length} / {diff.nodes.length} 个节点</span>
                  <label className="flex cursor-pointer items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={showUnchangedNodes}
                      onChange={(e) => setShowUnchangedNodes(e.target.checked)}
                    />
                    显示未变更节点
                  </label>
                </div>
                {visibleNodeDiffs.length === 0 ? (
                  <p className="rounded-control border border-border bg-surface px-4 py-6 text-center text-sm text-muted-foreground">
                    {diff.nodes.length === 0 && !diff.identical
                      ? '请切换到「预览对比」或「源码对比」查看差异。'
                      : '两个版本的节点结构完全一致。'}
                  </p>
                ) : (
                  <div className="flex flex-col gap-2">
                    {visibleNodeDiffs.map((entry) => {
                      const badge = NODE_STATUS_META[entry.kind]
                      return (
                        <div key={entry.nodeId} className="overflow-hidden rounded-control border border-border bg-surface">
                          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border/70 px-3 py-2 text-xs">
                            <div className="flex items-center gap-2">
                              <span className={cn('rounded-pill px-2 py-0.5 font-medium', badge.className)}>
                                {badge.label}
                              </span>
                              <span className="font-mono text-foreground">{entry.nodeId}</span>
                              <span className="text-muted-foreground">{entry.nodeType}</span>
                            </div>
                          </div>
                          {(entry.beforeJson || entry.afterJson) && (
                            <div className="grid grid-cols-1 divide-y divide-border md:grid-cols-2 md:divide-x md:divide-y-0">
                              <pre className="m-0 max-h-56 overflow-auto bg-danger-soft/40 p-2.5 font-mono text-xs whitespace-pre-wrap text-foreground">
                                {entry.beforeJson ?? '（无）'}
                              </pre>
                              <pre className="m-0 max-h-56 overflow-auto bg-success-soft/40 p-2.5 font-mono text-xs whitespace-pre-wrap text-foreground">
                                {entry.afterJson ?? '（已移除）'}
                              </pre>
                            </div>
                          )}
                        </div>
                      )
                    })}
                  </div>
                )}
              </div>
            ) : (
              <div className="overflow-hidden rounded-control border border-border bg-surface">
                {chartDiffs.length === 0 ? (
                  <p className="px-4 py-6 text-center text-sm text-muted-foreground">图表字段完全一致。</p>
                ) : (
                  <table className="w-full border-collapse text-xs">
                    <thead>
                      <tr className="border-b border-border bg-tonal text-left text-muted-foreground">
                        <th className="px-3 py-2 font-medium">字段</th>
                        <th className="px-3 py-2 font-medium">v{fromVer?.versionNumber ?? '?'}</th>
                        <th className="px-3 py-2 font-medium">v{toVer?.versionNumber ?? '?'}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {chartDiffs.map((row) => (
                        <tr key={row.field} className="border-b border-border/70 last:border-b-0 align-top">
                          <td className="px-3 py-2 font-mono font-medium text-foreground">{row.field}</td>
                          <td className="bg-danger-soft/35 px-3 py-2 font-mono break-all text-foreground">{row.beforeValue}</td>
                          <td className="bg-success-soft/35 px-3 py-2 font-mono break-all text-foreground">{row.afterValue}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </div>
            )
          ) : diff ? (
            <div className="overflow-hidden rounded-control border border-border bg-surface">
              <table className="w-full border-collapse font-mono text-xs leading-relaxed">
                <tbody>
                  {diff.lines.map((entry, idx) => (
                    <tr
                      key={idx}
                      className={cn(
                        entry.kind === 'added' && 'bg-success-soft/60',
                        entry.kind === 'removed' && 'bg-danger-soft/60',
                      )}
                    >
                      <td className="w-10 select-none px-2 text-right tabular-nums text-muted-foreground/70">
                        {entry.fromLine ?? ''}
                      </td>
                      <td className="w-10 select-none px-2 text-right tabular-nums text-muted-foreground/70">
                        {entry.toLine ?? ''}
                      </td>
                      <td className="w-5 select-none text-center text-muted-foreground">
                        {entry.kind === 'added' ? '+' : entry.kind === 'removed' ? '-' : ' '}
                      </td>
                      <td className="pr-4 whitespace-pre-wrap break-all text-foreground">{entry.text || '\u00a0'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null}
        </div>
        <div ref={setPortalEl} />
        </OverlayPortalProvider>
      </motion.div>
    </AnimatedModalShell>
  )
}
