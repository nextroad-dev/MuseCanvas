import { afterEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import {
  AssistantMessageItem,
  MessageItem,
  UserMessageItem,
  type MessageItemProps,
} from '@/features/chat/chat-pane'
import type {
  AttachedSearchSource,
  ComputeResultDetail,
  Message,
  PendingToolApproval,
  SourceBindingView,
  ToolCallSummary,
} from '@/lib/contract'

const originalSetTimeout = window.setTimeout
const originalClearTimeout = window.clearTimeout
const originalClipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
const originalSetSelectionRange = HTMLTextAreaElement.prototype.setSelectionRange

afterEach(() => {
  cleanup()
  window.setTimeout = originalSetTimeout
  window.clearTimeout = originalClearTimeout
  if (originalClipboardDescriptor) {
    Object.defineProperty(navigator, 'clipboard', originalClipboardDescriptor)
  } else {
    try {
      delete (navigator as unknown as { clipboard?: unknown }).clipboard
    } catch {
      // ignore
    }
  }
  HTMLTextAreaElement.prototype.setSelectionRange = originalSetSelectionRange
})

function setClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, 'clipboard', {
    value: { writeText },
    configurable: true,
  })
}

function makeToolCall(overrides: Partial<ToolCallSummary> = {}): ToolCallSummary {
  return {
    callId: 'call-1',
    toolName: 'web.search',
    status: 'completed',
    summary: '搜索完成',
    sideEffectCommitted: false,
    outcomeUncertain: false,
    artifactId: null,
    artifactVersionId: null,
    artifactTitle: null,
    artifactType: null,
    artifactOperation: null,
    ...overrides,
  }
}

function makeMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: 'msg-1',
    conversationId: 'conv-1',
    role: 'assistant',
    content: '',
    reasoningContent: null,
    status: 'done',
    modelId: null,
    usage: null,
    error: null,
    toolCalls: [],
    blocks: [],
    sources: [],
    attachments: [],
    createdAt: 1,
    ...overrides,
  }
}

function makeApproval(
  callId: string,
  overrides: Partial<PendingToolApproval['event']> = {},
  submitting = false,
): PendingToolApproval {
  return {
    conversationId: 'conv-1',
    assistantMessageId: 'msg-1',
    submitting,
    event: {
      type: 'toolApprovalRequired',
      requestId: 'req-1',
      callId,
      approvalId: `approval-${callId}`,
      toolName: 'web.fetch',
      permission: 'network.read',
      summary: '读取网页',
      target: 'https://example.com',
      outboundFields: ['url'],
      parameterNames: ['url'],
      resultDestination: '聊天回复',
      ...overrides,
    },
  }
}

function makeSource(label = 'A1'): SourceBindingView {
  return {
    bindingId: `bind-${label}`,
    localLabel: label,
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: `snap-${label}`,
      kind: 'web',
      title: 'Example',
      safeUrl: 'https://example.com',
      canonicalUrl: null,
      domain: 'example.com',
      retrievedAt: 1,
      publishedAt: null,
      providerId: null,
      providerDisplayName: null,
      providerKind: null,
      batchId: null,
      runId: null,
      queryText: null,
      snippet: 'snippet',
      snippetBasis: 'searchSnippet',
      supportsFacts: true,
      assetId: null,
      assetSha256: null,
      assetName: null,
      locator: null,
      warnings: [],
      duplicateOfSourceId: null,
      republicationOfSourceId: null,
      createdAt: 1,
    },
  }
}

function makeComputeResult(): ComputeResultDetail {
  return {
    code: 'print(1)',
    inputLabel: null,
    inputSha256: null,
    status: 'ok',
    stdout: '1',
    stderr: '',
    structuredResult: null,
    durationMs: 5,
    runtimeVersion: 'py 3',
    truncated: false,
    verified: true,
  }
}

function assistantProps(overrides: Partial<MessageItemProps> = {}): MessageItemProps {
  return {
    message: makeMessage({ content: 'hello' }),
    modelName: null,
    live: false,
    reasoningSummaryMode: 'concise',
    thinkingIntensity: 0,
    approvals: [],
    boundSources: [],
    highlighted: false,
    canRetry: false,
    userActionsDisabled: false,
    userActionsDisabledHint: '处理中',
    isEditing: false,
    editingDraft: '',
    editingError: null,
    editingSubmitting: false,
    editingAfterCount: 0,
    canSubmitEdit: false,
    isRollingBack: false,
    onStartEdit: () => {},
    onChangeEditDraft: () => {},
    onCancelEdit: () => {},
    onSubmitEdit: () => {},
    onRollback: () => {},
    onRetry: () => {},
    ...overrides,
  }
}

describe('UserMessageItem', () => {
  function userProps(overrides: Record<string, unknown> = {}) {
    const message = makeMessage({
      role: 'user',
      content: 'My prompt',
      attachments: [
        {
          assetId: 'a1',
          originalName: 'doc.pdf',
          kind: 'pdf',
          mime: 'application/pdf',
          sizeBytes: 10,
          localLabel: 'F1',
          slice: null,
          selectedForSend: true,
        },
        {
          assetId: 'a2',
          originalName: 'other.txt',
          kind: 'text',
          mime: 'text/plain',
          sizeBytes: 5,
          localLabel: null,
          slice: null,
          selectedForSend: true,
        },
      ],
      sources: [
        {
          id: 'S1',
          title: 'Search result',
          url: 'https://example.com/r',
          snippet: 'result snippet',
          publishedAt: null,
          retrievedAt: 1,
          providerId: 'exa',
          providerName: 'Exa',
          query: 'q',
        },
      ] satisfies AttachedSearchSource[],
    })
    return {
      message,
      highlighted: true,
      actionsDisabled: false,
      actionsDisabledHint: '处理中',
      isEditing: false,
      editingDraft: '',
      editingError: null,
      editingSubmitting: false,
      editingAfterCount: 0,
      canSubmitEdit: true,
      isRollingBack: false,
      onStartEdit: () => {},
      onChangeEditDraft: () => {},
      onCancelEdit: () => {},
      onSubmitEdit: () => {},
      onRollback: () => {},
      ...overrides,
    }
  }

  it('renders message content, attachments, collapsible sources and action buttons', async () => {
    const user = userEvent.setup()
    const onStartEdit = mock((_: Message) => {})
    const onRollback = mock((_: Message) => {})
    const props = userProps({ onStartEdit, onRollback })
    const { container, rerender } = render(<UserMessageItem {...(props as never)} />)
    expect(screen.getByText('My prompt')).toBeTruthy()
    expect(container.textContent).toContain('[F1] doc.pdf')
    expect(container.textContent).toContain('other.txt')

    const sourceToggle = screen.getByRole('button', { name: /已附带 1 条检索来源/ })
    expect(sourceToggle.getAttribute('aria-expanded')).toBe('false')
    await user.click(sourceToggle)
    expect(sourceToggle.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText(/\[S1\] Search result/)).toBeTruthy()
    expect(screen.getByText('https://example.com/r')).toBeTruthy()
    expect(screen.getByText('Exa')).toBeTruthy()
    expect(screen.getByText('result snippet')).toBeTruthy()
    await user.click(sourceToggle)
    expect(sourceToggle.getAttribute('aria-expanded')).toBe('false')

    await user.click(screen.getByRole('button', { name: '编辑并重新发送' }))
    expect(onStartEdit).toHaveBeenCalledWith(props.message)
    await user.click(screen.getByRole('button', { name: '回退到此消息前' }))
    expect(onRollback).toHaveBeenCalledWith(props.message)

    rerender(
      <UserMessageItem
        {...({
          ...props,
          highlighted: false,
          actionsDisabled: true,
          actionsDisabledHint: '请先停止生成',
          isRollingBack: true,
        } as never)}
      />,
    )
    const editBtn = screen.getByRole('button', { name: '编辑并重新发送' }) as HTMLButtonElement
    expect(editBtn.disabled).toBe(true)
    expect(editBtn.getAttribute('title')).toBe('请先停止生成')
    expect(screen.getByRole('button', { name: '回退到此消息前' }).textContent).toContain('回退中…')
    expect(container.querySelector('.opacity-100')).toBeTruthy()
  })

  it('renders inline editing controls with keyboard and helper branches', async () => {
    const user = userEvent.setup()
    const onChangeEditDraft = mock((_: string) => {})
    const onCancelEdit = mock(() => {})
    const onSubmitEdit = mock((_: Message) => {})
    const props = userProps({
      isEditing: true,
      editingDraft: 'Edited text',
      editingError: 'edit failed',
      editingAfterCount: 1,
      canSubmitEdit: true,
      onChangeEditDraft,
      onCancelEdit,
      onSubmitEdit,
    })
    const { rerender } = render(<UserMessageItem {...(props as never)} />)
    const textarea = screen.getByRole('textbox', { name: '编辑用户消息' }) as HTMLTextAreaElement
    expect(textarea.value).toBe('Edited text')
    expect(screen.getByRole('alert').textContent).toBe('edit failed')
    expect(screen.getByText(/覆盖紧随的 1 条回复/)).toBeTruthy()

    fireEvent.change(textarea, { target: { value: 'New text' } })
    expect(onChangeEditDraft).toHaveBeenCalledWith('New text')

    fireEvent.keyDown(textarea, { key: 'Escape' })
    expect(onCancelEdit).toHaveBeenCalledTimes(1)

    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true })
    expect(onSubmitEdit).toHaveBeenCalledWith(props.message)
    fireEvent.keyDown(textarea, { key: 'Enter', metaKey: true })
    expect(onSubmitEdit).toHaveBeenCalledTimes(2)
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true, keyCode: 229 })
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true, isComposing: true })
    expect(onSubmitEdit).toHaveBeenCalledTimes(2)

    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancelEdit).toHaveBeenCalledTimes(2)
    await user.click(screen.getByRole('button', { name: '重新发送' }))
    expect(onSubmitEdit).toHaveBeenCalledTimes(3)

    rerender(
      <UserMessageItem
        {...({
          ...props,
          editingAfterCount: 3,
          canSubmitEdit: false,
          editingSubmitting: true,
          editingError: null,
        } as never)}
      />,
    )
    expect(screen.getByText(/重新发送将清除其后的 3 条记录/)).toBeTruthy()
    expect((screen.getByRole('textbox', { name: '编辑用户消息' }) as HTMLTextAreaElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '取消' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '发送中…' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.keyDown(screen.getByRole('textbox', { name: '编辑用户消息' }), { key: 'Enter', ctrlKey: true })
    expect(onSubmitEdit).toHaveBeenCalledTimes(3)

    rerender(
      <UserMessageItem
        {...({
          ...props,
          editingAfterCount: 0,
          canSubmitEdit: true,
          editingError: null,
        } as never)}
      />,
    )
    expect(screen.getByText(/Ctrl\/Cmd \+ Enter 发送/)).toBeTruthy()
  })

  it('renders without sources or attachments and hides actions while editing', () => {
    const message = makeMessage({ role: 'user', content: 'Only text' })
    const view = render(
      <UserMessageItem
        {...({
          message,
          highlighted: false,
          actionsDisabled: false,
          actionsDisabledHint: 'hint',
          isEditing: true,
          editingDraft: '',
          editingError: null,
          editingSubmitting: false,
          editingAfterCount: 0,
          canSubmitEdit: false,
          isRollingBack: false,
          onStartEdit: () => {},
          onChangeEditDraft: () => {},
          onCancelEdit: () => {},
          onSubmitEdit: () => {},
          onRollback: () => {},
        } as never)}
      />,
    )
    expect(view.queryByText(/已附带/)).toBeNull()
    expect(view.queryByRole('button', { name: '编辑并重新发送' })).toBeNull()
    expect(view.queryByRole('button', { name: '回退到此消息前' })).toBeNull()
  })
})

describe('AssistantMessageItem', () => {
  it('shows waiting state, blocks, active tools, post-tool continuation and approvals', async () => {
    const user = userEvent.setup()
    const waiting = render(
      <AssistantMessageItem {...assistantProps({ live: true, message: makeMessage({ status: 'streaming', blocks: [] }) })} />,
    )
    expect(screen.getByRole('status', { name: '正在生成' })).toBeTruthy()
    waiting.unmount()

    // Active running tool + thinking selector disabled due to live.
    const runningCall = makeToolCall({
      callId: 'run-1',
      toolName: 'artifact.patch',
      status: 'running',
      summary: '正在修改章节',
    })
    const activeView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [
              { type: 'thinking', text: '思考内容' },
              { type: 'toolCall', callId: 'run-1' },
            ],
            toolCalls: [runningCall],
          }),
          thinkingIntensity: 3,
        })}
      />,
    )
    expect(activeView.getByText('思考过程')).toBeTruthy()
    expect(activeView.getByText('正在使用 编排作品')).toBeTruthy()
    expect(activeView.getByText(/正在修改章节/)).toBeTruthy()
    expect(activeView.queryByRole('status', { name: '正在整理回复' })).toBeNull()
    activeView.unmount()

    // Live reasoning as the final block auto-opens while thinking and obeys summary mode.
    const streamingThinking = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'thinking', text: 'stream thinking text' }],
          }),
        })}
      />,
    )
    expect(streamingThinking.getByText('正在思考')).toBeTruthy()
    expect(streamingThinking.getByText('stream thinking text')).toBeTruthy()
    streamingThinking.rerender(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          reasoningSummaryMode: 'off',
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'thinking', text: 'stream thinking text' }],
          }),
        })}
      />,
    )
    expect(streamingThinking.getByRole('button', { name: /正在思考/ }).getAttribute('aria-expanded')).toBe('false')
    streamingThinking.unmount()

    // Active artifact draft (completed draft operation while live).
    const draftCall = makeToolCall({
      callId: 'draft-1',
      toolName: 'artifact.create',
      status: 'completed',
      artifactOperation: 'draft',
      summary: '草稿',
    })
    const draftView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'toolCall', callId: 'draft-1' }],
            toolCalls: [draftCall],
          }),
        })}
      />,
    )
    expect(draftView.getByText('正在编排作品')).toBeTruthy()
    expect(draftView.getByText(/正在整理作品，尚未保存/)).toBeTruthy()
    draftView.unmount()

    // Completed last tool triggers post-tool continuation indicator.
    const continuationView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'toolCall', callId: 'done-1' }],
            toolCalls: [makeToolCall({ callId: 'done-1', summary: '已完成搜索' })],
          }),
        })}
      />,
    )
    expect(continuationView.getByRole('status', { name: '正在整理回复' })).toBeTruthy()
    expect(continuationView.getByText('已完成搜索')).toBeTruthy()
    continuationView.unmount()

    // Inline approval card for a block call, and trailing approval for unrendered call.
    const inlineApproval = makeApproval('ap-1')
    const approvalView = render(
      <AssistantMessageItem
        {...assistantProps({
          approvals: [inlineApproval],
          message: makeMessage({
            blocks: [
              { type: 'text', text: 'Before approval' },
              { type: 'toolCall', callId: 'ap-1' },
            ],
            toolCalls: [makeToolCall({ callId: 'ap-1', status: 'awaitingApproval' })],
          }),
        })}
      />,
    )
    expect(approvalView.getByText('Before approval')).toBeTruthy()
    expect(approvalView.getAllByRole('region', { name: '工具授权请求' })).toHaveLength(1)
    approvalView.unmount()

    const trailingView = render(
      <AssistantMessageItem
        {...assistantProps({
          approvals: [makeApproval('trailing-call', { headline: '尾部审批' })],
          message: makeMessage({ blocks: [{ type: 'text', text: 'Main text' }], toolCalls: [] }),
        })}
      />,
    )
    expect(trailingView.getByRole('heading', { name: '尾部审批' })).toBeTruthy()
    trailingView.unmount()

    // Missing call and non-rendered tool blocks produce nothing.
    const missingView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            blocks: [
              { type: 'toolCall', callId: 'missing' },
              { type: 'toolCall', callId: 'weird-call' },
              { type: 'thinking', text: '   ' },
              { type: 'text', text: '   ' },
            ],
            toolCalls: [makeToolCall({ callId: 'weird-call', status: 'weird' as ToolCallSummary['status'] })],
          }),
        })}
      />,
    )
    expect(missingView.queryByText('missing')).toBeNull()
    missingView.unmount()
    void user
  })

  it('renders timeline tools, artifact action, compute result and text citations', async () => {
    const user = userEvent.setup()
    const onOpenWorkspace = mock(() => {})
    const onOpenSources = mock((_: SourceBindingView[], __?: string | null) => {})
    const source = makeSource('A1')
    const callA = makeToolCall({ callId: 'c1', toolName: 'web.search', summary: '查询 A' })
    const callB = makeToolCall({
      callId: 'c2',
      toolName: 'artifact.create',
      summary: '已生成作品',
      sideEffectCommitted: true,
      artifactId: 'art-1',
      artifactTitle: '季度报告',
      artifactType: 'markdown',
      artifactOperation: 'create',
      computeResult: makeComputeResult(),
    })
    const view = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            content: 'Full answer copy',
            blocks: [
              { type: 'toolCall', callId: 'c1' },
              { type: 'toolCall', callId: 'c2' },
              { type: 'text', text: 'Answer with [A1] citation' },
            ],
            toolCalls: [callA, callB],
          }),
          boundSources: [source],
          onOpenWorkspace,
          onOpenSources,
        })}
      />,
    )
    expect(view.getByText('查询 A')).toBeTruthy()
    expect(view.getByText('已生成作品')).toBeTruthy()
    expect(view.getByText('Python 隔离计算')).toBeTruthy()
    expect(view.getByText(/季度报告/)).toBeTruthy()
    await user.click(view.getByRole('button', { name: /季度报告/ }))
    expect(onOpenWorkspace).toHaveBeenCalledTimes(1)

    const badge = view.getByRole('button', { name: 'A1 · Example (example.com)' })
    fireEvent.click(badge)
    expect(onOpenSources).toHaveBeenCalledWith([source], 'A1')
    await user.click(view.getByRole('button', { name: '1 条来源' }))
    expect(onOpenSources).toHaveBeenLastCalledWith([source], null)

    // Artifact action without title falls back to 查看作品; no onOpenWorkspace hides the card.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            blocks: [{ type: 'toolCall', callId: 'c2' }],
            toolCalls: [{ ...callB, artifactTitle: '   ', artifactType: 'html' }],
          }),
          onOpenWorkspace,
        })}
      />,
    )
    expect(view.getByText('查看作品')).toBeTruthy()
    expect(view.getByText(/HTML 页面 · 查看作品/)).toBeTruthy()
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            blocks: [{ type: 'toolCall', callId: 'c2' }],
            toolCalls: [callB],
          }),
        })}
      />,
    )
    expect(view.queryByText(/季度报告/)).toBeNull()
  })

  it('renders tool errors and retry visibility rules', async () => {
    const user = userEvent.setup()
    const onRetry = mock((_: string, __: string) => {})
    const base = assistantProps({
      canRetry: true,
      onRetry,
      message: makeMessage({ status: 'error', error: null, content: '' }),
    })
    const view = render(<AssistantMessageItem {...base} />)
    expect(screen.getByRole('alert').textContent).toContain('这次没能完成回复，请重试。')
    await user.click(screen.getByRole('button', { name: /重试/ }))
    expect(onRetry).toHaveBeenCalledWith('conv-1', 'msg-1')

    // Generic non-invalid error text.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'internal', message: 'db locked' },
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('内部错误：db locked')

    // Artifact issue with invalid error variants.
    const failedArtifact = makeToolCall({ callId: 'f-art', toolName: 'artifact.patch', status: 'failed' })
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'invalid', message: '这次没能保存' },
            toolCalls: [failedArtifact],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('这次没能保存')
    expect(screen.getByRole('alert').textContent).not.toContain('这次没能完成修改')

    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'invalid', message: '有些内容无法写入' },
            toolCalls: [failedArtifact],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('有些内容无法写入')

    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'invalid', message: 'ambiguous failure' },
            toolCalls: [failedArtifact],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('这次没能完成修改，请查看作品后再试。')
    expect(screen.getByRole('button', { name: /重试/ })).toBeTruthy()

    // Committed artifact write prefixes failure and blocks retry through side-effect tool.
    const committed = makeToolCall({
      callId: 'c-art',
      toolName: 'artifact.create',
      status: 'completed',
      sideEffectCommitted: true,
      artifactOperation: 'create',
      artifactId: 'art-1',
      artifactTitle: '报告',
    })
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({
            status: 'error',
            error: { kind: 'internal', message: 'stream broke' },
            toolCalls: [committed],
          }),
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('作品已写入，但后续回复失败。')
    expect(screen.queryByRole('button', { name: /重试/ })).toBeNull()

    // canRetry false also hides retry.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: false,
          message: makeMessage({ status: 'error', error: null }),
        })}
      />,
    )
    expect(screen.queryByRole('button', { name: /重试/ })).toBeNull()
  })

  it('covers timeline warning, active, preparing and non-prominent tool row styles', () => {
    const failed = makeToolCall({ callId: 'f-art', toolName: 'artifact.create', status: 'failed' })
    const ok = makeToolCall({ callId: 'ok-1', toolName: 'web.search', status: 'completed', summary: '' })
    const warnView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'error',
            toolCalls: [failed, ok],
            blocks: [
              { type: 'toolCall', callId: 'f-art' },
              { type: 'toolCall', callId: 'ok-1' },
            ],
          }),
        })}
      />,
    )
    expect(warnView.container.querySelector('.bg-warning')).toBeTruthy()
    warnView.unmount()

    const running = makeToolCall({ callId: 'run-1', toolName: 'artifact.patch', status: 'running', summary: '' })
    const done = makeToolCall({ callId: 'done-2', toolName: 'web.search', status: 'completed', summary: 'Done search' })
    const activeView = render(
      <AssistantMessageItem
        {...assistantProps({
          live: true,
          message: makeMessage({
            status: 'streaming',
            toolCalls: [running, done],
            blocks: [
              { type: 'toolCall', callId: 'run-1' },
              { type: 'toolCall', callId: 'done-2' },
            ],
          }),
        })}
      />,
    )
    expect(activeView.container.querySelector('.bg-accent')).toBeTruthy()
    activeView.unmount()

    const preparing = makeToolCall({ callId: 'prep-1', toolName: 'web.fetch', status: 'preparing', summary: '' })
    const prepView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'streaming',
            toolCalls: [preparing, ok],
            blocks: [
              { type: 'toolCall', callId: 'prep-1' },
              { type: 'toolCall', callId: 'ok-1' },
            ],
          }),
        })}
      />,
    )
    expect(prepView.container.querySelector('.bg-border-control')).toBeTruthy()
    prepView.unmount()

    // Completed row with empty summary is not concise, not active and not prominent -> muted text.
    const emptyDone = makeToolCall({ callId: 'empty-1', toolName: 'web.search', status: 'completed', summary: '' })
    const mutedView = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            toolCalls: [emptyDone],
            blocks: [{ type: 'toolCall', callId: 'empty-1' }],
          }),
        })}
      />,
    )
    const mutedSpan = mutedView.container.querySelector('.text-muted-foreground')
    expect(mutedSpan).toBeTruthy()
    mutedView.unmount()
  })

  it('renders cancelled/interrupted footers, copy feedback and details', async () => {
    const user = userEvent.setup()
    const onRetry = mock(() => {})
    const writeText = mock(async (_: string) => {})
    setClipboard(writeText)
    const manualTimers: Array<() => void> = []
    window.setTimeout = ((fn: TimerHandler, ms?: number, ...args: unknown[]) => {
      if (ms === 1600 && typeof fn === 'function') {
        manualTimers.push(() => (fn as (...a: unknown[]) => void)(...args))
        return 555
      }
      return originalSetTimeout(fn, ms, ...args)
    }) as typeof window.setTimeout
    const cleared: number[] = []
    const origClear = window.clearTimeout
    window.clearTimeout = ((id?: number) => {
      if (id === 555) cleared.push(555)
      return origClear(id)
    }) as typeof window.clearTimeout

    const view = render(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          message: makeMessage({ status: 'cancelled', content: 'Partial answer' }),
        })}
      />,
    )
    expect(screen.getByText('已停止生成')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /重新生成/ }))
    expect(onRetry).toHaveBeenCalledWith('conv-1', 'msg-1')

    const copyBtn = screen.getByRole('button', { name: '复制回复' })
    await act(async () => {
      fireEvent.click(copyBtn)
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制回复' })).toBeTruthy())
    expect(writeText).toHaveBeenCalledWith('Partial answer')
    act(() => {
      manualTimers[0]?.()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '复制回复' })).toBeTruthy())

    // Interrupted streaming message with model name and detailed usage.
    const streamingMessage = makeMessage({
      status: 'streaming',
      content: 'Interrupted answer',
      modelId: 'm1',
      usage: {
        inputTokens: 1000,
        outputTokens: 500,
        reasoningTokens: 120,
        durationMs: 1500,
        tps: 42.5,
      },
    })
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          onRetry,
          modelName: 'Test Model',
          message: streamingMessage,
        })}
      />,
    )
    expect(screen.getByText('上次生成被中断，未完成')).toBeTruthy()
    expect(screen.getByTitle('生成速率（Tokens / 秒）').textContent).toBe('42.5 tok/s')
    const detailsBtn = screen.getByRole('button', { name: /消息详情/ })
    expect(detailsBtn.getAttribute('aria-expanded')).toBe('false')
    await user.click(detailsBtn)
    expect(detailsBtn.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText(/模型：/).textContent).toContain('Test Model')
    expect(screen.getByText(/Token 用量：/).textContent).toContain('1,000')
    expect(screen.getByText(/Token 用量：/).textContent).toContain('120')
    expect(screen.getByText(/生成性能：/).textContent).toContain('1.5s')
    expect(screen.getByText(/生成性能：/).textContent).toContain('42.5 tok/s')

    // Usage without reasoning tokens, without tps, or without duration.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          modelName: 'Test Model',
          message: makeMessage({
            status: 'done',
            content: 'Answer',
            usage: { inputTokens: 1, outputTokens: 2, reasoningTokens: 0, durationMs: 800, tps: null },
          }),
        })}
      />,
    )
    expect(screen.getByText(/Token 用量：/).textContent).not.toContain('思考')
    expect(screen.getByText(/生成性能：/).textContent).toContain('800ms')
    expect(screen.getByText(/生成性能：/).textContent).not.toContain('·')

    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            content: 'Answer',
            usage: { inputTokens: 3, outputTokens: 4, tps: 9.7, durationMs: null },
          }),
        })}
      />,
    )
    expect(screen.getByText(/生成性能：/).textContent).toContain('9.7 tok/s')

    // Usage with neither tps nor duration hides performance line.
    view.rerender(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            content: 'Answer',
            usage: { inputTokens: 5, outputTokens: 6 },
          }),
        })}
      />,
    )
    expect(screen.queryByText(/生成性能：/)).toBeNull()

    // Unmount with pending copy timer clears it.
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '复制回复' }))
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制回复' })).toBeTruthy())
    view.unmount()
    expect(cleared).toContain(555)

    // Clipboard rejection is swallowed.
    setClipboard(mock(async () => Promise.reject(new Error('denied'))))
    const failView = render(
      <AssistantMessageItem
        {...assistantProps({ message: makeMessage({ status: 'done', content: 'Copy me' }) })}
      />,
    )
    await act(async () => {
      fireEvent.click(failView.getByRole('button', { name: '复制回复' }))
      await Promise.resolve()
    })
    expect(failView.getByRole('button', { name: '复制回复' })).toBeTruthy()
    failView.unmount()

    // Non-retryable interrupted message hides retry.
    const running = makeToolCall({ callId: 'r', status: 'running' })
    const blockedView = render(
      <AssistantMessageItem
        {...assistantProps({
          canRetry: true,
          message: makeMessage({
            status: 'streaming',
            blocks: [{ type: 'toolCall', callId: 'r' }],
            toolCalls: [running],
          }),
        })}
      />,
    )
    expect(blockedView.queryByRole('button', { name: /重新生成/ })).toBeNull()
    blockedView.unmount()
  })

  it('renders two thinking blocks and real reasoning tokens for a single block', () => {
    const single = render(
      <AssistantMessageItem
        {...assistantProps({
          modelName: 'M',
          message: makeMessage({
            status: 'done',
            content: 'Done',
            reasoningContent: 'step one',
            blocks: [{ type: 'thinking', text: 'step one' }, { type: 'text', text: 'Done' }],
            usage: { inputTokens: 1, outputTokens: 2, reasoningTokens: 55 },
          }),
        })}
      />,
    )
    expect(single.getByText('思考过程')).toBeTruthy()
    expect(single.container.textContent).toContain('55')
    single.unmount()

    const multi = render(
      <AssistantMessageItem
        {...assistantProps({
          message: makeMessage({
            status: 'done',
            content: 'Done',
            blocks: [
              { type: 'thinking', text: 'first' },
              { type: 'thinking', text: 'second' },
              { type: 'text', text: 'Done' },
            ],
            usage: { inputTokens: 1, outputTokens: 2, reasoningTokens: 55 },
          }),
        })}
      />,
    )
    expect(multi.getAllByText('思考过程')).toHaveLength(2)
    multi.unmount()
  })
})

describe('MessageItem wrapper', () => {
  it('renders user and assistant messages through the error boundary wrapper', () => {
    const userMsg = makeMessage({ id: 'u1', role: 'user', content: 'User text' })
    const assistantMsg = makeMessage({ id: 'a1', role: 'assistant', content: 'Assistant text' })
    const { container } = render(
      <ul>
        <MessageItem
          {...assistantProps({
            message: userMsg,
          })}
        />
        <MessageItem
          {...assistantProps({
            message: assistantMsg,
          })}
        />
      </ul>,
    )
    expect(container.textContent).toContain('User text')
    expect(container.textContent).toContain('Assistant text')
  })
})
