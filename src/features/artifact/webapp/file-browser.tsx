import { useEffect, useMemo, useState } from 'react'
import { buttonClass } from '@/components/ui/button'
import { cn } from '@/lib/cn'
import { api } from '@/lib/backend'
import type { ArtifactDocument, WebAppFile, WebAppFileContent } from '@/lib/contract'
import { formatWebAppBytes, webAppError } from './manifest'

interface FileNode { name: string; path: string; file?: WebAppFile; children: Map<string, FileNode> }

function fileTree(files: WebAppFile[]): FileNode {
  const root: FileNode = { name: '', path: '', children: new Map() }
  for (const file of files) {
    let parent = root
    const parts = file.path.split('/')
    parts.forEach((name, index) => {
      let child = parent.children.get(name)
      if (!child) {
        child = { name, path: parts.slice(0, index + 1).join('/'), children: new Map() }
        parent.children.set(name, child)
      }
      if (index === parts.length - 1) child.file = file
      parent = child
    })
  }
  return root
}

function TreeNodes({ root, selected, onSelect }: { root: FileNode; selected: string; onSelect: (path: string) => void }) {
  const nodes = [...root.children.values()].sort((a, b) => Number(Boolean(a.file)) - Number(Boolean(b.file)) || a.name.localeCompare(b.name))
  return <ul className="min-w-0 space-y-0.5">
    {nodes.map((node) => <li key={node.path} className="min-w-0">
      {node.file ? (
        <button
          type="button" aria-label={node.path} aria-current={selected === node.path ? 'true' : undefined}
          title={node.path} onClick={() => onSelect(node.path)}
          className={cn('w-full min-w-0 rounded-control px-2 py-1.5 text-left font-mono text-xs break-all outline-none focus-visible:ring-2 focus-visible:ring-ring', selected === node.path ? 'bg-tonal-selected text-foreground' : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground')}
        >{node.name}</button>
      ) : (
        <details open className="min-w-0">
          <summary aria-label={`${node.path}/`} title={`${node.path}/`} className="cursor-pointer rounded-control px-1 py-1 text-xs break-all text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring">{node.name}/</summary>
          <div className="ml-2 border-l border-border pl-1"><TreeNodes root={node} selected={selected} onSelect={onSelect} /></div>
        </details>
      )}
    </li>)}
  </ul>
}

export function WebAppFileBrowser({ artifact, files, entryPoint }: { artifact: ArtifactDocument; files: WebAppFile[]; entryPoint?: string }) {
  const [requested, setSelected] = useState(entryPoint ?? files[0]?.path ?? '')
  const selected = files.some((file) => file.path === requested) ? requested
    : files.find((file) => file.path === entryPoint)?.path ?? files[0]?.path ?? ''
  const root = useMemo(() => fileTree(files), [files])
  const file = files.find((item) => item.path === selected)
  return (
    <div className="flex h-full min-h-0 min-w-0 flex-col overflow-auto @min-[30rem]:flex-row @min-[30rem]:overflow-hidden">
      <nav tabIndex={-1} aria-label="产物文件树" className="max-h-48 min-h-20 shrink-0 overflow-auto border-b border-border bg-tonal/30 p-2 @min-[30rem]:max-h-none @min-[30rem]:w-44 @min-[30rem]:border-r @min-[30rem]:border-b-0" onKeyDown={(event) => {
        if (!['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return
        const items = Array.from(event.currentTarget.querySelectorAll<HTMLElement>('button, summary')).filter((item) => {
          let parent = item.parentElement
          while (parent && parent !== event.currentTarget) {
            if (parent instanceof HTMLDetailsElement && !parent.open && parent.firstElementChild !== item) return false
            parent = parent.parentElement
          }
          return true
        })
        const focused = document.activeElement as HTMLElement
        const index = items.indexOf(focused)
        if (index < 0) return
        event.preventDefault()
        event.stopPropagation()
        const directory = focused.tagName === 'SUMMARY' && focused.parentElement instanceof HTMLDetailsElement ? focused.parentElement : null
        if (event.key === 'ArrowLeft') {
          if (directory?.open) directory.open = false
          else (directory?.parentElement ?? focused)?.closest('details')?.querySelector('summary')?.focus()
        } else if (event.key === 'ArrowRight') {
          if (directory && !directory.open) directory.open = true
          else if (directory) items[index + 1]?.focus()
        } else {
          const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : Math.max(0, Math.min(items.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)))
          items[next]?.focus()
        }
      }}>
        <TreeNodes root={root} selected={selected} onSelect={setSelected} />
        {files.length === 0 && <p className="px-2 py-3 text-xs text-muted-foreground">没有可识别的文件清单。</p>}
      </nav>
      <div className="min-h-32 min-w-0 flex-1 overflow-auto p-3 @min-[30rem]:min-h-0">
        {file ? <ReadOnlyFile key={`${artifact.conversationId}:${artifact.id}:${artifact.versionId}:${file.path}:${file.sha256}`} artifact={artifact} file={file} /> : <p className="text-xs text-muted-foreground">选择文件以查看内容。</p>}
      </div>
    </div>
  )
}

type FileReadState = { status: 'loading' } | { status: 'ready'; content: WebAppFileContent } | { status: 'error'; message: string }

function ReadOnlyFile({ artifact, file }: { artifact: ArtifactDocument; file: WebAppFile }) {
  const [attempt, setAttempt] = useState(0)
  const [read, setRead] = useState<FileReadState>({ status: 'loading' })
  useEffect(() => {
    if (!file.text) return
    let cancelled = false
    setRead({ status: 'loading' })
    void api.artifactWebappReadFile(artifact.conversationId, artifact.id, artifact.versionId, file.path).then((result) => {
      if (cancelled) return
      if (result.path !== file.path || result.mimeType !== file.mimeType || result.sizeBytes !== file.sizeBytes) {
        throw new Error('返回的文件信息与此版本的文件清单不匹配，请重试')
      }
      setRead({ status: 'ready', content: result })
    }).catch((reason: unknown) => {
      if (cancelled) return
      setRead({ status: 'error', message: webAppError(reason, '文件读取失败') })
    })
    return () => { cancelled = true }
  }, [artifact.conversationId, artifact.id, artifact.versionId, file.path, file.text, file.mimeType, file.sizeBytes, attempt])
  return (
    <article aria-label={`只读文件 ${file.path}`} className="flex min-w-0 flex-col gap-3 text-xs text-foreground" aria-busy={file.text && read.status === 'loading'}>
      <h3 className="font-mono break-all">{file.path}</h3>
      <dl className="grid min-w-0 grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-muted-foreground">
        <dt>类型</dt><dd className="min-w-0 break-all">{file.mimeType}</dd>
        <dt>大小</dt><dd>{formatWebAppBytes(file.sizeBytes)}</dd>
        <dt>文件指纹</dt><dd className="min-w-0 font-mono break-all">{file.sha256}</dd>
      </dl>
      {!file.text ? <p className="rounded-control bg-tonal p-3 text-muted-foreground">二进制文件，仅展示元数据；完整字节会保留在导出的站点包中。</p> : read.status === 'loading' ? (
        <p role="status" className="text-muted-foreground">正在读取文件…</p>
      ) : read.status === 'error' ? (
        <div className="flex flex-wrap items-center gap-2"><p role="alert" className="min-w-0 break-words text-danger">{read.message}</p><button type="button" onClick={() => setAttempt((value) => value + 1)} className={buttonClass('tonal', 'sm')}>重试读取文件</button></div>
      ) : (
        <>
          {read.content.truncated && <p role="status" className="text-warning">文件较大，仅显示最多 256 KiB UTF-8 文本；导出包含完整文件。</p>}
          {read.content.text === null ? <p className="text-muted-foreground">此文件不提供 UTF-8 文本预览；请导出后查看。</p> : <pre tabIndex={0} aria-label="文件内容（只读）" className="m-0 min-w-0 overflow-auto rounded-control border border-border bg-canvas p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words outline-none focus-visible:ring-2 focus-visible:ring-ring">{read.content.text || '（空文件）'}</pre>}
        </>
      )}
    </article>
  )
}
