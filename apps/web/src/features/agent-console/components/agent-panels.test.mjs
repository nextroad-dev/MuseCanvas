import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { after, before, test } from 'node:test'
import * as React from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { AgentComposer } from './agent-composer.tsx'
import { ExecutionTimeline } from './execution-timeline.tsx'
import { InspectorPanel } from './inspector-panel.tsx'
import { SessionSidebar } from './session-sidebar.tsx'

const require = createRequire(import.meta.url)
const { QueryClient, QueryClientProvider } = require('@tanstack/react-query')
const { AppRouterContext } = require('next/dist/shared/lib/app-router-context.shared-runtime.js')
const originalReact = Object.getOwnPropertyDescriptor(globalThis, 'React')
before(() => Object.defineProperty(globalThis, 'React', { configurable: true, value: React }))
after(() => {
  if (originalReact) Object.defineProperty(globalThis, 'React', originalReact)
  else delete globalThis.React
})

const h = React.createElement
const noOp = () => {}
const time = '2026-01-17T08:20:00.000Z'
const sessionId = 'session-demo'
const base = {
  mode: 'live',
  serviceStatus: 'ready',
  sessionId,
  items: [],
  timeline: { approvals: {}, tools: {}, resyncRequired: null },
  activeTurn: null,
  turnActive: false,
  pendingApprovals: [],
  approvals: [],
  tools: [],
  snapshotQuery: { isPending: false },
  sessionsQuery: { isPending: false, isError: false },
  hasOlderItems: false,
  loadingOlderItems: false,
  loadOlderItems: noOp,
  reconnect: noOp,
  resync: noOp,
  mutations: Object.fromEntries(['sendMessage', 'steerTurn', 'cancelTurn', 'createSession'].map(key => [key, { isPending: false }])),
}
const common = {
  onCreateSession: noOp, onReusePrompt: noOp, onResolveApproval: noOp, onChangeDraft: noOp,
  onJumpToMessage: noOp, approvalErrors: {}, resolvingApproval: null, artifactDrafts: new Map(),
}
const image = { id: 'image-1', url: '/fixture.png', name: 'Reference coast' }
const item = (id, type, payload, toolCallId) => ({ id, type, payload, toolCallId, createdAt: time })
const approve = { id: 'approval-1', toolCallId: 'tool-1', status: 'pending', expiresAt: time }

function show(Component, controller = {}, props = {}) {
  const client = new QueryClient()
  try {
    return renderToStaticMarkup(h(AppRouterContext.Provider, { value: { push: noOp } },
      h(QueryClientProvider, { client }, h(Component, { ...common, console: { ...base, ...controller }, ...props })),
    ))
  } finally {
    client.clear()
  }
}

test('execution log renders roles and attachments, and deduplicates one pending approval', () => {
  const tools = { 'tool-1': { id: 'tool-1', toolName: 'generate_image', status: 'awaiting_approval' } }
  const controller = {
    pendingApprovals: [approve],
    timeline: { approvals: { [approve.id]: approve }, tools },
    items: [
      item('user-1', 'user_message', { content: 'Draw a coast' }),
      item('agent-1', 'assistant_message', { content: 'I can use the supplied <coast>.' }),
      item('call-1', 'tool_call', { toolName: 'generate_image' }, 'tool-1'),
      item('request-1', 'approval', { content: 'Image generation requires approval', approvalId: approve.id }, 'tool-1'),
    ],
  }
  const content = show(ExecutionTimeline, controller, {
    messageAttachments: { [sessionId + ':Draw a coast']: [image] },
    onOpenArtifact: noOp,
  })
  assert.match(content, /role="log" aria-label="Agent 执行时间线"/)
  assert.match(content, /<img[^>]*alt="Reference coast"/)
  assert.match(content, /Draw a coast/)
  assert.match(content, /I can use the supplied &lt;coast&gt;\./)
  assert.match(content, /Image generation requires approval/)
  assert.equal((content.match(/批准执行/g) ?? []).length, 1)
  const unseen = show(ExecutionTimeline, { pendingApprovals: [approve] })
  assert.match(unseen, /检测到待处理的工具执行审批/)
})

test('execution log makes unavailable, resync, pagination and running states distinguishable', () => {
  assert.match(show(ExecutionTimeline, { sessionId: null }), /选择或新建 Agent 会话.*新建对话/s)
  const disabled = show(ExecutionTimeline, { sessionId: null, serviceStatus: 'disabled_404' })
  assert.match(disabled, /Agent Core 服务未启用/)
  assert.doesNotMatch(disabled, />新建对话</)
  assert.match(show(ExecutionTimeline, { serviceStatus: 'admission_closed_503' }), /暂不可用.*重新检查/s)
  assert.match(show(ExecutionTimeline, { snapshotQuery: { isPending: true } }), /aria-label="正在加载执行时间线"/)
  const reconnect = show(ExecutionTimeline, {
    serviceStatus: 'error', error: new Error('Offline'), timeline: { ...base.timeline, resyncRequired: 'GAP' },
    hasOlderItems: true, loadOlderError: new Error('No older items'), activeTurn: { status: 'running', deadlineAt: time },
    turnActive: true,
  })
  assert.match(reconnect, /控制台同步异常.*Offline/s)
  assert.match(reconnect, /事件流重同步中.*GAP/s)
  assert.match(reconnect, /No older items.*重试加载.*加载后续分页记录/s)
  assert.match(reconnect, /轮次执行中.*截止/s)
})

test('composer disables empty and over-budget submissions while allowing image-only creation', () => {
  const disabledSend = /<button(?=[^>]*aria-label="发送")(?=[^>]*disabled="")[^>]*>/
  const activeSend = /<button(?=[^>]*aria-label="发送")(?![^>]*disabled="")[^>]*>/
  assert.match(show(AgentComposer, {}, { draftPrompt: '   ' }), disabledSend)
  assert.match(show(AgentComposer, {}, { draftPrompt: '画'.repeat(20_000) }), disabledSend)
  assert.match(show(AgentComposer, {}, { draftPrompt: 'Draw a lighthouse' }), activeSend)
  const attached = show(AgentComposer, {}, { draftPrompt: '', draftAttachments: [image], onRemoveAttachment: noOp })
  assert.match(attached, activeSend)
  assert.match(attached, /aria-label="移除参考图 Reference coast"/)
  assert.match(show(AgentComposer, { turnActive: true, activeTurn: { cancelRequestedAt: time } }, { draftPrompt: 'Make it brighter' }), /aria-label="停止中"/)
})

test('the session rail puts pinned sessions first and exposes the active route and editing actions', () => {
  const content = show(SessionSidebar, {}, {
    sessions: [{ id: 'regular-0aaa', createdAt: time, updatedAt: time }, { id: 'pinned-0bbb', createdAt: time, updatedAt: time }],
    activeSessionId: 'pinned-0bbb', pinnedSessionIds: ['pinned-0bbb'], sessionTitles: { 'pinned-0bbb': '  Product moodboard ' },
    onTogglePinSession: noOp, onRenameSession: noOp, onSelectSession: noOp, activeRoute: 'generate',
  })
  assert.match(content, /aria-label="Agent 会话列表"/)
  assert.match(content, /Product moodboard.*对话 #0AAA/s)
  assert.match(content, /aria-label="取消置顶对话"/)
  assert.match(content, /aria-label="重命名对话"/)
})

test('the inspector renders tool fallback history and distinguishes a pending approval', () => {
  const content = show(InspectorPanel, {
    pendingApprovals: [approve],
    items: [
      item('call', 'tool_call', { toolName: 'image_tool' }, 'previous-tool'),
      item('result', 'tool_result', { toolName: 'image_tool', status: 'completed' }, 'previous-tool'),
    ],
  }, { onClose: noOp })
  assert.match(content, /工作区检查器/)
  assert.match(content, /待处理审批 \(1\)/)
  assert.match(content, /工具与审批记录 \(1\).*image_tool/s)
  assert.match(content, /aria-label="收起检查器"/)
})
