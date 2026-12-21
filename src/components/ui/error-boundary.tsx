import { Component, type ErrorInfo, type ReactNode } from 'react'
import { ArrowClockwiseIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'

export interface ErrorBoundaryProps {
  children: ReactNode
  /** Compact mode for inline cards/messages; panel mode fills a pane. */
  variant?: 'inline' | 'panel'
  /** Optional title shown when an unexpected rendering error is caught. */
  title?: string
  /** Optional key; when it changes, the error state resets automatically. */
  resetKey?: string | number | null
  /** HTML element tag for the fallback container (use 'li' inside lists). */
  as?: 'div' | 'li'
  className?: string
  /** Optional extra actions rendered next to the retry button (panel variant only). */
  fallbackActions?: ReactNode
  /** Optional retry override; when supplied, caller handles confirmation/dedup and resets via `resetKey`. */
  onRetry?: () => void
  /** Optional callback fired when a render error is caught. */
  onError?: (error: Error, info: ErrorInfo) => void
  /** Optional disabled state for the retry button when `onRetry` is supplied. */
  retryDisabled?: boolean
  /** Optional label override for the retry button. */
  retryLabel?: string
}

interface ErrorBoundaryState {
  hasError: boolean
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { hasError: false }

  static getDerivedStateFromError(): ErrorBoundaryState {
    return { hasError: true }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('[ErrorBoundary]', error, info.componentStack)
    this.props.onError?.(error, info)
  }

  componentDidUpdate(prevProps: ErrorBoundaryProps) {
    if (this.state.hasError && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ hasError: false })
    }
  }

  private handleReset = () => {
    if (this.props.onRetry) {
      this.props.onRetry()
      return
    }
    this.setState({ hasError: false })
  }

  render() {
    if (!this.state.hasError) {
      return this.props.children
    }
    const {
      variant = 'inline',
      title = '该区域渲染出现异常',
      as = 'div',
      className,
      fallbackActions,
      retryDisabled = false,
      retryLabel = '重新显示',
    } = this.props
    const FallbackTag = as
    if (variant === 'panel') {
      return (
        <FallbackTag
          role="alert"
          className={cn(
            'flex h-full min-h-0 flex-1 flex-col items-center justify-center gap-3 bg-canvas px-6 py-8 text-center',
            as === 'li' && 'list-none',
            className,
          )}
        >
          <WarningCircleIcon className={cn(iconSize.lg, 'text-danger')} aria-hidden="true" />
          <div className="flex flex-col gap-1">
            <p className="text-sm font-medium text-foreground">{title}</p>
            <p className="text-xs text-muted-foreground">其他区域不受影响，可以尝试重新显示。</p>
          </div>
          <div className="flex flex-wrap items-center justify-center gap-2">
            <button
              type="button"
              disabled={retryDisabled}
              onClick={this.handleReset}
              className={buttonClass('tonal', 'sm')}
            >
              <ArrowClockwiseIcon className={iconSize.sm} aria-hidden="true" />
              {retryLabel}
            </button>
            {fallbackActions}
          </div>
        </FallbackTag>
      )
    }
    return (
      <FallbackTag
        role="alert"
        className={cn(
          'flex items-center justify-between gap-3 rounded-card bg-danger-soft px-4 py-3 text-sm text-danger',
          as === 'li' && 'list-none',
          className,
        )}
      >
        <div className="flex min-w-0 items-center gap-2">
          <WarningCircleIcon className={cn(iconSize.md, 'shrink-0')} aria-hidden="true" />
          <span className="min-w-0 truncate">{title}</span>
        </div>
        <button
          type="button"
          disabled={retryDisabled}
          onClick={this.handleReset}
          className={buttonClass('tonal', 'sm', 'shrink-0 bg-surface')}
        >
          <ArrowClockwiseIcon className={iconSize.xs} aria-hidden="true" />
          {retryLabel}
        </button>
      </FallbackTag>
    )
  }
}
