import {
  ArrowCounterClockwise,
  FileCsv,
  FileDoc,
  FilePdf,
  FileText,
  FileXls,
  FolderOpen,
  Image as ImageIcon,
  Prohibit,
  WarningCircle,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { ConversationAssetItem } from '@/lib/contract'
import {
  formatAssetKindLabel,
  formatBytes,
  formatSliceSummary,
} from './attachment-helpers'
import type { AssetKind } from './types'

function assetKindIcon(kind: AssetKind) {
  switch (kind) {
    case 'image':
      return <ImageIcon className={iconSize.sm} weight="duotone" />
    case 'csv':
      return <FileCsv className={iconSize.sm} weight="duotone" />
    case 'pdf':
      return <FilePdf className={iconSize.sm} weight="duotone" />
    case 'xlsx':
      return <FileXls className={iconSize.sm} weight="duotone" />
    case 'docx':
      return <FileDoc className={iconSize.sm} weight="duotone" />
    default:
      return <FileText className={iconSize.sm} weight="duotone" />
  }
}

export interface ConversationAssetPickerProps {
  items: readonly ConversationAssetItem[]
  loading?: boolean
  error?: string | null
  busyAssetId?: string | null
  onReuse: (item: ConversationAssetItem) => void
  onRevoke: (item: ConversationAssetItem) => void
  className?: string
}

/**
 * Displays files explicitly authorized for the current conversation (conversation
 * `message_assets` + current project's `selected_for_context` assets), with
 * one-click reuse and explicit revocation.
 */
export function ConversationAssetPicker({
  items,
  loading = false,
  error = null,
  busyAssetId = null,
  onReuse,
  onRevoke,
  className,
}: ConversationAssetPickerProps) {
  return (
    <section
      aria-label="当前会话已授权文件"
      className={cn(
        'w-full max-w-md space-y-2.5 rounded-card border border-border bg-surface p-3 shadow-card',
        className,
      )}
    >
      <header className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-sm font-medium text-foreground">
          <FolderOpen className={iconSize.sm} weight="duotone" />
          <span>已授权文件</span>
        </div>
        <span className="text-xs text-muted-foreground">{items.length} 个可用</span>
      </header>

      {loading && (
        <div className="rounded-control bg-tonal px-3 py-4 text-center text-xs text-muted-foreground">
          正在加载已授权文件…
        </div>
      )}

      {!loading && error && (
        <div className="flex items-start gap-2 rounded-control border border-danger-border bg-danger-soft px-3 py-2 text-xs text-danger">
          <WarningCircle className={cn(iconSize.xs, 'mt-0.5 shrink-0')} />
          <span>{error}</span>
        </div>
      )}

      {!loading && !error && items.length === 0 && (
        <div className="rounded-control bg-tonal px-3 py-4 text-center text-xs text-muted-foreground">
          当前会话暂无已授权文件。上传附件或在项目资料中开启「用于对话」后，可在此快速复用或撤销。
        </div>
      )}

      {!loading && !error && items.length > 0 && (
        <ul className="max-h-72 space-y-1.5 overflow-y-auto pr-0.5">
          {items.map((item) => {
            const isProject = item.source === 'project'
            const isBusy = busyAssetId === item.asset.id
            return (
              <li
                key={`${item.source}:${item.asset.id}`}
                className="flex flex-col gap-2 rounded-control border border-border bg-canvas px-2.5 py-2"
              >
                <div className="flex items-start gap-2">
                  <span className="mt-0.5 shrink-0 text-muted-foreground">
                    {assetKindIcon(item.asset.kind)}
                  </span>
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span
                        className="truncate text-xs font-medium text-foreground"
                        title={item.displayName}
                      >
                        {item.displayName}
                      </span>
                      <Badge variant={isProject ? 'info' : 'neutral'}>
                        {isProject ? '项目资料' : '当前会话'}
                      </Badge>
                    </div>
                    <p className="text-xs text-muted-foreground">
                      {formatAssetKindLabel(item.asset.kind)} · {formatBytes(item.asset.sizeBytes)}
                      {item.lastSlice
                        ? ` · ${formatSliceSummary(item.asset.kind, item.lastSlice)}`
                        : ''}
                    </p>
                  </div>
                </div>

                <div className="flex items-center justify-end gap-1.5">
                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => onReuse(item)}
                    className={buttonClass('tonal', 'sm')}
                  >
                    <ArrowCounterClockwise className={iconSize.xs} />
                    复用
                  </button>
                  <button
                    type="button"
                    disabled={isBusy || isProject}
                    title={
                      isProject
                        ? '来自项目资料授权，请在项目资料列表中关闭「用于对话」以撤销'
                        : '撤销此文件在当前会话中的授权'
                    }
                    onClick={() => onRevoke(item)}
                    className={buttonClass('dangerGhost', 'sm')}
                  >
                    <Prohibit className={iconSize.xs} />
                    撤销授权
                  </button>
                </div>
              </li>
            )
          })}
        </ul>
      )}
    </section>
  )
}
