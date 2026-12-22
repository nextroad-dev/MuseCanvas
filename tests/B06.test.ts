/**
 * RB06 · 控制上下文用量、固定排除和压缩摘要（真实前端行为测试）
 * 覆盖：上下文控制面板为消息与附件提供固定/排除入口，并提供摘要编辑与撤回修改入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { ContextControlPanel } from '@/features/chat/context'
import { makeTestMessage } from './helpers/workspace-082'

const messageWithAttachment = makeTestMessage({
  id: 'msg-ctx-2',
  conversationId: 'conv-ctx',
  role: 'assistant',
  content: '根据附件整理如下',
  attachments: [
    {
      assetId: 'asset-ctx-1',
      originalName: '品牌简报.pdf',
      assetKind: 'pdf',
      sha256: 'sha',
      mime: 'application/pdf',
      sizeBytes: 2048,
      slice: { includeAsImage: false },
    },
  ],
})

describe('RB06 · 上下文控制、固定排除与摘要修订（真实前端行为）', () => {
  test('消息与附件都显示固定/排除策略入口，并展示上下文用量控制区', () => {
    const userMessage = makeTestMessage({
      id: 'msg-ctx-1',
      conversationId: 'conv-ctx',
      role: 'user',
      content: '请保留品牌视觉约束',
    })
    const html = renderToStaticMarkup(
      createElement(ContextControlPanel, {
        conversationId: 'conv-ctx',
        messages: [userMessage, messageWithAttachment],
      }),
    )

    expect(html).toContain('上下文用量与控制')
    expect(html).toContain('固定 / 排除入口（消息与附件）')
    expect(html).toContain('请保留品牌视觉约束')
    expect(html).toContain('附件：品牌简报.pdf')
    // 2 条消息 + 1 个附件各有一组固定/排除按钮。
    expect((html.match(/>固定<\/button>/g) ?? []).length).toBe(3)
    expect((html.match(/>排除<\/button>/g) ?? []).length).toBe(3)
  })

  test('压缩摘要提供可编辑文本域、保存摘要与撤回修改入口', () => {
    const html = renderToStaticMarkup(
      createElement(ContextControlPanel, { conversationId: 'conv-ctx', messages: [] }),
    )

    expect(html).toContain('压缩摘要（排除项不会进入摘要或请求）')
    expect(html).toContain('<textarea')
    expect(html).toContain('保存摘要')
    expect(html).toContain('撤回修改')
    expect(html).not.toContain('固定 / 排除入口')
  })
})
