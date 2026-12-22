/**
 * Q02 round-6 regression tests for the concrete review blockers:
 * D01 task-kind classification, D04 unambiguous locate scope, A06 non-string digest guard.
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import { classifyChatTaskKind } from '@/features/chat/task-kind'
import { isExportPreviewFresh } from '@/features/artifact/export-preview'
import { buildEvidenceLocateScope } from '@/features/sources/evidence'
import { executeSheetPython } from '@/features/artifact/sheet'
import type { ArtifactExportPreview } from '@/lib/contract'
import {
  createMemoryStorage,
  makeTestConversation,
  makeTestMessage,
  makeTestModel,
  makeTestProvider,
} from './helpers/workspace-082'

const originalStorage = globalThis.localStorage

function preview(overrides: Partial<ArtifactExportPreview> = {}): ArtifactExportPreview {
  return {
    artifactId: 'art-1',
    versionId: 'v1',
    mode: 'pdf',
    pageBreaks: [],
    pageCount: 1,
    manifest: [],
    digest: 'sha256:abc',
    hasInlineScripts: false,
    missingImages: [],
    externalLinks: [],
    ...overrides,
  }
}

describe('Q02R6-01 D04 evidence locate scope', () => {
  test('never mixes message and artifact selectors, bindingId is authoritative', () => {
    expect(
      buildEvidenceLocateScope(
        {
          conversationId: 'conv-1',
          projectId: 'proj-1',
          messageId: 'msg-latest',
          artifactId: 'art-1',
          versionId: 'ver-1',
        },
        'bind-1',
      ),
    ).toEqual({
      conversationId: 'conv-1',
      projectId: 'proj-1',
      bindingId: 'bind-1',
      messageId: null,
      artifactId: null,
      versionId: null,
    })
    expect(buildEvidenceLocateScope({ conversationId: 'conv-1' })).toEqual({
      conversationId: 'conv-1',
      projectId: null,
      bindingId: null,
      messageId: null,
      artifactId: null,
      versionId: null,
    })
  })
})

describe('Q02R6-05 D01 task-kind classification', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
  })

  test('coding and analysis cues beat the active-artifact writing default', () => {
    expect(classifyChatTaskKind('请帮我修这个 bug：```ts\nconst x = 1\n```', { hasArtifactOrEdit: true })).toBe('coding')
    expect(classifyChatTaskKind('请分析这份数据的趋势并写总结', { hasArtifactOrEdit: true })).toBe('analysis')
    expect(classifyChatTaskKind('帮我润色这段文字', { hasArtifactOrEdit: true })).toBe('writing')
    expect(classifyChatTaskKind('')).toBe('writing')
  })

  test('real store send/retry/editResend transmit classified taskKind to API call sites', async () => {
    const store = await import('@/state/store')
    const provider = makeTestProvider({ id: 'prov-task' })
    const model = makeTestModel({ id: 'model-task', providerId: provider.id })
    const conv = makeTestConversation({ id: 'conv-task', preferredModelId: model.id })
    const userMsg = makeTestMessage({
      id: 'u-task',
      conversationId: conv.id,
      role: 'user',
      content: '请分析这份销售数据趋势',
    })
    const asstMsg = makeTestMessage({
      id: 'a-task',
      conversationId: conv.id,
      role: 'assistant',
      content: '',
    })
    const calls: Array<{ kind: string; taskKind: string | null }> = []
    store.__setStoreApiForTest({
      providerList: async () => [provider],
      modelList: async () => [model],
      conversationList: async () => [conv],
      messageList: async () => [userMsg, asstMsg],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      chatSend: async (
        _cid,
        _mid,
        _content,
        _thinking,
        onEvent,
        _activeArtifact,
        _sources,
        _searchProviderId,
        _attachments,
        _policy,
        _webSearch,
        _editTarget,
        taskKind,
      ) => {
        calls.push({ kind: 'send', taskKind: taskKind ?? null })
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-send', userMessageId: userMsg.id, assistantMessageId: asstMsg.id }
      },
      chatRetry: async (
        _assistantId,
        _modelId,
        _thinking,
        onEvent,
        _activeArtifact,
        _searchProviderId,
        _policy,
        _webSearch,
        taskKind,
      ) => {
        calls.push({ kind: 'retry', taskKind: taskKind ?? null })
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-retry', userMessageId: userMsg.id, assistantMessageId: asstMsg.id }
      },
      chatEditResend: async (
        _cid,
        _userMessageId,
        _content,
        _modelId,
        _thinking,
        onEvent,
        _activeArtifact,
        _searchProviderId,
        _policy,
        _webSearch,
        taskKind,
      ) => {
        calls.push({ kind: 'edit', taskKind: taskKind ?? null })
        onEvent({ type: 'done', usage: null })
        return { requestId: 'req-edit', userMessageId: userMsg.id, assistantMessageId: 'a-edited' }
      },
    })
    await store.loadProviders()
    await store.loadConversations()
    store.selectConversation(conv.id)
    store.selectModel(model.id)

    await store.retry(conv.id, asstMsg.id)
    await store.editAndResendUserMessage(conv.id, userMsg.id, '修复这个 bug 并写一个函数')
    await store.send('修复这个 bug 并写一个函数', null, {
      artifactId: 'art-active',
      displayedVersionId: 'v1',
    })

    expect(calls).toEqual([
      { kind: 'retry', taskKind: 'analysis' },
      { kind: 'edit', taskKind: 'coding' },
      { kind: 'send', taskKind: 'coding' },
    ])
  })
})

describe('Q02R6-09 A06 export preview freshness', () => {
  test('requires a non-empty string digest', () => {
    expect(isExportPreviewFresh(preview(), 'v1')).toBe(true)
    expect(isExportPreviewFresh(preview({ digest: '' }), 'v1')).toBe(false)
    expect(isExportPreviewFresh(preview({ digest: '   ' }), 'v1')).toBe(false)
    expect(isExportPreviewFresh({ ...preview(), digest: undefined } as unknown as ArtifactExportPreview, 'v1')).toBe(false)
    expect(isExportPreviewFresh({ ...preview(), digest: null } as unknown as ArtifactExportPreview, 'v1')).toBe(false)
    expect(isExportPreviewFresh(preview(), 'v2')).toBe(false)
  })
})

describe('Q02R6-07 E03 sheet Python error handling', () => {
  test('executeSheetPython converts rejection into a displayable error and returns success payload', async () => {
    const failed = await executeSheetPython(
      {
        sheetRunPythonAnalysis: async () => {
          throw new Error('Python 沙箱超时')
        },
      },
      {
        conversationId: 'conv-1',
        artifactId: 'sheet-1',
        range: 'A1:Z100',
        script: 'RESULT = 1',
        query: { sheetName: null, filters: [], pivot: null },
      },
    )
    expect(failed).toEqual({ ok: false, error: 'Python 沙箱超时' })

    const ok = await executeSheetPython(
      {
        sheetRunPythonAnalysis: async () => ({ isolated: true, scriptHash: 'sha-1' }),
      },
      {
        conversationId: 'conv-1',
        artifactId: 'sheet-1',
        range: 'A1:Z100',
        script: 'RESULT = 1',
        query: { sheetName: null, filters: [], pivot: null },
      },
    )
    expect(ok).toEqual({ ok: true, result: { isolated: true, scriptHash: 'sha-1' } })
  })
})
