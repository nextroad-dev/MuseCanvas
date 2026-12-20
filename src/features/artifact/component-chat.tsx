import { createContext, useContext, useEffect, useRef, useState } from 'react'
import { buttonClass, inputClass } from '@/components/ui/button'
import { api } from '@/lib/backend'
import type { ArtifactDocument } from '@/lib/contract'
import { artifactChanged, effectiveModelId, useStore } from '@/state/store'
import type { CompositionNode } from './spec'

const EDITABLE_NODE_TYPES = new Set(['Markdown', 'Chart', 'Text', 'Html'])

export const ChatScope = createContext<{
  doc: ArtifactDocument
  root: CompositionNode
  live: boolean
} | null>(null)

function candidates(node: CompositionNode): CompositionNode[] {
  if ('children' in node) return node.children.flatMap(candidates)
  return node.type === 'Chat' ? [] : [node]
}

export function ComponentChat({ id, title }: { id: string; title: string }) {
  const scope = useContext(ChatScope)
  const doc = scope?.doc
  const modelId = useStore(effectiveModelId)
  const [history, setHistory] = useState<{ question: string; answer: string; versionId: string }[]>([])
  const [prompt, setPrompt] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const running = useRef('')

  useEffect(() => {
    if (!doc) return
    let active = true
    void api
      .componentHistory(doc.id, id, doc.versionId)
      .then((rows) => {
        if (active) setHistory(rows)
      })
      .catch(() => {
        if (active) setError('未能加载对话记录')
      })
    return () => {
      active = false
      if (running.current) void api.chatCancel(running.current)
    }
  }, [doc?.id, doc?.versionId, id])

  if (!scope || !doc) return <div className="rounded-control bg-tonal p-4">{title} · 只读</div>

  async function ask() {
    if (!scope || !doc || !modelId || busy || !prompt.trim()) return
    setBusy(true)
    setError('')
    const requestId = crypto.randomUUID()
    running.current = requestId
    const allNodes = candidates(scope.root)
    const readIds = allNodes.map((node) => node.id)
    const updateIds = allNodes
      .filter((node) => EDITABLE_NODE_TYPES.has(node.type))
      .map((node) => node.id)
    try {
      const result = await api.componentAsk({
        requestId,
        modelId,
        artifactId: doc.id,
        conversationId: doc.conversationId,
        versionId: doc.versionId,
        componentId: id,
        read: readIds,
        update: updateIds,
        create: true,
        createParentId: scope.root.id,
        prompt,
      })
      setHistory((rows) => [
        ...rows.slice(-11),
        { question: prompt, answer: result.answer, versionId: result.versionId ?? doc.versionId },
      ])
      setPrompt('')
      if (result.versionId) artifactChanged(doc.conversationId, doc.id, result.versionId, 'update')
    } catch (e) {
      setError(e && typeof e === 'object' && 'message' in e ? String(e.message) : '请求未完成')
    } finally {
      running.current = ''
      setBusy(false)
    }
  }

  return (
    <section data-node-id={id} className="space-y-3 rounded-card border border-border/70 bg-surface p-4 shadow-soft">
      <h3 className="text-sm font-medium text-foreground">{title}</h3>
      {history.map((turn, i) => (
        <div className="space-y-2 whitespace-pre-wrap break-words text-sm" key={i}>
          <p className="ml-6 rounded-card border border-user-bubble-border bg-user-bubble px-3.5 py-2 text-foreground">
            {turn.question}
          </p>
          <p className="text-foreground">{turn.answer}</p>
          {turn.versionId !== doc.versionId && <small className="text-muted-foreground">来自其他版本</small>}
        </div>
      ))}
      {!scope.live ? (
        <small className="text-muted-foreground">历史对话 · 只读</small>
      ) : (
        <>
          {error && (
            <p role="alert" className="rounded-control bg-danger-soft px-3 py-1.5 text-xs text-danger">
              {error}
            </p>
          )}
          <form
            className="flex items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault()
              void ask()
            }}
          >
            <input
              className={inputClass}
              disabled={busy}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={modelId ? '在此提问或直接让 AI 修改本作品…' : '请先选择模型'}
              aria-label="在作品内提问"
            />
            {busy ? (
              <button
                type="button"
                onClick={() => void api.chatCancel(running.current)}
                className={buttonClass('tonal', 'md')}
              >
                停止
              </button>
            ) : (
              <button
                type="submit"
                disabled={!modelId || !prompt.trim()}
                className={buttonClass('primary', 'md')}
              >
                发送
              </button>
            )}
          </form>
        </>
      )}
    </section>
  )
}
