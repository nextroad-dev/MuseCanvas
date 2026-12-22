/**
 * RF01 · 在项目自由画布组织素材便签连线并框选交给 AI（真实前端行为测试）
 * 覆盖规格 F01：画布默认无节点且未框选禁用预览、草稿仅包含获准选中项、经真实 store 创建项目会话。
 */
import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { ProjectBoardView } from '@/features/projects/board'
import type { ProjectSummary } from '@/lib/contract'
import { createMemoryStorage, makeTestConversation } from './helpers/workspace-082'

const originalStorage = globalThis.localStorage

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

describe('RF01 · 项目级自由画布、便签连线与框选交 AI（真实前端行为）', () => {
  beforeEach(() => {
    globalThis.localStorage = createMemoryStorage()
  })

  afterEach(async () => {
    const store = await import('@/state/store')
    store.__setStoreApiForTest(null)
    globalThis.localStorage = originalStorage
  })

  test('画布默认展示空节点与缩放信息并禁用未选区预览，框选草稿仅包含选中便签', async () => {
    const html = renderToStaticMarkup(
      createElement(ProjectBoardView, {
        projectId: 'proj-f01',
        onSendSelectionToAi: () => {},
      }),
    )
    expect(html).toContain('项目自由画布')
    expect(html).toContain('项目自由画布 · 0 节点 · 0 连线 · 缩放 100%')
    expect(html).toContain('添加便签')
    expect(html).toContain('添加素材')
    expect(html).toContain('连线')
    expect(html).toContain('放大')
    expect(html).toContain('缩小')
    expect(html).toContain('平移')
    expect(html).toContain('拖拽框选节点，或点击上方添加便签、素材与连线。')
    expect(buttonAttrs(html, '预览所选 (0) 交 AI')).toContain('disabled=""')

    const { boardSelectionConversationTitle, summarizeBoardSelection, buildBoardSelectionDraft } =
      await import('@/features/projects/project-conversation')
    const selected = [
      { id: 'n1', kind: 'note' as const, label: '便签甲' },
      { id: 'n2', kind: 'note' as const, label: '便签乙' },
    ]
    expect(boardSelectionConversationTitle(2)).toBe('画布框选交 AI (2 项)')
    expect(summarizeBoardSelection(selected)).toBe(
      '- [note] 便签甲 (n1)\n- [note] 便签乙 (n2)',
    )
    const draft = buildBoardSelectionDraft('自由画布项目', selected)
    expect(draft).toContain('基于项目「自由画布项目」自由画布框选的 2 项元素继续创作：')
    expect(draft).toContain('- [note] 便签甲 (n1)')
    expect(draft).toContain('- [note] 便签乙 (n2)')
    expect(draft).not.toContain('机密素材')
    expect(draft).not.toContain('asset-secret')
    expect(draft.endsWith('\n\n')).toBe(true)
  })

  test('获准框选通过真实 store 创建项目会话、写入仅含选中项的草稿并刷新项目列表', async () => {
    const store = await import('@/state/store')
    const { createBoardSelectionConversation } = await import('@/features/projects/project-conversation')
    const createdCalls: Array<{ title: string; projectId: string | null }> = []
    let projectListCalls = 0
    const conv = makeTestConversation({
      id: 'conv-board-f01',
      title: '画布框选交 AI (2 项)',
      projectId: 'proj-f01',
    })
    const projectSummary: ProjectSummary = {
      project: {
        id: 'proj-f01',
        name: '自由画布项目',
        description: '',
        icon: '',
        archived: false,
        currentInstructionRevisionId: null,
        currentInstructionRevision: null,
        styleOverride: null,
        createdAt: 1,
        updatedAt: 1,
      },
      conversationCount: 1,
      artifactCount: 0,
      assetCount: 0,
    }
    store.__setStoreApiForTest({
      conversationCreate: async (title, projectId) => {
        createdCalls.push({ title: title ?? '', projectId: projectId ?? null })
        return { ...conv, title: title ?? conv.title, projectId: projectId ?? null }
      },
      projectList: async () => {
        projectListCalls += 1
        return [projectSummary]
      },
    })

    const result = await createBoardSelectionConversation({
      projectId: 'proj-f01',
      projectName: '自由画布项目',
      items: [
        { id: 'n1', kind: 'note', label: '便签甲' },
        { id: 'n2', kind: 'note', label: '便签乙' },
      ],
    })

    expect(result).not.toBeNull()
    expect(createdCalls).toEqual([{ title: '画布框选交 AI (2 项)', projectId: 'proj-f01' }])
    expect(result?.conversation.title).toBe('画布框选交 AI (2 项)')
    expect(result?.conversation.projectId).toBe('proj-f01')
    expect(result?.draftText).toContain('- [note] 便签甲 (n1)')
    expect(result?.draftText).toContain('- [note] 便签乙 (n2)')
    expect(result?.draftText).not.toContain('n3')
    expect(result?.draftText).not.toContain('机密素材')
    expect(store.getDraft(conv.id).text).toBe(result?.draftText)
    expect(store.getState().activeId).toBe(conv.id)
    expect(store.getState().projects.map((entry) => entry.project.id)).toEqual(['proj-f01'])
    expect(projectListCalls).toBe(1)

    const empty = await createBoardSelectionConversation({
      projectId: 'proj-f01',
      projectName: '自由画布项目',
      items: [],
    })
    expect(empty).toBeNull()
    expect(createdCalls).toHaveLength(1)
  })
})
