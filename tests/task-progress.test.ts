import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  canCancelTask,
  canResumeTask,
  getCollapsedStepHint,
  getTaskProgressPercent,
  isTaskTerminal,
  taskStatusLabel,
} from '@/features/chat/task-progress-card'
import type { ConversationTask, TaskStepStatus } from '@/lib/contract'

const cardSource = readFileSync(
  join(process.cwd(), 'src', 'features', 'chat', 'task-progress-card.tsx'),
  'utf8',
)

const chatPaneSource = readFileSync(
  join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'),
  'utf8',
)

const migrationSql = readFileSync(
  join(process.cwd(), 'src-tauri', 'migrations', '0018_conversation_task_progress.sql'),
  'utf8',
)

describe('task progress status helpers', () => {
  it('maps every TaskStepStatus to a non-empty Chinese label', () => {
    const statuses: TaskStepStatus[] = [
      'pending',
      'running',
      'completed',
      'failed',
      'cancelled',
      'interrupted',
    ]
    for (const status of statuses) {
      expect(taskStatusLabel(status).length).toBeGreaterThan(0)
    }
    expect(taskStatusLabel('pending')).toBe('待开始')
    expect(taskStatusLabel('running')).toBe('执行中')
    expect(taskStatusLabel('completed')).toBe('已完成')
    expect(taskStatusLabel('failed')).toBe('已失败')
    expect(taskStatusLabel('cancelled')).toBe('已取消')
    expect(taskStatusLabel('interrupted')).toBe('已中断')
  })

  it('computes terminal, cancel, and resume eligibility consistently', () => {
    expect(isTaskTerminal('completed')).toBe(true)
    expect(isTaskTerminal('failed')).toBe(true)
    expect(isTaskTerminal('cancelled')).toBe(true)
    expect(isTaskTerminal('pending')).toBe(false)
    expect(isTaskTerminal('running')).toBe(false)
    expect(isTaskTerminal('interrupted')).toBe(false)

    expect(canCancelTask('running')).toBe(true)
    expect(canCancelTask('pending')).toBe(false)
    expect(canCancelTask('completed')).toBe(false)
    expect(canCancelTask('interrupted')).toBe(false)

    expect(canResumeTask('interrupted')).toBe(true)
    expect(canResumeTask('cancelled')).toBe(true)
    expect(canResumeTask('failed')).toBe(true)
    expect(canResumeTask('running')).toBe(false)
    expect(canResumeTask('completed')).toBe(false)
    expect(canResumeTask('pending')).toBe(false)
  })

  it('clamps progress percentage safely between 0 and 100', () => {
    expect(getTaskProgressPercent(0, 0)).toBe(0)
    expect(getTaskProgressPercent(0, 4)).toBe(0)
    expect(getTaskProgressPercent(1, 3)).toBe(33)
    expect(getTaskProgressPercent(2, 4)).toBe(50)
    expect(getTaskProgressPercent(5, 4)).toBe(100)
    expect(getTaskProgressPercent(-1, 4)).toBe(0)
  })

  it('selects the most relevant step hint for the collapsed task bar', () => {
    const makeTask = (
      status: TaskStepStatus,
      stepStatuses: TaskStepStatus[],
    ): ConversationTask => ({
      id: 'task-hint',
      conversationId: 'conv-1',
      title: '多步任务',
      status,
      requestId: null,
      assistantMessageId: null,
      completedCount: stepStatuses.filter((s) => s === 'completed').length,
      totalCount: stepStatuses.length,
      createdAt: 1000,
      updatedAt: 2000,
      steps: stepStatuses.map((s, idx) => ({
        id: `step-${idx + 1}`,
        seq: idx + 1,
        title: `步骤 ${idx + 1}`,
        status: s,
        detail: idx === 1 ? '处理明细' : null,
        toolCallId: null,
        sideEffectCommitted: false,
        updatedAt: 2000,
      })),
    })

    // running: prefers running step, falls back to first pending step between transitions
    expect(getCollapsedStepHint(makeTask('running', ['completed', 'running', 'pending']))?.seq).toBe(2)
    expect(getCollapsedStepHint(makeTask('running', ['completed', 'pending', 'pending']))?.seq).toBe(2)
    // pending: picks first pending step
    expect(getCollapsedStepHint(makeTask('pending', ['pending', 'pending']))?.seq).toBe(1)
    // interrupted: prefers interrupted step, falls back to pending
    expect(getCollapsedStepHint(makeTask('interrupted', ['completed', 'interrupted', 'pending']))?.seq).toBe(2)
    expect(getCollapsedStepHint(makeTask('interrupted', ['completed', 'pending']))?.seq).toBe(2)
    // failed: picks failed step
    expect(getCollapsedStepHint(makeTask('failed', ['completed', 'failed', 'pending']))?.seq).toBe(2)
    // terminal completed / cancelled and empty steps show no hint
    expect(getCollapsedStepHint(makeTask('completed', ['completed', 'completed']))).toBeNull()
    expect(getCollapsedStepHint(makeTask('cancelled', ['completed', 'cancelled']))).toBeNull()
    expect(getCollapsedStepHint(makeTask('running', []))).toBeNull()
  })
})

describe('TaskProgressCard design & contract invariants', () => {
  it('uses Phosphor icons, design tokens, and required status/action labels', () => {
    expect(cardSource).toContain("from '@phosphor-icons/react'")
    expect(cardSource).toContain('CheckCircleIcon')
    expect(cardSource).toContain('CircleIcon')
    expect(cardSource).toContain('XCircleIcon')
    expect(cardSource).toContain('PauseCircleIcon')
    expect(cardSource).toContain('CaretRightIcon')
    expect(cardSource).toContain('XIcon')
    expect(cardSource).toContain('motion-typing-dot')
    expect(cardSource).toContain('已执行')
    expect(cardSource).toContain('继续任务')
    expect(cardSource).toContain('取消')
    expect(cardSource).toContain('关闭')
    expect(cardSource).toContain('aria-expanded')
    expect(cardSource).not.toMatch(/#[0-9a-fA-F]{3,8}/)
    expect(cardSource).not.toContain('any')
  })

  it('keeps the task header toggle free of hover effects', () => {
    const headerButtonMatch = cardSource.match(
      /<button\b(?:(?!<button\b)[\s\S])*?aria-expanded=\{expanded\}(?:(?!<button\b)[\s\S])*?className="([^"]*)"/,
    )
    expect(headerButtonMatch).not.toBeNull()
    const headerButtonBlock = headerButtonMatch?.[0] ?? ''
    const headerButtonClassName = headerButtonMatch?.[1] ?? ''
    expect(headerButtonClassName).not.toMatch(/\bhover:/)
    expect(headerButtonBlock).not.toMatch(/\bonMouse(?:Enter|Leave|Over|Out)\b/)
    expect(headerButtonBlock).not.toMatch(/\bonPointer(?:Enter|Leave|Over|Out)\b/)
  })

  it('defaults to collapsed with bounded vertical scroll when expanded', () => {
    expect(cardSource).toContain('defaultExpanded = false')
    expect(cardSource).toContain('getCollapsedStepHint(task)')
    expect(cardSource).toContain('!expanded && collapsedStepHint !== null')
    expect(cardSource).toContain('AnimatedDisclosure')
    expect(cardSource).toContain('max-h-60')
    expect(cardSource).toContain('overflow-y-auto')
  })

  it('renders the task bar at the top of ChatPane above the message scroll region', () => {
    const dialogSectionIdx = chatPaneSource.indexOf('<section aria-label="对话"')
    const taskCardIdx = chatPaneSource.indexOf('<TaskProgressCard')
    const scrollViewportIdx = chatPaneSource.indexOf('ref={scrollRef}')
    expect(dialogSectionIdx).toBeGreaterThan(-1)
    expect(taskCardIdx).toBeGreaterThan(dialogSectionIdx)
    expect(scrollViewportIdx).toBeGreaterThan(taskCardIdx)
    expect(chatPaneSource).toContain('key={activeTask.id}')
    expect(chatPaneSource).toContain('defaultExpanded={false}')
  })

  it('matches the ConversationTask contract shape', () => {
    const sample: ConversationTask = {
      id: 'task-1',
      conversationId: 'conv-1',
      title: '生成文档',
      status: 'interrupted',
      requestId: null,
      assistantMessageId: null,
      completedCount: 1,
      totalCount: 2,
      createdAt: 1000,
      updatedAt: 2000,
      steps: [
        {
          id: 'step-1',
          seq: 1,
          title: '收集资料',
          status: 'completed',
          detail: '找到 3 条来源',
          toolCallId: 'call-1',
          sideEffectCommitted: true,
          updatedAt: 1500,
        },
        {
          id: 'step-2',
          seq: 2,
          title: '写入草稿',
          status: 'interrupted',
          detail: null,
          toolCallId: 'call-2',
          sideEffectCommitted: false,
          updatedAt: 2000,
        },
      ],
    }
    expect(getTaskProgressPercent(sample.completedCount, sample.totalCount)).toBe(50)
    expect(canResumeTask(sample.status)).toBe(true)
    expect(isTaskTerminal(sample.status)).toBe(false)
  })
})

describe('migration 0018 invariants', () => {
  it('defines cascade deletes and required constraints', () => {
    expect(migrationSql).toContain('CREATE TABLE conversation_tasks')
    expect(migrationSql).toContain('REFERENCES conversations(id) ON DELETE CASCADE')
    expect(migrationSql).toContain('REFERENCES messages(id) ON DELETE SET NULL')
    expect(migrationSql).toContain('CREATE TABLE conversation_task_steps')
    expect(migrationSql).toContain('REFERENCES conversation_tasks(id) ON DELETE CASCADE')
    expect(migrationSql).toContain('UNIQUE (task_id, seq)')
    expect(migrationSql).toContain('conversation_tasks_conversation_updated')
    expect(migrationSql).toContain('conversation_task_steps_task_seq')
  })
})
