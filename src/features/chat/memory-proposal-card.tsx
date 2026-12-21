import { useEffect, useState } from 'react'
import { BookmarkSimpleIcon, CheckIcon, XIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { Select, type SelectOption } from '@/components/ui/select'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { MemoryCategory, MemoryProposal } from '@/lib/contract'

const MAX_MEMORY_CHARS = 200

const CATEGORY_OPTIONS: readonly SelectOption<MemoryCategory>[] = [

  { value: 'creative_style', label: '创作与审美' },
  { value: 'workflow_format', label: '研究与格式' },
  { value: 'profile_context', label: '个人与项目' },
  { value: 'constraints', label: '禁忌与约束' },
]

export interface MemoryProposalCardProps {
  proposal: MemoryProposal
  busy?: boolean
  error?: string | null
  onConfirm: (proposalId: string, editedContent: string, editedCategory: MemoryCategory) => void | Promise<void>
  onReject: (proposalId: string) => void | Promise<void>
}

export function MemoryProposalCard({
  proposal,
  busy = false,
  error = null,
  onConfirm,
  onReject,
}: MemoryProposalCardProps) {
  const [category, setCategory] = useState<MemoryCategory>(proposal.category)
  const [content, setContent] = useState(proposal.proposedContent)

  useEffect(() => {
    setCategory(proposal.category)
    setContent(proposal.proposedContent)
  }, [proposal.id, proposal.category, proposal.proposedContent])

  if (proposal.status !== 'pending') {
    return null
  }

  const trimmed = content.trim()
  const hasConflict = proposal.existingContent !== null && proposal.existingContent.trim().length > 0

  return (
    <div
      role="region"
      aria-label="记忆保存提议"
      className="flex flex-col gap-3 rounded-card border border-border bg-surface p-3.5 text-sm"
    >
      <div className="flex items-center gap-2 text-foreground">
        <BookmarkSimpleIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
        <span className="font-medium">{hasConflict ? '更新已有记忆？' : '保存这条记忆？'}</span>
      </div>

      {hasConflict && (
        <div className="rounded-control border border-border bg-tonal px-2.5 py-2 text-xs">
          <span className="text-muted-foreground">当前已有：</span>
          <span className="break-words text-foreground">{proposal.existingContent}</span>
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2">
        <div className="w-24 shrink-0">
          <Select<MemoryCategory>
            aria-label="提议记忆分类"
            value={category}
            onChange={setCategory}
            options={CATEGORY_OPTIONS}
            variant="compact"
            disabled={busy}
          />
        </div>
        <input
          type="text"
          aria-label="提议记忆内容"
          maxLength={MAX_MEMORY_CHARS}
          value={content}
          disabled={busy}
          onChange={(e) => setContent(e.target.value)}
          className={cn(inputClass, 'h-(--control-sm) min-w-0 flex-1 text-sm')}
        />
      </div>

      <p className="text-xs text-muted-foreground">
        确认后将保存在本机，并在开启长期记忆的普通会话中作为记忆摘要注入系统提示词
      </p>

      {error && (
        <p role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}

      <div className="flex items-center justify-end gap-2">
        <button
          type="button"
          disabled={busy}
          onClick={() => void onReject(proposal.id)}
          className={buttonClass('ghost', 'sm')}
        >
          <XIcon className={iconSize.sm} aria-hidden="true" />
          拒绝
        </button>
        <button
          type="button"
          disabled={busy || trimmed.length === 0}
          onClick={() => void onConfirm(proposal.id, trimmed, category)}
          className={buttonClass('primary', 'sm')}
        >
          <CheckIcon className={iconSize.sm} aria-hidden="true" />
          {busy ? '保存中…' : '确认保存'}
        </button>
      </div>
    </div>
  )
}
