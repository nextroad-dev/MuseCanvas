import { afterEach, describe, expect, it, mock } from 'bun:test'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import {
  ComposerToolMenu,
  NoModelState,
  ThinkingPicker,
  ToolApprovalCard,
  ToolGlyph,
  ToolPermissionPicker,
  WebSearchToggleButton,
  artifactTypeShortLabel,
  errorText,
  formatDuration,
  formatTps,
} from '@/features/chat/chat-pane'
import { closeSettings, getState } from '@/state/store'
import type { AppError, ThinkingOption, ToolApprovalPolicy, ToolAvailability } from '@/lib/contract'

afterEach(() => {
  cleanup()
  closeSettings()
})

describe('ChatPane exported helpers', () => {
  it('formats errors, tps, durations and artifact type labels', () => {
    const kinds: Array<AppError['kind']> = ['auth', 'network', 'rateLimit', 'provider', 'invalid', 'notFound', 'internal']
    for (const kind of kinds) {
      expect(errorText({ kind, message: 'boom' })).toBe(`${kind === 'auth' ? '认证失败' : kind === 'network' ? '网络错误' : kind === 'rateLimit' ? '请求过于频繁' : kind === 'provider' ? '模型服务出错' : kind === 'invalid' ? '请求无效' : kind === 'notFound' ? '未找到' : '内部错误'}：boom`)
    }
    expect(errorText({ kind: 'other' as AppError['kind'], message: '' })).toBe('错误：发生未知错误')
    expect(errorText({} as AppError)).toBe('错误：发生未知错误')

    expect(formatTps(12.34)).toBe('12.3 tok/s')
    expect(formatTps(12.34, true)).toBe('~12.3 tok/s')
    expect(formatDuration(500)).toBe('500ms')
    expect(formatDuration(2500)).toBe('2.5s')

    expect(artifactTypeShortLabel('markdown')).toBe('Markdown 文档')
    expect(artifactTypeShortLabel('code')).toBe('代码')
    expect(artifactTypeShortLabel('html')).toBe('HTML 页面')
    expect(artifactTypeShortLabel('svg')).toBe('SVG 图形')
    expect(artifactTypeShortLabel('chart')).toBe('数据图表')
    expect(artifactTypeShortLabel('composition')).toBe('组合页面')
    expect(artifactTypeShortLabel(null)).toBe('作品')
  })

  it('renders every tool glyph branch', () => {
    const names: Array<string | null | undefined> = [
      'web.search',
      'web.fetch',
      'web.browse',
      'python.exec',
      'artifact.create',
      'artifact.patch',
      'artifact.update',
      'artifact.commit',
      'artifact.guide',
      'artifact.read',
      'artifact.list',
      'memory.propose',
      'task.plan',
      'task.update',
      'attachment.read_authorized',
      'conversation.search',
      'conversation.read',
      'mcp.some_tool',
      'unknown.tool',
      null,
      undefined,
    ]
    for (const name of names) {
      const view = render(<ToolGlyph toolName={name} active={name === 'web.search'} className="extra" />)
      expect(view.container.querySelector('svg')).toBeTruthy()
      if (name === 'web.search') {
        expect(view.container.querySelector('.muse-searching')).toBeTruthy()
      }
      view.unmount()
    }
  })
})

describe('ComposerToolMenu', () => {
  function MenuHost({
    availability,
    onStartResearch = () => {},
  }: {
    availability: ToolAvailability | null
    onStartResearch?: () => void
  }) {
    const [open, setOpen] = React.useState(false)
    return (
      <ComposerToolMenu
        open={open}
        onOpenChange={setOpen}
        toolAvailability={availability}
        onStartResearch={onStartResearch}
      />
    )
  }

  it('toggles the menu, closes on escape/outside click and starts research', async () => {
    const user = userEvent.setup()
    const onOpenChange = mock((_: boolean) => {})
    const onStartResearch = mock(() => {})
    const blocked: ToolAvailability = {
      available: false,
      effectiveTools: [],
      blockers: [{ code: 'web', message: '需要配置搜索服务', settingsTarget: 'tools:web-search' }],
    }
    const closedView = render(
      <ComposerToolMenu open={false} onOpenChange={onOpenChange} toolAvailability={blocked} onStartResearch={onStartResearch} />,
    )
    const closedTrigger = screen.getByRole('button', { name: '创作工具与专题研究' })
    expect(closedTrigger.getAttribute('aria-expanded')).toBe('false')
    await user.click(closedTrigger)
    expect(onOpenChange).toHaveBeenCalledWith(true)
    closedView.unmount()

    render(
      <ComposerToolMenu open onOpenChange={onOpenChange} toolAvailability={blocked} onStartResearch={onStartResearch} />,
    )
    const trigger = screen.getByRole('button', { name: '创作工具与专题研究' })
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByRole('dialog', { name: '更多创作工具' })).toBeTruthy()
    expect(screen.getByText('需要配置搜索服务')).toBeTruthy()

    // Pointer down inside menu and inside a listbox portal does not close it.
    const beforeInside = onOpenChange.mock.calls.length
    fireEvent.mouseDown(trigger)
    const fakeListbox = document.createElement('div')
    fakeListbox.setAttribute('role', 'listbox')
    const fakeOption = document.createElement('button')
    fakeListbox.appendChild(fakeOption)
    document.body.appendChild(fakeListbox)
    fireEvent.mouseDown(fakeOption)
    fakeListbox.remove()
    expect(onOpenChange.mock.calls.length).toBe(beforeInside)

    // Pointer down outside closes it.
    fireEvent.mouseDown(document.body)
    expect(onOpenChange).toHaveBeenLastCalledWith(false)

    // Escape closes and focuses the trigger.
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onOpenChange).toHaveBeenLastCalledWith(false)
    expect(document.activeElement).toBe(trigger)

    // Clicking the blocker settings link closes the menu and opens settings.
    await user.click(screen.getByRole('button', { name: '前往设置' }))
    expect(onOpenChange).toHaveBeenLastCalledWith(false)
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('tools:web-search')

    // Research action fires.
    await user.click(screen.getByRole('button', { name: '专题研究' }))
    expect(onStartResearch).toHaveBeenCalledTimes(1)
    cleanup()
  })

  it('handles blocker/settings/availability variants without a settings link', () => {
    const onOpenChange = mock((_: boolean) => {})
    const view = render(
      <ComposerToolMenu
        open
        onOpenChange={onOpenChange}
        toolAvailability={{
          available: false,
          effectiveTools: [],
          blockers: [{ code: 'x', message: '无设置入口', settingsTarget: null }],
        }}
        onStartResearch={() => {}}
      />,
    )
    expect(screen.getByText('无设置入口')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '前往设置' })).toBeNull()
    view.unmount()

    const nullView = render(
      <ComposerToolMenu open onOpenChange={onOpenChange} toolAvailability={null} onStartResearch={() => {}} />,
    )
    expect(nullView.queryByText('无设置入口')).toBeNull()
    nullView.unmount()

    const availableView = render(
      <ComposerToolMenu
        open
        onOpenChange={onOpenChange}
        toolAvailability={{ available: true, effectiveTools: ['web.search'], blockers: [] }}
        onStartResearch={() => {}}
      />,
    )
    expect(availableView.getByRole('dialog')).toBeTruthy()
    availableView.unmount()
  })

  it('host component toggles open via trigger', async () => {
    const user = userEvent.setup()
    render(<MenuHost availability={null} />)
    const trigger = screen.getByRole('button', { name: '创作工具与专题研究' })
    await user.click(trigger)
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByRole('dialog')).toBeTruthy()
  })
})

describe('WebSearchToggleButton', () => {
  it('communicates all enabled/configured/policy states and toggles with spin', async () => {
    const user = userEvent.setup()
    const onToggle = mock(() => {})
    const provider = {
      id: 'p1',
      kind: 'exa' as const,
      name: 'Exa',
      revision: 1,
      hasKey: true,
      isDefault: true,
      lastTestAt: null,
      lastTestStatus: null,
      lastTestError: null,
      createdAt: 1,
      updatedAt: 1,
    }
    const { rerender, container } = render(
      <WebSearchToggleButton enabled={false} disabled={false} policyDenied={false} provider={null} onToggle={onToggle} />,
    )
    const btn = screen.getByRole('button', { name: '联网搜索已关闭（点击开启）' })
    expect(btn.getAttribute('aria-pressed')).toBe('false')
    await user.click(btn)
    expect(onToggle).toHaveBeenCalledTimes(1)
    expect(container.querySelector('.muse-search-toggle')).toBeTruthy()

    rerender(
      <WebSearchToggleButton enabled disabled policyDenied={false} searching provider={provider} onToggle={onToggle} />,
    )
    expect(screen.getByRole('button', { name: /联网搜索已开启（Exa · 点击关闭）/ }).hasAttribute('disabled')).toBe(true)
    expect(container.querySelector('.muse-searching')).toBeTruthy()
    expect(container.querySelector('.composer-websearch-active')).toBeTruthy()

    rerender(<WebSearchToggleButton enabled disabled={false} policyDenied={false} provider={null} onToggle={onToggle} />)
    expect(screen.getByRole('button', { name: /尚未配置搜索服务商或密钥/ })).toBeTruthy()
    expect(container.querySelector('.bg-warning-soft')).toBeTruthy()

    rerender(
      <WebSearchToggleButton
        enabled
        disabled={false}
        policyDenied={false}
        provider={{ ...provider, hasKey: false }}
        onToggle={onToggle}
      />,
    )
    expect(screen.getByRole('button', { name: /尚未配置搜索服务商或密钥/ })).toBeTruthy()

    rerender(<WebSearchToggleButton enabled disabled={false} policyDenied provider={provider} onToggle={onToggle} />)
    expect(screen.getByRole('button', { name: /当前权限策略为拒绝工具/ })).toBeTruthy()
    expect(container.querySelector('.text-muted-foreground')).toBeTruthy()
  })
})

describe('ToolPermissionPicker', () => {
  it('renders all policies and changes policy through the select menu', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: ToolApprovalPolicy) => {})
    const { rerender, container } = render(
      <ToolPermissionPicker value="ask" disabled={false} onChange={onChange} />,
    )
    const trigger = screen.getByRole('combobox', { name: '工具授权策略' })
    expect(trigger.textContent).toContain('询问')
    await user.click(trigger)
    const options = screen.getAllByRole('option')
    expect(options.length).toBe(3)
    await user.click(screen.getByRole('option', { name: /自动允许/ }))
    expect(onChange).toHaveBeenCalledWith('allow')

    rerender(<ToolPermissionPicker value="allow" disabled={false} onChange={onChange} />)
    rerender(<ToolPermissionPicker value="deny" disabled={false} onChange={onChange} />)
    expect(container.querySelector('.bg-warning-soft\\/80')).toBeTruthy()
    expect(screen.getByRole('combobox', { name: '工具授权策略' }).textContent).toContain('拒绝')

    rerender(<ToolPermissionPicker value="deny" disabled onChange={onChange} />)
    await user.click(screen.getByRole('combobox', { name: '工具授权策略' }))
    expect(screen.queryByRole('listbox')).toBeNull()
  })
})

describe('NoModelState', () => {
  it('opens model settings from the add-model action', async () => {
    const user = userEvent.setup()
    render(<NoModelState />)
    expect(screen.getByText('还没有可用模型')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /添加模型/ }))
    expect(getState().settingsOpen).toBe(true)
    expect(getState().settingsTarget).toBe('models:add')
  })
})

describe('ToolApprovalCard', () => {
  function makeEvent(overrides: Record<string, unknown> = {}) {
    return {
      type: 'toolApprovalRequired' as const,
      requestId: 'req-1',
      callId: 'call-1',
      approvalId: 'approval-1',
      toolName: 'web.fetch',
      permission: 'network.read',
      summary: '读取网页',
      target: 'https://example.com',
      outboundFields: ['url'],
      parameterNames: ['url', 'mode'],
      resultDestination: '聊天回复',
      ...overrides,
    }
  }

  it('renders full and minimal approval cards with disabled submitting state', async () => {
    const user = userEvent.setup()
    const full = makeEvent({
      toolName: 'mcp.server',
      target: 'My MCP',
      recipient: 'example.com',
      outboundPreview: '发送 URL 与查询',
      costHint: '可能产生费用',
      riskNote: '注意隐私',
      headline: null,
    })
    const { rerender } = render(<ToolApprovalCard event={full as never} submitting={false} />)
    expect(screen.getByRole('heading', { name: '需要授权：My MCP' })).toBeTruthy()
    expect(screen.getByText('接收方：example.com')).toBeTruthy()
    expect(screen.getByText('发送 URL 与查询')).toBeTruthy()
    expect(screen.getByText('可能产生费用')).toBeTruthy()
    expect(screen.getByText('注意隐私')).toBeTruthy()
    expect(screen.getByText('url、mode')).toBeTruthy()
    expect(screen.getByText('url')).toBeTruthy()
    expect(screen.getByText('聊天回复')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '拒绝' }))
    await user.click(screen.getByRole('button', { name: '仅本次允许' }))

    rerender(<ToolApprovalCard event={full as never} submitting />)
    expect((screen.getByRole('button', { name: '拒绝' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '处理中…' }) as HTMLButtonElement).disabled).toBe(true)

    const minimal = makeEvent({
      headline: '自定义标题',
      outboundPreview: '不向外发送任何内容',
      parameterNames: null,
      outboundFields: undefined,
      toolName: 'artifact.read',
    })
    rerender(<ToolApprovalCard event={minimal as never} submitting={false} />)
    expect(screen.getByRole('heading', { name: '自定义标题' })).toBeTruthy()
    expect(screen.getByText('不向外发送任何内容')).toBeTruthy()
    expect(screen.getAllByText('无').length).toBe(2)

    const mcpNoTarget = makeEvent({ headline: null, toolName: 'mcp.other', target: '' })
    rerender(<ToolApprovalCard event={mcpNoTarget as never} submitting={false} />)
    expect(screen.getByRole('heading', { name: '需要授权：外部工具' })).toBeTruthy()
  })
})

describe('ThinkingPicker', () => {
  const options: ThinkingOption[] = [
    { id: 'low', label: '低', setting: { kind: 'level', value: 'low' } },
    { id: 'high', label: '高', setting: { kind: 'level', value: 'high' } },
  ]

  it('renders nothing without options and changes thinking option', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string | null) => {})
    const empty = render(
      <ThinkingPicker options={[]} value={null} intensity={0} disabled={false} onChange={onChange} />,
    )
    expect(empty.container.innerHTML).toBe('')
    empty.unmount()

    const { rerender, container } = render(
      <ThinkingPicker options={options} value={null} intensity={0} disabled={false} onChange={onChange} />,
    )
    const trigger = screen.getByRole('combobox', { name: '思考等级' })
    await user.click(trigger)
    await user.click(screen.getByRole('option', { name: '高' }))
    expect(onChange).toHaveBeenCalledWith('high')

    await user.click(trigger)
    await user.click(screen.getByRole('option', { name: '默认' }))
    expect(onChange).toHaveBeenLastCalledWith(null)

    rerender(<ThinkingPicker options={options} value="low" intensity={2} active disabled={false} onChange={onChange} />)
    expect(container.querySelector('.bg-warning-soft\\/80')).toBeTruthy()
    rerender(<ThinkingPicker options={options} value="low" intensity={2} disabled onChange={onChange} />)
    expect(container.querySelector('.bg-warning-soft\\/80')).toBeTruthy()
    await user.click(screen.getByRole('combobox', { name: '思考等级' }))
    expect(screen.queryByRole('listbox')).toBeNull()
  })
})

// React import for the stateful host component above.
import React from 'react'
