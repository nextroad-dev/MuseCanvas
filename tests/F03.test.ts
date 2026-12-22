/**
 * RF03 · 将创作过程保存为参数化流程并重复运行（真实前端行为测试）
 * 覆盖：流程草稿校验（必填参数/重复步骤/白名单工具）、序列化去空白，以及面板默认重新确认授权与保存入口。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  ProjectWorkflowPanel,
  serializeWorkflowParams,
  serializeWorkflowSteps,
  validateWorkflowDraft,
  WORKFLOW_TOOL_OPTIONS,
} from '@/features/projects/workflow'

describe('RF03 · 参数化创作流程保存、重验授权与重复运行（真实前端行为）', () => {
  test('流程草稿校验拒绝缺名/空步骤/重复 ID/未授权工具与非法参数键，合法草稿通过', () => {
    const validSteps = [{ id: 's1', title: '撰写 {{product}} 简报', toolName: 'artifact.write' }]
    const validParams = [
      { key: 'product', label: '产品名', required: true, defaultValue: '' },
    ]

    expect(WORKFLOW_TOOL_OPTIONS).toContain('artifact.create')
    expect(WORKFLOW_TOOL_OPTIONS).toContain('artifact.write')
    expect(WORKFLOW_TOOL_OPTIONS).not.toContain('artifact.update')

    expect(validateWorkflowDraft('产品发布流程', validSteps, validParams)).toBeNull()
    expect(validateWorkflowDraft('   ', validSteps, validParams)).toBe('流程名称不能为空')
    expect(validateWorkflowDraft('流程', [], validParams)).toBe('至少需要一个流程步骤')
    expect(
      validateWorkflowDraft(
        '流程',
        [
          { id: 's1', title: '一', toolName: '' },
          { id: ' s1 ', title: '二', toolName: '' },
        ],
        validParams,
      ),
    ).toContain('重复')
    expect(
      validateWorkflowDraft(
        '流程',
        [{ id: 's1', title: '步骤', toolName: 'artifact.update' }],
        validParams,
      ),
    ).toContain('未受支持')
    expect(
      validateWorkflowDraft(
        '流程',
        validSteps,
        [{ key: 'product name', label: '产品', required: true, defaultValue: '' }],
      ),
    ).toContain('不能包含')
    expect(
      validateWorkflowDraft(
        '流程',
        [{ id: 's1', title: '步骤', toolName: '' }],
        [
          { key: 'topic', label: '主题', required: true, defaultValue: '' },
          { key: ' topic ', label: '重复主题', required: false, defaultValue: '' },
        ],
      ),
    ).toContain('重复')
  })

  test('流程步骤与参数序列化去除首尾空白并把空工具/空默认值归一为 null', () => {
    expect(
      serializeWorkflowSteps([
        { id: ' s1 ', title: ' 生成 {{product}} 配图说明 ', toolName: ' artifact.write ' },
        { id: 's2', title: '整理', toolName: '   ' },
      ]),
    ).toEqual([
      { id: 's1', title: '生成 {{product}} 配图说明', toolName: 'artifact.write' },
      { id: 's2', title: '整理', toolName: null },
    ])

    expect(
      serializeWorkflowParams([
        { key: ' product ', label: ' 产品名 ', required: true, defaultValue: ' Alpha ' },
        { key: 'budget', label: '预算', required: false, defaultValue: '   ' },
      ]),
    ).toEqual([
      { key: 'product', label: '产品名', required: true, defaultValue: ' Alpha ' },
      { key: 'budget', label: '预算', required: false, defaultValue: null },
    ])
  })

  test('流程面板展示保存、检查点与默认未授权的重新确认入口，并提示缺少目标会话', () => {
    const html = renderToStaticMarkup(
      createElement(ProjectWorkflowPanel, { projectId: null, conversationId: null }),
    )

    expect(html).toContain('可重复创作流程 (0)')
    expect(html).toContain('保存当前流程')
    expect(html).toContain('每批执行步骤数')
    expect(html).toContain('当前项目暂无可用目标会话（需先创建会话）')
    expect(html).toContain('本次运行重新确认工具授权')
    expect(html).toContain('步骤 ID')
    expect(html).toContain('参数')
    expect(html).toMatch(/<input type="checkbox"\/>/)
  })
})
