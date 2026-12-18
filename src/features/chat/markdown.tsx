import { memo, useState } from 'react'
import Markdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { CheckIcon, CopyIcon } from '@phosphor-icons/react'
import { cn } from '@/lib/cn'
import { iconSize } from '@/components/ui/size'

// Raw HTML in model output is never rendered: no rehype-raw, and `skipHtml` drops it.

interface HastNode {
  type: string
  value?: string
  tagName?: string
  properties?: { className?: unknown }
  children?: HastNode[]
}

function hastText(node: HastNode | undefined): string {
  if (!node) return ''
  if (node.type === 'text') return node.value ?? ''
  return (node.children ?? []).map(hastText).join('')
}

function CodeBlock({ node }: { node?: HastNode }) {
  const code = node?.children?.find((c) => c.tagName === 'code')
  const text = hastText(code).replace(/\n$/, '')
  const classes = code?.properties?.className
  const lang = (Array.isArray(classes) ? classes : [])
    .map(String)
    .find((c) => c.startsWith('language-'))
    ?.slice('language-'.length)
  const [copied, setCopied] = useState(false)

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text)
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    } catch {
      /* clipboard unavailable */
    }
  }

  return (
    <div className="my-3 overflow-hidden rounded-card bg-tonal">
      <div className="flex h-(--control-sm) items-center justify-between pr-1 pl-4">
        <span className="font-mono text-xs text-muted-foreground">{lang ?? 'text'}</span>
        <button
          type="button"
          onClick={copy}
          aria-label={copied ? '已复制' : '复制代码'}
          className="inline-flex h-(--control-xs) items-center gap-1 rounded-control px-2 text-xs text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground"
        >
          {copied ? (
            <CheckIcon className={iconSize.xs} aria-hidden="true" />
          ) : (
            <CopyIcon className={iconSize.xs} aria-hidden="true" />
          )}
          {copied ? '已复制' : '复制'}
        </button>
      </div>
      <pre className="m-0 overflow-x-auto px-4 pb-3 font-mono text-sm leading-relaxed">
        <code>{text}</code>
      </pre>
    </div>
  )
}

const components: Components = {
  pre: ({ node }) => <CodeBlock node={node as HastNode} />,
  code: ({ children }) => <code className="rounded-sm bg-tonal px-1 py-0.5 font-mono text-[0.9em]">{children}</code>,
  a: ({ href, children }) => (
    <a href={href} target="_blank" rel="noreferrer noopener" className="underline underline-offset-2 hover:text-muted-foreground">
      {children}
    </a>
  ),
  p: ({ children }) => <p className="my-2">{children}</p>,
  ul: ({ children }) => <ul className="my-2 list-disc pl-6">{children}</ul>,
  ol: ({ children }) => <ol className="my-2 list-decimal pl-6">{children}</ol>,
  li: ({ children }) => <li className="my-0.5">{children}</li>,
  h1: ({ children }) => <h1 className="mt-4 mb-2 text-section">{children}</h1>,
  h2: ({ children }) => <h2 className="mt-4 mb-2 text-subtitle">{children}</h2>,
  h3: ({ children }) => <h3 className="mt-3 mb-1 text-module font-normal">{children}</h3>,
  h4: ({ children }) => <h4 className="mt-3 mb-1 text-base">{children}</h4>,
  blockquote: ({ children }) => (
    <blockquote className="my-2 border-l-[3px] border-border pl-4 text-muted-foreground">{children}</blockquote>
  ),
  hr: () => <hr className="my-4 border-border" />,
  table: ({ children }) => (
    <div className="my-3 overflow-x-auto">
      <table className="w-full border-collapse text-sm">{children}</table>
    </div>
  ),
  th: ({ children }) => <th className="border-b border-border px-3 py-2 text-left font-medium">{children}</th>,
  td: ({ children }) => <td className="border-b border-border px-3 py-2">{children}</td>,
  img: ({ alt }) => <span className="text-muted-foreground">[图片{alt ? `：${alt}` : ''}]</span>,
}

export const MarkdownView = memo(function MarkdownView({ text, className }: { text: string; className?: string }) {
  return (
    <div className={cn('min-w-0 text-base [&>:first-child]:mt-0 [&>:last-child]:mb-0', className)}>
      <Markdown remarkPlugins={[remarkGfm]} skipHtml components={components}>
        {text}
      </Markdown>
    </div>
  )
})
