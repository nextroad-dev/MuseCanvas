import { afterEach, describe, expect, test } from 'bun:test'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { spyOn } from 'bun:test'
import { ProjectBoardView } from '@/features/projects/board'
import {
  buildBrandAppliedContent,
  ProjectBrandPanel,
} from '@/features/projects/brand'
import {
  DependencyImpactPanel,
  resolveImpactVersionPair,
} from '@/features/projects/impact'
import { ProjectTransferPanel } from '@/features/projects/transfer'
import {
  ProjectWorkflowPanel,
  serializeWorkflowParams,
  serializeWorkflowSteps,
  validateWorkflowDraft,
} from '@/features/projects/workflow'
import { api } from '@/lib/backend'
import type {
  ArtifactDocument,
  ArtifactType,
  DependencyImpactPreview,
  LibraryArtifactItem,
  ProjectAssetBinding,
  ProjectBoardState,
  ProjectBrandProfile,
  ProjectTransferManifest,
  ProjectWorkflow,
  WorkflowRunState,
} from '@/lib/contract'

const spies: Array<{ mockRestore: () => void }> = []

function track<T extends { mockRestore: () => void }>(spy: T): T {
  spies.push(spy)
  return spy
}

afterEach(() => {
  while (spies.length > 0) spies.pop()?.mockRestore()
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

async function waitUntil(check: () => boolean, timeout = 4000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 5))
    })
  }
  throw new Error('Timed out waiting for condition')
}

async function flush() {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0))
  })
}

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art1',
    conversationId: 'c1',
    type: 'html',
    title: '作品一',
    versionId: 'v1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'assistant',
    messageId: null,
    language: null,
    content: '<html><head></head><body><h1>标题</h1></body></html>',
    sha256: 'hash',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1,
    ...overrides,
  }
}

function makeArtifactItem(overrides: Partial<LibraryArtifactItem> = {}): LibraryArtifactItem {
  return {
    artifactId: 'art1',
    conversationId: 'c1',
    conversationTitle: '会话一',
    projectId: 'p1',
    projectName: '项目一',
    type: 'html',
    title: '作品一',
    currentVersionId: 'v1',
    versionCount: 2,
    updatedAt: 1,
    copiedFromArtifactId: null,
    copiedFromVersionId: null,
    ...overrides,
  }
}

function makeBinding(id: string, displayName: string, originalName: string): ProjectAssetBinding {
  return {
    projectId: 'p1',
    asset: {
      id,
      sha256: `sha-${id}`,
      originalName,
      kind: 'image',
      mime: 'image/png',
      sizeBytes: 10,
      parseStatus: 'parsed',
      parseError: null,
      meta: null,
      refCount: 1,
      confirmed: true,
      createdAt: 1,
      updatedAt: 1,
    },
    displayName,
    selectedSlice: null,
    selectedForContext: false,
    addedAt: 1,
  }
}

function makeBoard(overrides: Partial<ProjectBoardState> = {}): ProjectBoardState {
  return {
    projectId: 'p1',
    nodes: [],
    edges: [],
    transform: { x: 0, y: 0, scale: 1 },
    ...overrides,
  }
}

function makeWorkflow(overrides: Partial<ProjectWorkflow> = {}): ProjectWorkflow {
  return {
    id: 'wf1',
    projectId: 'p1',
    name: '发布流程',
    steps: [
      { id: 's1', title: '生成 {{topic}}', toolName: 'artifact.create' },
      { id: 's2', title: '整理', toolName: null },
    ],
    params: [
      { key: 'topic', label: '主题', required: true, defaultValue: 'AI' },
      { key: 'extra', label: '额外', required: false, defaultValue: null },
    ],
    createdAt: 1,
    updatedAt: 2,
    ...overrides,
  }
}

function makeRunState(overrides: Partial<WorkflowRunState> = {}): WorkflowRunState {
  return {
    runId: 'run1',
    workflowId: 'wf1',
    status: 'paused',
    completedStepIds: ['s1'],
    outputs: {},
    ...overrides,
  }
}

function makeManifest(overrides: Partial<ProjectTransferManifest> = {}): ProjectTransferManifest {
  return {
    schemaVersion: 2,
    projectId: 'p1',
    projectName: '项目一',
    checksums: { 'manifest.json': 'a', 'blobs/x': 'b' },
    counts: { conversations: 1 },
    excludedCategories: ['credentials'],
    ...overrides,
  }
}

describe('ProjectBoardView', () => {
  test('loads board, renders edges including dangling edge, toggles selection and previews/authorizes AI selection', async () => {
    const user = userEvent.setup()
    const loaded = makeBoard({
      nodes: [
        { id: 'n1', kind: 'note', label: '便签一', x: 10, y: 10, width: 100, height: 50 },
        { id: 'n2', kind: 'asset', label: '素材二', x: 200, y: 200, width: 100, height: 50 },
      ],
      edges: [
        { id: 'e1', fromId: 'n1', toId: 'n2', label: '关联' },
        { id: 'e2', fromId: 'n1', toId: 'missing' },
        { id: 'e3', fromId: 'missing', toId: 'n2' },
      ],
    })
    track(spyOn(api, 'projectBoardGet').mockResolvedValue(loaded))
    const previewPayload = {
      projectId: 'p1',
      selection: ['n1', 'n2'],
      previewItems: loaded.nodes,
      consentRequired: true,
    }
    track(spyOn(api, 'projectBoardBuildAiPreview').mockResolvedValue(previewPayload))
    const sent: Array<typeof previewPayload> = []
    const { rerender } = render(
      <ProjectBoardView projectId="p1" onSendSelectionToAi={(payload) => sent.push(payload)} />,
    )
    await waitUntil(() =>
      screen.queryByText('项目自由画布 · 2 节点 · 3 连线 · 缩放 100%') !== null,
    )
    expect(screen.getByText('便签一')).toBeTruthy()
    expect(screen.getByText('素材 (200,200)')).toBeTruthy()
    expect(screen.getByText('便签 (10,10)')).toBeTruthy()

    const n1Button = screen.getByText('便签一').closest('button')!
    await user.click(n1Button)
    expect((screen.getByRole('button', { name: /预览所选 \(1\)/ }) as HTMLButtonElement).disabled).toBe(false)
    await user.click(n1Button)
    expect((screen.getByRole('button', { name: /预览所选 \(0\)/ }) as HTMLButtonElement).disabled).toBe(true)

    await user.click(n1Button)
    const n2Button = screen.getByText('素材二').closest('button')!
    await user.click(n2Button)
    await user.click(screen.getByRole('button', { name: /预览所选 \(2\) 交 AI/ }))
    await waitUntil(() =>
      screen.queryByText('已预览框选的 2 项内容，确认授权后仅发送选中项。') !== null,
    )
    expect(api.projectBoardBuildAiPreview).toHaveBeenCalledWith('p1', ['n1', 'n2'])
    await user.click(screen.getByRole('button', { name: /授权发送/ }))
    expect(sent).toHaveLength(1)
    expect(sent[0]?.previewItems.length).toBe(2)

    // Without callback, preview banner renders but authorization button does not.
    rerender(<ProjectBoardView projectId="p1" />)
    await waitUntil(() =>
      screen.queryByText('项目自由画布 · 2 节点 · 3 连线 · 缩放 100%') !== null,
    )
    expect(screen.queryByRole('button', { name: /授权发送/ })).toBeNull()
  })

  test('handles load errors (Error/non-Error), stale load responses and stale preview success/error', async () => {
    const user = userEvent.setup()
    let rejectLoad: ((reason: unknown) => void) | undefined
    const pending = new Promise<ProjectBoardState>((_res, rej) => {
      rejectLoad = rej
    })
    const firstGet = track(
      spyOn(api, 'projectBoardGet').mockImplementation(async () => pending),
    )
    const { rerender, unmount } = render(<ProjectBoardView projectId="p1" />)
    const second = deferred<ProjectBoardState>()
    firstGet.mockImplementation(async (projectId) =>
      projectId === 'p1' ? pending : second.promise,
    )
    rerender(<ProjectBoardView projectId="p2" />)
    // Resolve stale p1 request with a mismatched projectId -> ignored.
    await act(async () => {
      rejectLoad?.(new Error('stale error'))
    })
    expect(screen.queryByText('stale error')).toBeNull()
    await act(async () => {
      second.resolve(makeBoard({ projectId: 'other' }))
    })
    await flush()

    // Non-Error rejection fallback.
    firstGet.mockRejectedValue('raw-load-error')
    rerender(<ProjectBoardView projectId="p3" />)
    await waitUntil(() => screen.queryByText('加载项目画布失败') !== null)
    unmount()

    // Error instance load rejection.
    const errGet = track(spyOn(api, 'projectBoardGet').mockRejectedValue(new Error('画布读取失败')))
    const errView = render(<ProjectBoardView projectId="p4" />)
    await waitUntil(() => screen.queryByText('画布读取失败') !== null)
    errGet.mockRestore()
    errView.unmount()

    // Preview error branches and stale responses.
    const board = makeBoard({
      projectId: 'p5',
      nodes: [{ id: 'n1', kind: 'note', label: '便签', x: 0, y: 0, width: 50, height: 50 }],
    })
    track(spyOn(api, 'projectBoardGet').mockResolvedValue(board))
    const preview = track(
      spyOn(api, 'projectBoardBuildAiPreview').mockRejectedValue(new Error('预览生成失败')),
    )
    const previewView = render(<ProjectBoardView projectId="p5" />)
    await waitUntil(() => screen.queryByText('便签') !== null)
    const node = screen.getByText('便签').closest('button')!
    fireEvent.click(node)
    await user.click(screen.getByRole('button', { name: /预览所选 \(1\) 交 AI/ }))
    await waitUntil(() => screen.queryByText('预览生成失败') !== null)
    preview.mockRejectedValue('raw-preview-error')
    await user.click(screen.getByRole('button', { name: /预览所选 \(1\) 交 AI/ }))
    await waitUntil(() => screen.queryByText('生成画布交 AI 预览失败') !== null)

    // Stale preview success when selection changes, and stale error after project switch.
    const slowPreview = deferred<{
      projectId: string
      selection: string[]
      previewItems: ProjectBoardState['nodes']
      consentRequired: boolean
    }>()
    preview.mockImplementationOnce(() => slowPreview.promise)
    await user.click(screen.getByRole('button', { name: /预览所选 \(1\) 交 AI/ }))
    const secondPreview = deferred<{
      projectId: string
      selection: string[]
      previewItems: ProjectBoardState['nodes']
      consentRequired: boolean
    }>()
    preview.mockImplementationOnce(() => secondPreview.promise)
    await user.click(screen.getByRole('button', { name: /预览所选 \(1\) 交 AI/ }))
    await act(async () => {
      slowPreview.resolve({ projectId: 'p5', selection: ['n1'], previewItems: board.nodes, consentRequired: true })
    })
    expect(screen.queryByText(/已预览框选的/)).toBeNull()

    const slowError = deferred<never>()
    preview.mockImplementationOnce(() => slowError.promise)
    await user.click(screen.getByRole('button', { name: /预览所选 \(1\) 交 AI/ }))
    previewView.rerender(<ProjectBoardView projectId="p6" />)
    await act(async () => {
      slowError.reject(new Error('stale preview fail'))
    })
    expect(screen.queryByText('stale preview fail')).toBeNull()
  })

  test('adds note/asset nodes, zooms, pans, connects edges, and handles save responses/errors/stale project', async () => {
    const user = userEvent.setup()
    const getSpy = track(spyOn(api, 'projectBoardGet').mockImplementation(async (projectId) => makeBoard({ projectId })))
    const saveSpy = track(
      spyOn(api, 'projectBoardSave').mockImplementation(async (board) => board),
    )
    const { rerender } = render(<ProjectBoardView projectId="p1" />)
    await waitUntil(() => screen.queryByText(/项目自由画布 · 0 节点/) !== null)
    expect(screen.getByText('拖拽框选节点，或点击上方添加便签、素材与连线。')).toBeTruthy()

    await user.click(screen.getByRole('button', { name: /添加便签/ }))
    await waitUntil(() => screen.queryByText('便签 1') !== null)
    await user.click(screen.getByRole('button', { name: /添加素材/ }))
    await waitUntil(() => screen.queryByText('素材卡片 2') !== null)
    expect(saveSpy).toHaveBeenCalled()

    await user.click(screen.getByRole('button', { name: '放大' }))
    await flush()
    expect(screen.getByText(/缩放 115%/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '缩小' }))
    await flush()
    expect(screen.getByText(/缩放 100%/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '平移' }))
    await flush()

    // Zoom clamps to max 2 and min 0.5.
    saveSpy.mockImplementation(async (board) => board)
    const high = makeBoard({
      projectId: 'p1high',
      transform: { x: 0, y: 0, scale: 1.95 },
    })
    getSpy.mockResolvedValue(high)
    rerender(<ProjectBoardView projectId="p1high" />)
    await waitUntil(() => screen.queryByText(/缩放 195%/) !== null)
    // id mismatch guard in persist: board projectId doesn't match projectId prop? keep matching after load.
    await flush()

    // Save error branches.
    saveSpy.mockRejectedValueOnce(new Error('保存冲突'))
    await user.click(screen.getByRole('button', { name: /添加便签/ }))
    await waitUntil(() => screen.queryByText('保存冲突') !== null)
    saveSpy.mockRejectedValueOnce('raw-save-error')
    await user.click(screen.getByRole('button', { name: /添加便签/ }))
    await waitUntil(() => screen.queryByText('保存项目画布失败') !== null)

    // Save response with mismatched projectId is ignored.
    const saveDeferred = deferred<ProjectBoardState>()
    saveSpy.mockImplementationOnce(() => saveDeferred.promise)
    await user.click(screen.getByRole('button', { name: /添加便签/ }))
    await act(async () => {
      saveDeferred.resolve(makeBoard({ projectId: 'other' }))
    })
    await flush()

    // Project switch during an in-flight save ignores the response and suppresses stale errors.
    const hangSave = deferred<ProjectBoardState>()
    saveSpy.mockImplementationOnce(() => hangSave.promise)
    await user.click(screen.getByRole('button', { name: /添加便签/ }))
    rerender(<ProjectBoardView projectId="p2" />)
    await waitUntil(() => screen.queryByText(/项目自由画布 · 0 节点/) !== null)
    await act(async () => {
      hangSave.resolve(makeBoard({ projectId: 'p1' }))
    })
    await flush()

    const hangError = deferred<ProjectBoardState>()
    saveSpy.mockImplementationOnce(() => hangError.promise)
    await user.click(screen.getByRole('button', { name: /添加便签/ }))
    rerender(<ProjectBoardView projectId="p3" />)
    await waitUntil(() => screen.queryByText(/项目自由画布 · 0 节点/) !== null)
    await act(async () => {
      hangError.reject(new Error('stale save error'))
    })
    await flush()
    expect(screen.queryByText('stale save error')).toBeNull()
  })

  test('connect mode creates edges, handles self/cancel and toggles; marquee selects overlapping nodes', async () => {
    const user = userEvent.setup()
    const loaded = makeBoard({
      nodes: [
        { id: 'n1', kind: 'note', label: '甲', x: 10, y: 10, width: 100, height: 50 },
        { id: 'n2', kind: 'asset', label: '乙', x: 200, y: 200, width: 100, height: 50 },
      ],
    })
    track(spyOn(api, 'projectBoardGet').mockResolvedValue(loaded))
    const saveSpy = track(
      spyOn(api, 'projectBoardSave').mockImplementation(async (board) => board),
    )
    render(<ProjectBoardView projectId="p1" />)
    await waitUntil(() => screen.queryByText('甲') !== null)

    const connectBtn = screen.getByRole('button', { name: '连线' })
    await user.click(connectBtn)
    expect(screen.getByRole('button', { name: '连线模式 (开)' })).toBeTruthy()
    const nodeA = screen.getByText('甲').closest('button')!
    const nodeB = screen.getByText('乙').closest('button')!
    await user.click(nodeA)
    expect(screen.getByRole('button', { name: '请点目标节点…' })).toBeTruthy()
    // Clicking same source cancels connectFrom.
    await user.click(nodeA)
    expect(screen.getByRole('button', { name: '连线模式 (开)' })).toBeTruthy()
    await user.click(nodeA)
    await user.click(nodeB)
    await flush()
    expect(saveSpy).toHaveBeenCalled()
    expect(screen.getByText(/1 连线/)).toBeTruthy()
    // Toggle connect off.
    await user.click(screen.getByRole('button', { name: '连线模式 (开)' }))
    expect(screen.getByRole('button', { name: '连线' })).toBeTruthy()

    // Canvas marquee interactions.
    const canvas = screen.getByLabelText('世界坐标画布区域')
    fireEvent.mouseMove(canvas, { clientX: 1, clientY: 1 })
    fireEvent.mouseUp(canvas)
    fireEvent.mouseDown(canvas, { clientX: 0, clientY: 0 })
    fireEvent.mouseMove(canvas, { clientX: 150, clientY: 100 })
    expect(document.querySelector('.border-border-focus')).toBeTruthy()
    fireEvent.mouseUp(canvas)
    expect((screen.getByRole('button', { name: /预览所选 \(1\) 交 AI/ }) as HTMLButtonElement).disabled).toBe(false)

    // Tiny marquee under threshold does not change selection.
    fireEvent.mouseDown(canvas, { clientX: 0, clientY: 0 })
    fireEvent.mouseMove(canvas, { clientX: 2, clientY: 2 })
    fireEvent.mouseUp(canvas)
    // Mouse down on node (not canvas) is ignored by canvas handler.
    fireEvent.mouseDown(nodeA, { clientX: 5, clientY: 5 })
    expect(screen.getByText(/预览所选 \(1\) 交 AI/)).toBeTruthy()
  })

  test('clamps zoom and handles persist early guard via project switch races', async () => {
    const user = userEvent.setup()
    track(spyOn(api, 'projectBoardGet').mockResolvedValue(
      makeBoard({ projectId: 'pz', transform: { x: 0, y: 0, scale: 1.95 } }),
    ))
    const saves: ProjectBoardState[] = []
    track(spyOn(api, 'projectBoardSave').mockImplementation(async (board) => {
      saves.push(board)
      return board
    }))
    render(<ProjectBoardView projectId="pz" />)
    await waitUntil(() => screen.queryByText(/缩放 195%/) !== null)
    await user.click(screen.getByRole('button', { name: '放大' }))
    await waitUntil(() => screen.queryByText(/缩放 200%/) !== null)
    expect(saves[saves.length - 1]?.transform.scale).toBe(2)
    await user.click(screen.getByRole('button', { name: '缩小' }))
    await flush()
  })
})

describe('buildBrandAppliedContent', () => {
  test('applies HTML brand CSS with and without head, strips prior style, filters unsafe values', () => {
    const withHead = buildBrandAppliedContent(
      '<html><head><style data-brand-profile="true">old</style></head><body><h1>活动</h1></body></html>',
      'html',
      { primary: ' #1E3A8A ' },
      [' Inter ', 'Bad;Font', '   ', 'Noto Sans SC'],
      ['logo-1'],
    )
    expect(withHead.appliedContent.match(/data-brand-profile="true"/g)?.length).toBe(1)
    expect(withHead.appliedContent).toContain('--brand-primary:#1E3A8A;')
    expect(withHead.appliedContent).toContain('Inter, BadFont, Noto Sans SC')
    expect(withHead.summaryLines).toEqual([
      '主题主色 -> #1E3A8A',
      '字体栈 -> Inter, BadFont, Noto Sans SC',
      '绑定品牌资源 -> 1 项',
    ])
    expect(withHead.beforeSnippet.length).toBeLessThanOrEqual(140)
    expect(withHead.afterSnippet.length).toBeLessThanOrEqual(180)

    const noHead = buildBrandAppliedContent(
      '<div>无头</div>',
      'html',
      { primary: 'not-a-hex' },
      [';;;'],
      [],
    )
    expect(noHead.appliedContent.startsWith('<style data-brand-profile="true">')).toBe(true)
    expect(noHead.appliedContent).toContain('--brand-font:Google Sans, Noto Sans SC, sans-serif;')
    expect(noHead.summaryLines).toEqual([])

    const noFontsWithHead = buildBrandAppliedContent(
      '<html><head></head><body>x</body></html>',
      'html',
      { primary: 123 },
      [],
      [],
    )
    expect(noFontsWithHead.appliedContent).toContain('--brand-font:Google Sans, Noto Sans SC, sans-serif;')
  })

  test('applies composition v2 theme updates and falls back on invalid JSON', () => {
    const v2 = buildBrandAppliedContent(
      JSON.stringify({ schemaVersion: 2, theme: { accent: '#000', font: 'sans', mode: 'dark' }, layout: {} }),
      'composition',
      { primary: '#1E3A8A' },
      ['Source Serif'],
      [],
    )
    const parsed = JSON.parse(v2.appliedContent) as { theme: { accent: string; font: string; mode: string } }
    expect(parsed.theme).toEqual({ accent: '#1E3A8A', font: 'serif', mode: 'dark' })
    expect(v2.beforeSnippet).toContain('#000')
    expect(v2.afterSnippet).toContain('#1E3A8A')

    const v2NoTheme = buildBrandAppliedContent(
      JSON.stringify({ schemaVersion: 2 }),
      'composition',
      {},
      ['Inter'],
      [],
    )
    const parsedNoTheme = JSON.parse(v2NoTheme.appliedContent) as { theme: { font: string } }
    expect(parsedNoTheme.theme).toEqual({ font: 'sans' })
    expect(v2NoTheme.beforeSnippet).toBe('{}')

    const invalid = buildBrandAppliedContent('{bad', 'composition', { primary: '#fff' }, [], [])
    expect(invalid.appliedContent).toBe('{bad')
    expect(invalid.summaryLines).toEqual(['主题主色 -> #fff'])
  })

  test('applies composition v1 accent tones recursively and handles missing root/children', () => {
    const v1 = buildBrandAppliedContent(
      JSON.stringify({
        schemaVersion: 1,
        root: {
          id: 'r',
          type: 'Page',
          children: [
            { type: 'Text', text: '标题' },
            null,
            { type: 'Page', children: [{ type: 'Text', text: '嵌套' }, { type: 'Frame', children: [] }] },
          ],
        },
      }),
      'composition',
      { primary: '#1E3A8A' },
      [],
      [],
    )
    const parsed = JSON.parse(v1.appliedContent) as {
      root: { children: Array<null | { tone?: string; children?: Array<{ tone?: string } | { tone?: string }> }> }
    }
    expect(parsed.root.children[0]?.tone).toBe('accent')
    expect(parsed.root.children[2]?.children?.[0]?.tone).toBe('accent')
    expect(v1.afterSnippet).toContain('"tone": "accent"')

    const noRoot = buildBrandAppliedContent(
      JSON.stringify({ schemaVersion: 1 }),
      'composition',
      {},
      [],
      [],
    )
    expect(JSON.parse(noRoot.appliedContent)).toEqual({ schemaVersion: 1 })
  })

  test('applies slides brand fields with/without primary and catches invalid JSON', () => {
    const slides = buildBrandAppliedContent(
      JSON.stringify({ theme: 'editorial', pages: [] }),
      'slides',
      { primary: '#1E3A8A' },
      ['Inter'],
      [],
    )
    const parsed = JSON.parse(slides.appliedContent) as {
      theme: string
      brandPalette: { primary?: string }
      brandFonts: string[]
    }
    expect(parsed.theme).toBe('contrast')
    expect(parsed.brandPalette).toEqual({ primary: '#1E3A8A' })
    expect(parsed.brandFonts).toEqual(['Inter'])
    expect(slides.beforeSnippet).toBe('theme: editorial')
    expect(slides.afterSnippet).toBe('theme: contrast · fonts: Inter')

    const defaultSlides = buildBrandAppliedContent(
      JSON.stringify({ pages: [] }),
      'slides',
      {},
      [],
      [],
    )
    const parsedDefault = JSON.parse(defaultSlides.appliedContent) as {
      theme: string
      brandPalette: Record<string, unknown>
      brandFonts: string[]
    }
    expect(parsedDefault.theme).toBe('editorial')
    expect(parsedDefault.brandPalette).toEqual({})
    expect(parsedDefault.brandFonts).toEqual([])

    const broken = buildBrandAppliedContent('not-json', 'slides', { primary: '#fff' }, [], [])
    expect(broken.appliedContent).toBe('not-json')
    expect(broken.afterSnippet).toBe('not-json')
  })

  test('returns unchanged content for unsupported artifact types', () => {
    const result = buildBrandAppliedContent('chart', 'chart', { primary: '#fff' }, [], [])
    expect(result.appliedContent).toBe('chart')
    expect(result.beforeSnippet).toBe('chart')
    expect(result.summaryLines).toContain('主题主色 -> #fff')
  })
})

describe('ProjectBrandPanel', () => {
  const profile: ProjectBrandProfile = {
    projectId: 'p1',
    palette: { primary: '#1E3A8A', secondary: '#fff' },
    fontRefs: ['Inter', 'Noto Sans SC'],
    assetIds: ['a1'],
    updatedAt: 1,
  }
  const assets = [
    makeBinding('a1', '标志', 'logo.png'),
    makeBinding('a2', '', 'template.pdf'),
  ]
  const art1 = makeArtifactItem({ artifactId: 'art1', title: '作品一', versionCount: 2 })
  const art2 = makeArtifactItem({ artifactId: 'art2', title: '作品二', type: 'slides', versionCount: 4 })

  test('loads profile/assets/artifacts, edits inputs, toggles bindings, previews diff and applies to artifact', async () => {
    const user = userEvent.setup()
    track(spyOn(api, 'projectBrandGet').mockResolvedValue(profile))
    track(spyOn(api, 'projectListAssets').mockResolvedValue(assets))
    const listArtifacts = track(
      spyOn(api, 'libraryListArtifacts').mockResolvedValue({ items: [art1, art2], total: 2, hasMore: false }),
    )
    const doc = makeDoc({ id: 'art1', versionId: 'v1', content: '<html><head></head><body>原稿</body></html>' })
    const readSpy = track(spyOn(api, 'artifactRead').mockResolvedValue(doc))
    const previewDiff = track(
      spyOn(api, 'projectBrandPreviewDiff').mockResolvedValue({
        projectId: 'p1',
        changes: ['主色更新', '字体栈更新'],
        fontFallbacks: ['缺失字体替换为默认字体'],
      }),
    )
    const savedProfile: ProjectBrandProfile = { ...profile, palette: { primary: '#111111' }, updatedAt: 5 }
    const saveSpy = track(spyOn(api, 'projectBrandSave').mockResolvedValue(savedProfile))
    const updatedDoc = makeDoc({ id: 'art1', versionId: 'v2', versionNumber: 2, title: '新作品' })
    const updateSpy = track(spyOn(api, 'artifactUpdate').mockResolvedValue(updatedDoc))

    render(<ProjectBrandPanel projectId="p1" projectName="品牌甲" />)
    await waitUntil(() => screen.queryByText('品牌规范 · 品牌甲') !== null)
    await waitUntil(() => (screen.getByLabelText('品牌主色值') as HTMLInputElement).value === '#1E3A8A')
    expect((screen.getByLabelText('品牌字体栈（逗号分隔）') as HTMLInputElement).value).toBe('Inter, Noto Sans SC')
    expect((screen.getByRole('checkbox', { name: '标志' }) as HTMLInputElement).checked).toBe(true)
    expect((screen.getByRole('checkbox', { name: 'template.pdf' }) as HTMLInputElement).checked).toBe(false)
    expect((screen.getByLabelText('品牌应用目标作品') as HTMLSelectElement).value).toBe('art1')
    expect(screen.getByRole('option', { name: '作品一（html · v2）' })).toBeTruthy()

    // Toggle asset bindings on/off.
    await user.click(screen.getByRole('checkbox', { name: 'template.pdf' }))
    await user.click(screen.getByRole('checkbox', { name: '标志' }))
    await user.click(screen.getByRole('checkbox', { name: '标志' }))

    // Edit inputs and switch artifact resets previous preview.
    fireEvent.change(screen.getByLabelText('品牌主色值'), { target: { value: '#111111' } })
    fireEvent.change(screen.getByLabelText('品牌字体栈（逗号分隔）'), {
      target: { value: 'Inter, Source Serif' },
    })
    await user.selectOptions(screen.getByLabelText('品牌应用目标作品'), 'art2')
    expect((screen.getByLabelText('品牌应用目标作品') as HTMLSelectElement).value).toBe('art2')
    await user.selectOptions(screen.getByLabelText('品牌应用目标作品'), 'art1')

    // Save profile.
    const saveDeferred = deferred<ProjectBrandProfile>()
    saveSpy.mockImplementationOnce(() => saveDeferred.promise)
    await user.click(screen.getByRole('button', { name: '保存品牌规范' }))
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      saveDeferred.resolve(savedProfile)
    })
    await waitUntil(() =>
      screen.queryByText('项目品牌规范已保存，引用中的品牌资源已受防误删保护') !== null,
    )
    expect(saveSpy).toHaveBeenCalledWith(
      'p1',
      { secondary: '#fff', primary: '#111111' },
      ['Inter', 'Source Serif'],
      ['a2', 'a1'],
    )

    // Preview diff for selected artifact.
    const previewDeferred = deferred<{ projectId: string; changes: string[]; fontFallbacks: string[] }>()
    previewDiff.mockImplementationOnce(() => previewDeferred.promise)
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await act(async () => {
      previewDeferred.resolve({
        projectId: 'p1',
        changes: ['主色更新', '字体栈更新'],
        fontFallbacks: ['缺失字体替换为默认字体'],
      })
    })
    await waitUntil(() => screen.queryByText('应用视觉差异预览') !== null)
    expect(screen.getByText('主色更新')).toBeTruthy()
    expect(screen.getByText('缺字体替代提示：缺失字体替换为默认字体')).toBeTruthy()
    expect(screen.getByText('应用前')).toBeTruthy()
    expect(screen.getByText('应用后预览')).toBeTruthy()
    expect(previewDiff).toHaveBeenCalledWith('p1', { primary: '#111111' }, ['Inter', 'Source Serif'], ['a2', 'a1'])
    expect(readSpy).toHaveBeenCalledWith('art1')
    expect(screen.getByText('应用前')).toBeTruthy()

    // Apply to artifact; deferred update shows applying state.
    const updateDeferred = deferred<ArtifactDocument>()
    updateSpy.mockImplementationOnce(() => updateDeferred.promise)
    await user.click(screen.getByRole('button', { name: '应用品牌到所选作品' }))
    await waitUntil(() => screen.queryByRole('button', { name: '应用中…' }) !== null)
    expect(screen.getByRole('button', { name: '应用中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      updateDeferred.resolve(updatedDoc)
    })
    await waitUntil(() =>
      screen.queryByText('已将品牌规范应用到「新作品」并生成新版本 v2') !== null,
    )
    expect(updateSpy).toHaveBeenCalledWith(
      'art1',
      'v1',
      expect.stringContaining('data-brand-profile="true"'),
      '作品一',
      '应用项目「品牌甲」品牌规范',
    )
    expect(listArtifacts.mock.calls.length).toBeGreaterThan(1)

    // Second preview/apply with refresh failure is caught silently.
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('应用视觉差异预览') !== null)
    listArtifacts.mockRejectedValueOnce(new Error('list refresh failed'))
    readSpy.mockResolvedValue(makeDoc({ id: 'art1', versionId: 'v1' }))
    updateSpy.mockResolvedValueOnce(makeDoc({ id: 'art1', versionId: 'v3', versionNumber: 3, title: '第三版' }))
    await user.click(screen.getByRole('button', { name: '应用品牌到所选作品' }))
    await waitUntil(() =>
      screen.queryByText('已将品牌规范应用到「第三版」并生成新版本 v3') !== null,
    )
    await flush()
  })

  test('loads array artifact result and handles load failures, blank primary, and asset fallbacks', async () => {
    const user = userEvent.setup()
    const getSpy = track(spyOn(api, 'projectBrandGet').mockResolvedValue({
      ...profile,
      palette: { primary: 42 },
      fontRefs: [],
      assetIds: [],
    }))
    track(spyOn(api, 'projectListAssets').mockRejectedValue(new Error('assets fail')))
    const listSpy = track(
      spyOn(api, 'libraryListArtifacts').mockResolvedValue([art1] as unknown as Awaited<ReturnType<typeof api.libraryListArtifacts>>),
    )
    const { rerender } = render(<ProjectBrandPanel projectId="p1" projectName="品牌甲" />)
    await waitUntil(() => screen.queryByText('作品一（html · v2）') !== null)
    expect((screen.getByLabelText('品牌主色值') as HTMLInputElement).value).toBe('')
    expect((screen.getByLabelText('品牌字体栈（逗号分隔）') as HTMLInputElement).value).toBe('')

    // Preview without selected artifact (artifacts empty) clears visual diff.
    listSpy.mockResolvedValue({ items: [], total: 0, hasMore: false })
    track(spyOn(api, 'projectBrandPreviewDiff').mockResolvedValue({
      projectId: 'p1',
      changes: ['无作品变更'],
      fontFallbacks: [],
    }))
    rerender(<ProjectBrandPanel projectId="p2" projectName="品牌乙" />)
    getSpy.mockResolvedValue({ ...profile, projectId: 'p2', palette: {}, fontRefs: [], assetIds: [] })
    await waitUntil(() => screen.queryByText('作品一（html · v2）') === null)
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('无作品变更') !== null)
    expect(screen.queryByText('应用前')).toBeNull()

    // Load catch branches: Error and non-Error; libraryListArtifacts rejection fallback too.
    track(spyOn(api, 'libraryListArtifacts').mockRejectedValue(new Error('artifacts fail')))
    getSpy.mockRejectedValue(new Error('读取品牌失败'))
    rerender(<ProjectBrandPanel projectId="p3" projectName="品牌丙" />)
    await waitUntil(() => screen.queryByText('读取品牌失败') !== null)
    getSpy.mockRejectedValue('raw-brand-error')
    rerender(<ProjectBrandPanel projectId="p4" projectName="品牌丁" />)
    await waitUntil(() => screen.queryByText('加载项目品牌规范失败') !== null)

    // Preview errors: Error and non-Error fallbacks.
    const previewSpy = track(
      spyOn(api, 'projectBrandPreviewDiff').mockRejectedValue(new Error('预览失败')),
    )
    getSpy.mockResolvedValue({ ...profile, projectId: 'p4', assetIds: [] })
    rerender(<ProjectBrandPanel projectId="p4" projectName="品牌丁" />)
    await waitUntil(() => screen.queryByText('保存品牌规范') !== null)
    await flush()
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('预览失败') !== null)
    previewSpy.mockRejectedValue('raw-preview')
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('生成品牌差异预览失败') !== null)
  })

  test('ignores stale load/preview/apply/save responses across project switches and reports apply/save errors', async () => {
    const user = userEvent.setup()
    const getSpy = track(spyOn(api, 'projectBrandGet').mockResolvedValue(profile))
    track(spyOn(api, 'projectListAssets').mockResolvedValue(assets))
    const listSpy = track(
      spyOn(api, 'libraryListArtifacts').mockResolvedValue({ items: [art1], total: 1, hasMore: false }),
    )
    const previewSpy = track(
      spyOn(api, 'projectBrandPreviewDiff').mockResolvedValue({
        projectId: 'p1',
        changes: ['主色更新'],
        fontFallbacks: [],
      }),
    )
    const readSpy = track(spyOn(api, 'artifactRead').mockResolvedValue(makeDoc()))
    const saveSpy = track(spyOn(api, 'projectBrandSave').mockResolvedValue(profile))
    const { rerender } = render(<ProjectBrandPanel projectId="p1" projectName="品牌甲" />)
    await waitUntil(() => screen.queryByText('作品一（html · v2）') !== null)

    // Stale load: p1 request resolves after switching to p2.
    const loadDeferred = deferred<ProjectBrandProfile>()
    getSpy.mockImplementation(async (projectId) =>
      projectId === 'p1' ? loadDeferred.promise : { ...profile, projectId: 'p2', palette: {}, fontRefs: [], assetIds: [] },
    )
    rerender(<ProjectBrandPanel projectId="p2" projectName="品牌乙" />)
    await flush()
    rerender(<ProjectBrandPanel projectId="p1" projectName="品牌甲" />)
    await flush()
    rerender(<ProjectBrandPanel projectId="p2" projectName="品牌乙" />)
    await waitUntil(() => screen.queryByText('品牌规范 · 品牌乙') !== null)
    await act(async () => {
      loadDeferred.resolve({ ...profile, palette: { primary: '#000000' } })
    })
    await flush()

    // Stale preview while switching project before preview resolves.
    const previewDeferred = deferred<{ projectId: string; changes: string[]; fontFallbacks: string[] }>()
    previewSpy.mockImplementationOnce(() => previewDeferred.promise)
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    rerender(<ProjectBrandPanel projectId="p3" projectName="品牌丙" />)
    await flush()
    await act(async () => {
      previewDeferred.resolve({ projectId: 'p2', changes: ['stale'], fontFallbacks: [] })
    })
    expect(screen.queryByText('stale')).toBeNull()

    // Stale preview after artifactRead resolves post project switch.
    getSpy.mockResolvedValue(profile)
    rerender(<ProjectBrandPanel projectId="p1" projectName="品牌甲" />)
    await waitUntil(() => screen.queryByText('作品一（html · v2）') !== null)
    const slowRead = deferred<ArtifactDocument>()
    readSpy.mockImplementationOnce(() => slowRead.promise)
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => previewSpy.mock.calls.length > 0)
    await flush()
    rerender(<ProjectBrandPanel projectId="p2" projectName="品牌乙" />)
    await waitUntil(() => screen.queryByText('品牌规范 · 品牌乙') !== null)
    await act(async () => {
      slowRead.resolve(makeDoc())
    })
    expect(screen.queryByText('应用前')).toBeNull()

    // Restore load for p2 and preview/apply mismatch/error flows.
    getSpy.mockResolvedValue({ ...profile, projectId: 'p2' })
    readSpy.mockResolvedValue(makeDoc())
    previewSpy.mockResolvedValue({
      projectId: 'p2',
      changes: ['主色更新'],
      fontFallbacks: [],
    })
    rerender(<ProjectBrandPanel projectId="p2" projectName="品牌乙" />)
    await waitUntil(() => screen.queryByText('作品一（html · v2）') !== null)
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('应用视觉差异预览') !== null)

    // Version changed before apply -> mismatch error.
    readSpy.mockResolvedValueOnce(makeDoc({ versionId: 'v2', versionNumber: 2 }))
    await user.click(screen.getByRole('button', { name: '应用品牌到所选作品' }))
    await waitUntil(() =>
      screen.queryByText('目标作品或项目已切换/版本已变化，请重新预览品牌差异后再应用') !== null,
    )
    expect(screen.queryByRole('button', { name: '应用品牌到所选作品' })).toBeNull()

    // Re-preview, artifactUpdate rejects non-Error while still on project.
    readSpy.mockResolvedValue(makeDoc())
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('应用视觉差异预览') !== null)
    const updateSpy = track(spyOn(api, 'artifactUpdate').mockRejectedValue('raw-update-error'))
    await user.click(screen.getByRole('button', { name: '应用品牌到所选作品' }))
    await waitUntil(() => screen.queryByText('应用品牌规范到作品失败') !== null)

    // Re-preview, error instance from artifactUpdate.
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('应用视觉差异预览') !== null)
    updateSpy.mockRejectedValue(new Error('更新被拒绝'))
    await user.click(screen.getByRole('button', { name: '应用品牌到所选作品' }))
    await waitUntil(() => screen.queryByText('更新被拒绝') !== null)

    // Re-preview, project switch while artifactUpdate pending returns without clearing.
    await user.click(screen.getByRole('button', { name: /预览品牌差异/ }))
    await waitUntil(() => screen.queryByText('应用视觉差异预览') !== null)
    const slowUpdate = deferred<ArtifactDocument>()
    updateSpy.mockImplementationOnce(() => slowUpdate.promise)
    await user.click(screen.getByRole('button', { name: '应用品牌到所选作品' }))
    rerender(<ProjectBrandPanel projectId="p4" projectName="品牌丁" />)
    await waitUntil(() => screen.queryByText('品牌规范 · 品牌丁') !== null)
    await act(async () => {
      slowUpdate.resolve(makeDoc({ versionId: 'v2', versionNumber: 2, title: 'x' }))
    })
    await flush()

    // Save error branches.
    getSpy.mockResolvedValue({ ...profile, projectId: 'p4', assetIds: [] })
    rerender(<ProjectBrandPanel projectId="p4" projectName="品牌丁" />)
    await flush()
    saveSpy.mockRejectedValueOnce(new Error('保存失败'))
    await user.click(screen.getByRole('button', { name: '保存品牌规范' }))
    await waitUntil(() => screen.queryByText('保存失败') !== null)
    saveSpy.mockRejectedValueOnce('raw-save-fail')
    await user.click(screen.getByRole('button', { name: '保存品牌规范' }))
    await waitUntil(() => screen.queryByText('保存项目品牌规范失败') !== null)

    // Save stale project switch: response arrives after project changes, no apply notice.
    const saveDeferred = deferred<ProjectBrandProfile>()
    saveSpy.mockImplementationOnce(() => saveDeferred.promise)
    await user.click(screen.getByRole('button', { name: '保存品牌规范' }))
    rerender(<ProjectBrandPanel projectId="p5" projectName="品牌戊" />)
    await waitUntil(() => screen.queryByText('品牌规范 · 品牌戊') !== null)
    await act(async () => {
      saveDeferred.resolve({ ...profile, projectId: 'p4' })
    })
    await flush()

    // Save stale project switch error suppressed.
    const errSave = deferred<ProjectBrandProfile>()
    saveSpy.mockImplementationOnce(() => errSave.promise)
    await user.click(screen.getByRole('button', { name: '保存品牌规范' }))
    rerender(<ProjectBrandPanel projectId="p6" projectName="品牌己" />)
    await waitUntil(() => screen.queryByText('品牌规范 · 品牌己') !== null)
    await act(async () => {
      errSave.reject(new Error('stale save error'))
    })
    await flush()
    expect(screen.queryByText('stale save error')).toBeNull()
    listSpy.mockReset()
  })
})

describe('impact helpers and DependencyImpactPanel', () => {
  const preview: DependencyImpactPreview = {
    fromVersion: 'v1',
    toVersion: 'v2',
    affectedIds: ['a1', 'a2'],
    cycleDetected: false,
  }

  test('resolveImpactVersionPair deduplicates, sorts, and falls back when current is missing or only one version', () => {
    const pair = resolveImpactVersionPair(
      [
        { id: '', versionNumber: 9 },
        { id: 'v1', versionNumber: 1 },
        { id: 'v3', versionNumber: 3 },
        { id: 'v2', versionNumber: 2 },
        { id: 'v2', versionNumber: 2 },
      ],
      'v2',
    )
    expect(pair.versions.map((v) => v.id)).toEqual(['v3', 'v2', 'v1'])
    expect(pair.toVersion).toBe('v2')
    expect(pair.fromVersion).toBe('v3')
    const missingCurrent = resolveImpactVersionPair(
      [
        { id: 'v1', versionNumber: 1 },
        { id: 'v2', versionNumber: 2 },
      ],
      'missing',
    )
    expect(missingCurrent.toVersion).toBe('v2')
    expect(missingCurrent.fromVersion).toBe('v1')
    const single = resolveImpactVersionPair([{ id: 'v1', versionNumber: 1 }], 'v1')
    expect(single.fromVersion).toBe('v1')
    const empty = resolveImpactVersionPair([], null)
    expect(empty.toVersion).toBe('')
    expect(empty.fromVersion).toBe('')
  })

  test('toggles affected selections, links dependencies, applies selected updates, shows results/cycle/empty states', async () => {
    const user = userEvent.setup()
    const linkSpy = track(spyOn(api, 'artifactDependencyLink').mockResolvedValue(true))
    const updateSpy = track(
      spyOn(api, 'artifactDependencyUpdateSelected').mockResolvedValue({
        updatedIds: ['a1'],
        staleIds: ['a2'],
        preservedOldPointers: ['a3'],
      }),
    )
    const { rerender } = render(<DependencyImpactPanel artifactId="art-a" preview={preview} />)
    expect(screen.getByText('上游版本 v1 → v2 · 影响 2 项（已去重）')).toBeTruthy()
    const cb1 = screen.getAllByRole('checkbox')[0] as HTMLInputElement
    expect(cb1.checked).toBe(true)
    // Deselect both -> update button disabled.
    await user.click(screen.getAllByRole('checkbox')[0]!)
    await user.click(screen.getAllByRole('checkbox')[1]!)
    expect((screen.getByRole('button', { name: /更新勾选项/ }) as HTMLButtonElement).disabled).toBe(true)
    // Reselect first only.
    await user.click(screen.getAllByRole('checkbox')[0]!)
    await user.click(screen.getByRole('button', { name: /更新勾选项/ }))
    await waitUntil(() =>
      screen.queryByText('已更新 1 项，标记过期 1 项，失败保留旧指针 1 项。') !== null,
    )
    expect(updateSpy).toHaveBeenCalledWith({
      artifactId: 'art-a',
      fromVersion: 'v1',
      toVersion: 'v2',
      updateSet: ['a1'],
    })
    expect(screen.queryByRole('alert')).toBeNull()

    // Link dependency success and failure messages.
    const targetInput = screen.getByPlaceholderText('输入下游作品 ID 建立依赖')
    fireEvent.change(targetInput, { target: { value: ' downstream ' } })
    await user.click(screen.getByRole('button', { name: '关联依赖' }))
    await waitUntil(() => screen.queryByText('已关联上游依赖 downstream') !== null)
    expect(linkSpy).toHaveBeenCalledWith('art-a', 'downstream', 'v2')
    expect((targetInput as HTMLInputElement).value).toBe('')
    expect((screen.getByRole('button', { name: '关联依赖' }) as HTMLButtonElement).disabled).toBe(true)

    fireEvent.change(targetInput, { target: { value: 'bad-target' } })
    linkSpy.mockRejectedValueOnce(new Error('关联被拒'))
    await user.click(screen.getByRole('button', { name: '关联依赖' }))
    await waitUntil(() => screen.queryByText('关联被拒') !== null)
    linkSpy.mockRejectedValueOnce('raw-link-error')
    await user.click(screen.getByRole('button', { name: '关联依赖' }))
    await waitUntil(() => screen.queryByText('关联依赖失败') !== null)

    // Apply error branches.
    updateSpy.mockRejectedValueOnce(new Error('按需更新失败'))
    await user.click(screen.getByRole('button', { name: /更新勾选项/ }))
    await waitUntil(() => screen.getByRole('alert').textContent?.includes('按需更新失败') === true)
    updateSpy.mockImplementationOnce(async () => {
      throw 'raw-update'
    })
    await user.click(screen.getByRole('button', { name: /更新勾选项/ }))
    await flush()
    await waitUntil(() => screen.queryByText('按需更新依赖失败') !== null)

    // New preview resets selection/result/inputs/notices.
    rerender(<DependencyImpactPanel artifactId="art-a" preview={{ ...preview, affectedIds: ['b1'] }} />)
    await flush()
    expect(screen.queryByText('已更新 1 项，标记过期 1 项，失败保留旧指针 1 项。')).toBeNull()
    expect(screen.queryByText('按需更新依赖失败')).toBeNull()
    expect((screen.getAllByRole('checkbox')[0] as HTMLInputElement).checked).toBe(true)

    // Cycle detected disables update and shows warning.
    rerender(
      <DependencyImpactPanel
        artifactId="art-a"
        preview={{ ...preview, cycleDetected: true }}
      />,
    )
    await flush()
    expect(screen.getByText('检测到循环依赖，已禁止自动更新。')).toBeTruthy()
    expect((screen.getByRole('button', { name: /更新勾选项/ }) as HTMLButtonElement).disabled).toBe(true)

    // Empty affected ids.
    rerender(
      <DependencyImpactPanel
        artifactId="art-a"
        preview={{ ...preview, affectedIds: [], cycleDetected: false }}
      />,
    )
    await flush()
    expect(screen.getByText('当前没有受该版本变更影响的下游作品。')).toBeTruthy()
  })

  test('guards blank targets and prevents duplicate in-flight update/link actions', async () => {
    const user = userEvent.setup()
    const updateDeferred = deferred<{
      updatedIds: string[]
      staleIds: string[]
      preservedOldPointers: string[]
    }>()
    const updateSpy = track(
      spyOn(api, 'artifactDependencyUpdateSelected').mockImplementation(() => updateDeferred.promise),
    )
    track(spyOn(api, 'artifactDependencyLink').mockResolvedValue(true))
    render(<DependencyImpactPanel artifactId="art-a" preview={preview} />)
    await user.click(screen.getByRole('button', { name: /更新勾选项/ }))
    expect((screen.getByRole('button', { name: /更新勾选项/ }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '关联依赖' }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      updateDeferred.resolve({ updatedIds: ['a1', 'a2'], staleIds: [], preservedOldPointers: [] })
    })
    await waitUntil(() => screen.queryByText(/已更新 2 项/) !== null)

    const targetInput = screen.getByPlaceholderText('输入下游作品 ID 建立依赖')
    fireEvent.change(targetInput, { target: { value: 'x' } })
    const linkDeferred = deferred<boolean>()
    const linkSpy = spyOn(api, 'artifactDependencyLink').mockImplementation(() => linkDeferred.promise)
    track(linkSpy)
    await user.click(screen.getByRole('button', { name: '关联依赖' }))
    expect((screen.getByRole('button', { name: '关联依赖' }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      linkDeferred.resolve(true)
    })
    await waitUntil(() => screen.queryByText('已关联上游依赖 x') !== null)
    expect(updateSpy).toHaveBeenCalledTimes(1)
  })
})

describe('ProjectTransferPanel', () => {
  test('picks export path/import archive, exports, imports with remap notice, and handles error branches', async () => {
    const user = userEvent.setup()
    const pickExport = track(
      spyOn(api, 'artifactPickExportPath').mockResolvedValueOnce(null),
    )
    const pickFiles = track(
      spyOn(api, 'attachmentPickFiles').mockResolvedValue(['notes.txt', 'PACKAGE.ZIP']),
    )
    const exportSpy = track(spyOn(api, 'projectTransferExport').mockResolvedValue(makeManifest()))
    const inspectSpy = track(spyOn(api, 'projectTransferInspect').mockResolvedValue(makeManifest()))
    const importSpy = track(
      spyOn(api, 'projectTransferImport').mockResolvedValue({
        manifest: makeManifest(),
        idMap: {},
        importedProjectId: 'imported-1',
        remappedForCollision: true,
      }),
    )

    const { rerender } = render(<ProjectTransferPanel projectId="p1" />)
    const exportInput = screen.getByPlaceholderText('导出迁移包路径（.zip，由系统保存对话框授权）')
    const importInput = screen.getByPlaceholderText('待导入迁移包路径（.zip，由系统文件选择器选择）')
    expect((screen.getByRole('button', { name: /导出项目包/ }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: /校验并导入/ }) as HTMLButtonElement).disabled).toBe(true)

    // Cancelled export picker has zero side effects.
    await user.click(screen.getByRole('button', { name: '选择导出路径' }))
    await flush()
    expect((exportInput as HTMLInputElement).value).toBe('')

    // Successful export picker fills path and overwrite confirmation.
    pickExport.mockResolvedValueOnce({ path: '/tmp/project.zip', overwriteConfirmed: true })
    await user.click(screen.getByRole('button', { name: '选择导出路径' }))
    await waitUntil(() => (exportInput as HTMLInputElement).value === '/tmp/project.zip')
    expect((screen.getByRole('checkbox') as HTMLInputElement).checked).toBe(true)
    await user.click(screen.getByRole('checkbox'))
    expect((screen.getByRole('checkbox') as HTMLInputElement).checked).toBe(false)
    fireEvent.change(exportInput, { target: { value: '/tmp/manual.zip' } })
    await user.click(screen.getByRole('button', { name: /导出项目包/ }))
    await waitUntil(() =>
      screen.queryByText('清单 v2 · 项目「项目一」· 校验文件 2 项') !== null,
    )
    expect(exportSpy).toHaveBeenCalledWith('p1', '/tmp/manual.zip', false)

    // Import path picks only zip case-insensitively.
    await user.click(screen.getByRole('button', { name: '选择迁移包' }))
    await waitUntil(() => (importInput as HTMLInputElement).value === 'PACKAGE.ZIP')
    expect(pickFiles).toHaveBeenCalledWith()
    await user.click(screen.getByRole('button', { name: /校验并导入/ }))
    await waitUntil(() =>
      screen.queryByText('已导入为项目 imported-1（检测到同 ID 冲突，已自动重映射全部 ID）') !== null,
    )
    expect(inspectSpy).toHaveBeenCalledWith('PACKAGE.ZIP')
    expect(importSpy).toHaveBeenCalledWith('PACKAGE.ZIP')

    // Non-zip file selection leaves import path unchanged.
    pickFiles.mockResolvedValueOnce(['readme.md'])
    fireEvent.change(importInput, { target: { value: 'custom.zip' } })
    await user.click(screen.getByRole('button', { name: '选择迁移包' }))
    await flush()
    expect((importInput as HTMLInputElement).value).toBe('custom.zip')

    // Picker error branches.
    pickExport.mockRejectedValueOnce(new Error('选路径失败'))
    await user.click(screen.getByRole('button', { name: '选择导出路径' }))
    await waitUntil(() => screen.queryByText('选路径失败') !== null)
    pickExport.mockRejectedValueOnce('raw-pick')
    await user.click(screen.getByRole('button', { name: '选择导出路径' }))
    await waitUntil(() => screen.queryByText('选择导出路径失败') !== null)
    pickFiles.mockRejectedValueOnce(new Error('选文件失败'))
    await user.click(screen.getByRole('button', { name: '选择迁移包' }))
    await waitUntil(() => screen.queryByText('选文件失败') !== null)
    pickFiles.mockRejectedValueOnce('raw-files')
    await user.click(screen.getByRole('button', { name: '选择迁移包' }))
    await waitUntil(() => screen.queryByText('选择迁移包失败') !== null)

    // Export error branches.
    exportSpy.mockRejectedValueOnce(new Error('导出失败'))
    await user.click(screen.getByRole('button', { name: /导出项目包/ }))
    await waitUntil(() => screen.queryByText('导出失败') !== null)
    exportSpy.mockRejectedValueOnce('raw-export')
    await user.click(screen.getByRole('button', { name: /导出项目包/ }))
    await waitUntil(() => screen.queryByText('项目迁移包导出失败') !== null)

    // Import error branches (non-Error inspect failure and Error import failure).
    inspectSpy.mockRejectedValueOnce('raw-inspect')
    await user.click(screen.getByRole('button', { name: /校验并导入/ }))
    await waitUntil(() => screen.queryByText('迁移包校验失败（零写入）') !== null)
    inspectSpy.mockResolvedValueOnce(makeManifest())
    importSpy.mockRejectedValueOnce(new Error('导入被拒'))
    await user.click(screen.getByRole('button', { name: /校验并导入/ }))
    await waitUntil(() => screen.queryByText('导入被拒') !== null)

    // Remapped false rendering on another project.
    importSpy.mockResolvedValueOnce({
      manifest: makeManifest(),
      idMap: {},
      importedProjectId: 'imported-2',
      remappedForCollision: false,
    })
    inspectSpy.mockResolvedValueOnce(makeManifest())
    rerender(<ProjectTransferPanel projectId="p2" />)
    await user.click(screen.getByRole('button', { name: /校验并导入/ }))
    await waitUntil(() => screen.queryByText('已导入为项目 imported-2') !== null)
  })
})

describe('workflow helpers', () => {
  test('validateWorkflowDraft rejects every invalid draft shape and accepts valid drafts', () => {
    const step = { id: 's1', title: '标题', toolName: 'artifact.create' }
    const param = { key: 'topic', label: '主题', required: true, defaultValue: '' }
    expect(validateWorkflowDraft('流程', [step], [param])).toBeNull()
    expect(validateWorkflowDraft('   ', [step], [param])).toBe('流程名称不能为空')
    expect(validateWorkflowDraft('x'.repeat(161), [step], [param])).toBe('流程名称超过 160 个字符')
    expect(validateWorkflowDraft('流程', [], [param])).toBe('至少需要一个流程步骤')
    expect(validateWorkflowDraft('流程', [{ ...step, id: ' ' }], [param])).toBe('步骤 ID 不能为空')
    expect(validateWorkflowDraft('流程', [{ ...step, id: 's'.repeat(65) }], [param])).toContain('步骤 ID 超过 64 个字符')
    expect(
      validateWorkflowDraft('流程', [step, { ...step, id: ' s1 ', title: '重复' }], [param]),
    ).toBe('步骤 ID 重复：s1')
    expect(validateWorkflowDraft('流程', [{ ...step, title: ' ' }], [param])).toBe('步骤 s1 的标题不能为空')
    expect(
      validateWorkflowDraft('流程', [{ ...step, toolName: 'artifact.update' }], [param]),
    ).toBe('步骤 s1 引用了未受支持或未授权的工具：artifact.update')
    expect(validateWorkflowDraft('流程', [step], [{ ...param, key: ' ' }])).toBe('参数 key 不能为空')
    expect(
      validateWorkflowDraft('流程', [step], [{ ...param, key: 'k'.repeat(65) }]),
    ).toContain('参数 key 超过 64 个字符')
    expect(validateWorkflowDraft('流程', [step], [{ ...param, key: 'a b' }])).toBe(
      '参数 key「a b」不能包含空白、控制字符或花括号',
    )
    expect(validateWorkflowDraft('流程', [step], [{ ...param, key: 'a{b}' }])).toContain('不能包含')
    expect(validateWorkflowDraft('流程', [step], [{ ...param, key: 'a\u0007' }])).toContain('不能包含')
    expect(
      validateWorkflowDraft('流程', [step], [param, { ...param, key: ' topic ' }]),
    ).toBe('参数 key 重复：topic')
    expect(validateWorkflowDraft('流程', [{ ...step, toolName: '' }], [param])).toBeNull()
    expect(validateWorkflowDraft('流程', [{ ...step, toolName: 'artifact.write' }], [param])).toBeNull()
  })

  test('serializeWorkflowSteps and serializeWorkflowParams normalize whitespace and nulls', () => {
    expect(
      serializeWorkflowSteps([
        { id: ' s1 ', title: ' 标题 ', toolName: ' artifact.write ' },
        { id: 's2', title: '无工具', toolName: '   ' },
      ]),
    ).toEqual([
      { id: 's1', title: '标题', toolName: 'artifact.write' },
      { id: 's2', title: '无工具', toolName: null },
    ])
    expect(
      serializeWorkflowParams([
        { key: ' topic ', label: ' 主题 ', required: true, defaultValue: ' AI ' },
        { key: 'none', label: '空', required: false, defaultValue: '  ' },
      ]),
    ).toEqual([
      { key: 'topic', label: '主题', required: true, defaultValue: ' AI ' },
      { key: 'none', label: '空', required: false, defaultValue: null },
    ])
  })
})

describe('ProjectWorkflowPanel', () => {
  test('loads project workflows, edits/saves drafts, renders workflow details and errors', async () => {
    const user = userEvent.setup()
    const wf1 = makeWorkflow()
    const wfOther = makeWorkflow({ id: 'wf2', projectId: 'p2', name: '其它项目流程' })
    const listSpy = track(
      spyOn(api, 'workflowList').mockResolvedValue([wf1, wfOther]),
    )
    const saved = makeWorkflow({
      id: 'wf-new',
      name: '我的流程',
      steps: [{ id: 's1', title: '标题', toolName: 'artifact.write' }],
      params: [{ key: 'p1', label: '参数', required: true, defaultValue: 'def' }],
    })
    const saveSpy = track(spyOn(api, 'workflowSaveFromSession').mockResolvedValue(saved))
    const { rerender } = render(<ProjectWorkflowPanel projectId="p1" conversationId={null} />)
    await waitUntil(() => screen.queryByText('发布流程') !== null)
    expect(screen.queryByText('其它项目流程')).toBeNull()
    expect(screen.getByText('2 步：s1(artifact.create) → s2')).toBeTruthy()
    expect(screen.getByText('当前项目暂无可用目标会话（需先创建会话）')).toBeTruthy()

    // Edit step drafts and params.
    const stepId = screen.getByLabelText('步骤 1 ID') as HTMLInputElement
    const stepTitle = screen.getByLabelText('步骤 1 标题') as HTMLInputElement
    const stepTool = screen.getByLabelText('步骤 1 工具') as HTMLSelectElement
    fireEvent.change(stepId, { target: { value: 's1' } })
    fireEvent.change(stepTitle, { target: { value: '标题' } })
    fireEvent.change(stepTool, { target: { value: 'artifact.write' } })
    fireEvent.change(screen.getByLabelText('参数 1 key'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('参数 1 标签'), { target: { value: '参数' } })
    fireEvent.change(screen.getByLabelText('参数 1 默认值'), { target: { value: 'def' } })
    fireEvent.click(screen.getAllByRole('checkbox')[1]!)
    expect((screen.getByLabelText('参数 1 默认值') as HTMLInputElement).value).toBe('def')

    // Add/remove step and param (single step cannot be removed).
    const firstStepRow = screen.getByLabelText('步骤 1 ID').closest('div')!
    expect((within(firstStepRow).getByRole('button', { name: /移除/ }) as HTMLButtonElement).disabled).toBe(true)
    await user.click(screen.getByRole('button', { name: /添加步骤/ }))
    await flush()
    const step2Row = screen.getByLabelText('步骤 2 ID').closest('div')!
    await user.click(within(step2Row).getByRole('button', { name: /移除/ }))
    await flush()
    expect(screen.queryByLabelText('步骤 2 ID')).toBeNull()
    await user.click(screen.getByRole('button', { name: /添加参数/ }))
    await flush()
    const param2Row = screen.getByLabelText('参数 2 key').closest('div')!
    await user.click(within(param2Row).getByRole('button', { name: /移除/ }))
    await flush()
    expect(screen.queryByLabelText('参数 2 key')).toBeNull()

    // Validation failure when required fields invalid.
    fireEvent.change(screen.getByLabelText('步骤 1 标题'), { target: { value: '' } })
    await user.click(screen.getByRole('button', { name: /保存当前流程/ }))
    await waitUntil(() => screen.queryByText('步骤 s1 的标题不能为空') !== null)

    // Empty name uses default name; save succeeds with trimmed payload.
    fireEvent.change(screen.getByLabelText('步骤 1 标题'), { target: { value: ' 标题 ' } })
    const saveDeferred = deferred<ProjectWorkflow>()
    saveSpy.mockImplementationOnce(() => saveDeferred.promise)
    await user.click(screen.getByRole('button', { name: /保存当前流程/ }))
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      saveDeferred.resolve(saved)
    })
    await waitUntil(() => screen.queryByText('我的流程') !== null)
    expect(saveSpy).toHaveBeenCalledWith(
      'p1',
      '项目流程 2',
      [{ id: 's1', title: '标题', toolName: 'artifact.write' }],
      [{ key: 'p1', label: '参数', required: false, defaultValue: 'def' }],
    )

    // Named save and error branches.
    fireEvent.change(screen.getByPlaceholderText('新流程名称（从当前会话过程沉淀）'), {
      target: { value: '  命名流程  ' },
    })
    saveSpy.mockRejectedValueOnce(new Error('保存流程失败'))
    await user.click(screen.getByRole('button', { name: /保存当前流程/ }))
    await waitUntil(() => screen.queryByText('保存流程失败') !== null)
    saveSpy.mockRejectedValueOnce('raw-save-fail')
    await user.click(screen.getByRole('button', { name: /保存当前流程/ }))
    await waitUntil(() => screen.queryByText('保存创作流程失败') !== null)

    // Single-step first draft: removal disabled (fresh project view).
    listSpy.mockResolvedValue([])
    rerender(<ProjectWorkflowPanel projectId="p9" conversationId={null} />)
    await waitUntil(() => screen.queryByText('可重复创作流程 (0)') !== null)
    const freshStepRow = screen.getByLabelText('步骤 1 ID').closest('div')!
    expect((within(freshStepRow).getByRole('button', { name: /移除/ }) as HTMLButtonElement).disabled).toBe(true)
  })

  test('loads null project without filtering, handles load errors and stale save cancellation', async () => {
    const user = userEvent.setup()
    const wfA = makeWorkflow({ id: 'wa', projectId: null, name: '无项目流程' })
    const wfB = makeWorkflow({ id: 'wb', projectId: 'px', name: '外部流程' })
    const listSpy = track(spyOn(api, 'workflowList').mockResolvedValue([wfA, wfB]))
    const initial = render(<ProjectWorkflowPanel projectId={null} conversationId={null} />)
    await waitUntil(() => screen.queryByText('无项目流程') !== null)
    expect(screen.getByText('外部流程')).toBeTruthy()
    expect(listSpy).toHaveBeenCalledWith(null)

    // Error branches on load.
    listSpy.mockRejectedValueOnce(new Error('加载失败'))
    initial.rerender(<ProjectWorkflowPanel projectId="px" conversationId={null} />)
    await waitUntil(() => screen.queryByText('加载失败') !== null)
    listSpy.mockRejectedValueOnce('raw-list-error')
    initial.rerender(<ProjectWorkflowPanel projectId="py" conversationId={null} />)
    await waitUntil(() => screen.queryByText('加载创作流程失败') !== null)

    // Stale load response ignored after project switch.
    const staleList = deferred<ProjectWorkflow[]>()
    listSpy.mockImplementationOnce(() => staleList.promise)
    initial.rerender(<ProjectWorkflowPanel projectId="pz" conversationId={null} />)
    initial.rerender(<ProjectWorkflowPanel projectId="pz-next" conversationId={null} />)
    await act(async () => {
      staleList.resolve([makeWorkflow({ id: 'stale', name: '过时流程', projectId: 'pz' })])
    })
    await flush()
    expect(screen.queryByText('过时流程')).toBeNull()
    initial.unmount()

    // Stale save response ignored after project switch, error suppressed.
    const saveSpy = track(
      spyOn(api, 'workflowSaveFromSession').mockResolvedValue(makeWorkflow({ id: 'saved' })),
    )
    listSpy.mockResolvedValue([])
    const firstView = render(<ProjectWorkflowPanel projectId="p1" conversationId={null} />)
    await flush()
    const saveDeferred = deferred<ProjectWorkflow>()
    saveSpy.mockImplementationOnce(() => saveDeferred.promise)
    await user.click(screen.getByRole('button', { name: /保存当前流程/ }))
    firstView.rerender(<ProjectWorkflowPanel projectId="p2" conversationId={null} />)
    await flush()
    await act(async () => {
      saveDeferred.resolve(makeWorkflow({ id: 'saved' }))
    })
    await flush()
    expect(screen.queryByText('发布流程')).toBeNull()
    firstView.unmount()

    const errorView = render(<ProjectWorkflowPanel projectId="p2" conversationId={null} />)
    await flush()
    const saveError = deferred<ProjectWorkflow>()
    saveSpy.mockImplementationOnce(() => saveError.promise)
    await user.click(screen.getByRole('button', { name: /保存当前流程/ }))
    errorView.rerender(<ProjectWorkflowPanel projectId="p3" conversationId={null} />)
    await flush()
    await act(async () => {
      saveError.reject(new Error('stale save'))
    })
    await flush()
    expect(screen.queryByText('stale save')).toBeNull()
    errorView.unmount()

    // Interaction resets drafts on project change.
    listSpy.mockResolvedValue([makeWorkflow({ projectId: 'p4' })])
    const resetView = render(<ProjectWorkflowPanel projectId="p4" conversationId={null} />)
    await waitUntil(() => screen.queryByText('发布流程') !== null)
    fireEvent.change(screen.getByLabelText('步骤 1 标题'), { target: { value: '临时' } })
    resetView.rerender(<ProjectWorkflowPanel projectId="p5" conversationId={null} />)
    await flush()
    expect((screen.getByLabelText('步骤 1 标题') as HTMLInputElement).value).toBe('生成作品初稿')
  })

  test('runs workflows with scoped params/auth/checkpoint, errors, stale guards, and resumes checkpoints', async () => {
    const user = userEvent.setup()
    const wf = makeWorkflow()
    const listSpy = track(spyOn(api, 'workflowList').mockResolvedValue([wf]))
    const runSpy = track(spyOn(api, 'workflowRunStart').mockResolvedValue(makeRunState()))
    const resumeSpy = track(
      spyOn(api, 'workflowRunResume').mockResolvedValue(
        makeRunState({ status: 'completed', completedStepIds: ['s1', 's2'] }),
      ),
    )
    const { rerender, unmount } = render(<ProjectWorkflowPanel projectId="p1" conversationId="conv-1234567890" />)
    await waitUntil(() => screen.queryByText('发布流程') !== null)
    expect(screen.getByText('目标会话：conv-1234567')).toBeTruthy()
    track(spyOn(api, 'workflowSaveFromSession').mockResolvedValue(wf))

    // Fill workflow params and authorization; invalid checkpoint clamps to 1.
    const topicInput = screen.getByPlaceholderText('主题（必填）')
    const extraInput = screen.getByPlaceholderText('额外')
    fireEvent.change(topicInput, { target: { value: '人工智能' } })
    expect((extraInput as HTMLInputElement).value).toBe('')
    fireEvent.change(extraInput, { target: { value: '补充' } })
    fireEvent.click(screen.getByRole('checkbox', { name: '本次运行重新确认工具授权' }))
    fireEvent.change(screen.getByLabelText('每批执行步骤数'), { target: { value: '0' } })
    await user.click(within(screen.getByText('发布流程').closest('div')!.parentElement!).getByRole('button', { name: /运行流程/ }))
    await waitUntil(() => screen.queryByText(/最近运行 run1 · paused · 已完成 1 步/) !== null)
    expect(runSpy).toHaveBeenCalledWith({
      workflowId: 'wf1',
      inputRefs: ['conversation:conv-1234567890'],
      paramValues: { topic: '人工智能', extra: '补充', conversationId: 'conv-1234567890' },
      toolAuthorized: true,
      maxStepsBeforeCheckpoint: 1,
    })
    // Single-run consent resets.
    expect((screen.getByRole('checkbox', { name: '本次运行重新确认工具授权' }) as HTMLInputElement).checked).toBe(false)

    // Next run with valid checkpoint and run error branches.
    fireEvent.change(screen.getByLabelText('每批执行步骤数'), { target: { value: '3' } })
    runSpy.mockRejectedValueOnce(new Error('运行被拦截'))
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    await waitUntil(() => screen.queryByText('运行被拦截') !== null)
    runSpy.mockRejectedValueOnce('raw-run-error')
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    await waitUntil(() => screen.queryByText('流程运行被拦截') !== null)
    fireEvent.click(screen.getByRole('checkbox', { name: '本次运行重新确认工具授权' }))
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    await waitUntil(() => screen.queryByText('运行被拦截') === null)
    expect(runSpy).toHaveBeenLastCalledWith(expect.objectContaining({ maxStepsBeforeCheckpoint: 3 }))

    // Resume checkpoint with authorization and errors.
    fireEvent.click(screen.getByRole('checkbox', { name: '本次运行重新确认工具授权' }))
    await user.click(screen.getByRole('button', { name: /断点续跑/ }))
    await waitUntil(() => screen.queryByText(/最近运行 run1 · completed · 已完成 2 步/) !== null)
    expect(resumeSpy).toHaveBeenCalledWith('run1', true)
    expect((screen.getByRole('checkbox', { name: '本次运行重新确认工具授权' }) as HTMLInputElement).checked).toBe(false)

    resumeSpy.mockRejectedValueOnce(new Error('续跑被拦截'))
    await user.click(screen.getByRole('button', { name: /断点续跑/ }))
    await waitUntil(() => screen.queryByText('续跑被拦截') !== null)
    resumeSpy.mockRejectedValueOnce('raw-resume')
    await user.click(screen.getByRole('button', { name: /断点续跑/ }))
    await waitUntil(() => screen.queryByText('断点续跑被拦截') !== null)

    // Busy guards while run is in-flight.
    const busyRun = deferred<WorkflowRunState>()
    runSpy.mockImplementationOnce(() => busyRun.promise)
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    expect((screen.getByRole('button', { name: /运行流程/ }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: /断点续跑/ }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      busyRun.resolve(makeRunState())
    })
    await flush()

    // Defensive guard: a workflow reference whose project no longer matches is rejected.
    wf.projectId = 'other-project'
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    await waitUntil(() => screen.queryByText('所选流程不属于当前项目，已拒绝运行') !== null)
    // Resume missing workflow guard when the saved workflow id no longer exists.
    wf.projectId = 'p1'
    wf.id = 'mutated-id'
    await user.click(screen.getByRole('button', { name: /断点续跑/ }))
    await waitUntil(() => screen.queryByText('断点流程不属于当前项目或已失效，已拒绝续跑') !== null)
    wf.id = 'wf1'

    // Stale run success after project switch is ignored.
    listSpy.mockImplementation(async (projectId) => [
      makeWorkflow({
        id: `wf-${projectId}`,
        projectId,
        name: `流程-${projectId}`,
      }),
    ])
    rerender(<ProjectWorkflowPanel projectId="p2" conversationId={null} />)
    await waitUntil(() => screen.queryByText('流程-p2') !== null)
    const staleRun = deferred<WorkflowRunState>()
    runSpy.mockImplementationOnce(() => staleRun.promise)
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    rerender(<ProjectWorkflowPanel projectId="p3" conversationId={null} />)
    await waitUntil(() => screen.queryByText('流程-p3') !== null)
    await act(async () => {
      staleRun.resolve(makeRunState({ runId: 'stale-run', workflowId: 'wf-p2' }))
    })
    await flush()
    expect(screen.queryByText(/stale-run/)).toBeNull()
    unmount()

    // Stale run error after project switch is suppressed on a fresh mount.
    const fresh = render(<ProjectWorkflowPanel projectId="p3" conversationId={null} />)
    await waitUntil(() => screen.queryByText('流程-p3') !== null)
    const staleErr = deferred<WorkflowRunState>()
    runSpy.mockImplementationOnce(() => staleErr.promise)
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    fresh.rerender(<ProjectWorkflowPanel projectId="p4" conversationId={null} />)
    await waitUntil(() => screen.queryByText('流程-p4') !== null)
    await act(async () => {
      staleErr.reject(new Error('stale run error'))
    })
    await flush()
    expect(screen.queryByText('stale run error')).toBeNull()
  })

  test('rejects a run when the workflow lookup disappears between render and click', async () => {
    const user = userEvent.setup()
    const tricky = makeWorkflow({ id: 'wf1', projectId: 'p1' })
    let idReads = 0
    Object.defineProperty(tricky, 'id', {
      enumerable: true,
      configurable: true,
      get() {
        idReads += 1
        return idReads === 2 ? 'missing-workflow' : 'wf1'
      },
    })
    track(spyOn(api, 'workflowList').mockResolvedValue([tricky]))
    const runSpy = track(spyOn(api, 'workflowRunStart').mockResolvedValue(makeRunState()))
    render(<ProjectWorkflowPanel projectId="p1" conversationId={null} />)
    await waitUntil(() => screen.queryByText('发布流程') !== null)
    await user.click(screen.getByRole('button', { name: /运行流程/ }))
    await waitUntil(() => screen.queryByText('流程不属于当前项目或已失效，请重新加载') !== null)
    expect(runSpy).not.toHaveBeenCalled()
  })
})
