/**
 * Coverage-focused real behavior tests for chat compare/context/task editor,
 * source evidence/citation helpers, library search helpers and clipboard image extraction.
 * Only public component/helper behavior is asserted; no source-text assertions.
 */
import { afterEach, describe, expect, it, spyOn } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { api } from '@/lib/backend'
import {
  COMPARE_POLL_INTERVAL_MS,
  ParallelComparePanel,
  canCancelCompareRun,
  canSynthesizeCompareRun,
  compareErrorText,
  compareRunStatusText,
  shouldPollCompareRun,
} from '@/features/chat/compare'
import { ContextControlPanel } from '@/features/chat/context'
import { TaskEditor } from '@/features/chat/task-editor'
import { EvidencePanel, buildEvidenceLocateScope } from '@/features/sources/evidence'
import {
  UNVERIFIED_LABEL_TEXT,
  canonicalizeUrlForDedup,
  countIndependentEvidence,
  formatLocatorSummary,
  isSafeHttpUrl,
  parseCitationMarkers,
  previewUnsupportedFilters,
  resolveCitationMarkers,
  snippetBasisLabel,
  verificationStatusLabel,
  warningLabel,
} from '@/features/sources/citation-utils'
import {
  artifactTypeLabel,
  extractReadableSnippet,
  formatShortTimestamp,
  formatSourceOrigin,
  groupSearchHits,
  highlightTextSegments,
  splitSearchTerms,
  timeRangeStartMs,
} from '@/features/library/search-helpers'
import {
  ALLOWED_IMAGE_TYPES,
  MAX_IMAGES_PER_MESSAGE,
  extractClipboardImages,
  isSupportedImageFile,
  type ClipboardDataLike,
  type ClipboardItemLike,
} from '@/features/attachments/clipboard-image'
import type {
  ContextPlan,
  ConversationTask,
  EvidenceClaimCheck,
  EvidenceRange,
  EvidenceSnapshotRef,
  LocalSearchHit,
  Message,
  ParallelCompareBranch,
  ParallelCompareRun,
  SourceBindingView,
  SourceRefreshPreview,
  SourceSnapshot,
  TaskProgressStep,
} from '@/lib/contract'

type SpyRestore = { mockRestore(): void }
const restores: Array<() => void> = []

function rememberSpy<T extends SpyRestore>(spy: T): T {
  restores.push(() => spy.mockRestore())
  return spy
}

function spyApi<K extends keyof typeof api>(method: K) {
  return rememberSpy(spyOn(api, method))
}

afterEach(() => {
  while (restores.length > 0) restores.pop()?.()
  cleanup()
})

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function captureIntervals() {
  let callback: (() => void) | null = null
  let nextId = 9000
  const setSpy = rememberSpy(
    spyOn(globalThis, 'setInterval').mockImplementation(((fn: TimerHandler, delay?: number) => {
      nextId += 1
      if (delay === COMPARE_POLL_INTERVAL_MS && typeof fn === 'function') callback = fn
      return nextId as unknown as ReturnType<typeof setInterval>
    }) as unknown as typeof setInterval),
  )
  const clearSpy = rememberSpy(
    spyOn(globalThis, 'clearInterval').mockImplementation((() => {}) as unknown as typeof clearInterval),
  )
  return {
    setSpy,
    clearSpy,
    tick: () => callback?.(),
    hasCallback: () => callback !== null,
  }
}

// ------------------------------------------------------------------ fixtures

function makeBranch(overrides: Partial<ParallelCompareBranch> = {}): ParallelCompareBranch {
  return {
    runId: 'branch-1',
    modelId: 'model-a',
    status: 'running',
    content: null,
    usageTokens: 0,
    error: null,
    ...overrides,
  }
}

function makeCompareRun(overrides: Partial<ParallelCompareRun> = {}): ParallelCompareRun {
  return {
    id: 'cmp-1',
    conversationId: 'conv-compare',
    runIds: ['branch-1', 'branch-2'],
    budget: 10_000,
    reserved: 5_500,
    usage: 0,
    status: 'running',
    branches: [
      makeBranch({ runId: 'branch-1', modelId: 'model-a', status: 'running' }),
      makeBranch({ runId: 'branch-2', modelId: 'model-b', status: 'running' }),
    ],
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: 'msg-1',
    conversationId: 'conv-context',
    role: 'user',
    content: '消息内容',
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

function makePlan(overrides: Partial<ContextPlan> = {}): ContextPlan {
  return {
    conversationId: 'conv-context',
    budgetTokens: 4096,
    tokenEstimate: 512,
    pinned: [],
    excluded: [],
    summaryRevision: 3,
    summaryText: '默认摘要',
    blockedReason: null,
    items: [],
    ...overrides,
  }
}

function makeStep(overrides: Partial<TaskProgressStep> = {}): TaskProgressStep {
  return {
    id: 'step-1',
    seq: 1,
    title: '步骤一',
    status: 'pending',
    detail: null,
    toolCallId: null,
    sideEffectCommitted: false,
    revision: 1,
    checkpoint: null,
    attempt: 0,
    outputVersionId: null,
    updatedAt: 1,
    ...overrides,
  }
}

function makeTask(overrides: Partial<ConversationTask> = {}): ConversationTask {
  return {
    id: 'task-1',
    conversationId: 'conv-task',
    title: '季度报告任务',
    status: 'running',
    requestId: null,
    assistantMessageId: null,
    completedCount: 0,
    totalCount: 3,
    steps: [],
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeSnapshot(overrides: Partial<SourceSnapshot> = {}): SourceSnapshot {
  return {
    id: 'snap-1',
    kind: 'web',
    title: 'Example',
    safeUrl: 'https://example.com/article',
    canonicalUrl: null,
    domain: 'example.com',
    retrievedAt: 1,
    publishedAt: '2026-01-02',
    providerId: 'provider-1',
    providerDisplayName: 'Exa',
    providerKind: 'exa',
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
    ...overrides,
  }
}

function makeBinding(overrides: Partial<SourceBindingView> = {}, snapshot: Partial<SourceSnapshot> = {}): SourceBindingView {
  return {
    bindingId: 'bind-1',
    localLabel: 'A1',
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: makeSnapshot(snapshot),
    ...overrides,
  }
}

function makePreview(overrides: Partial<SourceRefreshPreview> = {}): SourceRefreshPreview {
  return {
    id: 'refresh-1',
    oldSnapshotId: 'snap-old',
    newHash: 'hash-new',
    diff: [],
    bindingId: 'bind-preview',
    changed: false,
    offlineFallback: false,
    confirmed: false,
    ...overrides,
  }
}

function makeHit(overrides: Partial<LocalSearchHit> = {}): LocalSearchHit {
  return {
    docId: 'doc-1',
    entityKind: 'message',
    entityId: 'msg-1',
    conversationId: 'conv-1',
    conversationTitle: '会话一',
    projectId: null,
    projectName: null,
    versionId: null,
    versionNumber: null,
    isCurrentVersion: true,
    artifactType: null,
    title: '标题',
    snippet: '摘要',
    timestamp: 1_700_000_000_000,
    ...overrides,
  }
}

// ------------------------------------------------------------------ compare.tsx

describe('compare.tsx behavior', () => {
  it('evaluates run polling, synthesis, cancellation, status and error helpers', () => {
    expect(shouldPollCompareRun(null)).toBe(false)
    expect(shouldPollCompareRun(undefined)).toBe(false)
    expect(shouldPollCompareRun(makeCompareRun({ status: 'completed' }))).toBe(false)
    expect(
      shouldPollCompareRun(
        makeCompareRun({ status: 'running', branches: [makeBranch({ status: 'done' })] }),
      ),
    ).toBe(false)
    expect(shouldPollCompareRun(makeCompareRun())).toBe(true)

    expect(
      compareRunStatusText(makeCompareRun({ status: 'completed', synthesisId: 'syn-1' })),
    ).toBe('综合已完成')
    expect(compareRunStatusText(makeCompareRun({ status: 'cancelled' }))).toBe('已取消并释放预留预算')
    expect(compareRunStatusText(makeCompareRun({ status: 'failed' }))).toBe('全部分支失败，已释放预留预算')
    expect(compareRunStatusText(makeCompareRun({ status: 'running', branches: [] }))).toBe(
      '未返回候选分支',
    )
    expect(
      compareRunStatusText(
        makeCompareRun({
          status: 'awaiting_synthesis',
          branches: [makeBranch({ status: 'done', content: '可用结果' })],
        }),
      ),
    ).toBe('分支已结束，可综合可用结果')
    expect(
      compareRunStatusText(
        makeCompareRun({
          status: 'awaiting_synthesis',
          branches: [makeBranch({ status: 'done', content: '   ' })],
        }),
      ),
    ).toBe('没有可用候选结果')
    expect(compareRunStatusText(makeCompareRun())).toBe('分支生成中…')
    expect(
      compareRunStatusText(
        makeCompareRun({
          status: 'running',
          branches: [makeBranch({ status: 'failed', error: 'err' })],
        }),
      ),
    ).toBe('没有可用候选结果')
    expect(
      compareRunStatusText(
        makeCompareRun({
          status: 'running',
          branches: [makeBranch({ status: 'done', content: 'done' })],
        }),
      ),
    ).toBe('分支已结束，可综合可用结果')

    expect(canSynthesizeCompareRun(makeCompareRun({ status: 'completed' }))).toBe(false)
    expect(canSynthesizeCompareRun(makeCompareRun({ status: 'cancelled' }))).toBe(false)
    expect(canSynthesizeCompareRun(makeCompareRun({ status: 'failed' }))).toBe(false)
    expect(canSynthesizeCompareRun(makeCompareRun())).toBe(false)
    expect(
      canSynthesizeCompareRun(
        makeCompareRun({ branches: [makeBranch({ status: 'done', content: '   ' })] }),
      ),
    ).toBe(false)
    expect(
      canSynthesizeCompareRun(
        makeCompareRun({ branches: [makeBranch({ status: 'done', content: '结果' })] }),
      ),
    ).toBe(true)
    expect(
      canSynthesizeCompareRun(
        makeCompareRun({
          status: 'awaiting_synthesis',
          branches: [makeBranch({ status: 'done', content: '结果' })],
        }),
      ),
    ).toBe(true)

    expect(canCancelCompareRun(makeCompareRun({ status: 'running' }))).toBe(true)
    expect(canCancelCompareRun(makeCompareRun({ status: 'awaiting_synthesis' }))).toBe(true)
    expect(canCancelCompareRun(makeCompareRun({ status: 'completed' }))).toBe(false)
    expect(canCancelCompareRun(makeCompareRun({ status: 'cancelled' }))).toBe(false)
    expect(canCancelCompareRun(makeCompareRun({ status: 'failed' }))).toBe(false)

    expect(compareErrorText(new Error('预算不足'), '回退')).toBe('预算不足')
    expect(compareErrorText(new Error(''), '回退')).toBe('回退')
    expect(compareErrorText({ message: '作用域不匹配' }, '回退')).toBe('作用域不匹配')
    expect(compareErrorText({ message: '   ' }, '回退')).toBe('回退')
    expect(compareErrorText({ message: 42 }, '回退')).toBe('回退')
    expect(compareErrorText('plain', '回退')).toBe('回退')
    expect(compareErrorText(null, '回退')).toBe('回退')
    expect(COMPARE_POLL_INTERVAL_MS).toBe(700)
  })

  it('polls a running compare run, updates on matching conversation and respects in-flight/unmount guards', async () => {
    const capture = captureIntervals()
    const running = makeCompareRun({ id: 'run-poll', conversationId: 'conv-c', status: 'running' })
    const updated = makeCompareRun({
      id: 'run-poll',
      conversationId: 'conv-c',
      status: 'awaiting_synthesis',
      branches: [makeBranch({ status: 'done', content: '结果' })],
    })
    const pending = deferred<ParallelCompareRun>()
    const getSpy = spyApi('compareRunGet').mockImplementation(() => pending.promise)
    let updates: ParallelCompareRun[] = []
    const { unmount } = render(
      <ParallelComparePanel
        run={running}
        projectId="proj-c"
        onUpdate={(next) => {
          updates = [...updates, next]
        }}
      />,
    )

    await waitFor(() => expect(getSpy).toHaveBeenCalledTimes(1))
    expect(getSpy).toHaveBeenCalledWith('run-poll', 'conv-c', 'proj-c')
    expect(capture.hasCallback()).toBe(true)
    expect(capture.setSpy).toHaveBeenCalledWith(expect.any(Function), COMPARE_POLL_INTERVAL_MS)

    // Interval tick while the first request is still in-flight is ignored.
    act(() => {
      capture.tick()
    })
    expect(getSpy).toHaveBeenCalledTimes(1)

    await act(async () => {
      pending.resolve(updated)
      await Promise.resolve()
    })
    await waitFor(() => expect(updates).toEqual([updated]))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    // Stale conversation responses must be ignored.
    const stale = deferred<ParallelCompareRun>()
    getSpy.mockImplementationOnce(() => stale.promise)
    act(() => {
      capture.tick()
    })
    expect(getSpy).toHaveBeenCalledTimes(2)
    await act(async () => {
      stale.resolve({ ...updated, conversationId: 'conv-other' })
      await Promise.resolve()
    })
    expect(updates).toEqual([updated])

    unmount()
    expect(capture.clearSpy).toHaveBeenCalledWith(9001)
    // Invoking the captured callback after unmount is a no-op due to cancelled guard.
    act(() => {
      capture.tick()
    })
    expect(getSpy).toHaveBeenCalledTimes(2)
  })

  it('surfaces polling errors with Error message and fallback text, and clears error when run id changes', async () => {
    const capture = captureIntervals()
    const run = makeCompareRun({ id: 'run-err', conversationId: 'conv-e' })
    const getSpy = spyApi('compareRunGet').mockRejectedValueOnce(new Error('刷新失败'))
    const { rerender } = render(<ParallelComparePanel run={run} onUpdate={() => {}} />)

    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('刷新失败'))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    getSpy.mockRejectedValueOnce('non-error')
    await act(async () => {
      capture.tick()
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(screen.getByRole('alert').textContent).toBe('刷新并行比较状态失败'),
    )

    rerender(
      <ParallelComparePanel
        run={makeCompareRun({ id: 'run-err-2', conversationId: 'conv-e', status: 'cancelled' })}
        onUpdate={() => {}}
      />,
    )
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull())
  })

  it('synthesizes and cancels compare runs with busy guards and error handling', async () => {
    const compareRun = makeCompareRun({
      id: 'run-act',
      conversationId: 'conv-act',
      status: 'awaiting_synthesis',
      branches: [makeBranch({ status: 'done', content: '方案 A', usageTokens: 12 })],
    })
    const synthNext = makeCompareRun({
      id: 'run-act',
      conversationId: 'conv-act',
      status: 'completed',
      synthesisId: 'syn-1',
      reserved: 0,
    })
    const cancelNext = makeCompareRun({
      id: 'run-act',
      conversationId: 'conv-act',
      status: 'cancelled',
      reserved: 0,
    })
    const synthDeferred = deferred<ParallelCompareRun>()
    const synthSpy = spyApi('compareRunSynthesize').mockImplementationOnce(() => synthDeferred.promise)
    const cancelSpy = spyApi('compareRunCancel').mockResolvedValue(cancelNext)
    const updates: ParallelCompareRun[] = []
    const { rerender } = render(
      <ParallelComparePanel
        run={compareRun}
        projectId="proj-act"
        onUpdate={(next) => updates.push(next)}
      />,
    )

    const synthButton = screen.getByRole('button', { name: '综合可用结果' })
    const cancelButton = screen.getByRole('button', { name: '取消并释放预算' })
    expect((synthButton as HTMLButtonElement).disabled).toBe(false)
    expect((cancelButton as HTMLButtonElement).disabled).toBe(false)

    fireEvent.click(synthButton)
    await waitFor(() => expect(synthSpy).toHaveBeenCalledTimes(1))
    expect(synthSpy).toHaveBeenCalledWith('run-act', compareRun.branches, 500, 'conv-act', 'proj-act')
    expect((synthButton as HTMLButtonElement).disabled).toBe(true)
    expect((cancelButton as HTMLButtonElement).disabled).toBe(true)

    await act(async () => {
      synthDeferred.resolve(synthNext)
      await Promise.resolve()
    })
    await waitFor(() => expect(updates).toEqual([synthNext]))
    expect((synthButton as HTMLButtonElement).disabled).toBe(false)

    fireEvent.click(cancelButton)
    await waitFor(() =>
      expect(cancelSpy).toHaveBeenCalledWith('run-act', 'conv-act', 'proj-act'),
    )
    await waitFor(() => expect(updates).toEqual([synthNext, cancelNext]))

    // Synthesis failure surfaces error message and restores controls.
    synthSpy.mockRejectedValueOnce(new Error('综合超预算'))
    fireEvent.click(synthButton)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('综合超预算'))
    expect((synthButton as HTMLButtonElement).disabled).toBe(false)

    // Cancel failure with non-Error falls back.
    cancelSpy.mockRejectedValueOnce('bad-cancel')
    fireEvent.click(cancelButton)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('取消并行比较失败'))

    // Running state without synthesis-ready branch disables synthesis and shows waiting label.
    rerender(
      <ParallelComparePanel
        run={makeCompareRun({ id: 'run-busy', conversationId: 'conv-act' })}
        onUpdate={() => {}}
      />,
    )
    const waitingButton = screen.getByRole('button', { name: '等待分支完成…' })
    expect((waitingButton as HTMLButtonElement).disabled).toBe(true)
    expect(waitingButton.getAttribute('title')).toBe('至少需要一个成功的候选结果')
  })

  it('renders failed, cancelled, completed and empty-branch statuses plus every branch status label', async () => {
    spyApi('compareRunGet').mockResolvedValue(makeCompareRun({ id: 'noop' }))
    const { rerender, container } = render(
      <ParallelComparePanel
        run={makeCompareRun({
          id: 'run-status',
          status: 'failed',
          branches: [
            makeBranch({ runId: 'b-run', modelId: 'm-run', status: 'running', content: null }),
            makeBranch({ runId: 'b-done', modelId: 'm-done', status: 'done', content: null, usageTokens: 7 }),
            makeBranch({ runId: 'b-fail', modelId: 'm-fail', status: 'failed', error: '429 限流' }),
            makeBranch({ runId: 'b-cancel', modelId: 'm-cancel', status: 'cancelled', content: null }),
            makeBranch({ runId: 'b-ok', modelId: 'm-ok', status: 'done', content: '最终内容', error: null }),
          ],
        })}
        onUpdate={() => {}}
      />,
    )

    expect(screen.getByRole('status').textContent).toContain('全部分支失败')
    expect(container.textContent).toContain('m-run')
    expect(container.textContent).toContain('m-done完成 · 7 tokens')
    expect(container.textContent).toContain('m-fail失败')
    expect(container.textContent).toContain('m-cancel已取消')
    expect(container.textContent).toContain('生成中…')
    expect(container.textContent).toContain('（空结果）')
    expect(container.textContent).toContain('429 限流')
    expect(container.textContent).toContain('最终内容')

    rerender(
      <ParallelComparePanel
        run={makeCompareRun({
          id: 'run-cancelled',
          status: 'cancelled',
          branches: [],
          reserved: 0,
        })}
        onUpdate={() => {}}
      />,
    )
    expect(container.textContent).toContain(
      '并行比较已取消，预留预算已释放；已完成的分支结果保留供查看。',
    )
    expect(container.textContent).toContain('本次比较未返回候选分支。')

    rerender(
      <ParallelComparePanel
        run={makeCompareRun({
          id: 'run-completed',
          status: 'completed',
          synthesisId: 'syn-99',
          reserved: 0,
        })}
        onUpdate={() => {}}
      />,
    )
    expect(screen.getByRole('status').textContent).toContain('综合记录 syn-99')

    rerender(
      <ParallelComparePanel
        run={makeCompareRun({
          id: 'run-completed-no-synth',
          status: 'completed',
          synthesisId: null,
          reserved: 0,
        })}
        onUpdate={() => {}}
      />,
    )
    expect(container.textContent).not.toContain('综合记录')
  })
})

// ------------------------------------------------------------------ context.tsx

describe('context.tsx behavior', () => {
  it('loads context plan with Error/non-Error failures and renders plan summary/blocked alert', async () => {
    const inspect = spyApi('contextPlanInspect').mockRejectedValueOnce(new Error('加载失败'))
    const first = render(<ContextControlPanel conversationId="conv-context" />)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('加载失败'))
    first.unmount()

    inspect.mockRejectedValueOnce('plain')
    const second = render(<ContextControlPanel conversationId="conv-context" />)
    await waitFor(() =>
      expect(screen.getByRole('alert').textContent).toBe('加载上下文计划失败'),
    )
    second.unmount()

    const plan = makePlan({
      tokenEstimate: 777,
      budgetTokens: 4096,
      summaryRevision: 5,
      summaryText: '已有摘要',
      blockedReason: '固定项已超出预算',
    })
    inspect.mockResolvedValue(plan)
    render(<ContextControlPanel conversationId="conv-context" />)
    await waitFor(() => expect((screen.getByRole('textbox') as HTMLTextAreaElement).value).toBe('已有摘要'))
    expect(screen.getByText('估算 777 / 预算 4096（修订 r5）')).toBeTruthy()
    expect(screen.getByRole('alert').textContent).toBe('固定项已超出预算')
  })

  it('renders message and attachment pin/exclude states and calls policy API with exact arguments', async () => {
    const plan = makePlan({
      items: [
        { itemId: 'msg-pinned', itemKind: 'message', pinned: true, excluded: false, tokenEstimate: 10 },
        { itemId: 'msg-excluded', itemKind: 'message', pinned: false, excluded: true, tokenEstimate: 20 },
        { itemId: 'asset-pinned', itemKind: 'asset', pinned: true, excluded: false, tokenEstimate: 30 },
        { itemId: 'asset-excluded', itemKind: 'asset', pinned: false, excluded: true, tokenEstimate: 40 },
      ],
    })
    const inspect = spyApi('contextPlanInspect').mockResolvedValue(plan)
    const setPolicy = spyApi('contextItemSetPolicy').mockResolvedValue(plan)

    const messages = [
      makeMessage({ id: 'msg-pinned', role: 'user', content: '' }),
      makeMessage({
        id: 'msg-excluded',
        role: 'assistant',
        content: '助手回复',
        attachments: [
          {
            assetId: 'asset-pinned',
            originalName: 'pinned.pdf',
            kind: 'pdf',
            mime: 'application/pdf',
            sizeBytes: 10,
            selectedForSend: true,
          },
          {
            assetId: 'asset-excluded',
            originalName: 'excluded.pdf',
            kind: 'pdf',
            mime: 'application/pdf',
            sizeBytes: 10,
            selectedForSend: true,
          },
        ],
      }),
      makeMessage({
        id: 'msg-missing',
        role: 'assistant',
        content: '缺少策略的回复',
        attachments: [
          {
            assetId: 'asset-missing',
            originalName: 'missing.pdf',
            kind: 'pdf',
            mime: 'application/pdf',
            sizeBytes: 10,
            selectedForSend: true,
          },
        ],
      }),
    ]

    render(<ContextControlPanel conversationId="conv-context" messages={messages} />)
    await waitFor(() => expect(inspect).toHaveBeenCalledWith('conv-context'))
    await waitFor(() => expect(screen.getByText('估算 512 / 预算 4096（修订 r3）')).toBeTruthy())

    expect(screen.getByText('你：（空）')).toBeTruthy()
    expect(screen.getByText('助手：助手回复')).toBeTruthy()
    expect(screen.getByText('助手：缺少策略的回复')).toBeTruthy()
    expect(screen.getByText('附件：pinned.pdf')).toBeTruthy()
    expect(screen.getByText('附件：excluded.pdf')).toBeTruthy()
    expect(screen.getByText('附件：missing.pdf')).toBeTruthy()

    const pinnedRow = screen.getByText('你：（空）').parentElement as HTMLElement
    const excludedRow = screen.getByText('助手：助手回复').parentElement as HTMLElement
    const missingRow = screen.getByText('助手：缺少策略的回复').parentElement as HTMLElement

    fireEvent.click(within(pinnedRow).getByRole('button', { name: '已固定' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith('conv-context', 'msg-pinned', 'message', false, false),
    )
    fireEvent.click(within(pinnedRow).getByRole('button', { name: '排除' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith('conv-context', 'msg-pinned', 'message', false, true),
    )

    fireEvent.click(within(excludedRow).getAllByRole('button')[0] as HTMLElement)
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'msg-excluded',
        'message',
        true,
        true,
      ),
    )
    fireEvent.click(within(excludedRow).getAllByRole('button')[1] as HTMLElement)
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'msg-excluded',
        'message',
        false,
        false,
      ),
    )

    fireEvent.click(within(missingRow).getAllByRole('button')[0] as HTMLElement)
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'msg-missing',
        'message',
        true,
        false,
      ),
    )
    fireEvent.click(within(missingRow).getAllByRole('button')[1] as HTMLElement)
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'msg-missing',
        'message',
        false,
        true,
      ),
    )

    const pinnedAtt = screen.getByText('附件：pinned.pdf').parentElement as HTMLElement
    const excludedAtt = screen.getByText('附件：excluded.pdf').parentElement as HTMLElement
    const missingAtt = screen.getByText('附件：missing.pdf').parentElement as HTMLElement

    fireEvent.click(within(pinnedAtt).getByRole('button', { name: '已固定' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'asset-pinned',
        'asset',
        false,
        false,
      ),
    )
    fireEvent.click(within(pinnedAtt).getByRole('button', { name: '排除' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'asset-pinned',
        'asset',
        false,
        true,
      ),
    )

    fireEvent.click(within(excludedAtt).getByRole('button', { name: '固定' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'asset-excluded',
        'asset',
        true,
        true,
      ),
    )
    fireEvent.click(within(excludedAtt).getByRole('button', { name: '已排除' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'asset-excluded',
        'asset',
        false,
        false,
      ),
    )

    fireEvent.click(within(missingAtt).getByRole('button', { name: '固定' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'asset-missing',
        'asset',
        true,
        false,
      ),
    )
    fireEvent.click(within(missingAtt).getByRole('button', { name: '排除' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'asset-missing',
        'asset',
        false,
        true,
      ),
    )
  })

  it('renders plan item list, toggles plan items, and handles policy update errors', async () => {
    const plan = makePlan({
      items: [
        { itemId: 'item-pinned', itemKind: 'message', pinned: true, excluded: false, tokenEstimate: 11 },
        { itemId: 'item-excluded', itemKind: 'asset', pinned: false, excluded: true, tokenEstimate: 22 },
      ],
    })
    spyApi('contextPlanInspect').mockResolvedValue(plan)
    const setPolicy = spyApi('contextItemSetPolicy').mockResolvedValue(plan)
    const { container } = render(<ContextControlPanel conversationId="conv-context" />)

    await waitFor(() => expect(screen.getByText('message · item-pinned (11 tok)')).toBeTruthy())
    expect(screen.getByText('asset · item-excluded (22 tok)')).toBeTruthy()

    const rows = container.querySelectorAll('li')
    expect(rows).toHaveLength(2)
    const pinnedRow = rows[0] as HTMLElement
    const excludedRow = rows[1] as HTMLElement

    fireEvent.click(within(pinnedRow).getByRole('button', { name: '已固定' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'item-pinned',
        'message',
        false,
        false,
      ),
    )
    fireEvent.click(within(pinnedRow).getByRole('button', { name: '排除' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'item-pinned',
        'message',
        false,
        true,
      ),
    )

    fireEvent.click(within(excludedRow).getByRole('button', { name: '固定' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'item-excluded',
        'asset',
        true,
        false,
      ),
    )
    fireEvent.click(within(excludedRow).getByRole('button', { name: '已排除' }))
    await waitFor(() =>
      expect(setPolicy).toHaveBeenLastCalledWith(
        'conv-context',
        'item-excluded',
        'asset',
        false,
        false,
      ),
    )

    setPolicy.mockRejectedValueOnce(new Error('策略更新失败'))
    fireEvent.click(within(rows[0] as HTMLElement).getByRole('button', { name: '已固定' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('策略更新失败'))

    setPolicy.mockRejectedValueOnce('plain')
    fireEvent.click(within(rows[0] as HTMLElement).getByRole('button', { name: '已固定' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('更新上下文策略失败'))
  })

  it('edits and saves/undoes summary, disables buttons while saving, and surfaces summary errors', async () => {
    const plan = makePlan({ summaryText: '初始摘要' })
    spyApi('contextPlanInspect').mockResolvedValue(plan)
    const pending = deferred<ContextPlan>()
    const update = spyApi('contextSummaryUpdate').mockImplementationOnce(() => pending.promise)
    render(<ContextControlPanel conversationId="conv-context" />)
    await waitFor(() => expect((screen.getByRole('textbox') as HTMLTextAreaElement).value).toBe('初始摘要'))

    const textarea = screen.getByRole('textbox') as HTMLTextAreaElement
    fireEvent.change(textarea, { target: { value: '编辑后的摘要' } })
    expect(textarea.value).toBe('编辑后的摘要')

    const saveButton = screen.getByRole('button', { name: '保存摘要' })
    const undoButton = screen.getByRole('button', { name: '撤回修改' })
    fireEvent.click(saveButton)
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('conv-context', '编辑后的摘要', false),
    )
    expect((saveButton as HTMLButtonElement).disabled).toBe(true)
    expect((undoButton as HTMLButtonElement).disabled).toBe(true)

    const savedPlan = makePlan({ summaryText: '服务端摘要', summaryRevision: 4 })
    await act(async () => {
      pending.resolve(savedPlan)
      await Promise.resolve()
    })
    await waitFor(() => expect(textarea.value).toBe('服务端摘要'))
    expect((saveButton as HTMLButtonElement).disabled).toBe(false)

    update.mockResolvedValueOnce(makePlan({ summaryText: '撤回后摘要', summaryRevision: 3 }))
    fireEvent.click(undoButton)
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('conv-context', '服务端摘要', true),
    )
    await waitFor(() => expect(textarea.value).toBe('撤回后摘要'))

    update.mockRejectedValueOnce(new Error('摘要保存失败'))
    fireEvent.click(saveButton)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('摘要保存失败'))
    expect((saveButton as HTMLButtonElement).disabled).toBe(false)

    update.mockRejectedValueOnce('plain')
    fireEvent.click(saveButton)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('更新摘要失败'))
  })
})

// ------------------------------------------------------------------ task-editor.tsx

describe('task-editor.tsx behavior', () => {
  it('pauses a running task, disables buttons while busy, and surfaces errors', async () => {
    const task = makeTask({
      status: 'running',
      steps: [
        makeStep({
          id: 'step-1',
          seq: 1,
          title: '收集资料',
          status: 'completed',
          sideEffectCommitted: true,
          outputVersionId: 'ver-intermediate-1',
        }),
        makeStep({ id: 'step-2', seq: 2, title: '撰写正文', status: 'running', revision: 2, attempt: 1 }),
        makeStep({ id: 'step-3', seq: 3, title: '校对', status: 'pending' }),
        makeStep({ id: 'step-4', seq: 4, title: '发布', status: 'failed' }),
        makeStep({ id: 'step-5', seq: 5, title: '重试任务', status: 'interrupted' }),
        makeStep({ id: 'step-6', seq: 6, title: '归档', status: 'completed' }),
      ],
    })
    const paused = makeTask({ ...task, status: 'interrupted' })
    const pending = deferred<ConversationTask>()
    const pauseSpy = spyApi('taskProgressPause').mockImplementationOnce(() => pending.promise)
    const updated: ConversationTask[] = []
    const onOpenArtifact = (versionId: string) => {
      openedVersions.push(versionId)
    }
    const openedVersions: string[] = []

    const { container } = render(
      <TaskEditor task={task} onUpdated={(next) => updated.push(next)} onOpenArtifactVersion={onOpenArtifact} />,
    )

    expect(screen.getByText('季度报告任务')).toBeTruthy()
    expect(screen.getByText('1. 收集资料')).toBeTruthy()
    expect(container.textContent).toContain('已提交副作用（防重放）')
    expect(container.textContent).toContain('[running · r2 · 第1次]')
    expect(container.textContent).toContain('[pending · r1 · 第0次]')
    expect(screen.getAllByRole('button', { name: '编辑' })).toHaveLength(4)
    expect(screen.getAllByRole('button', { name: '跳过' })).toHaveLength(4)
    expect(screen.getAllByRole('button', { name: '重试' })).toHaveLength(2)

    const outputButton = screen.getByRole('button', { name: /打开中间产物/ })
    expect(outputButton.textContent).toContain('ver-inte')
    fireEvent.click(outputButton)
    expect(openedVersions).toEqual(['ver-intermediate-1'])

    const pauseButton = screen.getByRole('button', { name: '暂停任务' })
    fireEvent.click(pauseButton)
    await waitFor(() => expect(pauseSpy).toHaveBeenCalledWith('conv-task', 'task-1', 'user-pause', null))
    expect((pauseButton as HTMLButtonElement).disabled).toBe(true)

    await act(async () => {
      pending.resolve(paused)
      await Promise.resolve()
    })
    await waitFor(() => expect(updated).toEqual([paused]))
    expect((pauseButton as HTMLButtonElement).disabled).toBe(false)

    pauseSpy.mockRejectedValueOnce(new Error('暂停失败'))
    fireEvent.click(pauseButton)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('暂停失败'))

    pauseSpy.mockRejectedValueOnce('plain')
    fireEvent.click(pauseButton)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('操作失败'))
  })

  it('resumes with runtime execute callback when provided, otherwise calls resume API, covering errors', async () => {
    const task = makeTask({ status: 'interrupted' })
    const resumed = makeTask({ ...task, status: 'running' })
    const resumeApi = spyApi('taskProgressResume').mockResolvedValue(resumed)
    const updated: ConversationTask[] = []

    const first = render(
      <TaskEditor task={task} onUpdated={(next) => updated.push(next)} />,
    )
    fireEvent.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(resumeApi).toHaveBeenCalledWith('conv-task', 'task-1'))
    await waitFor(() => expect(updated).toEqual([resumed]))

    resumeApi.mockRejectedValueOnce(new Error('恢复 API 失败'))
    fireEvent.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('恢复 API 失败'))

    resumeApi.mockRejectedValueOnce('plain')
    fireEvent.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('恢复执行失败'))
    first.unmount()

    const runtimeCalls: string[] = []
    const runtime = async (taskId: string) => {
      runtimeCalls.push(taskId)
    }
    const second = render(
      <TaskEditor task={task} onUpdated={() => {}} onResumeExecute={runtime} />,
    )
    fireEvent.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(runtimeCalls).toEqual(['task-1']))
    expect(resumeApi).toHaveBeenCalledTimes(3)

    const failingRuntime = async () => {
      throw new Error('运行恢复失败')
    }
    second.rerender(
      <TaskEditor task={task} onUpdated={() => {}} onResumeExecute={failingRuntime} />,
    )
    fireEvent.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('运行恢复失败'))

    const failingPlain = async () => {
      throw 'plain-runtime'
    }
    second.rerender(
      <TaskEditor task={task} onUpdated={() => {}} onResumeExecute={failingPlain} />,
    )
    fireEvent.click(screen.getByRole('button', { name: '恢复执行' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('恢复执行失败'))
  })

  it('edits, skips, retries and supplements task steps with validation and error paths', async () => {
    const task = makeTask({
      status: 'interrupted',
      steps: [
        makeStep({ id: 'step-fail', seq: 1, title: '失败步骤', status: 'failed', revision: 3, attempt: 2 }),
        makeStep({ id: 'step-pending', seq: 2, title: '待办步骤', status: 'pending' }),
        makeStep({ id: 'step-done', seq: 3, title: '已完成步骤', status: 'completed', sideEffectCommitted: true }),
      ],
    })
    const afterEdit = makeTask({ ...task, steps: [] })
    const editSpy = spyApi('taskProgressEditSteps').mockResolvedValue(afterEdit)
    const skipSpy = spyApi('taskProgressSkipStep').mockResolvedValue(afterEdit)
    const retrySpy = spyApi('taskProgressRetryStep').mockResolvedValue(afterEdit)
    const supplementSpy = spyApi('taskProgressSupplement').mockResolvedValue(afterEdit)
    const resumeCalls: string[] = []
    const updates: ConversationTask[] = []

    render(
      <TaskEditor
        task={task}
        onUpdated={(next) => updates.push(next)}
        onResumeExecute={async (taskId) => {
          resumeCalls.push(taskId)
        }}
      />,
    )

    const stepItems = screen.getAllByRole('listitem')
    expect(stepItems).toHaveLength(3)
    const pendingRow = stepItems[1] as HTMLElement
    fireEvent.click(within(pendingRow).getByRole('button', { name: '编辑' }))
    const editInput = within(pendingRow).getByRole('textbox') as HTMLInputElement
    expect(editInput.value).toBe('待办步骤')
    fireEvent.change(editInput, { target: { value: '   ' } })
    expect((within(pendingRow).getByRole('button', { name: '保存' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.change(editInput, { target: { value: '  新步骤标题  ' } })
    fireEvent.click(within(pendingRow).getByRole('button', { name: '保存' }))
    await waitFor(() =>
      expect(editSpy).toHaveBeenCalledWith('conv-task', 'task-1', [['step-pending', '新步骤标题']]),
    )

    fireEvent.click(within(pendingRow).getByRole('button', { name: '跳过' }))
    await waitFor(() => expect(skipSpy).toHaveBeenCalledWith('conv-task', 'task-1', 'step-pending'))

    const failRow = stepItems[0] as HTMLElement
    fireEvent.click(within(failRow).getByRole('button', { name: '重试' }))
    await waitFor(() => expect(retrySpy).toHaveBeenCalledWith('conv-task', 'task-1', 'step-fail'))
    await waitFor(() => expect(resumeCalls).toEqual(['task-1']))
    expect((await waitFor(() => updates.length)) >= 2).toBe(true)

    const supplementInput = screen.getByPlaceholderText('补充后续步骤要求（不重放已完成副作用）')
    const supplementButton = screen.getByRole('button', { name: '补充要求' })
    expect((supplementButton as HTMLButtonElement).disabled).toBe(true)
    fireEvent.change(supplementInput, { target: { value: '  补充要求  ' } })
    expect((supplementButton as HTMLButtonElement).disabled).toBe(false)
    fireEvent.click(supplementButton)
    await waitFor(() =>
      expect(supplementSpy).toHaveBeenCalledWith('conv-task', 'task-1', '补充要求'),
    )
    expect((supplementInput as HTMLInputElement).value).toBe('')

    editSpy.mockRejectedValueOnce(new Error('编辑失败'))
    fireEvent.click(within(pendingRow).getByRole('button', { name: '编辑' }))
    fireEvent.click(within(pendingRow).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('编辑失败'))

    supplementSpy.mockRejectedValueOnce('plain')
    fireEvent.change(supplementInput, { target: { value: '再次补充' } })
    fireEvent.click(supplementButton)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('操作失败'))
  })

  it('allows retry without a resume callback', async () => {
    const task = makeTask({
      status: 'interrupted',
      steps: [makeStep({ id: 'step-fail', seq: 1, title: '失败步骤', status: 'failed' })],
    })
    const retrySpy = spyApi('taskProgressRetryStep').mockResolvedValue(task)
    render(<TaskEditor task={task} onUpdated={() => {}} />)
    fireEvent.click(screen.getByRole('button', { name: '重试' }))
    await waitFor(() => expect(retrySpy).toHaveBeenCalledWith('conv-task', 'task-1', 'step-fail'))
  })
})

// ------------------------------------------------------------------ evidence.tsx

describe('evidence.tsx behavior', () => {
  it('builds unambiguous locate scopes', () => {
    expect(
      buildEvidenceLocateScope(
        {
          conversationId: 'conv-1',
          projectId: 'proj-1',
          bindingId: 'scope-bind',
          messageId: 'msg-1',
          artifactId: 'art-1',
          versionId: 'ver-1',
        },
        'override-bind',
      ),
    ).toEqual({
      conversationId: 'conv-1',
      projectId: 'proj-1',
      bindingId: 'override-bind',
      messageId: null,
      artifactId: null,
      versionId: null,
    })
    expect(buildEvidenceLocateScope({ bindingId: 'scope-bind' })).toEqual({
      conversationId: null,
      projectId: null,
      bindingId: 'scope-bind',
      messageId: null,
      artifactId: null,
      versionId: null,
    })
    expect(buildEvidenceLocateScope(null)).toEqual({
      conversationId: null,
      projectId: null,
      bindingId: null,
      messageId: null,
      artifactId: null,
      versionId: null,
    })
    expect(buildEvidenceLocateScope(undefined, null)).toEqual({
      conversationId: null,
      projectId: null,
      bindingId: null,
      messageId: null,
      artifactId: null,
      versionId: null,
    })
  })

  it('renders checks, locates quotes with range/fallback values, and handles locate failures', async () => {
    const locate = spyApi('evidenceLocateQuote')
    const jumps: Array<[string, number | undefined, number | undefined]> = []
    const checks: EvidenceClaimCheck[] = [
      {
        claimId: 'c-unverified',
        verdict: 'unverified',
        detail: '缺少来源',
        snapshotId: null,
      },
      {
        claimId: 'c-refs',
        verdict: 'conflicting',
        detail: '来源冲突',
        snapshotId: 'snap-alpha-1234',
        publishedAt: '2026-01-02',
        snapshotRefs: [
          {
            snapshotId: 'snap-alpha-1234',
            bindingId: 'bind-a',
            range: { start: 5, end: 9, quote: ' 引文 ' },
            publishedAt: '2026-01-02',
            supportsClaim: true,
          },
          {
            snapshotId: 'snap-beta',
            bindingId: null,
            range: null,
            supportsClaim: false,
          },
        ],
      },
      {
        claimId: 'c-single',
        verdict: 'verified',
        detail: '单一来源',
        snapshotId: 'snap-single',
        bindingId: 'bind-single',
        range: { start: 1, end: 3, quote: '原文' },
        publishedAt: '2026-02-03',
      },
      {
        claimId: 'c-single-unbound',
        verdict: 'conflicting',
        detail: '未绑定来源',
        snapshotId: 'snap-unbound',
        bindingId: null,
        range: null,
        publishedAt: null,
      },
    ]
    render(
      <EvidencePanel
        checks={checks}
        scope={{ conversationId: 'conv-ev', projectId: 'proj-ev' }}
        onJumpToSnapshot={(snapshotId, start, end) => jumps.push([snapshotId, start, end])}
      />,
    )

    expect(screen.getByText('unverified')).toBeTruthy()
    expect(screen.getAllByText('conflicting')).toHaveLength(2)
    expect(screen.getByText('verified')).toBeTruthy()
    expect(screen.getAllByText('发布：2026-01-02').length).toBeGreaterThan(0)
    expect(screen.getByText('支持主张 · snap-alp · 发布于 2026-01-02')).toBeTruthy()
    expect(screen.getByText('未命中原文 · snap-bet')).toBeTruthy()
    expect(screen.getByText('支持主张 · snap-sin · 发布于 2026-02-03')).toBeTruthy()
    expect(screen.getByText('未命中原文 · snap-unb')).toBeTruthy()

    locate.mockResolvedValueOnce({ start: 2, end: 6, quote: '定位引文' })
    const locateButtons = screen.getAllByRole('button', { name: '定位原文' })
    expect(locateButtons).toHaveLength(4)
    fireEvent.click(locateButtons[0] as HTMLElement)
    await waitFor(() =>
      expect(locate).toHaveBeenCalledWith(
        'snap-alpha-1234',
        '引文',
        {
          conversationId: 'conv-ev',
          projectId: 'proj-ev',
          bindingId: 'bind-a',
          messageId: null,
          artifactId: null,
          versionId: null,
        },
      ),
    )
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已定位原文 (snap-alpha-1234)：定位引文'))
    expect(jumps[0]).toEqual(['snap-alpha-1234', 2, 6])

    locate.mockResolvedValueOnce(null as unknown as EvidenceRange)
    fireEvent.click(locateButtons[1] as HTMLElement)
    await waitFor(() =>
      expect(locate).toHaveBeenLastCalledWith(
        'snap-beta',
        'c-refs',
        {
          conversationId: 'conv-ev',
          projectId: 'proj-ev',
          bindingId: null,
          messageId: null,
          artifactId: null,
          versionId: null,
        },
      ),
    )
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已定位原文 (snap-beta)：c-refs'))
    expect(jumps[1]).toEqual(['snap-beta', undefined, undefined])

    locate.mockRejectedValueOnce(new Error('定位失败'))
    fireEvent.click(locateButtons[2] as HTMLElement)
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已定位原文 (snap-single)：定位失败'))
    expect(jumps[2]).toEqual(['snap-single', 1, 3])

    locate.mockRejectedValueOnce('plain')
    fireEvent.click(locateButtons[3] as HTMLElement)
    await waitFor(() =>
      expect(screen.getByRole('status').textContent).toContain(
        '已定位原文 (snap-unbound)：无法定位原文（缺少会话或绑定作用域）',
      ),
    )
    expect(jumps[3]).toEqual(['snap-unbound', undefined, undefined])
  })

  it('refreshes snapshots with direct/preview binding resolution and handles refresh errors', async () => {
    const refresh = spyApi('sourceSnapshotRefresh')
    const updates: SourceRefreshPreview[] = []
    const preview = makePreview({
      id: 'refresh-ev',
      oldSnapshotId: 'snap-old',
      bindingId: 'bind-preview',
      changed: true,
      diff: [
        { kind: 'added', text: '新增内容' },
        { kind: 'removed', text: '删除内容' },
        { kind: 'context', text: '上下文内容' },
      ],
    })
    const refreshed = makePreview({ ...preview, id: 'refresh-new' })
    refresh.mockResolvedValueOnce(refreshed)

    const checks: EvidenceClaimCheck[] = [
      {
        claimId: 'c-direct',
        verdict: 'verified',
        detail: '直接绑定',
        snapshotId: 'snap-direct',
        snapshotRefs: [
          { snapshotId: 'snap-direct', bindingId: 'bind-direct', supportsClaim: true },
          { snapshotId: 'snap-old', bindingId: null, supportsClaim: true },
          { snapshotId: 'snap-unbound', bindingId: null, supportsClaim: false },
        ],
      },
    ]
    const { rerender } = render(
      <EvidencePanel
        checks={checks}
        scope={{ conversationId: 'conv-ev' }}
        refreshPreview={preview}
        onRefreshUpdated={(next) => updates.push(next)}
      />,
    )

    expect(screen.getByRole('button', { name: '确认换绑' })).toBeTruthy()
    expect(screen.getByText('+ 新增内容')).toBeTruthy()
    expect(screen.getByText('- 删除内容')).toBeTruthy()
    expect(screen.getByText('- 上下文内容')).toBeTruthy()

    const refreshButtons = screen.getAllByRole('button', { name: '重新抓取' })
    expect(refreshButtons).toHaveLength(3)
    expect((refreshButtons[0] as HTMLButtonElement).disabled).toBe(false)
    expect((refreshButtons[1] as HTMLButtonElement).disabled).toBe(false)
    expect((refreshButtons[2] as HTMLButtonElement).disabled).toBe(true)
    expect(refreshButtons[2]?.getAttribute('title')).toBe('该来源尚未绑定到消息或作品')

    fireEvent.click(refreshButtons[0] as HTMLElement)
    await waitFor(() =>
      expect(refresh).toHaveBeenCalledWith('bind-direct', 'snap-direct', null, 'conv-ev'),
    )
    await waitFor(() => expect(updates).toEqual([refreshed]))

    // Uses refreshPreview.bindingId when the ref has no binding and matches oldSnapshotId.
    fireEvent.click(refreshButtons[1] as HTMLElement)
    await waitFor(() =>
      expect(refresh).toHaveBeenLastCalledWith('bind-preview', 'snap-old', null, 'conv-ev'),
    )

    refresh.mockRejectedValueOnce(new Error('抓取失败'))
    fireEvent.click(refreshButtons[0] as HTMLElement)
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已定位原文 (snap-direct)：抓取失败'))

    refresh.mockRejectedValueOnce('plain')
    fireEvent.click(refreshButtons[0] as HTMLElement)
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已定位原文 (snap-direct)：刷新抓取失败'))

    // Confirm rebind success and errors.
    const confirm = spyApi('sourceBindingConfirmUpdate')
    const confirmed = makePreview({ ...preview, confirmed: true })
    confirm.mockResolvedValueOnce(confirmed)
    fireEvent.click(screen.getByRole('button', { name: '确认换绑' }))
    await waitFor(() => expect(confirm).toHaveBeenCalledWith('refresh-ev', true))
    await waitFor(() => expect(updates).toEqual([refreshed, confirmed]))

    confirm.mockRejectedValueOnce(new Error('确认失败'))
    fireEvent.click(screen.getByRole('button', { name: '确认换绑' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已定位原文 (snap-old)：确认失败'))

    confirm.mockRejectedValueOnce('plain')
    fireEvent.click(screen.getByRole('button', { name: '确认换绑' }))
    await waitFor(() =>
      expect(screen.getByRole('status').textContent).toContain('已定位原文 (snap-old)：确认换绑失败'),
    )

    // Without scope, conversationId falls back to null.
    rerender(
      <EvidencePanel
        checks={[{ claimId: 'c-noscope', verdict: 'unverified', detail: '无作用域', snapshotId: null }]}
        refreshPreview={preview}
      />,
    )
    fireEvent.click(screen.getByRole('button', { name: '确认换绑' }))
    await waitFor(() => expect(confirm).toHaveBeenLastCalledWith('refresh-ev', true))
  })

  it('renders offline, unchanged and already-confirmed refresh previews without confirm action', () => {
    const check: EvidenceClaimCheck = {
      claimId: 'c-preview',
      verdict: 'verified',
      detail: '预览',
      snapshotId: 'snap-old',
      snapshotRefs: [{ snapshotId: 'snap-old', bindingId: 'bind-1', supportsClaim: true }],
    }
    const { rerender } = render(
      <EvidencePanel checks={[check]} refreshPreview={makePreview({ offlineFallback: true })} />,
    )
    expect(screen.getByText('当前离线或抓取失败，继续保留旧快照可读')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '确认换绑' })).toBeNull()

    rerender(<EvidencePanel checks={[check]} refreshPreview={makePreview({ changed: false })} />)
    expect(screen.getByText('内容哈希一致，已去重')).toBeTruthy()

    rerender(
      <EvidencePanel
        checks={[check]}
        refreshPreview={makePreview({ changed: true, confirmed: true })}
      />,
    )
    expect(screen.getByText('来源内容有更新，请确认是否替换引用绑定')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '确认换绑' })).toBeNull()
  })
})

// ------------------------------------------------------------------ citation-utils.ts

describe('citation-utils.ts behavior', () => {
  it('validates safe HTTP URLs strictly across protocol, credential, host and malformed branches', () => {
    expect(isSafeHttpUrl(null)).toBe(false)
    expect(isSafeHttpUrl(undefined)).toBe(false)
    expect(isSafeHttpUrl('')).toBe(false)
    expect(isSafeHttpUrl('https://example.com/' + 'a'.repeat(2050))).toBe(false)
    expect(isSafeHttpUrl('not a url')).toBe(false)
    expect(isSafeHttpUrl('http://[invalid')).toBe(false)
    expect(isSafeHttpUrl('javascript:alert(1)')).toBe(false)
    expect(isSafeHttpUrl('ftp://example.com/file')).toBe(false)
    expect(isSafeHttpUrl('https://user:pass@example.com/')).toBe(false)
    expect(isSafeHttpUrl('http://localhost/')).toBe(false)
    expect(isSafeHttpUrl('http://server.local/')).toBe(false)
    expect(isSafeHttpUrl('http://0.0.0.0/')).toBe(false)
    // WHATWG URL keeps IPv6 brackets in hostname; isSafeHttpUrl must normalize them
    // and reject IPv6 loopback instead of silently accepting it.
    expect(new URL('http://[::1]/').hostname).toBe('[::1]')
    expect(isSafeHttpUrl('http://[::1]/')).toBe(false)
    expect(isSafeHttpUrl('http://example.com/')).toBe(true)
    expect(isSafeHttpUrl('  https://example.com/path  ')).toBe(true)
  })

  it('canonicalizes URLs for dedup and strips tracking/default ports/trailing slashes', () => {
    expect(canonicalizeUrlForDedup('not a url')).toBeNull()
    expect(canonicalizeUrlForDedup('http://localhost/private')).toBeNull()
    expect(
      canonicalizeUrlForDedup(
        'HTTPS://Example.COM:443/a/b/?b=2&a=1&utm_source=x&ref=abc&fbclid=1&UTM_Medium=y#frag',
      ),
    ).toBe('https://example.com/a/b?a=1&b=2')
    expect(canonicalizeUrlForDedup('http://Example.com:80/a///?x=2&x=1')).toBe(
      'http://example.com/a?x=1&x=2',
    )
    expect(canonicalizeUrlForDedup('https://example.com:8443/')).toBe(
      'https://example.com:8443/',
    )
  })

  it('parses citation markers outside code fences/spans, links and invalid labels', () => {
    const text = [
      'Intro [A1] and [^B2, F3]',
      '```ts',
      'const x = "[A4]"',
      '   [A5]',
      '```',
      '`[A6]` and ``[B7]`` then `[A8]` [C9]',
      '``[A10]`` and [A11]',
      '[1] [a2] [A0] [A1](https://example.com) [A' + '1'.repeat(70) + '] [] [^A12]',
      '```text',
      'nested [A13]',
      '```',
      '   [B9] and [^F12]',
      'trailing [A',
    ].join('\n')
    const labels = parseCitationMarkers(text).map((m) => m.label)
    expect(labels).toContain('A1')
    expect(labels).toContain('B2')
    expect(labels).toContain('F3')
    expect(labels).not.toContain('A4')
    expect(labels).not.toContain('A5')
    expect(labels).not.toContain('A6')
    expect(labels).not.toContain('B7')
    expect(labels).not.toContain('A8')
    expect(labels).not.toContain('C9')
    expect(labels).not.toContain('A10')
    expect(labels).toContain('A11')
    expect(labels).toEqual(
      expect.arrayContaining(['A1', 'B2', 'F3', 'A11', 'A12', 'B9', 'F12']),
    )
    expect(labels).not.toContain('A13')
    expect(labels).not.toContain('A0')
    expect(labels).not.toContain('a2')
    expect(labels).not.toContain('1')

    const resolved = resolveCitationMarkers('[A1][^B2]', [makeBinding({ localLabel: 'A1' })])
    expect(resolved).toHaveLength(2)
    expect(resolved[0]).toMatchObject({ label: 'A1', bound: true, fallbackText: null })
    expect(resolved[0]?.binding?.localLabel).toBe('A1')
    expect(resolved[1]).toMatchObject({
      label: 'B2',
      bound: false,
      fallbackText: UNVERIFIED_LABEL_TEXT,
      binding: null,
    })
  })

  it('maps snippet basis, verification status and warning labels for every value', () => {
    expect(snippetBasisLabel('searchSnippet')).toBe('根据搜索摘要')
    expect(snippetBasisLabel('webPageBody')).toBe('已读取网页正文')
    expect(snippetBasisLabel('linkLeadOnly')).toBe('仅链接线索')
    expect(snippetBasisLabel('attachmentExcerpt')).toBe('本地附件摘录')
    expect(snippetBasisLabel('tableRow')).toBe('本地表格数据')
    expect(snippetBasisLabel('manualEntry')).toBe('手动附加来源')

    expect(verificationStatusLabel('verified')).toBe('已绑定快照')
    expect(verificationStatusLabel('linkLeadOnly')).toBe('仅链接线索（不作事实支撑）')
    expect(verificationStatusLabel('assetMissing')).toBe('原附件已移除')
    expect(verificationStatusLabel('unverified')).toBe(UNVERIFIED_LABEL_TEXT)

    expect(warningLabel('truncated')).toBe('摘要已截断')
    expect(warningLabel('emptySnippet')).toBe('无摘要文本')
    expect(warningLabel('linkLeadOnly')).toBe('仅链接线索，不参与事实支撑')
    expect(warningLabel('possibleRepublication')).toBe('可能转载（不计为独立证据）')
    expect(warningLabel('invalidDate')).toBe('发布日期格式无法核实')
    expect(warningLabel('assetMissing')).toBe('原附件已移除（保留快照哈希）')
    expect(warningLabel('promptInjectionDetected')).toBe('含可疑指令文本（已按不可信文本隔离）')
    expect(warningLabel('other-warning')).toBe('other-warning')
  })

  it('previews unsupported search filters and formats locator summaries across all branches', () => {
    expect(previewUnsupportedFilters('exa', 'zh-cn', true)).toEqual(['language', 'filterByLanguage'])
    expect(previewUnsupportedFilters('exa', null, false)).toEqual([])
    expect(previewUnsupportedFilters('exa', 'en', false)).toEqual(['language'])
    expect(previewUnsupportedFilters('exa', '', true)).toEqual(['filterByLanguage'])
    expect(previewUnsupportedFilters('brave', null, true)).toEqual(['filterByLanguage'])
    expect(previewUnsupportedFilters('brave', 'en', false)).toEqual([])
    expect(previewUnsupportedFilters('tavily', null, true)).toEqual(['filterByLanguage'])
    expect(previewUnsupportedFilters('tavily', 'en', true)).toEqual([])
    expect(previewUnsupportedFilters('tavily', null, false)).toEqual([])
    expect(previewUnsupportedFilters('builtin', 'en', true)).toEqual([])

    expect(formatLocatorSummary(null)).toBeNull()
    expect(formatLocatorSummary(undefined)).toBeNull()
    expect(formatLocatorSummary({})).toBeNull()
    expect(formatLocatorSummary({ sheetName: '', pageStart: 'bad' })).toBeNull()
    expect(formatLocatorSummary({ sheetName: 5 })).toBeNull()
    expect(formatLocatorSummary({ sheetName: 'Sheet 1', pageStart: 2, pageEnd: 2 })).toBe(
      '工作表 Sheet 1 · 第 2 页',
    )
    expect(formatLocatorSummary({ pageStart: 2, pageEnd: 5 })).toBe('第 2–5 页')
    expect(formatLocatorSummary({ pageStart: 0, pageEnd: 'x' })).toBe('第 0 页')
    expect(formatLocatorSummary({ rowStart: 1, rowEnd: 1, lineStart: 3, lineEnd: 3 })).toBe(
      '第 1 行 · 第 3 行',
    )
    expect(formatLocatorSummary({ rowStart: 1, rowEnd: 4, lineStart: 3, lineEnd: 7 })).toBe(
      '第 1–4 行 · 第 3–7 行',
    )
    expect(formatLocatorSummary({ rowStart: 2 })).toBe('第 2 行')
    expect(formatLocatorSummary({ lineStart: 5 })).toBe('第 5 行')
  })

  it('counts independent factual evidence excluding link leads, duplicates and republications', () => {
    const bindings = [
      makeBinding({ bindingId: 'b1' }, { supportsFacts: true, duplicateOfSourceId: null, republicationOfSourceId: null }),
      makeBinding({ bindingId: 'b2' }, { supportsFacts: false }),
      makeBinding({ bindingId: 'b3' }, { supportsFacts: true, duplicateOfSourceId: 'snap-1' }),
      makeBinding({ bindingId: 'b4' }, { supportsFacts: true, republicationOfSourceId: 'snap-1' }),
      makeBinding({ bindingId: 'b5' }, { supportsFacts: true, duplicateOfSourceId: null, republicationOfSourceId: null }),
    ]
    expect(countIndependentEvidence(bindings)).toBe(2)
    expect(countIndependentEvidence([])).toBe(0)
  })
})

// ------------------------------------------------------------------ search-helpers.ts

describe('search-helpers.ts behavior', () => {
  it('computes time range bounds and splits unique capped search terms', () => {
    const now = 1_700_000_000_000
    expect(timeRangeStartMs('all', now)).toBeNull()
    expect(timeRangeStartMs('24h', now)).toBe(now - 86_400_000)
    expect(timeRangeStartMs('7d', now)).toBe(now - 7 * 86_400_000)
    expect(timeRangeStartMs('30d', now)).toBe(now - 30 * 86_400_000)
    expect(timeRangeStartMs('90d', now)).toBe(now - 90 * 86_400_000)
    expect(typeof timeRangeStartMs('24h')).toBe('number')

    expect(splitSearchTerms('   ')).toEqual([])
    expect(splitSearchTerms('  季度   复盘 季度 Q3-2026  ')).toEqual(['季度', '复盘', 'Q3-2026'])
    expect(splitSearchTerms('a b c d e f g h i j')).toEqual(['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'])
  })

  it('highlights literal terms with merging, non-matches and boundary coverage', () => {
    expect(highlightTextSegments('', 'abc')).toEqual([{ text: '', matched: false }])
    expect(highlightTextSegments('原始文本', '   ')).toEqual([{ text: '原始文本', matched: false }])
    expect(highlightTextSegments('hello world', 'zzz')).toEqual([{ text: 'hello world', matched: false }])

    const segments = highlightTextSegments('Q3 EBITDA% 同比增长 12.5% (C++ engine)', 'EBITDA% c++ 增长')
    expect(segments.filter((s) => s.matched).map((s) => s.text)).toEqual(['EBITDA%', '增长', 'C++'])
    expect(segments.map((s) => s.text).join('')).toBe('Q3 EBITDA% 同比增长 12.5% (C++ engine)')

    expect(highlightTextSegments('季度经营复盘报告', '季度经营 经营复盘')).toEqual([
      { text: '季度经营复盘', matched: true },
      { text: '报告', matched: false },
    ])
    expect(highlightTextSegments('abcde', 'abc cde')).toEqual([
      { text: 'abcde', matched: true },
    ])
    expect(highlightTextSegments('prefix-match-at-end', 'end')).toEqual([
      { text: 'prefix-match-at-', matched: false },
      { text: 'end', matched: true },
    ])
    expect(highlightTextSegments('aaaa', 'aa aaa')).toEqual([{ text: 'aaaa', matched: true }])
  })

  it('extracts readable text from full JSON objects, arrays and nested structures', () => {
    const full = JSON.stringify({
      id: '01a2932a-7b3c-7000-8000-000000000001',
      title: '季度经营复盘',
      subtitle: '2026 Q3 概览',
      components: {
        '01a2932a-7b3c-7000-8000-000000000002': {
          type: 'metric',
          label: '总营收',
          text: '¥1,280 万',
        },
      },
    })
    expect(extractReadableSnippet(full, 'composition')).toBe(
      '季度经营复盘 · 2026 Q3 概览 · 总营收 · ¥1,280 万',
    )

    const arr = JSON.stringify([
      { name: '华东区', content: '同比增长 24%' },
      { name: '01a2932a-7b3c-7000-8000-000000000009' },
      null,
      'primitive',
    ])
    expect(extractReadableSnippet(arr, null)).toBe('华东区 · 同比增长 24%')

    const values = JSON.stringify({
      title: '重复文本',
      name: '重复文本',
      label: 'abcdef0123456789',
      subtitle: 'data:text/plain;base64,xyz',
      heading: '{"nested":1}',
      content: '   ',
      text: '{测试} 普通文本',
      description: 'z'.repeat(200),
    })
    const extracted = extractReadableSnippet(values, null)
    expect(extracted).toBe(`重复文本 · {测试} 普通文本 · ${'z'.repeat(140)}…`)

    const manyParts = JSON.stringify({
      title: 't',
      name: 'n',
      label: 'l',
      subtitle: 's',
      heading: 'h',
      content: 'c',
      text: 'x',
      description: 'd',
    })
    expect(extractReadableSnippet(manyParts, null)).toBe('t · n · l · s · h · c')

    const manyArray = JSON.stringify([
      { title: 'one' },
      { title: 'two' },
      { title: 'three' },
      { title: 'four' },
      { title: 'five' },
      { title: 'six' },
      { title: 'seven' },
    ])
    expect(extractReadableSnippet(manyArray, null)).toBe('one · two · three · four · five · six')

    let deep: Record<string, unknown> = { title: 'deep' }
    for (let i = 0; i < 15; i++) deep = { child: deep }
    expect(extractReadableSnippet(JSON.stringify(deep), null)).toBe('')
  })

  it('handles truncated/ellipsized JSON fragments, decode fallback and plain text', () => {
    expect(extractReadableSnippet('   ', null)).toBe('')
    expect(extractReadableSnippet('Q3 营收同比增长 18%。', 'markdown')).toBe('Q3 营收同比增长 18%。')
    expect(extractReadableSnippet('{测试} 普通文本消息', null)).toBe('{测试} 普通文本消息')
    expect(extractReadableSnippet('...', null)).toBe('...')

    const truncated =
      '{"components":{"01a2932a-7b3c-7000-8000-000000000001":{"id":"01a2932a-7b3c-7000-8000-000000000001","type":"section","children":["01a2932a-7b3c-7000-8000-000000000002"]…'
    expect(extractReadableSnippet(truncated, 'composition')).toBe('')
    expect(extractReadableSnippet(truncated, null)).toBe('')

    const ellipsized =
      '…{"type":"card","props":{"title":"华东区销售趋势","subtitle":"同比增长 24.5%","id":"01a2932a-7b3c-7000-8000-000000000003"}…'
    expect(extractReadableSnippet(ellipsized, 'composition')).toBe('华东区销售趋势 · 同比增长 24.5%')

    expect(
      extractReadableSnippet('prefix "name":"hello"', 'chart'),
    ).toBe('hello')
    expect(
      extractReadableSnippet('{"id":"01a2932a-7b3c-7000-8000-000000000001","type":"grid"}', 'chart'),
    ).toBe('')
    expect(
      extractReadableSnippet('…","children":["01a2932a"],"layout":"grid","gap":16…', 'composition'),
    ).toBe('')
    expect(extractReadableSnippet('{test}', 'composition')).toBe('')
    expect(extractReadableSnippet('{test}', null)).toBe('{test}')

    // Valid JSON string fragment decodes through JSON.parse.
    expect(extractReadableSnippet('…{"title":"line\\nnext"', null)).toBe('line next')
    // Invalid JSON escape falls back to manual replacements.
    const invalid = '…{"title":"line\\nbreak \\"quote\\" back\\\\slash \\r\\t\\q"'
    const decoded = extractReadableSnippet(invalid, null)
    expect(decoded).toContain('line')
    expect(decoded).toContain('break')
    expect(decoded).toContain('"quote"')
    expect(decoded).toContain('back\\slash')

    // Fragment with more than six readable keys caps at six parts.
    const manyFragment =
      '…' +
      Array.from({ length: 8 }, (_, i) => `"title":"part-${i}"`).join(',')
    expect(extractReadableSnippet(manyFragment, null)).toBe(
      'part-0 · part-1 · part-2 · part-3 · part-4 · part-5',
    )
  })

  it('groups message hits per conversation while preserving rank order and deduplicating docs', () => {
    const hits: LocalSearchHit[] = [
      makeHit({
        docId: 'm1',
        conversationId: 'conv-a',
        conversationTitle: '产品路线图',
        projectName: '研发项目',
        timestamp: 1000,
      }),
      makeHit({
        docId: 'a1',
        entityKind: 'artifact',
        conversationId: 'conv-a',
        artifactType: 'composition',
        title: '路线图看板',
        timestamp: 2000,
      }),
      makeHit({
        docId: 'm1',
        conversationId: 'conv-a',
        conversationTitle: '产品路线图',
        projectName: '研发项目',
        timestamp: 500,
      }),
      makeHit({
        docId: 'm2',
        conversationId: 'conv-a',
        conversationTitle: '产品路线图',
        projectName: '研发项目',
        timestamp: 3000,
      }),
      makeHit({
        docId: 'm3',
        conversationId: 'conv-b',
        conversationTitle: '',
        title: '回退标题',
        projectName: null,
        timestamp: 2500,
      }),
      makeHit({
        docId: 'm4',
        conversationId: 'conv-b',
        conversationTitle: '',
        title: '回退标题',
        projectName: null,
        timestamp: 2000,
      }),
    ]
    const entries = groupSearchHits(hits)
    expect(entries).toHaveLength(3)
    expect(entries[0]?.kind).toBe('messageGroup')
    if (entries[0]?.kind === 'messageGroup') {
      expect(entries[0].conversationId).toBe('conv-a')
      expect(entries[0].conversationTitle).toBe('产品路线图')
      expect(entries[0].projectName).toBe('研发项目')
      expect(entries[0].latestTimestamp).toBe(3000)
      expect(entries[0].messages.map((m) => m.docId)).toEqual(['m1', 'm2'])
    }
    expect(entries[1]?.kind).toBe('artifact')
    expect(entries[2]?.kind).toBe('messageGroup')
    if (entries[2]?.kind === 'messageGroup') {
      expect(entries[2].conversationTitle).toBe('回退标题')
      expect(entries[2].latestTimestamp).toBe(2500)
      expect(entries[2].messages.map((m) => m.docId)).toEqual(['m3', 'm4'])
    }
  })

  it('formats timestamps, artifact type labels and source origins', () => {
    expect(formatShortTimestamp(Number.NaN)).toBe('')
    const formatted = formatShortTimestamp(1_700_000_000_000)
    expect(formatted).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/)

    expect(artifactTypeLabel('markdown')).toBe('Markdown')
    expect(artifactTypeLabel('code')).toBe('代码')
    expect(artifactTypeLabel('html')).toBe('HTML')
    expect(artifactTypeLabel('svg')).toBe('SVG')
    expect(artifactTypeLabel('chart')).toBe('图表')
    expect(artifactTypeLabel('composition')).toBe('组合页面')
    expect(artifactTypeLabel('image')).toBe('图片')
    expect(artifactTypeLabel('sheet')).toBe('表格')
    expect(artifactTypeLabel('slides')).toBe('演示文稿')
    expect(artifactTypeLabel('custom')).toBe('custom')

    expect(formatSourceOrigin('季度经营复盘', '财务分析', 2)).toBe('季度经营复盘 / 财务分析 · v2')
    expect(formatSourceOrigin(null, '临时对话', 1)).toBe('独立会话 / 临时对话 · v1')
    expect(formatSourceOrigin(undefined, '临时对话', 0)).toBe('独立会话 / 临时对话')
    expect(formatSourceOrigin('项目', '会话', null)).toBe('项目 / 会话')
    expect(formatSourceOrigin('项目', '会话')).toBe('项目 / 会话')
  })
})

// ------------------------------------------------------------------ clipboard-image.ts

describe('clipboard-image.ts behavior', () => {
  function makeFile(name: string, type: string, content = 'x', lastModified = 123): File {
    return new File([content], name, { type, lastModified })
  }

  it('validates supported image files by MIME type or extension', () => {
    expect(MAX_IMAGES_PER_MESSAGE).toBe(6)
    expect([...ALLOWED_IMAGE_TYPES]).toEqual(['image/png', 'image/jpeg', 'image/webp'])

    expect(isSupportedImageFile({ name: 'a.png', type: 'image/png' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.bin', type: ' Image/JPEG ' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.bin', type: 'IMAGE/WEBP' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.png', type: 'image/gif' })).toBe(false)
    expect(isSupportedImageFile({ name: 'a.svg', type: 'image/svg+xml' })).toBe(false)
    expect(isSupportedImageFile({ name: 'a.png', type: 'text/plain' })).toBe(false)

    expect(isSupportedImageFile({ name: 'a.png', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.PNG', type: '   ' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.jpg', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.jpeg', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.webp', type: '' })).toBe(true)
    expect(isSupportedImageFile({ name: 'a.gif', type: '' })).toBe(false)
    expect(isSupportedImageFile({ name: '', type: '' })).toBe(false)
    expect(isSupportedImageFile({})).toBe(false)
  })

  it('normalizes generic filenames and extensions from MIME or name', () => {
    const item = (file: File | null, type = 'image/png'): ClipboardItemLike => ({
      kind: 'file',
      type,
      getAsFile: () => file,
    })
    const data: ClipboardDataLike = {
      getData: () => '',
      items: {
        length: 8,
        0: item(makeFile('image.jpeg', '')),
        1: item(makeFile('image.webp', '')),
        2: item(makeFile('image.png', '')),
        3: item(makeFile('image', 'image/png')),
        4: item(makeFile('blob', '')),
        5: item(makeFile('image', 'image/webp')),
        6: item(makeFile('image', 'image/jpeg')),
        7: item(makeFile('IMAGE.PNG', '', 'different', 456)),
      },
    }
    const out = extractClipboardImages(data)
    expect(out.map((f) => f.name)).toEqual([
      'clipboard-image-1.jpg',
      'clipboard-image-2.webp',
      'clipboard-image-3.png',
      'clipboard-image-4.png',
      'clipboard-image-5.webp',
      'clipboard-image-6.jpg',
      'clipboard-image-7.png',
    ])
    expect(out.map((f) => f.type)).toEqual([
      'image/jpeg',
      'image/webp',
      'image/png',
      'image/png',
      'image/webp',
      'image/jpeg',
      'image/png',
    ])
    expect(out[0]?.lastModified).toBe(123)

    const named = extractClipboardImages({
      getData: () => '',
      items: [item(makeFile('photo.webp', 'image/webp'), 'IMAGE/WEBP')],
    })
    expect(named).toHaveLength(1)
    expect(named[0]?.name).toBe('photo.webp')
  })

  it('skips non-file/text items, files, unsupported types, duplicates and deduplicates by key', () => {
    expect(extractClipboardImages(null)).toEqual([])
    expect(extractClipboardImages(undefined)).toEqual([])
    expect(extractClipboardImages({ getData: () => '' })).toEqual([])
    expect(extractClipboardImages({ getData: () => 'plain text' })).toEqual([])
    expect(
      extractClipboardImages({
        getData: (format) => (format === 'text/plain' ? 'has text' : ''),
        items: [{ kind: 'file', type: 'image/png', getAsFile: () => makeFile('a.png', 'image/png') }],
        files: [makeFile('b.png', 'image/png')],
      }),
    ).toEqual([])

    const img = makeFile('photo.png', 'image/png', 'abc', 555)
    const sameKey = makeFile('photo.png', 'image/png', 'abc', 555)
    const gif = makeFile('anim.gif', 'image/gif')
    const data: ClipboardDataLike = {
      getData: () => '',
      items: [
        null as unknown as ClipboardItemLike,
        { kind: 'string', type: 'image/png', getAsFile: () => img },
        { kind: 'file', type: 'text/plain', getAsFile: () => img },
        { kind: 'file', type: 'image/png', getAsFile: () => null },
        { kind: 'file', type: 'image/png', getAsFile: () => img },
        { kind: 'file', type: 'image/gif', getAsFile: () => gif },
        { kind: 'file', type: 'image/png', getAsFile: () => sameKey },
      ],
      files: [img, sameKey, makeFile('notes.txt', 'text/plain')],
    }
    const out = extractClipboardImages(data)
    expect(out).toHaveLength(1)
    expect(out[0]).toBe(img)
    expect(out[0]?.name).toBe('photo.png')

    // files-only clipboard path and empty items fallback.
    const filesOnly = extractClipboardImages({
      getData: () => '',
      items: { length: 0 },
      files: [makeFile('shot.png', 'image/png')],
    })
    expect(filesOnly.map((f) => f.name)).toEqual(['shot.png'])

    const noItems = extractClipboardImages({
      getData: () => '',
      items: null,
      files: null,
    })
    expect(noItems).toEqual([])
  })
})
