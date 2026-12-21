import { useEffect, useRef, useState } from 'react'
import { motion } from 'motion/react'
import { CopyIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { Field } from '@/components/ui/field'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { OverlayPortalProvider } from '@/components/ui/overlay-portal'
import { Select } from '@/components/ui/select'
import { iconSize } from '@/components/ui/size'
import { dialogPanelVariants } from '@/lib/motion'
import type { Conversation } from '@/lib/contract'
import { formatSourceOrigin } from './search-helpers'

export interface CopyArtifactTarget {
  artifactId: string
  versionId: string | null
  versionNumber: number | null
  title: string
  sourceConversationId: string
  sourceConversationTitle: string
  sourceProjectName: string | null
}

interface CopyArtifactDialogProps {
  target: CopyArtifactTarget | null
  conversations: Conversation[]
  defaultTargetConversationId?: string | null
  onCancel: () => void
  onConfirm: (
    sourceArtifactId: string,
    sourceVersionId: string | null,
    targetConversationId: string,
  ) => Promise<void>
}

export function CopyArtifactDialog({
  target,
  conversations,
  defaultTargetConversationId = null,
  onCancel,
  onConfirm,
}: CopyArtifactDialogProps) {
  const [selectedConvId, setSelectedConvId] = useState<string>('')
  const [submitting, setSubmitting] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [portalEl, setPortalEl] = useState<HTMLDivElement | null>(null)
  const lastTargetRef = useRef<CopyArtifactTarget | null>(null)
  if (target) lastTargetRef.current = target
  const activeTarget = target ?? lastTargetRef.current
  const open = target !== null

  useEffect(() => {
    if (!target) return
    const fallback =
      (defaultTargetConversationId &&
      conversations.some((c) => c.id === defaultTargetConversationId)
        ? defaultTargetConversationId
        : conversations.find((c) => c.id !== target.sourceConversationId)?.id ??
          conversations[0]?.id) ?? ''
    setSelectedConvId(fallback)
    setError(null)
    setSubmitting(false)
  }, [target, conversations, defaultTargetConversationId])

  useEffect(() => {
    if (!target) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      if (document.querySelector('[role="listbox"]')) return
      e.preventDefault()
      e.stopPropagation()
      onCancel()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [target, onCancel])

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!selectedConvId || submitting || !activeTarget) return
    setSubmitting(true)
    setError(null)
    try {
      await onConfirm(activeTarget.artifactId, activeTarget.versionId, selectedConvId)
      onCancel()
    } catch (err) {
      setError(err instanceof Error ? err.message : '复制失败，请稍后重试。')
      setSubmitting(false)
    }
  }

  return (
    <AnimatedModalShell open={open} onBackdropClick={onCancel}>
      {activeTarget && (
        <motion.form
          role="dialog"
          aria-modal="true"
          aria-label="复制作品到会话"
          variants={dialogPanelVariants}
          onSubmit={(e) => void submit(e)}
          className="relative flex w-full max-w-dialog-narrow flex-col gap-4 rounded-panel border border-border bg-surface p-5 shadow-modal"
        >
          <OverlayPortalProvider container={portalEl}>
            <div>
              <h2 className="flex items-center gap-2 text-subtitle">
                <CopyIcon className={iconSize.sm} aria-hidden="true" />
                <span>复制到会话</span>
              </h2>
              <p className="mt-1.5 text-xs text-muted-foreground">
                将作为新作品复制到目标会话，不影响原作品。
              </p>
              <p className="mt-1 text-xs text-muted-foreground">
                来源：{formatSourceOrigin(activeTarget.sourceProjectName, activeTarget.sourceConversationTitle)}
              </p>
            </div>
            <Field label="目标会话" htmlFor="copy-artifact-target-conv" error={error}>
              <Select<string>
                id="copy-artifact-target-conv"
                value={selectedConvId}
                options={conversations.map((c) => ({
                  value: c.id,
                  label: c.title,
                  description: c.id === activeTarget.sourceConversationId ? '当前所在会话' : undefined,
                }))}
                onChange={setSelectedConvId}
                placeholder={conversations.length === 0 ? '暂无可用会话' : '选择目标会话'}
                disabled={conversations.length === 0 || submitting}
                variant="field"
              />
            </Field>
            <div className="flex justify-end gap-2">
              <button type="button" onClick={onCancel} className={buttonClass('tonal', 'sm')}>
                取消
              </button>
              <button
                type="submit"
                disabled={!selectedConvId || submitting}
                className={buttonClass('primary', 'sm')}
              >
                {submitting ? '复制中…' : '复制'}
              </button>
            </div>
            <div ref={setPortalEl} />
          </OverlayPortalProvider>
        </motion.form>
      )}
    </AnimatedModalShell>
  )
}
