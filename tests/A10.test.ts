/**
 * RA10 · 批量归档、移动、打标签及导出（真实前端 Store 行为测试）
 * 覆盖规格 A10：移动会话到目标项目、归档/取消归档，以及失败时不破坏既有会话归属或归档状态。
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import {
  createMemoryStorage,
  makeTestConversation,
} from './helpers/workspace-082'

const originalStorage = globalThis.localStorage

describe('RA10 · 批量移动、归档与失败回滚（真实前端 Store 行为）', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
  })

  test('会话移动到目标项目成功更新项目归属，失败时保留原归属并记录错误', async () => {
    const store = await import('@/state/store')
    const conversations = [
      makeTestConversation({ id: 'conv-a10-move-1', title: '会话一', projectId: null }),
      makeTestConversation({ id: 'conv-a10-move-2', title: '会话二', projectId: 'proj-old' }),
    ]
    const moveCalls: Array<[string, string | null]> = []

    store.__setStoreApiForTest({
      conversationList: async () => conversations,
      messageList: async () => [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      projectList: async () => [],
      projectMoveConversation: async (conversationId, projectId) => {
        moveCalls.push([conversationId, projectId])
        if (projectId === 'proj-fail') throw new Error('目标项目不可用')
        const target = conversations.find((c) => c.id === conversationId)!
        const updated = { ...target, projectId }
        conversations[conversations.indexOf(target)] = updated
        return updated
      },
    })

    await store.loadConversations()
    await store.moveConversationToProject('conv-a10-move-1', 'proj-a10')

    const moved = store.getState().conversations.find((c) => c.id === 'conv-a10-move-1')
    expect(moved?.projectId).toBe('proj-a10')
    expect(store.getState().loadError).toBeNull()

    await store.moveConversationToProject('conv-a10-move-2', 'proj-fail')
    const failed = store.getState().conversations.find((c) => c.id === 'conv-a10-move-2')
    expect(moveCalls).toEqual([
      ['conv-a10-move-1', 'proj-a10'],
      ['conv-a10-move-2', 'proj-fail'],
    ])
    expect(failed?.projectId).toBe('proj-old')
    expect(store.getState().loadError?.message).toContain('目标项目不可用')
  })

  test('归档与取消归档更新归档状态和时间戳，归档失败回滚到原状态', async () => {
    const store = await import('@/state/store')
    const conversations = [
      makeTestConversation({ id: 'conv-a10-arch-1', title: '会话甲' }),
      makeTestConversation({ id: 'conv-a10-arch-2', title: '会话乙' }),
    ]
    const archiveCalls: Array<[string, boolean]> = []

    store.__setStoreApiForTest({
      conversationList: async () => conversations,
      messageList: async () => [],
      memoryProposalList: async () => [],
      taskProgressList: async () => [],
      conversationSetArchived: async (conversationId, archived) => {
        archiveCalls.push([conversationId, archived])
        if (conversationId === 'conv-a10-arch-2' && archived) {
          throw new Error('归档被拒绝')
        }
        const target = conversations.find((c) => c.id === conversationId)!
        const updated = {
          ...target,
          archived,
          archivedAt: archived ? 1_766_000_111_000 : null,
        }
        conversations[conversations.indexOf(target)] = updated
        return updated
      },
    })

    await store.loadConversations()
    const archived = await store.archiveConversation('conv-a10-arch-1')
    expect(archived?.archived).toBe(true)
    expect(store.getState().conversations.find((c) => c.id === 'conv-a10-arch-1')?.archived).toBe(true)
    expect(
      store.getState().conversations.find((c) => c.id === 'conv-a10-arch-1')?.archivedAt,
    ).toBe(1_766_000_111_000)
    // 归档当前激活会话后自动切换到剩余活跃会话。
    expect(store.getState().activeId).toBe('conv-a10-arch-2')

    const failed = await store.archiveConversation('conv-a10-arch-2')
    expect(failed).toBeNull()
    expect(store.getState().conversations.find((c) => c.id === 'conv-a10-arch-2')?.archived).toBe(false)
    expect(store.getState().loadError?.message).toContain('归档被拒绝')

    const restored = await store.unarchiveConversation('conv-a10-arch-1')
    expect(restored?.archived).toBe(false)
    expect(archiveCalls).toEqual([
      ['conv-a10-arch-1', true],
      ['conv-a10-arch-2', true],
      ['conv-a10-arch-1', false],
    ])
  })
})
