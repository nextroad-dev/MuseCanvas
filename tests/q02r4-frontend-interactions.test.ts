/**
 * Real frontend behavior tests for Q02R4 / Q02R3-12 interactions:
 * F01 (board selection -> store conversation), A09 (favorite refresh sync),
 * A12 (layered Escape), A03 (multi-compare base invalidation).
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import type { ArtifactMultiCompareResult, Conversation, ProjectSummary } from '@/lib/contract'
import { createMemoryStorage, makeTestConversation } from './helpers/workspace-082'
import {
  buildBoardSelectionDraft,
  createBoardSelectionConversation,
} from '@/features/projects/project-conversation'
import {
  FAVORITES_CHANGED_EVENT,
  FAVORITES_STORAGE_KEY,
  collectFavoriteConversationIds,
  createFavoritesRefreshGate,
  notifyFavoritesChanged,
  runFavoritesRefresh,
  subscribeFavoritesChanged,
  type FavoritesChangedDetail,
} from '@/features/sidebar/favorites-sync'
import { escapeLayerTransition, resolveEscapeLayer } from '@/lib/escape-layers'
import {
  buildMultiCompareScope,
  isMultiCompareCurrent,
  multiCompareScopeKey,
} from '@/features/artifact/version-compare-helpers'

const originalStorage = globalThis.localStorage
const originalWindowDescriptor = Object.getOwnPropertyDescriptor(globalThis, 'window')

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeProjectSummary(projectId: string): ProjectSummary {
  return {
    project: {
      id: projectId,
      name: '画板项目',
      description: '',
      icon: 'folder',
      archived: false,
      currentInstructionRevisionId: null,
      currentInstructionRevision: null,
      styleOverride: null,
      createdAt: 1_766_000_000_000,
      updatedAt: 1_766_000_000_000,
    },
    conversationCount: 1,
    artifactCount: 0,
    assetCount: 0,
  }
}

describe('F01 · board selection handoff uses the shared store', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
  })

  test('creates the conversation inside the project via the store, persists the draft and refreshes projects', async () => {
    const store = await import('@/state/store')
    const projectId = 'proj-board-store'
    const created: Conversation = makeTestConversation({
      id: 'conv-board-created',
      title: '画布框选交 AI (2 项)',
      projectId,
    })
    const createCalls: Array<{ title?: string; projectId?: string | null }> = []
    let moveCalls = 0
    let projectRefreshCalls = 0

    store.__setStoreApiForTest({
      conversationCreate: async (title, pid) => {
        createCalls.push({ title, projectId: pid })
        return created
      },
      projectMoveConversation: async () => {
        moveCalls += 1
        return created
      },
      projectList: async () => {
        projectRefreshCalls += 1
        return [makeProjectSummary(projectId)]
      },
      conversationList: async () => [created],
      messageList: async () => [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
    })

    const items = [
      { id: 'n1', kind: 'note' as const, label: '便签甲' },
      { id: 'n2', kind: 'asset' as const, label: '素材乙' },
      { id: 'n3', kind: 'note' as const, label: '便签丙' },
    ]
    const result = await createBoardSelectionConversation({
      projectId,
      projectName: '画板项目',
      items: items.slice(0, 2),
    })

    expect(result?.conversation.id).toBe(created.id)
    expect(createCalls).toEqual([{ title: '画布框选交 AI (2 项)', projectId }])
    // Created directly inside the project through store.createConversation, not created then moved.
    expect(moveCalls).toBe(0)
    expect(projectRefreshCalls).toBeGreaterThanOrEqual(1)

    const state = store.getState()
    expect(state.activeId).toBe(created.id)
    expect(state.conversations.find((c) => c.id === created.id)).toMatchObject({
      id: created.id,
      projectId,
    })
    expect(state.projects.some((p) => p.project.id === projectId)).toBe(true)
    expect(state.drafts[created.id]?.text).toBe(
      buildBoardSelectionDraft('画板项目', items.slice(0, 2)),
    )
    expect(state.drafts[created.id]?.text).toContain('- [note] 便签甲 (n1)')
    expect(state.drafts[created.id]?.text).toContain('- [asset] 素材乙 (n2)')
    expect(state.drafts[created.id]?.text).not.toContain('便签丙')
  })

  test('returns null without creating anything when the selection is empty', async () => {
    const store = await import('@/state/store')
    let created = 0
    store.__setStoreApiForTest({
      conversationCreate: async () => {
        created += 1
        return makeTestConversation({ id: 'conv-should-not-exist' })
      },
    })
    const result = await createBoardSelectionConversation({
      projectId: 'proj-empty',
      projectName: '空选区',
      items: [],
    })
    expect(result).toBeNull()
    expect(created).toBe(0)
  })
})

describe('A09 · favorites refresh synchronization', () => {
  afterEach(() => {
    if (originalWindowDescriptor) {
      Object.defineProperty(globalThis, 'window', originalWindowDescriptor)
    } else {
      delete (globalThis as { window?: unknown }).window
    }
  })

  test('collects unique conversation ids from favorite messages', () => {
    const ids = collectFavoriteConversationIds([
      { conversationId: 'conv-1' },
      { conversationId: 'conv-1' },
      { conversationId: '' },
      { conversationId: 'conv-2' },
    ])
    expect([...ids].sort()).toEqual(['conv-1', 'conv-2'])
  })

  test('applies only the latest favorites lookup and ignores stale or failed responses', async () => {
    const gate = createFavoritesRefreshGate()
    const first = deferred<Array<{ conversationId: string }>>()
    const second = deferred<Array<{ conversationId: string }>>()
    const applied: string[][] = []
    const queue = [first, second]
    let call = 0
    const run = () =>
      runFavoritesRefresh({
        gate,
        listFavorites: () => queue[call++]!.promise,
        apply: (ids) => applied.push([...ids].sort()),
      })

    const p1 = run()
    const p2 = run()
    first.resolve([{ conversationId: 'stale-conv' }])
    expect(await p1).toBe(false)
    expect(applied).toEqual([])
    second.resolve([
      { conversationId: 'new-conv' },
      { conversationId: 'new-conv' },
      { conversationId: 'other-conv' },
    ])
    expect(await p2).toBe(true)
    expect(applied).toEqual([['new-conv', 'other-conv']])

    const failed = await runFavoritesRefresh({
      gate,
      listFavorites: () => Promise.reject(new Error('offline')),
      apply: () => {
        throw new Error('must not apply a failed lookup')
      },
    })
    expect(failed).toBe(false)
  })

  test('notifyFavoritesChanged reaches subscribers immediately and cross-window storage events also refresh', () => {
    const target = new EventTarget() as EventTarget & { localStorage?: Storage }
    target.localStorage = createMemoryStorage()
    Object.defineProperty(globalThis, 'window', {
      value: target,
      configurable: true,
      writable: true,
    })

    const received: Array<FavoritesChangedDetail | undefined> = []
    const unsubscribe = subscribeFavoritesChanged((detail) => received.push(detail))

    notifyFavoritesChanged({ conversationId: 'conv-1', messageId: 'm1', favorite: true })
    expect(received).toEqual([{ conversationId: 'conv-1', messageId: 'm1', favorite: true }])
    expect(target.localStorage.getItem(FAVORITES_STORAGE_KEY)).not.toBeNull()

    const storageFromOtherWindow = Object.assign(new Event('storage'), { key: FAVORITES_STORAGE_KEY })
    target.dispatchEvent(storageFromOtherWindow)
    expect(received.length).toBe(2)

    const unrelatedStorage = Object.assign(new Event('storage'), { key: 'unrelated-key' })
    target.dispatchEvent(unrelatedStorage)
    expect(received.length).toBe(2)

    const customEvent = new Event(FAVORITES_CHANGED_EVENT)
    target.dispatchEvent(customEvent)
    expect(received.length).toBe(3)

    unsubscribe()
    notifyFavoritesChanged({ conversationId: 'conv-2', favorite: true })
    expect(received.length).toBe(3)
  })
})

describe('A12 · Escape exits layers one at a time', () => {
  test('panel expansion -> fullscreen -> focus -> normal without collapsing two layers on one keypress', () => {
    let state = {
      panelExpanded: true,
      viewMode: 'fullscreen' as 'normal' | 'focus' | 'fullscreen',
      focusMode: true,
    }
    const press = () =>
      escapeLayerTransition({
        defaultPrevented: false,
        dialogOpen: false,
        artifactPanelExpanded: state.panelExpanded,
        viewMode: state.viewMode,
        focusMode: state.focusMode,
      })

    // First Esc: panel's own handler collapses it; App must keep fullscreen + focus.
    const first = press()
    expect(first.layer).toBe('artifact-panel')
    expect(first.handledByApp).toBe(false)
    expect(first.nextViewMode).toBe('fullscreen')
    expect(first.nextFocusMode).toBe(true)

    state = { ...state, panelExpanded: false }
    // Second Esc: leave fullscreen back to focus.
    const second = press()
    expect(second.layer).toBe('fullscreen')
    expect(second.handledByApp).toBe(true)
    expect(second.nextViewMode).toBe('focus')
    expect(second.nextFocusMode).toBe(true)

    state = { ...state, viewMode: second.nextViewMode, focusMode: second.nextFocusMode }
    // Third Esc: leave focus.
    const third = press()
    expect(third.layer).toBe('focus')
    expect(third.handledByApp).toBe(true)
    expect(third.nextViewMode).toBe('normal')
    expect(third.nextFocusMode).toBe(false)

    state = { ...state, viewMode: third.nextViewMode, focusMode: third.nextFocusMode }
    // Fourth Esc: nothing left to close.
    expect(press().layer).toBe('none')
  })

  test('respects defaultPrevented and open dialogs before touching App modes', () => {
    const base = {
      dialogOpen: false,
      artifactPanelExpanded: false,
      viewMode: 'fullscreen' as const,
      focusMode: true,
    }
    expect(resolveEscapeLayer({ ...base, defaultPrevented: true })).toBe('none')
    expect(
      resolveEscapeLayer({ ...base, defaultPrevented: false, dialogOpen: true }),
    ).toBe('none')

    const consumedByPanel = escapeLayerTransition({ ...base, defaultPrevented: true })
    expect(consumedByPanel.handledByApp).toBe(false)
    expect(consumedByPanel.nextViewMode).toBe('fullscreen')
    expect(consumedByPanel.nextFocusMode).toBe(true)

    // Fullscreen without focus returns straight to normal.
    const noFocus = escapeLayerTransition({
      defaultPrevented: false,
      dialogOpen: false,
      artifactPanelExpanded: false,
      viewMode: 'fullscreen',
      focusMode: false,
    })
    expect(noFocus).toMatchObject({
      layer: 'fullscreen',
      handledByApp: true,
      nextViewMode: 'normal',
      nextFocusMode: false,
    })
  })
})

describe('A03 · multi-compare results are scoped to the artifact and base version', () => {
  const versions = [{ id: 'v1' }, { id: 'v2' }, { id: 'v3' }, { id: 'v4' }, { id: 'v5' }]
  const diffStub = { identical: true } as ArtifactMultiCompareResult['diffs'][number]

  test('builds targets from non-base versions, deduped and capped', () => {
    expect(
      buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: 'v1', versions }),
    ).toEqual({ artifactId: 'art-1', baseVersionId: 'v1', targets: ['v2', 'v3', 'v4'] })
    expect(
      buildMultiCompareScope({
        artifactId: 'art-1',
        baseVersionId: 'v2',
        versions: [{ id: 'v1' }, { id: 'v1' }, { id: 'v2' }, { id: 'v3' }],
      }),
    ).toEqual({ artifactId: 'art-1', baseVersionId: 'v2', targets: ['v1', 'v3'] })
    expect(
      buildMultiCompareScope({ artifactId: 'art-1', baseVersionId: 'v1', versions: [{ id: 'v1' }] }),
    ).toBeNull()
    expect(
      buildMultiCompareScope({ artifactId: null, baseVersionId: 'v1', versions }),
    ).toBeNull()
  })

  test('changing base version or artifact invalidates cached results and scope keys', () => {
    const scopeA = buildMultiCompareScope({
      artifactId: 'art-1',
      baseVersionId: 'v1',
      versions,
    })!
    const result: ArtifactMultiCompareResult = {
      artifactId: 'art-1',
      baseVersionId: 'v1',
      compareIds: ['v2', 'v3', 'v4'],
      diffs: [diffStub],
    }
    expect(isMultiCompareCurrent(result, scopeA)).toBe(true)

    const scopeNewBase = buildMultiCompareScope({
      artifactId: 'art-1',
      baseVersionId: 'v2',
      versions,
    })!
    expect(multiCompareScopeKey(scopeNewBase)).not.toBe(multiCompareScopeKey(scopeA))
    // Same artifact, new base -> old result must not be shown.
    expect(isMultiCompareCurrent(result, scopeNewBase)).toBe(false)

    const scopeNewArtifact = buildMultiCompareScope({
      artifactId: 'art-2',
      baseVersionId: 'v1',
      versions,
    })!
    expect(multiCompareScopeKey(scopeNewArtifact)).not.toBe(multiCompareScopeKey(scopeA))
    expect(isMultiCompareCurrent(result, scopeNewArtifact)).toBe(false)
  })

  test('rejects results with mismatched target sets', () => {
    const scope = buildMultiCompareScope({
      artifactId: 'art-1',
      baseVersionId: 'v1',
      versions,
    })!
    const reordered: ArtifactMultiCompareResult = {
      artifactId: 'art-1',
      baseVersionId: 'v1',
      compareIds: ['v4', 'v3', 'v2'],
      diffs: [diffStub],
    }
    expect(isMultiCompareCurrent(reordered, scope)).toBe(true)

    const missingTarget = { ...reordered, compareIds: ['v2', 'v3'] }
    expect(isMultiCompareCurrent(missingTarget, scope)).toBe(false)
    const duplicatedTarget = { ...reordered, compareIds: ['v2', 'v2', 'v3'] }
    expect(isMultiCompareCurrent(duplicatedTarget, scope)).toBe(false)
    const otherArtifact = { ...reordered, artifactId: 'art-9' }
    expect(isMultiCompareCurrent(otherArtifact, scope)).toBe(false)
    expect(isMultiCompareCurrent(null, scope)).toBe(false)
  })
})
