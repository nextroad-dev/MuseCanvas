import { Eye, FileText, Trash, Warning } from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { controlSquare, iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { cn } from '@/lib/cn'
import {
  formatAssetKindLabel,
  formatBytes,
  formatSliceSummary,
} from './attachment-helpers'
import type { ProjectAssetBinding } from './types'

function formatParseStatusLabel(status: string): string {
  switch (status) {
    case 'pending':
      return '解析中'
    case 'failed':
      return '解析失败'
    case 'unsupported':
      return '不支持'
    case 'partial':
      return '部分解析'
    case 'cancelled':
      return '已取消'
    default:
      return status
  }
}

export interface ProjectAssetListProps {
  bindings: readonly ProjectAssetBinding[]
  loading?: boolean
  onToggleContext: (assetId: string, selected: boolean) => void
  onPreview?: (binding: ProjectAssetBinding) => void
  onDetach: (binding: ProjectAssetBinding) => void
  className?: string
}

/**
 * Reusable project-asset management list for `src/features/projects/`.
 * Enforces visibility != sendability: only explicitly toggled items enter context.
 * Detaching never silently deletes underlying blobs still referenced elsewhere.
 *
 * Context eligibility mirrors the backend scope rule: only `confirmed` assets are
 * selectable; `parseStatus` is shown as an informational badge and does not gate
 * the switch on its own.
 */
export function canSelectProjectAssetInContext(asset: { confirmed: boolean }): boolean {
  return asset.confirmed
}

export function ProjectAssetList({
  bindings,
  loading = false,
  onToggleContext,
  onPreview,
  onDetach,
  className,
}: ProjectAssetListProps) {
  if (loading) {
    return <p className={cn('text-xs text-muted-foreground', className)}>正在加载项目资料…</p>
  }

  if (bindings.length === 0) {
    return (
      <div className={cn('rounded-card border border-border bg-tonal p-4 text-xs text-muted-foreground', className)}>
        暂无项目资料。
      </div>
    )
  }

  return (
    <div className={cn('divide-y divide-border rounded-card border border-border bg-surface', className)}>
      {bindings.map((binding) => {
        const { asset } = binding
        const selectable = canSelectProjectAssetInContext(asset)
        return (
          <div key={asset.id} className="space-y-2 px-3.5 py-3">
            <div className="flex items-center justify-between gap-3">
              <div className="min-w-0 flex-1 space-y-0.5">
                <div className="flex flex-wrap items-center gap-1.5">
                  <FileText className={cn(iconSize.xs, 'shrink-0 text-muted-foreground')} />
                  <span className="truncate text-sm font-medium text-foreground" title={binding.displayName}>
                    {binding.displayName}
                  </span>
                  <Badge variant="neutral">{formatAssetKindLabel(asset.kind)}</Badge>
                  {!asset.confirmed && (
                    <Badge variant="warning">
                      <Warning className={iconSize.xs} />
                      待确认
                    </Badge>
                  )}
                  {asset.parseStatus !== 'parsed' && (
                    <Badge variant="warning">
                      <Warning className={iconSize.xs} />
                      {formatParseStatusLabel(asset.parseStatus)}
                    </Badge>
                  )}
                </div>
                <p className="text-xs text-muted-foreground">
                  {formatBytes(asset.sizeBytes)} · {formatSliceSummary(asset.kind, binding.selectedSlice)}
                </p>
              </div>

              <div className="flex shrink-0 items-center gap-2">
                <div className="flex items-center gap-1.5">
                  <label
                    htmlFor={`mc-proj-asset-${asset.id}`}
                    className="text-xs text-muted-foreground"
                  >
                    用于对话
                  </label>
                  <Switch
                    id={`mc-proj-asset-${asset.id}`}
                    checked={binding.selectedForContext}
                    disabled={!selectable}
                    onCheckedChange={(checked) => onToggleContext(asset.id, checked)}
                  />
                </div>
                {onPreview && (
                  <button
                    type="button"
                    aria-label={`预览 ${binding.displayName}`}
                    title="预览与修改范围"
                    onClick={() => onPreview(binding)}
                    className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
                  >
                    <Eye className={iconSize.sm} />
                  </button>
                )}
                <button
                  type="button"
                  aria-label={`移出项目 ${binding.displayName}`}
                  title="从项目移出"
                  onClick={() => onDetach(binding)}
                  className={cn(buttonClass('dangerGhost', 'sm'), controlSquare.sm, 'px-0')}
                >
                  <Trash className={iconSize.sm} />
                </button>
              </div>
            </div>
          </div>
        )
      })}
    </div>
  )
}
