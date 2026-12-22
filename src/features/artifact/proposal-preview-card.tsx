/**
 * Preview & single-approval banner/panel for targeted AI edit proposals ("让 AI 修改").
 * - Uses frozen `ArtifactEditProposal` contract DTO directly.
 * - For HTML / SVG / Chart / Composition, builds an in-memory preview copy without committing
 *   and renders BOTH before/after inside `ArtifactRenderer` (`sandbox=""` + strict CSP).
 * - Apply commits ONLY via explicit user approval in a Rust write transaction.
 * - Reject creates zero new versions.
 */
import { useMemo, useState } from 'react'
import { CheckIcon, WarningCircleIcon, XIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { SegmentedControl } from '@/components/ui/segmented-control'
import { iconSize } from '@/components/ui/size'
import type {
  ArtifactDocument,
  ArtifactEditProposal,
  ProposalDecisionEntry,
} from '@/lib/contract'
import { ArtifactRenderer } from './artifact-renderer'
import type { CompositionNode, CompositionSpec } from './spec'

export interface ProposalPreviewCardProps {
  proposal: ArtifactEditProposal
  currentDoc: ArtifactDocument
  busy: boolean
  onApprove: (proposalId: string) => Promise<void>
  onReject: (proposalId: string) => Promise<void>
  batchProposals?: ArtifactEditProposal[]
  onResolveBatch?: (decisions: ProposalDecisionEntry[]) => Promise<void>
}

function replaceCompositionNodeInTree(
  node: CompositionNode,
  nodeId: string,
  replacement: CompositionNode,
): CompositionNode {
  if (node.id === nodeId) return replacement
  if ('children' in node && Array.isArray(node.children)) {
    return {
      ...node,
      children: node.children.map((child) => replaceCompositionNodeInTree(child, nodeId, replacement)),
    } as CompositionNode
  }
  return node
}

/**
 * Mirrors the backend v2 rule: proposed `{id, type, name, ...fields}` becomes a pool
 * entry `{name, type, props: {...fields}}`. `id`/`type`/`name` are pool-level metadata and
 * are kept out of `props`; `name` stays a top-level entry field.
 */
function stripIdType(node: Record<string, unknown>): Record<string, unknown> {
  const { id: _id, type: _type, name: _name, ...rest } = node
  return rest
}

function buildV2PoolAfterDoc(
  currentDoc: ArtifactDocument,
  proposal: ArtifactEditProposal,
  nodeId: string,
  raw: Record<string, unknown>,
): ArtifactDocument | null {
  const nextNode = JSON.parse(proposal.proposedFragment) as Record<string, unknown>
  if (!nextNode || typeof nextNode !== 'object' || typeof nextNode.type !== 'string') return null
  const pool = raw.components
  if (!pool || typeof pool !== 'object' || Array.isArray(pool)) return null
  const poolRecord = pool as Record<string, unknown>
  const existing = poolRecord[nodeId] as Record<string, unknown> | undefined
  if (!existing || typeof existing !== 'object') return null
  const poolName = typeof nextNode.name === 'string' ? nextNode.name : undefined
  const nextPool: Record<string, unknown> = {
    ...poolRecord,
    [nodeId]: {
      ...existing,
      type: nextNode.type,
      ...(poolName !== undefined ? { name: poolName } : {}),
      props: stripIdType(nextNode),
    },
  }
  return {
    ...currentDoc,
    title: proposal.proposedTitle ?? currentDoc.title,
    content: JSON.stringify({ ...raw, components: nextPool }, null, 2),
  }
}

/**
 * Builds an in-memory preview document for a pending proposal without committing.
 * Exported for focused regression tests. Returns `null` when the target cannot be previewed.
 */
export function buildPreviewAfterDoc(
  currentDoc: ArtifactDocument,
  proposal: ArtifactEditProposal,
): ArtifactDocument | null {
  try {
    if (proposal.target.kind === 'wholeDocument') {
      return {
        ...currentDoc,
        title: proposal.proposedTitle ?? currentDoc.title,
        content: proposal.proposedFragment,
      }
    }
    if (proposal.target.kind === 'compositionNode' && proposal.target.nodeId) {
      const nodeId = proposal.target.nodeId
      const parsed = JSON.parse(currentDoc.content) as Record<string, unknown>
      if (parsed.schemaVersion === 2) {
        return buildV2PoolAfterDoc(currentDoc, proposal, nodeId, parsed)
      }
      const nextNode = JSON.parse(proposal.proposedFragment) as CompositionNode
      const v1Spec = parsed as unknown as CompositionSpec
      const nextSpec: CompositionSpec = {
        ...v1Spec,
        root: replaceCompositionNodeInTree(v1Spec.root, nodeId, nextNode) as CompositionSpec['root'],
      }
      return {
        ...currentDoc,
        title: proposal.proposedTitle ?? currentDoc.title,
        content: JSON.stringify(nextSpec, null, 2),
      }
    }
    return null
  } catch {
    return null
  }
}

function describeTarget(proposal: ArtifactEditProposal): string {
  const t = proposal.target
  if (t.previewText) return t.previewText
  if (t.kind === 'compositionNode' && t.nodeId) return `节点 ${t.nodeId}`
  if (t.kind === 'codeLines' && t.startLine) {
    return t.endLine && t.endLine !== t.startLine
      ? `第 ${t.startLine}–${t.endLine} 行`
      : `第 ${t.startLine} 行`
  }
  if (t.kind === 'markdownParagraph' && t.startLine) {
    return t.endLine && t.endLine !== t.startLine
      ? `第 ${t.startLine}–${t.endLine} 行段落`
      : `第 ${t.startLine} 行段落`
  }
  return '整个作品'
}

export function ProposalPreviewCard({
  proposal,
  currentDoc,
  busy,
  onApprove,
  onReject,
  batchProposals,
  onResolveBatch,
}: ProposalPreviewCardProps) {
  const isStale = proposal.baseVersionId !== currentDoc.versionId || proposal.status === 'stale'
  const [decisions, setDecisions] = useState<Record<string, 'accept' | 'reject' | 'keep'>>({})
  const commitBatch = async () => {
    if (!batchProposals || !onResolveBatch || isStale) return
    const entries: ProposalDecisionEntry[] = batchProposals.map((item) => ({
      proposalId: item.id,
      decision: decisions[item.id] ?? 'keep',
    }))
    await onResolveBatch(entries)
  }
  const afterDoc = useMemo(
    () => (isStale ? null : buildPreviewAfterDoc(currentDoc, proposal)),
    [currentDoc, proposal, isStale],
  )
  const canVisualPreview =
    !!afterDoc &&
    (currentDoc.type === 'html' ||
      currentDoc.type === 'svg' ||
      currentDoc.type === 'chart' ||
      currentDoc.type === 'composition')
  const [mode, setMode] = useState<'diff' | 'before' | 'after'>('diff')
  // When no visual after-doc can be built (stale or unsupported target), force the diff fallback.
  const effectiveMode: 'diff' | 'before' | 'after' = afterDoc ? mode : 'diff'

  return (
    <section
      aria-label="局部修改提案预览"
      className="flex shrink-0 flex-col gap-2.5 border-b border-border bg-tonal/70 px-4 py-3 text-xs"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="font-medium text-foreground">
            待确认修改 · {describeTarget(proposal)}
          </span>
          {proposal.changeSummary && (
            <span className="text-muted-foreground">· {proposal.changeSummary}</span>
          )}
        </div>

        <div className="flex items-center gap-2">
          {canVisualPreview && (
            <SegmentedControl<'diff' | 'before' | 'after'>
              aria-label="提案预览模式"
              value={mode}
              onChange={setMode}
              options={[
                { value: 'diff', label: '差异' },
                { value: 'before', label: '修改前' },
                { value: 'after', label: '修改后' },
              ]}
            />
          )}
          <button
            type="button"
            disabled={busy}
            onClick={() => void onReject(proposal.id)}
            className={buttonClass('tonal', 'sm')}
          >
            <XIcon className={iconSize.xs} aria-hidden="true" />
            拒绝
          </button>
          <button
            type="button"
            disabled={busy || isStale}
            onClick={() => void onApprove(proposal.id)}
            className={buttonClass('primary', 'sm')}
          >
            <CheckIcon className={iconSize.xs} aria-hidden="true" />
            {busy ? '写入中…' : '接受并生成新版'}
          </button>
        </div>
      </div>

      {isStale && (
        <div role="alert" className="flex items-center gap-1.5 rounded-control border border-warning-border bg-warning-soft px-2.5 py-1.5 text-warning">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          基准版本已过期，已禁止覆盖当前版本；请重新选择目标后再发起修改。
        </div>
      )}

      {batchProposals && batchProposals.length > 1 && onResolveBatch && (
        <div className="flex flex-col gap-1.5 rounded-control border border-border bg-surface p-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium text-foreground">批量提案逐项取舍 ({batchProposals.length} 项)</span>
            <button
              type="button"
              disabled={busy || isStale}
              onClick={() => void commitBatch()}
              className={buttonClass('primary', 'sm')}
            >
              提交批量取舍
            </button>
          </div>
          <ul className="m-0 flex list-none flex-col gap-1 p-0">
            {batchProposals.map((item) => {
              const choice = decisions[item.id] ?? 'keep'
              return (
                <li key={item.id} className="flex flex-wrap items-center justify-between gap-2 rounded-sm border border-border/60 px-2 py-1">
                  <span className="truncate text-foreground">{describeTarget(item)}</span>
                  <div className="flex items-center gap-1">
                    {(['accept', 'reject', 'keep'] as const).map((opt) => (
                      <button
                        key={opt}
                        type="button"
                        onClick={() => setDecisions((prev) => ({ ...prev, [item.id]: opt }))}
                        className={buttonClass(choice === opt ? 'primary' : 'ghost', 'sm')}
                      >
                        {opt === 'accept' ? '接受' : opt === 'reject' ? '拒绝' : '保留'}
                      </button>
                    ))}
                  </div>
                </li>
              )
            })}
          </ul>
        </div>
      )}

      {effectiveMode === 'diff' ? (
        <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
          <div className="overflow-hidden rounded-control border border-border bg-surface">
            <div className="border-b border-border/70 bg-danger-soft/50 px-2.5 py-1 font-medium text-danger">
              修改前
            </div>
            <pre className="m-0 max-h-40 overflow-auto p-2.5 font-mono text-xs whitespace-pre-wrap break-all text-foreground">
              {proposal.originalFragment}
            </pre>
          </div>
          <div className="overflow-hidden rounded-control border border-border bg-surface">
            <div className="border-b border-border/70 bg-success-soft/50 px-2.5 py-1 font-medium text-success">
              修改后
            </div>
            <pre className="m-0 max-h-40 overflow-auto p-2.5 font-mono text-xs whitespace-pre-wrap break-all text-foreground">
              {proposal.proposedFragment}
            </pre>
          </div>
        </div>
      ) : (
        <div className="h-72 overflow-hidden rounded-control border border-border bg-surface">
          <ArtifactRenderer
            artifact={effectiveMode === 'before' ? currentDoc : afterDoc!}
          />
        </div>
      )}
    </section>
  )
}
