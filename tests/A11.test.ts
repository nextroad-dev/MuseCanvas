/**
 * RA11 · 回收和恢复会话（真实前端行为测试）
 * 覆盖规格 A11：已归档视图仅显示归档会话、按归档时间排序、展示归属项目与恢复/删除入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { ArchivedView } from '@/features/archive/archived-view'
import type { Conversation, ProjectSummary } from '@/lib/contract'

function makeConversation(overrides: Partial<Conversation>): Conversation {
  return {
    id: 'conv-a11',
    title: '会话',
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: null,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1_766_000_000_000,
    updatedAt: 1_766_000_000_000,
    ...overrides,
  }
}

const projects: ProjectSummary[] = [
  {
    project: {
      id: 'proj-a11',
      name: '恢复归属项目',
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
  },
]

describe('RA11 · 归档会话视图与恢复/删除入口（真实前端组件）', () => {
  test('已归档视图只展示归档会话并按归档时间倒序，显示项目归属与取消归档/删除入口', () => {
    const older = makeConversation({
      id: 'conv-a11-older',
      title: '较早归档会话',
      archived: true,
      archivedAt: 1_766_000_000_000,
    })
    const newer = makeConversation({
      id: 'conv-a11-newer',
      title: '最新归档会话',
      archived: true,
      archivedAt: 1_766_000_500_000,
      projectId: 'proj-a11',
    })
    const active = makeConversation({
      id: 'conv-a11-active',
      title: '仍在活跃列表的会话',
      archived: false,
    })

    const html = renderToStaticMarkup(
      createElement(ArchivedView, {
        conversations: [older, newer, active],
        projects,
        onOpenConversation: () => {},
        onUnarchive: async () => {},
        onDelete: async () => {},
      }),
    )

    expect(html).toContain('已归档')
    expect(html).toContain('最新归档会话')
    expect(html).toContain('较早归档会话')
    expect(html).not.toContain('仍在活跃列表的会话')
    expect(html.indexOf('最新归档会话')).toBeLessThan(html.indexOf('较早归档会话'))
    expect(html).toContain('恢复归属项目')
    expect((html.match(/>取消归档<\/span>/g) ?? []).length).toBe(2)
    expect((html.match(/>删除<\/span>/g) ?? []).length).toBe(2)
    expect(html).toContain('发消息将自动取消归档')
  })

  test('没有归档会话时显示空状态与归档引导文案', () => {
    const html = renderToStaticMarkup(
      createElement(ArchivedView, {
        conversations: [makeConversation({ archived: false })],
        projects: [],
        onOpenConversation: () => {},
        onUnarchive: async () => {},
        onDelete: async () => {},
      }),
    )

    expect(html).toContain('暂无已归档会话')
    expect(html).toContain('在左侧会话菜单中选择「归档」即可收纳旧对话')
    expect(html).not.toContain('取消归档')
  })
})
