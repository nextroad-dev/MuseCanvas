/**
 * Unified ArtifactRenderer dispatching all 6 Artifact types:
 * `markdown`, `code`, `html`, `svg`, `chart`, and `composition`.
 * Retains invalid-spec repair callback ("让 AI 修复") and read-only source badges.
 * HTML previews run in a dedicated origin (`musecanvas-artifact://`) with `sandbox="allow-scripts"`
 * and no same-origin access; SVG previews (including SVG inside composition) stay fully static
 * inside `sandbox=""`.
 */
import { lazy, Suspense, useMemo } from 'react'
import { PencilSimpleIcon } from '@/components/icons/muse'
import { iconSize } from '@/components/ui/size'
import type {
  ArtifactDocument,
  ArtifactEditTargetRef,
  SourceBindingView,
} from '@/lib/contract'
import { MarkdownView } from '@/features/chat/markdown'
import { CodeSnippet, CompositionRenderer } from './composition-renderer'
import { ChatScope } from './component-chat'
import { HTML_PREVIEW_SANDBOX, useHtmlPreview } from './html-preview'
import { parseChartSpec, parseCompositionSpec } from './spec'
import { SvgPreview } from './svg-preview'
import { sha256Hex } from './target-locator'

const LazyEChartsRenderer = lazy(() =>
  import('./echarts-renderer').then((m) => ({ default: m.EChartsRenderer })),
)

export interface ArtifactRendererProps {
  live?: boolean
  artifact: ArtifactDocument
  onSelectTarget?: (targetRef: ArtifactEditTargetRef) => void
  sources?: SourceBindingView[]
  onOpenSource?: (localLabel: string) => void
}

function InvalidSpecFallback({
  label,
  error,
  content,
  onRepair,
}: {
  label: string
  error: string
  content: string
  onRepair?: () => void
}) {
  return (
    <div className="flex h-full flex-col gap-3 p-5">
      <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-control bg-warning-soft px-3.5 py-2.5 text-xs text-warning">
        <span className="min-w-0 flex-1 break-words">
          {label}校验失败：{error}
        </span>
        {onRepair && (
          <button
            type="button"
            onClick={onRepair}
            className="inline-flex h-6 shrink-0 items-center gap-1 rounded-sm bg-surface px-2 text-xs text-foreground motion-press hover:bg-tonal-hover"
          >
            <PencilSimpleIcon className={iconSize.xs} aria-hidden="true" />
            让 AI 修复
          </button>
        )}
      </div>
      <pre className="m-0 min-h-0 flex-1 overflow-auto rounded-control border border-border bg-surface p-3 font-mono text-xs whitespace-pre-wrap text-foreground">
        {content}
      </pre>
    </div>
  )
}

function HtmlArtifactPreview({
  title,
  html,
}: {
  title: string
  html: string
}) {
  const preview = useHtmlPreview(html)
  return (
    <div className="flex h-full flex-col bg-surface">
      {preview.error ? (
        <div role="alert" className="p-5 text-xs text-warning">
          <span className="rounded-control bg-warning-soft px-3 py-2">HTML 预览不可用：{preview.error}</span>
        </div>
      ) : preview.ready && (preview.src || preview.srcDoc) ? (
        <iframe
          title={title}
          sandbox={HTML_PREVIEW_SANDBOX}
          referrerPolicy="no-referrer"
          src={preview.src ?? undefined}
          srcDoc={preview.src ? undefined : (preview.srcDoc ?? undefined)}
          className="min-h-0 w-full flex-1 border-0 bg-surface"
        />
      ) : (
        <div className="min-h-0 flex-1" aria-busy="true" />
      )}
    </div>
  )
}

function SourcesFooter({
  sources,
  onOpenSource,
}: {
  sources: SourceBindingView[]
  onOpenSource?: (localLabel: string) => void
}) {
  if (sources.length === 0) return null
  return (
    <footer
      aria-label="作品引用来源"
      className="flex shrink-0 flex-wrap items-center gap-1.5 border-t border-border bg-tonal/60 px-4 py-2 text-xs"
    >
      <span className="text-muted-foreground">来源：</span>
      {sources.map((src) => (
        <button
          key={src.bindingId}
          type="button"
          onClick={() => onOpenSource?.(src.localLabel)}
          className="inline-flex items-center gap-1 rounded-pill border border-border bg-surface px-2 py-0.5 font-mono text-xs text-foreground motion-press hover:bg-tonal-hover"
          title={src.snapshot.title}
        >
          <span>[{src.localLabel}]</span>
          <span className="max-w-36 truncate font-sans text-muted-foreground">{src.snapshot.title}</span>
          {src.verificationStatus === 'assetMissing' && (
            <span className="font-sans text-warning">（附件缺失）</span>
          )}
          {src.verificationStatus === 'unverified' && (
            <span className="font-sans text-warning">（待核实）</span>
          )}
        </button>
      ))}
    </footer>
  )
}

export function ArtifactRenderer({
  live,
  artifact,
  onSelectTarget,
  sources,
  onOpenSource,
}: ArtifactRendererProps) {
  const chartParsed = useMemo(
    () => (artifact.type === 'chart' ? parseChartSpec(artifact.content) : null),
    [artifact.type, artifact.content],
  )
  const compParsed = useMemo(
    () => (artifact.type === 'composition' ? parseCompositionSpec(artifact.content) : null),
    [artifact.type, artifact.content],
  )

  const emitRepairRequest = async (error: string) => {
    if (!onSelectTarget) return
    const originalHash = await sha256Hex(artifact.content)
    const brief = error.replace(/\s+/g, ' ').slice(0, 120)
    onSelectTarget({
      conversationId: artifact.conversationId,
      artifactId: artifact.id,
      versionId: artifact.versionId,
      artifactTitle: artifact.title,
      artifactType: artifact.type,
      target: {
        kind: 'wholeDocument',
        headingPath: [],
        previewText: `校验失败，请修复：${brief}`,
      },
      originalHash,
      originalFragment: artifact.content,
    })
  }

  const withSourcesFooter = (body: React.ReactNode) => (
    <div className="flex h-full min-h-0 flex-col bg-surface">
      <div className="min-h-0 flex-1 overflow-hidden">{body}</div>
      {sources && sources.length > 0 && (
        <SourcesFooter sources={sources} onOpenSource={onOpenSource} />
      )}
    </div>
  )

  switch (artifact.type) {
    case 'markdown':
      return withSourcesFooter(
        <div className="h-full overflow-auto bg-surface">
          <MarkdownView text={artifact.content} className="mx-auto max-w-reading px-6 py-6" />
        </div>,
      )
    case 'code':
      return withSourcesFooter(
        <CodeSnippet
          code={artifact.content}
          language={artifact.language}
          title={artifact.title}
          fullHeight
        />,
      )
    case 'html': {
      return withSourcesFooter(
        <HtmlArtifactPreview
          title={artifact.title}
          html={artifact.content}
        />,
      )
    }
    case 'svg':
      return withSourcesFooter(
        <SvgPreview title={artifact.title} content={artifact.content} />,
      )
    case 'chart': {
      if (!chartParsed || !chartParsed.ok) {
        return withSourcesFooter(
          <InvalidSpecFallback
            label="图表配置"
            error={chartParsed && !chartParsed.ok ? chartParsed.error : '未知错误'}
            content={artifact.content}
            onRepair={onSelectTarget ? () => void emitRepairRequest(chartParsed && !chartParsed.ok ? chartParsed.error : '未知错误') : undefined}
          />,
        )
      }
      return withSourcesFooter(
        <div className="h-full overflow-auto bg-surface p-6">
          <div className="mx-auto flex max-w-content flex-col gap-3">
            <Suspense fallback={<div className="h-80 rounded-control bg-tonal/60" aria-busy="true" />}>
              <LazyEChartsRenderer spec={chartParsed.value} height={360} />
            </Suspense>
          </div>
        </div>,
      )
    }
    case 'composition': {
      if (!compParsed || !compParsed.ok) {
        return withSourcesFooter(
          <InvalidSpecFallback
            label="组合页面配置"
            error={compParsed && !compParsed.ok ? compParsed.error : '未知错误'}
            content={artifact.content}
            onRepair={onSelectTarget ? () => void emitRepairRequest(compParsed && !compParsed.ok ? compParsed.error : '未知错误') : undefined}
          />,
        )
      }
      return withSourcesFooter(
        <div className="h-full overflow-auto bg-surface">
          <ChatScope.Provider key={artifact.id+artifact.versionId} value={compParsed.value.schemaVersion===2 ? {doc:artifact,root:compParsed.value.root,live:!!live}:null}>
            <CompositionRenderer spec={compParsed.value} />
          </ChatScope.Provider>
        </div>,
      )
    }
  }
}
