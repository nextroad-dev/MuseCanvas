import { afterEach, describe, expect, it, mock } from 'bun:test'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { ChatScope, ComponentChat } from '@/features/artifact/component-chat'
import {
  CodeSnippet,
  CompositionRenderer,
} from '@/features/artifact/composition-renderer'
import { DraftPreview } from '@/features/artifact/draft-preview'
import * as echarts from 'echarts/core'
import { ChartDataTable, EChartsRenderer } from '@/features/artifact/echarts-renderer'
import type {
  ChartSpec,
  CompositionNode,
  CompositionSpec,
} from '@/features/artifact/spec'
import type { ArtifactDocument } from '@/lib/contract'
import {
  __setStoreApiForTest,
  getState,
  loadProviders,
  selectModel,
} from '@/state/store'

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'composition',
    title: '组合',
    versionId: 'v-1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'agent',
    messageId: null,
    language: null,
    content: '{}',
    sha256: '',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1,
    ...overrides,
  }
}

function installTauriInvoke(handler: (cmd: string, args?: Record<string, unknown>) => unknown) {
  Object.defineProperty(window, '__TAURI_INTERNALS__', {
    value: { invoke: handler, transformCallback: () => 0 },
    configurable: true,
    writable: true,
  })
}

function setIframeLoading(enabled: boolean) {
  const holder = globalThis as unknown as {
    happyDOM?: { settings: { enableIframePageLoading?: boolean; disableIframePageLoading?: boolean } }
  }
  if (holder.happyDOM) {
    holder.happyDOM.settings.enableIframePageLoading = enabled
    holder.happyDOM.settings.disableIframePageLoading = false
  }
}

afterEach(async () => {
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
  setIframeLoading(false)
  __setStoreApiForTest({
    providerList: (async () => []) as never,
    modelList: (async () => []) as never,
  })
  await loadProviders()
  __setStoreApiForTest(null)
  localStorage.clear()
})

const megaSpec: CompositionSpec = {
  schemaVersion: 1,
  root: {
    id: 'page',
    type: 'Page',
    title: '页面标题',
    subtitle: '页面副标题',
    children: [
      {
        id: 'sec',
        type: 'Section',
        title: '章节',
        description: '描述',
        children: [
          { id: 'sec-empty', type: 'Section', children: [] },
          { id: 'grid1', type: 'Grid', columns: 1, gap: 'sm', children: [{ id: 'g1h', type: 'Heading', text: 'G1', level: 1 }] },
          {
            id: 'grid2',
            type: 'Grid',
            columns: 2,
            children: [
              { id: 'g2h', type: 'Heading', text: 'G2', level: 2 },
              { id: 'g2h3', type: 'Heading', text: 'G2-3', level: 3 },
              { id: 'g2h4', type: 'Heading', text: 'G2-4', level: 4 },
            ],
          },
          {
            id: 'grid3',
            type: 'Grid',
            columns: 3,
            gap: 'lg',
            children: [
              { id: 'stack1', type: 'Stack', direction: 'horizontal', gap: 'sm', align: 'center', children: [{ id: 'stack-child', type: 'Text', text: '堆叠子项' }] },
              { id: 'stack2', type: 'Stack', direction: 'vertical', align: 'start', children: [] },
              { id: 'stack3', type: 'Stack', align: 'end', children: [] },
              { id: 'stack4', type: 'Stack', align: 'stretch', children: [] },
            ],
          },
          { id: 'grid4', type: 'Grid', columns: 4, gap: 'md', children: [{ id: 'g4h', type: 'Heading', text: 'G4' }] },
        ],
      },
      { id: 'div1', type: 'Divider', label: '分隔' },
      { id: 'div2', type: 'Divider' },
      { id: 'text1', type: 'Text', text: '默认文本' },
      { id: 'text2', type: 'Text', text: '强调', tone: 'accent', size: 'lg' },
      { id: 'text3', type: 'Text', text: '弱化', tone: 'muted', size: 'sm' },
      { id: 'text4', type: 'Text', text: '成功', tone: 'success' },
      { id: 'text5', type: 'Text', text: '警告', tone: 'warning' },
      { id: 'text6', type: 'Text', text: '危险', tone: 'danger' },
      { id: 'md', type: 'Markdown', content: '**markdown** content' },
      { id: 'call1', type: 'Callout', text: 'info 文本' },
      { id: 'call2', type: 'Callout', tone: 'success', title: '成功标题', text: '成功提示文本' },
      { id: 'call3', type: 'Callout', tone: 'warning', text: '警告提示文本' },
      { id: 'call4', type: 'Callout', tone: 'danger', text: '危险提示文本', icon: 'star' },
      { id: 'call6', type: 'Callout', tone: 'danger', text: '危险无图标提示' },
      { id: 'call5', type: 'Callout', tone: 'neutral', icon: 'clock', text: '中性提示文本' },
      { id: 'quote1', type: 'Quote', text: '引用', author: '作者' },
      { id: 'quote2', type: 'Quote', text: '无作者' },
      { id: 'code1', type: 'Code', code: 'const a = 1\n\n// 注释', language: 'ts', title: '代码' },
      { id: 'code2', type: 'Code', code: 'plain' },
      { id: 'icon1', type: 'Icon', name: 'wallet', label: '钱包', size: 'sm', tone: 'accent' },
      { id: 'icon2', type: 'Icon', name: 'star', size: 'lg' },
      { id: 'icon3', type: 'Icon', name: 'clock', size: 'md', tone: 'muted' },
      { id: 'badge1', type: 'Badge', text: '徽章', icon: 'star', tone: 'success' },
      { id: 'badge2', type: 'Badge', text: '无图标', tone: 'accent' },
      { id: 'badge3', type: 'Badge', text: 'w', tone: 'warning' },
      { id: 'badge4', type: 'Badge', text: 'd', tone: 'danger' },
      { id: 'badge5', type: 'Badge', text: 'i', tone: 'info' },
      {
        id: 'list1',
        type: 'List',
        ordered: true,
        items: ['一', { text: '二', icon: 'star', detail: '详情' }, { text: '三' }],
      },
      { id: 'list2', type: 'List', items: ['甲', { text: '乙' }] },
      {
        id: 'timeline',
        type: 'Timeline',
        items: [
          { time: '1', title: 'done', status: 'done', description: 'desc' },
          { time: '2', title: 'current', status: 'current' },
          { time: '3', title: 'warning', status: 'warning' },
          { time: '4', title: 'danger', status: 'danger' },
          { time: '5', title: 'upcoming' },
        ],
      },
      {
        id: 'steps',
        type: 'Steps',
        items: [
          { title: 'done', status: 'done', description: 'd' },
          { title: 'current', status: 'current' },
          { title: 'upcoming' },
        ],
      },
      {
        id: 'metric1',
        type: 'Metric',
        label: '指标',
        value: 12345,
        icon: 'trend-up',
        unit: '元',
        delta: '+5%',
        deltaTone: 'positive',
        description: '说明',
      },
      { id: 'metric2', type: 'Metric', label: '字符串', value: '42', delta: '-2', deltaTone: 'negative' },
      { id: 'metric3', type: 'Metric', label: '中性', value: 0, delta: '0', deltaTone: 'neutral' },
      { id: 'metric4', type: 'Metric', label: '默认', value: 1, delta: 'x' },
      { id: 'prog1', type: 'Progress', label: '进度', value: 50, max: 100, unit: '个', tone: 'success' },
      { id: 'prog2', type: 'Progress', label: '隐藏', value: 150, showValue: false, tone: 'danger' },
      { id: 'prog3', type: 'Progress', label: '默认', value: -5, tone: 'default' },
      { id: 'prog4', type: 'Progress', label: '警告', value: 10, tone: 'warning' },
      { id: 'prog5', type: 'Progress', label: '强调进度', value: 10, tone: 'accent' },
      {
        id: 'table',
        type: 'Table',
        caption: '表格标题',
        columns: [
          { key: 'a', label: '左', align: 'left' },
          { key: 'b', label: '中', align: 'center' },
          { key: 'c', label: '右', align: 'right' },
          { key: 'd', label: '默认' },
        ],
        rows: [
          { a: '文本', b: 1234, c: true, d: null },
          { a: 0, b: false, c: null, d: 'x' },
        ] as never,
      },
      {
        id: 'table2',
        type: 'Table',
        columns: [{ key: 'a', label: 'A' }],
        rows: [{ a: 'only' }],
      },
      { id: 'chat', type: 'Chat', title: '助手块' },
      { id: 'html', type: 'Html', content: '<p>html 区块</p>' },
      { id: 'snap', type: 'ChatSnapshot', messages: [{ role: 'user', text: '问' }, { role: 'assistant', text: '答' }] },
      { id: 'svg', type: 'Svg', content: '<svg width="10" height="10"></svg>', title: '矢量', height: 100 },
      { id: 'svg2', type: 'Svg', content: '<svg width="10" height="10"></svg>' },
      {
        id: 'chart',
        type: 'Chart',
        spec: {
          schemaVersion: 1,
          kind: 'pie',
          title: '图表',
          data: [{ name: 'A', value: 1 }],
        },
      },
    ],
  },
}

describe('CompositionRenderer mega coverage', () => {
  it('renders all 24 node types and options', async () => {
    const { container } = render(<CompositionRenderer spec={megaSpec} />)
    expect(screen.getByText('页面标题')).toBeTruthy()
    expect(screen.getByText('页面副标题')).toBeTruthy()
    expect(screen.getByText('章节')).toBeTruthy()
    expect(screen.getByText('描述')).toBeTruthy()
    expect(screen.getByText('G1')).toBeTruthy()
    expect(screen.getByText('G2')).toBeTruthy()
    expect(screen.getByText('G2-3')).toBeTruthy()
    expect(screen.getByText('G2-4')).toBeTruthy()
    expect(screen.getByText('G4')).toBeTruthy()
    expect(screen.getByText('分隔')).toBeTruthy()
    expect(screen.getByText('默认文本')).toBeTruthy()
    expect(screen.getByText('强调')).toBeTruthy()
    expect(screen.getByText('成功')).toBeTruthy()
    expect(screen.getByText('markdown')).toBeTruthy()
    expect(screen.getByText('info 文本')).toBeTruthy()
    expect(screen.getByText('成功标题')).toBeTruthy()
    expect(screen.getByText('中性提示文本')).toBeTruthy()
    expect(screen.getByText('堆叠子项')).toBeTruthy()
    expect(screen.getByText('危险无图标提示')).toBeTruthy()
    expect(screen.getByText('引用')).toBeTruthy()
    expect(screen.getByText('— 作者')).toBeTruthy()
    expect(screen.getByText('代码 · ts')).toBeTruthy()
    expect(screen.getByText('钱包')).toBeTruthy()
    expect(screen.getByText('徽章')).toBeTruthy()
    expect(screen.getByText('详情')).toBeTruthy()
    expect(screen.getByText('甲')).toBeTruthy()
    expect(screen.getByText('desc')).toBeTruthy()
    expect(screen.getByText('指标')).toBeTruthy()
    expect(screen.getByText('12,345')).toBeTruthy()
    expect(screen.getByText('+5%')).toBeTruthy()
    expect(screen.getByText('字符串')).toBeTruthy()
    expect(screen.getByText('进度')).toBeTruthy()
    expect(screen.getByText('50/100 个 (50%)')).toBeTruthy()
    expect(screen.queryByText(/150\/100/)).toBeNull()
    expect(screen.getByText('表格标题')).toBeTruthy()
    expect(container.querySelector('[data-node-id="table"]')?.textContent).toContain('文本')
    expect(screen.getByText('是')).toBeTruthy()
    expect(screen.getByText('否')).toBeTruthy()
    expect(screen.getByText('助手块 · 只读')).toBeTruthy()
    const htmlFrame = screen.getByTitle('HTML 区块') as HTMLIFrameElement
    expect(htmlFrame.getAttribute('sandbox')).toBe('allow-scripts')
    expect(htmlFrame.getAttribute('srcdoc')).toContain('html 区块')
    expect(screen.getByText('对话摘录')).toBeTruthy()
    expect(screen.getByTitle('矢量')).toBeTruthy()
    expect(screen.getByTitle('SVG 插图')).toBeTruthy()
    // Wait for lazy chart renderer to resolve.
    await waitFor(() => expect(screen.getByRole('button', { name: '数据表' })).toBeTruthy(), { timeout: 4000 })
    expect(container.querySelector('[data-node-id="prog2"]')?.textContent).not.toContain('150/100')
    expect(container.querySelector('[data-node-id="table"]')?.textContent).toContain('—')
    expect(container.querySelector('[data-node-id="metric1"]')?.textContent).toContain('元')
    expect(container.querySelector('[data-node-id="call4"]')).not.toBeNull()
    expect(container.querySelector('[data-node-id="html"]')).not.toBeNull()
  })

  it('CodeSnippet copies code, handles copy failure and renders header fallbacks', async () => {
    const user = userEvent.setup()
    const writeText = mock(async (_: string) => {})
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    })
    try {
      const view = render(
        <CodeSnippet code={'const a = 1\n\nconst b = 2'} language="ts" title="示例" />,
      )
      expect(screen.getByText('示例 · ts')).toBeTruthy()
      const button = screen.getByRole('button', { name: '复制代码' })
      await user.click(button)
      await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy())
      expect(writeText).toHaveBeenCalledWith('const a = 1\n\nconst b = 2')
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 1600))
      })
      expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy()

      view.rerender(<CodeSnippet code="plain" />)
      expect(screen.getByText('text')).toBeTruthy()

      writeText.mockImplementation(async () => {
        throw new Error('clipboard unavailable')
      })
      await user.click(screen.getByRole('button', { name: '复制代码' }))
      await act(async () => {
        await Promise.resolve()
      })
      expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy()
      view.unmount()
    } finally {
      if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
      else Reflect.deleteProperty(navigator, 'clipboard')
    }
  })

  it('renders themed variants, switches preview variant and injects theme CSS into Html nodes', async () => {
    const variantSpec: CompositionSpec = {
      schemaVersion: 1,
      theme: { mode: 'dark', accent: '#abcdef' },
      root: {
        id: 'variant-page',
        type: 'Page',
        title: '变体标题',
        children: [{ id: 'vm', type: 'Text', text: '变体正文' }],
      },
    }
    const themed: CompositionSpec = {
      schemaVersion: 1,
      theme: {
        mode: 'dark',
        accent: '#112233',
        font: 'serif',
        spacing: 'compact',
        radius: 'square',
        width: 'narrow',
      },
      variants: new Map([['暗色', variantSpec]]),
      root: {
        id: 'page',
        type: 'Page',
        title: '主题页面',
        children: [
          { id: 'html', type: 'Html', content: '<p>主题 HTML</p>' },
          { id: 'chat', type: 'Chat', title: '主题助手' },
        ],
      },
    }
    const { container } = render(<CompositionRenderer spec={themed} />)
    const artwork = container.querySelector('[data-artwork]') as HTMLElement
    expect(artwork).not.toBeNull()
    expect(artwork.getAttribute('data-theme')).toBe('dark')
    expect(artwork.className).toContain('font-serif')
    expect(artwork.className).toContain('max-w-prose')
    expect(artwork.className).toContain('gap-3')
    expect(artwork.className).toContain('rounded-none')
    expect(artwork.style.getPropertyValue('--color-accent')).toBe('#112233')
    expect(artwork.style.borderTop).toContain('3px solid')
    const frame = screen.getByTitle('HTML 区块') as HTMLIFrameElement
    expect(frame.getAttribute('srcdoc')).toContain('--artifact-accent:#112233')
    expect(frame.getAttribute('srcdoc')).toContain('color-scheme:dark')
    expect(screen.getByText('主题助手 · 只读')).toBeTruthy()

    const select = container.querySelector('select') as HTMLSelectElement
    expect(select).not.toBeNull()
    expect(within(select).getAllByRole('option').length).toBe(2)
    fireEvent.change(select, { target: { value: '暗色' } })
    expect(screen.getByText('变体标题')).toBeTruthy()
    expect(screen.getByText('变体正文')).toBeTruthy()
    expect(screen.getByText('在主对话中说「采用暗色」')).toBeTruthy()
    fireEvent.change(select, { target: { value: '' } })
    expect(screen.queryByText('变体正文')).toBeNull()
    expect(screen.getByText('主题页面')).toBeTruthy()
  })

  it('uses light color-scheme and inherit accent when theme values are invalid, and desktop Html loading/error/src states', async () => {
    const invalidTheme: CompositionSpec = {
      schemaVersion: 1,
      theme: { accent: 'not-a-color', mode: 'light' },
      root: { id: 'p', type: 'Page', children: [{ id: 'h', type: 'Html', content: '<b>raw</b>' }] },
    }
    const first = render(<CompositionRenderer spec={invalidTheme} />)
    const frame = screen.getByTitle('HTML 区块') as HTMLIFrameElement
    expect(frame.getAttribute('srcdoc')).toContain('--artifact-accent:inherit')
    expect(frame.getAttribute('srcdoc')).toContain('color-scheme:light')
    first.unmount()

    // desktop pending registration -> busy placeholder
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return new Promise(() => {})
    })
    const pending = render(<CompositionRenderer spec={invalidTheme} />)
    expect(pending.container.querySelector('[aria-busy="true"]')).not.toBeNull()
    pending.unmount()

    // desktop error -> fallback pre
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject(new Error('注册失败'))
    })
    const failed = render(<CompositionRenderer spec={invalidTheme} />)
    await waitFor(() => expect(screen.getByText(/<b>raw<\/b>/)).toBeTruthy())
    failed.unmount()

    // desktop success -> iframe src
    setIframeLoading(true)
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.resolve({ id: 'r1', url: 'about:blank' })
      if (cmd === 'artifact_preview_release') return Promise.resolve(undefined)
    })
    const loaded = render(<CompositionRenderer spec={invalidTheme} />)
    await waitFor(() => {
      const loadedFrame = screen.getByTitle('HTML 区块') as HTMLIFrameElement
      expect(loadedFrame.getAttribute('src')).toBe('about:blank')
      expect(loadedFrame.getAttribute('srcdoc')).toBeNull()
    })
    loaded.unmount()
  })
})

describe('ComponentChat interactions and states', () => {
  const provider = {
    id: 'p1',
    presetId: null,
    name: '测试供应商',
    protocol: 'openai',
    baseUrl: 'http://localhost',
    authMode: 'api-key',
    accountMeta: null,
    enabled: true,
    hasKey: true,
    createdAt: 1,
  }
  const model = { id: 'm1', providerId: 'p1', remoteId: 'gpt', name: '模型' }

  async function configureModel(modelId = 'm1') {
    __setStoreApiForTest({
      providerList: (async () => [provider]) as never,
      modelList: (async () => [model]) as never,
    })
    await loadProviders()
    selectModel(modelId)
  }

  const rootNode: CompositionNode = {
    id: 'page',
    type: 'Page',
    children: [
      { id: 'md1', type: 'Markdown', content: 'x' },
      { id: 'chart1', type: 'Chart', spec: { schemaVersion: 1, kind: 'pie', data: [{ name: 'A', value: 1 }] } },
      { id: 'text1', type: 'Text', text: 't' },
      { id: 'html1', type: 'Html', content: '<p>x</p>' },
      { id: 'inner', type: 'Section', children: [{ id: 'nestedMd', type: 'Markdown', content: 'n' }, { id: 'chat1', type: 'Chat', title: 'ignore' }] } as CompositionNode,
    ],
  }

  it('renders readonly outside scope and history/readonly state inside non-live scope', async () => {
    const outside = render(<ComponentChat id="c1" title="只读块" />)
    expect(screen.getByText('只读块 · 只读')).toBeTruthy()
    outside.unmount()

    const historyCalls: Array<Record<string, unknown>> = []
    installTauriInvoke((cmd, args) => {
      if (cmd === 'component_history') {
        historyCalls.push(args ?? {})
        return Promise.resolve([
          { question: '旧问题', answer: '旧回答', versionId: 'v-old' },
          { question: '当前问题', answer: '当前回答', versionId: 'v-1' },
        ])
      }
      return Promise.resolve(undefined)
    })
    const doc = makeDoc()
    render(
      <ChatScope.Provider value={{ doc, root: rootNode, live: false }}>
        <ComponentChat id="c1" title="历史块" />
      </ChatScope.Provider>,
    )
    await waitFor(() => expect(screen.getByText('历史块')).toBeTruthy())
    expect(historyCalls[0]).toEqual({ artifactId: 'art-1', componentId: 'c1', versionId: 'v-1' })
    expect(screen.getByText('旧问题')).toBeTruthy()
    expect(screen.getByText('来自其他版本')).toBeTruthy()
    expect(screen.getByText('历史对话 · 只读')).toBeTruthy()
    expect(screen.queryByLabelText('在作品内提问')).toBeNull()
  })

  it('shows history load errors, and model-missing form is disabled', async () => {
    installTauriInvoke((cmd) => {
      if (cmd === 'component_history') return Promise.reject(new Error('加载失败'))
      return Promise.resolve(undefined)
    })
    await configureModel('missing-model')
    const view = render(
      <ChatScope.Provider value={{ doc: makeDoc(), root: rootNode, live: true }}>
        <ComponentChat id="c1" title="块" />
      </ChatScope.Provider>,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('未能加载对话记录'))
    const input = screen.getByLabelText('在作品内提问') as HTMLInputElement
    expect(input.placeholder).toBe('请先选择模型')
    expect((screen.getByRole('button', { name: '发送' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.change(input, { target: { value: '你好' } })
    expect((screen.getByRole('button', { name: '发送' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.submit(input.closest('form')!)
    // Cleanup unmount before history rejection active=false path (already settled).
    view.unmount()
  })

  it('asks component AI with read/update ids, appends history, notifies artifact change and handles errors', async () => {
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let askImpl: () => Promise<unknown> = () => Promise.resolve({ answer: '回答一', versionId: 'v-2' })
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'component_history') return Promise.resolve([])
      if (cmd === 'component_ask') return askImpl()
      if (cmd === 'chat_cancel') return Promise.resolve(undefined)
      return Promise.resolve(undefined)
    })
    await configureModel('m1')
    const user = userEvent.setup()
    const doc = makeDoc()
    const view = render(
      <ChatScope.Provider value={{ doc, root: rootNode, live: true }}>
        <ComponentChat id="c1" title="助手块" />
      </ChatScope.Provider>,
    )
    const input = screen.getByLabelText('在作品内提问') as HTMLInputElement
    await waitFor(() => expect(input.placeholder).toBe('在此提问或直接让 AI 修改本作品…'))
    const send = screen.getByRole('button', { name: '发送' }) as HTMLButtonElement
    expect(send.disabled).toBe(true)
    await user.type(input, '请修改图表')
    expect(send.disabled).toBe(false)
    await user.click(send)
    await waitFor(() => expect(screen.getByText('回答一')).toBeTruthy())
    const askCall = calls.find((c) => c.cmd === 'component_ask')
    expect(askCall).toBeTruthy()
    const askInput = (askCall!.args as { input: Record<string, unknown> }).input
    expect(askInput).toMatchObject({
      modelId: 'm1',
      artifactId: 'art-1',
      conversationId: 'conv-1',
      versionId: 'v-1',
      componentId: 'c1',
      prompt: '请修改图表',
      create: true,
      createParentId: 'page',
    })
    expect(askInput.read).toEqual(['md1', 'chart1', 'text1', 'html1', 'nestedMd'])
    expect(askInput.update).toEqual(['md1', 'chart1', 'text1', 'html1', 'nestedMd'])
    expect(screen.getByText('来自其他版本')).toBeTruthy()
    expect((input as HTMLInputElement).value).toBe('')
    expect(getState().lastArtifactEvent?.artifactId).toBe('art-1')
    expect(getState().lastArtifactEvent?.versionId).toBe('v-2')

    // result with null versionId uses doc constant version
    askImpl = () => Promise.resolve({ answer: '回答二', versionId: null })
    await user.type(screen.getByLabelText('在作品内提问'), '第二问')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByText('回答二')).toBeTruthy())
    const oldVersionLabels = screen.getAllByText('来自其他版本')
    expect(oldVersionLabels.length).toBe(1)

    // Error Error message
    askImpl = () => Promise.reject(new Error('后台错误'))
    await user.type(screen.getByLabelText('在作品内提问'), '错误问')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('后台错误'))

    // Error non-object -> fallback
    askImpl = () => Promise.reject('plain')
    await user.type(screen.getByLabelText('在作品内提问'), '错误问2')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('请求未完成'))
    view.unmount()
  })

  it('supports busy cancel button, cancel on unmount and empty submit guard', async () => {
    let resolveAsk!: (value: { answer: string; versionId: string | null }) => void
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'component_history') return Promise.resolve([])
      if (cmd === 'component_ask') {
        return new Promise((resolve) => {
          resolveAsk = resolve
        })
      }
      if (cmd === 'chat_cancel') return Promise.resolve(undefined)
      return Promise.resolve(undefined)
    })
    await configureModel('m1')
    const user = userEvent.setup()
    const view = render(
      <ChatScope.Provider value={{ doc: makeDoc(), root: rootNode, live: true }}>
        <ComponentChat id="c1" title="块" />
      </ChatScope.Provider>,
    )
    const input = screen.getByLabelText('在作品内提问')
    // whitespace-only prompt is blocked but not disabled? button disabled based trim
    await user.type(input, '   ')
    expect((screen.getByRole('button', { name: '发送' }) as HTMLButtonElement).disabled).toBe(true)
    await user.clear(input)
    await user.type(input, '长任务')
    await user.click(screen.getByRole('button', { name: '发送' }))
    const stop = await screen.findByRole('button', { name: '停止' })
    await user.click(stop)
    const cancelCalls = calls.filter((c) => c.cmd === 'chat_cancel')
    expect(cancelCalls.length).toBe(1)
    expect((cancelCalls[0].args as { requestId: string }).requestId).toBeTruthy()
    await act(async () => {
      resolveAsk({ answer: '完成', versionId: null })
    })
    await waitFor(() => expect(screen.getByText('完成')).toBeTruthy())

    // unmount while another ask is running triggers cleanup cancel
    await user.type(screen.getByLabelText('在作品内提问'), '再长任务')
    await user.click(screen.getByRole('button', { name: '发送' }))
    await screen.findByRole('button', { name: '停止' })
    const cancelsBefore = calls.filter((c) => c.cmd === 'chat_cancel').length
    view.unmount()
    expect(calls.filter((c) => c.cmd === 'chat_cancel').length).toBeGreaterThan(cancelsBefore)
    await act(async () => {
      resolveAsk({ answer: 'after-unmount', versionId: null })
      await Promise.resolve()
    })
  })
})

describe('DraftPreview', () => {
  it('renders valid draft via CompositionRenderer and invalid draft error', () => {
    const valid: CompositionSpec = {
      schemaVersion: 1,
      root: { id: 'p', type: 'Page', title: '草稿标题', children: [{ id: 't', type: 'Text', text: '草稿内容' }] },
    }
    const draft = {
      type: 'artifactDraft' as const,
      requestId: 'r1',
      artifactId: 'a1',
      seq: 2,
      title: '草稿作品',
      content: JSON.stringify(valid),
    }
    const { unmount } = render(<DraftPreview draft={draft} />)
    expect(screen.getByRole('status').textContent).toContain('草稿作品')
    expect(screen.getByText('编排中 · 草稿 2')).toBeTruthy()
    expect(screen.getByText('草稿内容')).toBeTruthy()
    unmount()
    render(<DraftPreview draft={{ ...draft, content: '{}' }} />)
    expect(screen.getByText(/校验失败|schemaVersion|unsupported/)).toBeTruthy()
  })
})

describe('EChartsRenderer and ChartDataTable', () => {
  const lineSpec: ChartSpec = {
    schemaVersion: 1,
    kind: 'line',
    title: '标题',
    subtitle: '副标题',
    categories: ['A', 'B'],
    series: [{ name: 'S', values: [1, null] }],
  }

  it('ChartDataTable renders all chart kinds and malformed array fallbacks', () => {
    const malformed = (spec: unknown) => render(<ChartDataTable spec={spec as ChartSpec} />)

    const line = render(<ChartDataTable spec={{ ...lineSpec, unit: '元' }} />)
    expect(line.container.textContent).toContain('1')
    expect(line.container.textContent).toContain('—')
    expect(line.container.textContent).toContain('(元)')
    line.unmount()

    const badLine = malformed({ schemaVersion: 1, kind: 'line', categories: null, series: null })
    expect(badLine.container.textContent).toContain('分类')
    badLine.unmount()

    const badValues = malformed({
      schemaVersion: 1,
      kind: 'line',
      categories: ['A'],
      series: [{ name: 'S', values: null }],
    })
    expect(badValues.container.textContent).toContain('—')
    badValues.unmount()

    const pie = render(
      <ChartDataTable
        spec={{
          schemaVersion: 1,
          kind: 'donut',
          unit: '个',
          data: [
            { name: 'A', value: 1 },
            { name: 'B', value: Number.NaN },
          ],
        }}
      />,
    )
    expect(pie.container.textContent).toContain('100.0%')
    expect(pie.container.textContent).toContain('—')
    pie.unmount()

    const badPie = malformed({ schemaVersion: 1, kind: 'pie', data: null })
    expect(badPie.container.textContent).toContain('项')
    badPie.unmount()

    const zeroPie = malformed({ schemaVersion: 1, kind: 'pie', data: [{ name: 'Z', value: 0 }] })
    expect(zeroPie.container.textContent).toContain('—')
    zeroPie.unmount()

    const scatter = render(
      <ChartDataTable
        spec={{
          schemaVersion: 1,
          kind: 'scatter',
          xAxisLabel: 'X轴',
          yAxisLabel: 'Y轴',
          series: [{ name: 'S', points: [[1, 2]] }],
        }}
      />,
    )
    expect(scatter.container.textContent).toContain('X轴')
    scatter.unmount()

    const badScatter = malformed({
      schemaVersion: 1,
      kind: 'scatter',
      series: [{ name: 'S', points: null }, { name: 'T', points: [null] }],
    })
    expect(badScatter.container.textContent).toContain('Y')
    expect(badScatter.container.textContent).toContain('—')
    badScatter.unmount()
    const badScatterSeries = malformed({ schemaVersion: 1, kind: 'scatter', series: null })
    expect(badScatterSeries.container.textContent).toContain('系列')
    badScatterSeries.unmount()

    const radar = render(
      <ChartDataTable
        spec={{
          schemaVersion: 1,
          kind: 'radar',
          indicators: [{ name: 'I', max: 10 }],
          series: [{ name: 'S', values: [5] }],
        }}
      />,
    )
    expect(radar.container.textContent).toContain('I（10）')
    radar.unmount()
    const badRadar = malformed({
      schemaVersion: 1,
      kind: 'radar',
      indicators: null,
      series: [{ name: 'S', values: null }],
    })
    expect(badRadar.container.textContent).toContain('维度')
    badRadar.unmount()
    const badRadarSeries = malformed({ schemaVersion: 1, kind: 'radar', indicators: [], series: null })
    expect(badRadarSeries.container.textContent).toContain('维度')
    badRadarSeries.unmount()

    const heat = render(
      <ChartDataTable
        spec={{
          schemaVersion: 1,
          kind: 'heatmap',
          xCategories: ['x'],
          yCategories: ['y'],
          values: [
            [0, 0, 7],
            [0, 0, 8],
          ],
        }}
      />,
    )
    expect(heat.container.textContent).toContain('7')
    heat.unmount()
    const badHeat = malformed({
      schemaVersion: 1,
      kind: 'heatmap',
      xCategories: null,
      yCategories: null,
      values: null,
    })
    expect(badHeat.container.textContent).toContain('Y / X')
    badHeat.unmount()
    const heatMissing = malformed({
      schemaVersion: 1,
      kind: 'heatmap',
      xCategories: ['x'],
      yCategories: ['y'],
      values: [[0, 0, null]],
    })
    expect(heatMissing.container.textContent).toContain('—')
    heatMissing.unmount()

    const unknown = malformed({ schemaVersion: 1, kind: 'unknown' })
    expect(unknown.container.textContent).toBe('')
    unknown.unmount()
  })

  it('renders figure header, headerSlot and toggles chart/table modes', async () => {
    const user = userEvent.setup()
    const origGetContext = HTMLCanvasElement.prototype.getContext
    const origClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    const origClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
    // Keep host size 0 so ECharts render effect exits early without canvas errors.
    const view = render(
      <EChartsRenderer spec={lineSpec} height={222} className="custom" headerSlot={<span>头部插槽</span>} />,
    )
    expect(screen.getByText('标题')).toBeTruthy()
    expect(screen.getByText('副标题')).toBeTruthy()
    expect(screen.getByText('头部插槽')).toBeTruthy()
    const host = screen.getByRole('img', { name: '标题' })
    expect(host.style.height).toBe('222px')
    const chartBtn = screen.getByRole('button', { name: '图表' })
    const tableBtn = screen.getByRole('button', { name: '数据表' })
    expect(chartBtn.getAttribute('aria-pressed')).toBe('true')
    await user.click(tableBtn)
    expect(tableBtn.getAttribute('aria-pressed')).toBe('true')
    expect(screen.getByText('分类')).toBeTruthy()
    await user.click(chartBtn)
    expect(chartBtn.getAttribute('aria-pressed')).toBe('true')
    expect(screen.getByRole('img', { name: '标题' })).toBeTruthy()
    view.unmount()

    // default aria-label and no title/subtitle render
    render(<EChartsRenderer spec={{ schemaVersion: 1, kind: 'pie', data: [{ name: 'A', value: 1 }] }} />)
    expect(screen.getByRole('img', { name: '数据图表' })).toBeTruthy()
    HTMLCanvasElement.prototype.getContext = origGetContext
    if (origClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', origClientWidth)
    if (origClientHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', origClientHeight)
  })

  it('initializes ECharts, reacts to theme mutations/media and ResizeObserver', async () => {
    const originalGetContext = HTMLCanvasElement.prototype.getContext
    const originalToDataURL = HTMLCanvasElement.prototype.toDataURL
    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    const originalClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
    const originalRO = globalThis.ResizeObserver
    const originalMM = window.matchMedia
    const originalMutationObserver = globalThis.MutationObserver
    const noop = () => {}
    const gradient = { addColorStop: noop }
    const fake2d = new Proxy(
      {
        canvas: null as unknown,
        measureText: (text: string) => ({ width: text.length * 6 }),
        createLinearGradient: () => gradient,
        createRadialGradient: () => gradient,
        createPattern: () => ({}),
        getImageData: () => ({ data: new Uint8ClampedArray(4) }),
        setLineDash: noop,
        save: noop,
        restore: noop,
        beginPath: noop,
        closePath: noop,
        moveTo: noop,
        lineTo: noop,
        arc: noop,
        rect: noop,
        fill: noop,
        stroke: noop,
        fillRect: noop,
        strokeRect: noop,
        clearRect: noop,
        fillText: noop,
        strokeText: noop,
        translate: noop,
        scale: noop,
        rotate: noop,
        setTransform: noop,
        transform: noop,
        clip: noop,
        drawImage: noop,
        putImageData: noop,
        isPointInPath: () => false,
      },
      {
        get(target, prop) {
          if (prop in target) return (target as Record<PropertyKey, unknown>)[prop]
          return noop
        },
        set(target, prop, value) {
          ;(target as Record<PropertyKey, unknown>)[prop] = value
          return true
        },
      },
    )
    HTMLCanvasElement.prototype.getContext = function getContext() {
      return fake2d as unknown as CanvasRenderingContext2D
    } as typeof HTMLCanvasElement.prototype.getContext
    HTMLCanvasElement.prototype.toDataURL = () => 'data:image/png;base64,AAAA'
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get() {
        return 480
      },
    })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
      configurable: true,
      get() {
        return 280
      },
    })
    let matchListener: (() => void) | null = null
    window.matchMedia = ((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: (_: string, cb: () => void) => {
        matchListener = cb
      },
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    })) as unknown as typeof window.matchMedia
    let roCallback: (() => void) | null = null
    class MockRO {
      constructor(cb: () => void) {
        roCallback = cb
      }
      observe() {}
      disconnect() {}
      unobserve() {}
    }
    // @ts-expect-error mock ResizeObserver
    globalThis.ResizeObserver = MockRO
    // Capture mutation callbacks so theme attribute changes are observable.
    let mutationCb: (() => void) | null = null
    class MockMutationObserver {
      constructor(cb: () => void) {
        mutationCb = cb
      }
      observe() {}
      disconnect() {}
      takeRecords() {
        return []
      }
    }
    // @ts-expect-error mock MutationObserver
    globalThis.MutationObserver = MockMutationObserver

    const view = render(<EChartsRenderer spec={lineSpec} />)
    await waitFor(() => expect(screen.getByRole('img', { name: '标题' })).toBeTruthy())
    // flush any pending chart operations
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30))
    })
    await act(async () => {
      mutationCb?.()
      matchListener?.()
    })
    await act(async () => {
      roCallback?.()
      await new Promise((resolve) => setTimeout(resolve, 60))
    })
    // trigger again to exercise disposed guard on resize rAF?
    view.unmount()
    await act(async () => {
      roCallback?.()
      mutationCb?.()
      matchListener?.()
      await new Promise((resolve) => setTimeout(resolve, 20))
    })

    // Heatmap tooltip valueFormatter branches (array null, array value, non-array)
    const heatSpec: ChartSpec = {
      schemaVersion: 1,
      kind: 'heatmap',
      title: '热力',
      xCategories: ['x'],
      yCategories: ['y'],
      values: [[0, 0, 5]],
    }
    const heatView = render(<EChartsRenderer spec={heatSpec} />)
    const heatHost = await waitFor(() => screen.getByRole('img', { name: '热力' }))
    await waitFor(() => expect(echarts.getInstanceByDom(heatHost)).toBeTruthy())
    const instance = echarts.getInstanceByDom(heatHost)
    const rawOption = instance?.getOption() as { tooltip?: unknown } | undefined
    const tooltipRaw = rawOption?.tooltip
    const tooltipObj = (Array.isArray(tooltipRaw) ? tooltipRaw[0] : tooltipRaw) as {
      valueFormatter?: (value: unknown) => string
    }
    expect(typeof tooltipObj?.valueFormatter).toBe('function')
    const formatter = tooltipObj.valueFormatter!
    expect(formatter([0, 0, null])).toBe('—')
    expect(formatter([0, 0, 5])).toBe('5')
    expect(formatter(5)).toBe('5')
    heatView.unmount()

    HTMLCanvasElement.prototype.getContext = originalGetContext
    HTMLCanvasElement.prototype.toDataURL = originalToDataURL
    if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
    else Reflect.deleteProperty(HTMLElement.prototype, 'clientWidth')
    if (originalClientHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalClientHeight)
    else Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
    globalThis.ResizeObserver = originalRO
    window.matchMedia = originalMM
    globalThis.MutationObserver = originalMutationObserver
  })

  it('shows render error alert, retries and switches to table, including string errors', async () => {
    const user = userEvent.setup()
    const originalGetContext = HTMLCanvasElement.prototype.getContext
    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    const originalClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
    const originalRO = globalThis.ResizeObserver
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get() {
        return 480
      },
    })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
      configurable: true,
      get() {
        return 280
      },
    })
    class MockRO {
      observe() {}
      disconnect() {}
      unobserve() {}
    }
    // @ts-expect-error mock ResizeObserver
    globalThis.ResizeObserver = MockRO
    try {
      HTMLCanvasElement.prototype.getContext = function getContext() {
        throw new Error('canvas boom')
      } as typeof HTMLCanvasElement.prototype.getContext
      const view = render(<EChartsRenderer spec={lineSpec} />)
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('图表画布渲染异常：canvas boom'))
      await user.click(screen.getByRole('button', { name: '重试渲染' }))
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('canvas boom'))
      await user.click(screen.getByRole('button', { name: '查看数据表' }))
      expect(screen.getByText('分类')).toBeTruthy()
      expect(screen.queryByRole('alert')).toBeNull()
      await user.click(screen.getByRole('button', { name: '图表' }))
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('canvas boom'))
      view.unmount()

      HTMLCanvasElement.prototype.getContext = function getContext() {
        throw 'string-boom'
      } as typeof HTMLCanvasElement.prototype.getContext
      render(<EChartsRenderer spec={lineSpec} />)
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('图表画布渲染异常：图表渲染失败'))
    } finally {
      HTMLCanvasElement.prototype.getContext = originalGetContext
      if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientWidth')
      if (originalClientHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalClientHeight)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
      globalThis.ResizeObserver = originalRO
    }
  })

  it('covers lazy ResizeObserver chart init, resize errors, cleanup cancel and missing matchMedia', async () => {
    const originalGetContext = HTMLCanvasElement.prototype.getContext
    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    const originalClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
    const originalRO = globalThis.ResizeObserver
    const originalMM = window.matchMedia
    const originalRaf = globalThis.requestAnimationFrame
    const originalCancelRaf = globalThis.cancelAnimationFrame
    let width = 0
    let height = 0
    const noop = () => {}
    const gradient = { addColorStop: noop }
    const fake2d = new Proxy(
      {
        canvas: null as unknown,
        measureText: (text: string) => ({ width: text.length * 6 }),
        createLinearGradient: () => gradient,
        createRadialGradient: () => gradient,
        createPattern: () => ({}),
        getImageData: () => ({ data: new Uint8ClampedArray(4) }),
        setLineDash: noop,
        save: noop,
        restore: noop,
        beginPath: noop,
        closePath: noop,
        moveTo: noop,
        lineTo: noop,
        arc: noop,
        rect: noop,
        fill: noop,
        stroke: noop,
        fillRect: noop,
        strokeRect: noop,
        clearRect: noop,
        fillText: noop,
        strokeText: noop,
        translate: noop,
        scale: noop,
        rotate: noop,
        setTransform: noop,
        transform: noop,
        clip: noop,
        drawImage: noop,
        putImageData: noop,
        isPointInPath: () => false,
      },
      {
        get(target, prop) {
          if (prop in target) return (target as Record<PropertyKey, unknown>)[prop]
          return noop
        },
        set(target, prop, value) {
          ;(target as Record<PropertyKey, unknown>)[prop] = value
          return true
        },
      },
    )
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get() {
        return width
      },
    })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
      configurable: true,
      get() {
        return height
      },
    })
    let roCallback: (() => void) | null = null
    class MockRO {
      constructor(cb: () => void) {
        roCallback = cb
      }
      observe() {}
      disconnect() {}
      unobserve() {}
    }
    // @ts-expect-error mock ResizeObserver
    globalThis.ResizeObserver = MockRO
    // @ts-expect-error force matchMedia missing branch
    window.matchMedia = undefined
    try {
      HTMLCanvasElement.prototype.getContext = function getContext() {
        return fake2d as unknown as CanvasRenderingContext2D
      } as typeof HTMLCanvasElement.prototype.getContext

      const first = render(<EChartsRenderer spec={lineSpec} />)
      await act(async () => {
        await Promise.resolve()
      })
      expect(screen.queryByRole('alert')).toBeNull()
      width = 480
      height = 280
      await act(async () => {
        roCallback?.()
        await new Promise((resolve) => setTimeout(resolve, 80))
      })
      expect(screen.queryByRole('alert')).toBeNull()
      first.unmount()

      // lazy init fails with non-Error string in resize rAF callback
      width = 0
      height = 0
      HTMLCanvasElement.prototype.getContext = function getContext() {
        throw 'string-resize-boom'
      } as typeof HTMLCanvasElement.prototype.getContext
      const second = render(<EChartsRenderer spec={lineSpec} />)
      width = 480
      height = 280
      await act(async () => {
        roCallback?.()
        await new Promise((resolve) => setTimeout(resolve, 80))
      })
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('图表渲染失败'))
      second.unmount()

      // cleanup cancels pending resize rAF
      width = 0
      height = 0
      let canceled = 0
      globalThis.requestAnimationFrame = (() => 12345) as typeof requestAnimationFrame
      globalThis.cancelAnimationFrame = (() => {
        canceled += 1
      }) as typeof cancelAnimationFrame
      const third = render(<EChartsRenderer spec={lineSpec} />)
      act(() => {
        roCallback?.()
      })
      third.unmount()
      expect(canceled).toBeGreaterThanOrEqual(1)
    } finally {
      HTMLCanvasElement.prototype.getContext = originalGetContext
      if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientWidth')
      if (originalClientHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalClientHeight)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
      globalThis.ResizeObserver = originalRO
      window.matchMedia = originalMM
      globalThis.requestAnimationFrame = originalRaf
      globalThis.cancelAnimationFrame = originalCancelRaf
    }
  })
})
