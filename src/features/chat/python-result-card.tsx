import { useState } from 'react'
import {
  CaretDown,
  CaretRight,
  CheckCircle,
  Clock,
  Code,
  Database,
  TerminalWindow,
  WarningCircle,
  XCircle,
} from '@/components/icons/muse'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { ComputeResultDetail, ComputeRunStatus } from '@/lib/contract'

interface StatusMeta {
  label: string
  variant: BadgeVariant
  kind: 'ok' | 'timeout' | 'warning' | 'danger' | 'neutral'
}

function getStatusMeta(result: ComputeResultDetail): StatusMeta {
  if (result.verified) {
    return {
      label: '已通过代码验证',
      variant: 'success',
      kind: 'ok',
    }
  }
  const map: Record<ComputeRunStatus, StatusMeta> = {
    ok: {
      label: '输出超限已截断',
      variant: 'warning',
      kind: 'warning',
    },
    syntaxError: {
      label: '语法错误',
      variant: 'danger',
      kind: 'danger',
    },
    runtimeError: {
      label: '运行错误',
      variant: 'danger',
      kind: 'danger',
    },
    timeout: {
      label: '超时已终止',
      variant: 'warning',
      kind: 'timeout',
    },
    memoryLimit: {
      label: '超出内存限制',
      variant: 'danger',
      kind: 'danger',
    },
    outputLimit: {
      label: '输出超限已截断',
      variant: 'warning',
      kind: 'warning',
    },
    cancelled: {
      label: '已取消',
      variant: 'neutral',
      kind: 'neutral',
    },
  }
  return map[result.status]
}

function StatusIcon({ kind }: { kind: StatusMeta['kind'] }) {
  switch (kind) {
    case 'ok':
      return <CheckCircle className={iconSize.xs} weight="fill" aria-hidden="true" />
    case 'timeout':
      return <Clock className={iconSize.xs} weight="fill" aria-hidden="true" />
    case 'warning':
      return <WarningCircle className={iconSize.xs} weight="fill" aria-hidden="true" />
    case 'neutral':
      return <XCircle className={iconSize.xs} weight="regular" aria-hidden="true" />
    case 'danger':
    default:
      return <XCircle className={iconSize.xs} weight="fill" aria-hidden="true" />
  }
}

function formatStructuredResult(value: unknown): string | null {
  if (value === undefined || value === null) return null
  try {
    return JSON.stringify(value, null, 2)
  } catch {
    return String(value)
  }
}

export interface PythonResultCardProps {
  result: ComputeResultDetail
  defaultOpen?: boolean
  className?: string
}

export function PythonResultCard({
  result,
  defaultOpen = false,
  className,
}: PythonResultCardProps) {
  const [open, setOpen] = useState(defaultOpen || !result.verified)
  const meta = getStatusMeta(result)
  const structuredText = formatStructuredResult(result.structuredResult)
  const hasStdout = result.stdout.trim().length > 0
  const hasStderr = result.stderr.trim().length > 0
  const shortHash = result.inputSha256 ? result.inputSha256.slice(0, 8) : null

  return (
    <div
      className={cn(
        'rounded-card border border-border bg-surface text-foreground overflow-hidden',
        className,
      )}
      data-compute-status={result.status}
      data-compute-verified={result.verified ? 'true' : 'false'}
    >
      <button
        type="button"
        onClick={() => setOpen((prev) => !prev)}
        aria-expanded={open}
        className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left transition-colors hover:bg-surface-hover focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-border-focus"
      >
        <div className="flex min-w-0 items-center gap-2">
          {open ? (
            <CaretDown className={cn(iconSize.xs, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
          ) : (
            <CaretRight className={cn(iconSize.xs, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
          )}
          <TerminalWindow className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
          <span className="truncate text-sm font-medium text-foreground">Python 隔离计算</span>
          <Badge variant={meta.variant} className="shrink-0">
            <StatusIcon kind={meta.kind} />
            {meta.label}
          </Badge>
        </div>
        <div className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
          {result.inputLabel ? (
            <span
              className="inline-flex max-w-36 items-center gap-1 truncate rounded-control bg-tonal px-1.5 py-0.5"
              title={shortHash ? `${result.inputLabel} (校验指纹: ${shortHash})` : result.inputLabel}
            >
              <Database className={iconSize.xs} aria-hidden="true" />
              <span className="truncate">{result.inputLabel}</span>
            </span>
          ) : null}
          <span className="font-mono">{result.durationMs} ms</span>
        </div>
      </button>

      {open ? (
        <div className="divide-y divide-border border-t border-border bg-tonal/40">
          <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-1.5 text-xs text-muted-foreground">
            <span>{result.runtimeVersion}</span>
            <div className="flex items-center gap-2">
              {shortHash ? (
                <span className="font-mono" title={`输入数据校验指纹: ${result.inputSha256}`}>
                  输入 #{shortHash}
                </span>
              ) : null}
              {result.truncated ? (
                <Badge variant="warning">输出已截断</Badge>
              ) : null}
            </div>
          </div>

          {structuredText ? (
            <div className="px-3 py-2">
              <div className="mb-1 text-xs font-medium text-muted-foreground">结构化结果 (JSON)</div>
              <pre className="select-text overflow-x-auto rounded-control border border-border bg-surface p-2 font-mono text-xs leading-relaxed text-foreground">
                {structuredText}
              </pre>
            </div>
          ) : null}

          {hasStdout ? (
            <div className="px-3 py-2">
              <div className="mb-1 text-xs font-medium text-muted-foreground">标准输出</div>
              <pre className="select-text max-h-56 overflow-auto rounded-control border border-border bg-surface p-2 font-mono text-xs leading-relaxed text-foreground whitespace-pre-wrap break-words">
                {result.stdout}
              </pre>
            </div>
          ) : null}

          {hasStderr ? (
            <div className="px-3 py-2">
              <div className="mb-1 text-xs font-medium text-danger">错误输出</div>
              <pre className="select-text max-h-48 overflow-auto rounded-control border border-danger-border bg-danger-soft p-2 font-mono text-xs leading-relaxed text-danger whitespace-pre-wrap break-words">
                {result.stderr}
              </pre>
            </div>
          ) : null}

          <div className="px-3 py-2">
            <div className="mb-1 flex items-center gap-1 text-xs font-medium text-muted-foreground">
              <Code className={iconSize.xs} aria-hidden="true" />
              <span>执行代码</span>
            </div>
            <pre className="select-text max-h-64 overflow-auto rounded-control border border-border bg-surface p-2 font-mono text-xs leading-relaxed text-foreground whitespace-pre-wrap break-words">
              {result.code}
            </pre>
          </div>
        </div>
      ) : null}
    </div>
  )
}
