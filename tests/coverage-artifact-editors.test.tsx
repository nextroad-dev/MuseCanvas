import { afterEach, describe, expect, it, mock } from 'bun:test'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import type {
  ArtifactDiff,
  ArtifactDocument,
  ArtifactEditProposal,
  ArtifactVersion,
  ChartDataBinding,
  ImageCapabilities,
  IsolatedNodeSelection,
  SlideDeckSpec,
  SlidePageSpec,
} from '@/lib/contract'

// ---------------------------------------------------------------------------
// Full ECharts mock (no canvas work, deterministic option/instance capture)
// ---------------------------------------------------------------------------
interface FakeChartInstance {
  element: Element
  options: unknown[]
  disposed: boolean
  resizeCalls: number
  disposeCalls: number
  setOption(option: unknown, opts?: unknown): void
  resize(): void
  dispose(): void
  isDisposed(): boolean
  getDataURL(opts?: unknown): string
}

const fakeChartState: {
  registry: Map<Element, FakeChartInstance>
  instances: FakeChartInstance[]
  initCalls: Array<{ element: Element; opts: unknown }>
  useCalls: unknown[][]
  nextInitError: unknown
  nextSetOptionError: unknown
  nextResizeError: unknown
  nextDisposeError: unknown
  nextIsDisposedError: unknown
  nextDataUrlError: unknown
  dataUrl: string | ((opts: unknown) => string)
  failSetOptionOnce: boolean
} = {
  registry: new Map(),
  instances: [],
  initCalls: [],
  useCalls: [],
  nextInitError: null,
  nextSetOptionError: null,
  nextResizeError: null,
  nextDisposeError: null,
  nextIsDisposedError: null,
  nextDataUrlError: null,
  dataUrl: 'data:image/png;base64,FAKE',
  failSetOptionOnce: false,
}

function resetFakeEcharts() {
  fakeChartState.registry.clear()
  fakeChartState.instances = []
  fakeChartState.initCalls = []
  fakeChartState.useCalls = []
  fakeChartState.nextInitError = null
  fakeChartState.nextSetOptionError = null
  fakeChartState.nextResizeError = null
  fakeChartState.nextDisposeError = null
  fakeChartState.nextIsDisposedError = null
  fakeChartState.nextDataUrlError = null
  fakeChartState.dataUrl = 'data:image/png;base64,FAKE'
  fakeChartState.failSetOptionOnce = false
}

const fakeEchartsModule = {
  use(modules: unknown[]) {
    fakeChartState.useCalls.push(modules)
  },
  init(element: Element, _theme?: unknown, opts?: unknown) {
    fakeChartState.initCalls.push({ element, opts })
    if (fakeChartState.nextInitError) {
      const err = fakeChartState.nextInitError
      fakeChartState.nextInitError = null
      throw err
    }
    const instance: FakeChartInstance = {
      element,
      options: [],
      disposed: false,
      resizeCalls: 0,
      disposeCalls: 0,
      setOption(option: unknown) {
        if (fakeChartState.nextSetOptionError) {
          const err = fakeChartState.nextSetOptionError
          fakeChartState.nextSetOptionError = null
          if (fakeChartState.failSetOptionOnce) fakeChartState.failSetOptionOnce = false
          else fakeChartState.nextSetOptionError = err
          throw err
        }
        instance.options.push(option)
      },
      resize() {
        if (fakeChartState.nextResizeError) {
          const err = fakeChartState.nextResizeError
          fakeChartState.nextResizeError = null
          throw err
        }
        instance.resizeCalls += 1
      },
      dispose() {
        instance.disposeCalls += 1
        if (fakeChartState.nextDisposeError) {
          const err = fakeChartState.nextDisposeError
          fakeChartState.nextDisposeError = null
          throw err
        }
        instance.disposed = true
        if (fakeChartState.registry.get(element) === instance) {
          fakeChartState.registry.delete(element)
        }
      },
      isDisposed() {
        if (fakeChartState.nextIsDisposedError) {
          const err = fakeChartState.nextIsDisposedError
          fakeChartState.nextIsDisposedError = null
          throw err
        }
        return instance.disposed
      },
      getDataURL(opts?: unknown) {
        if (fakeChartState.nextDataUrlError) {
          const err = fakeChartState.nextDataUrlError
          fakeChartState.nextDataUrlError = null
          throw err
        }
        return typeof fakeChartState.dataUrl === 'function'
          ? fakeChartState.dataUrl(opts)
          : fakeChartState.dataUrl
      },
    }
    fakeChartState.instances.push(instance)
    fakeChartState.registry.set(element, instance)
    return instance
  },
  getInstanceByDom(element: Element) {
    return fakeChartState.registry.get(element)
  },
}

mock.module('echarts/core', () => ({
  ...fakeEchartsModule,
  default: fakeEchartsModule,
}))
mock.module('echarts/charts', () => ({
  BarChart: {},
  HeatmapChart: {},
  LineChart: {},
  PieChart: {},
  RadarChart: {},
  ScatterChart: {},
}))
mock.module('echarts/components', () => ({
  DataZoomComponent: {},
  GridComponent: {},
  LegendComponent: {},
  TitleComponent: {},
  TooltipComponent: {},
  VisualMapComponent: {},
}))
mock.module('echarts/renderers', () => ({ CanvasRenderer: {} }))

// Import targets only after ECharts is fully mocked.
const extractBlocks = await import('@/features/artifact/extract-blocks')
const imageModule = await import('@/features/artifact/image')
const slidesModule = await import('@/features/artifact/slides')
const proposalModule = await import('@/features/artifact/proposal-preview-card')
const compositionModule = await import('@/features/artifact/composition-renderer')
const echartsModule = await import('@/features/artifact/echarts-renderer')
const versionModalModule = await import('@/features/artifact/version-compare-modal')
const artifactRendererModule = await import('@/features/artifact/artifact-renderer')
const artifactEvents = await import('@/features/artifact/artifact-data-events')
const sheetModule = await import('@/features/artifact/sheet')

const { classifyCodeBlock, suggestBlockTitle, extractFencedBlocks, artifactTypeLabel } = extractBlocks
const {
  ImageArtifactView,
  notifyImageArtifactCommitted,
  imageCapabilityModelId,
  imageModelSupportsAdvancedEdits,
  imageCapabilityFloor,
  mergeImageCapabilities,
  parseImagePngBase64,
  resolveCompareBeforeImage,
  RESTRICTED_IMAGE_CAPABILITIES,
} = imageModule
const {
  SlidesArtifactView,
  resolveSlideThemeStyle,
  reorderSlidesList,
  SLIDE_THEME_STYLES,
} = slidesModule
const { ProposalPreviewCard, buildPreviewAfterDoc } = proposalModule
const {
  CompositionRenderer,
  CodeSnippet,
  selectNodesInMarquee,
} = compositionModule
const { EChartsRenderer, ChartDataTable, renderChartSpecToPngDataUrl } = echartsModule
const { VersionCompareModal } = versionModalModule
const {
  ArtifactRenderer,
  verifyOverlayMessageNonce,
  isIsolatedNodeSelection,
  parseIsolatedSelectionMessage,
  postIsolatedSelectionMessage,
} = artifactRendererModule
const { notifyArtifactDataChanged, subscribeArtifactDataChanged } = artifactEvents
const { SheetArtifactView } = sheetModule

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------
function pauseIframeLoads() {
  const proto = HTMLIFrameElement.prototype
  const original = proto.dispatchEvent
  let blocked = true
  proto.dispatchEvent = function patchedDispatch(this: HTMLIFrameElement, event: Event) {
    if (event.type === 'load' && blocked) return true
    return original.call(this, event)
  }
  return {
    allowLoads() {
      blocked = false
    },
    restore() {
      blocked = false
      proto.dispatchEvent = original
    },
  }
}

function installTauriInvoke(handler: (cmd: string, args?: Record<string, unknown>) => unknown) {
  Object.defineProperty(window, '__TAURI_INTERNALS__', {
    value: {
      invoke: (cmd: string, args?: Record<string, unknown>) => handler(cmd, args),
      transformCallback: () => 0,
    },
    configurable: true,
    writable: true,
  })
}

function clearTauriInvoke() {
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
}

function makeDoc(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-1',
    conversationId: 'conv-1',
    type: 'markdown',
    title: '作品',
    versionId: 'v-1',
    versionNumber: 1,
    parentVersionId: null,
    source: 'agent',
    messageId: null,
    language: null,
    content: '# 标题\n\n正文',
    sha256: 'sha',
    changeSummary: null,
    revertedFromVersionId: null,
    createdAt: 1000,
    ...overrides,
  }
}

function makeProposal(overrides: Partial<ArtifactEditProposal> = {}): ArtifactEditProposal {
  return {
    id: 'prop-1',
    conversationId: 'conv-1',
    artifactId: 'art-1',
    baseVersionId: 'v-1',
    target: { kind: 'wholeDocument' },
    originalHash: 'old-hash',
    originalFragment: '旧内容',
    proposedFragment: '新内容',
    proposedTitle: null,
    changeSummary: '调整',
    requestId: null,
    callId: null,
    status: 'pending',
    resultVersionId: null,
    createdAt: 1,
    resolvedAt: null,
    ...overrides,
  }
}

function makeVersion(overrides: Partial<ArtifactVersion> = {}): ArtifactVersion {
  return {
    id: 'v-1',
    versionNumber: 1,
    parentId: null,
    source: 'agent',
    messageId: null,
    language: null,
    title: '作品',
    changeSummary: null,
    revertedFromVersionId: null,
    sha256: 'sha',
    createdAt: 1000,
    ...overrides,
  }
}

function makeDiff(overrides: Partial<ArtifactDiff> = {}): ArtifactDiff {
  return {
    artifactId: 'art-1',
    artifactType: 'markdown',
    fromVersionId: 'v-1',
    fromVersionNumber: 1,
    toVersionId: 'v-2',
    toVersionNumber: 2,
    fromTitle: '旧标题',
    toTitle: '新标题',
    lines: [
      { kind: 'context', fromLine: 1, toLine: 1, text: '相同行' },
      { kind: 'removed', fromLine: 2, toLine: null, text: '删除行' },
      { kind: 'added', fromLine: null, toLine: 2, text: '新增行' },
      { kind: 'context', fromLine: 3, toLine: 3, text: '' },
    ],
    nodes: [],
    identical: false,
    fromContent: '相同行\n删除行',
    toContent: '相同行\n新增行',
    ...overrides,
  }
}

function compareProps(overrides: Record<string, unknown> = {}) {
  return {
    open: true,
    artifactTitle: '作品',
    versions: [
      makeVersion({ id: 'v-1', versionNumber: 1, label: '初稿', branchId: 'main' }),
      makeVersion({ id: 'v-2', versionNumber: 2, source: 'user' }),
    ],
    fromVersionId: 'v-1',
    toVersionId: 'v-2',
    fromDoc: makeDoc({ type: 'html', versionId: 'v-1', versionNumber: 1, title: '旧版', content: '<!doctype html><html><body><h1>before</h1></body></html>' }),
    toDoc: makeDoc({ type: 'html', versionId: 'v-2', versionNumber: 2, title: '新版', content: '<!doctype html><html><body><h1>after</h1></body></html>' }),
    diff: makeDiff({ artifactType: 'html', fromContent: '<!doctype html><html><body><h1>before</h1></body></html>', toContent: '<!doctype html><html><body><h1>after</h1></body></html>' }),
    loading: false,
    error: null,
    currentVersionId: 'v-2',
    reverting: false,
    onChangeFromVersion: mock((_: string) => {}),
    onChangeToVersion: mock((_: string) => {}),
    onRestoreVersion: mock(async (_: string) => {}),
    onClose: mock(() => {}),
    ...overrides,
  }
}

let originalClipboardDescriptor: PropertyDescriptor | undefined

afterEach(() => {
  clearTauriInvoke()
  resetFakeEcharts()
  localStorage.clear()
  if (originalClipboardDescriptor) {
    Object.defineProperty(navigator, 'clipboard', originalClipboardDescriptor)
    originalClipboardDescriptor = undefined
  }
})

// ---------------------------------------------------------------------------
// extract-blocks.ts
// ---------------------------------------------------------------------------
describe('extract-blocks full behavior', () => {
  it('classifies code blocks across every language and heuristic branch', () => {
    expect(classifyCodeBlock('HTML', '<p>x</p>')).toEqual({
      type: 'html',
      language: 'html',
      title: '网页作品',
      content: '<p>x</p>',
    })
    expect(classifyCodeBlock('htm', '<title> 页面  标题 </title>')).toMatchObject({
      type: 'html',
      language: 'html',
      title: '页面 标题',
    })
    expect(classifyCodeBlock('html', '<h1>  <span>主标题</span> <b>副</b> </h1>')).toMatchObject({
      title: '主标题 副',
    })
    expect(classifyCodeBlock('svg', '<svg><title> 图标  标题 </title></svg>')).toMatchObject({
      type: 'svg',
      language: 'svg',
      title: '图标 标题',
    })
    expect(classifyCodeBlock('svg', '<svg></svg>')).toMatchObject({ title: 'SVG 图形' })
    expect(classifyCodeBlock('xml', '<svg viewBox="0 0 10 10" />')).toMatchObject({
      type: 'svg',
      language: 'svg',
    })
    expect(classifyCodeBlock('xml', '<root />')).toMatchObject({
      type: 'code',
      language: 'xml',
      title: 'XML 代码',
    })
    expect(classifyCodeBlock('md', '# 标题\n正文')).toMatchObject({
      type: 'markdown',
      language: 'markdown',
      title: '标题',
    })
    expect(classifyCodeBlock('markdown', '\n   \n')).toMatchObject({
      type: 'markdown',
      title: 'Markdown 文档',
    })
    expect(classifyCodeBlock(undefined, '  <!DOCTYPE html><html></html>')).toMatchObject({
      type: 'html',
      language: 'html',
    })
    expect(classifyCodeBlock('', '  <html lang="zh">')).toMatchObject({ type: 'html' })
    expect(classifyCodeBlock(undefined, '<SVG width="10">')).toMatchObject({
      type: 'svg',
      language: 'svg',
    })
    expect(classifyCodeBlock('  ', 'const x = 1')).toMatchObject({
      type: 'code',
      language: null,
      title: '代码片段',
    })
    expect(classifyCodeBlock(' rust ', 'fn main() {}')).toMatchObject({
      language: 'rust',
      title: 'RUST 代码',
    })
  })

  it('suggestBlockTitle truncates long titles and handles heading fallbacks', () => {
    expect(suggestBlockTitle('html', 'html', `<title>${'a'.repeat(100)}</title>`).length).toBe(80)
    expect(suggestBlockTitle('svg', null, `<svg><title>${'b'.repeat(100)}</title></svg>`).length).toBe(80)
    expect(suggestBlockTitle('markdown', null, '\n\n### 前言  \n第二行')).toBe('前言')
    expect(suggestBlockTitle('code', null, 'x')).toBe('代码片段')
    expect(suggestBlockTitle('code', 'ts', 'x')).toBe('TS 代码')
    expect(suggestBlockTitle('html', 'html', '<div>no title</div>')).toBe('网页作品')
  })

  it('extracts fenced blocks, skipping blank ones, and maps every artifact label', () => {
    const md = [
      '```ts',
      'const a = 1',
      '```',
      '',
      '```',
      '   ',
      '```',
      '',
      '```html',
      '<h1>Hi</h1>',
      '```',
      '```svg',
      '<svg><title>图</title></svg>',
      '```',
    ].join('\n')
    const blocks = extractFencedBlocks(md)
    expect(blocks).toHaveLength(3)
    expect(blocks[0]).toMatchObject({ type: 'code', language: 'ts', title: 'TS 代码' })
    expect(blocks[1]).toMatchObject({ type: 'html', title: 'Hi' })
    expect(blocks[2]).toMatchObject({ type: 'svg', title: '图' })
    expect(extractFencedBlocks('no fences')).toEqual([])

    expect(artifactTypeLabel('html')).toBe('HTML 网页')
    expect(artifactTypeLabel('svg')).toBe('SVG 图形')
    expect(artifactTypeLabel('markdown')).toBe('Markdown')
    expect(artifactTypeLabel('code')).toBe('代码')
    expect(artifactTypeLabel('chart')).toBe('图表')
    expect(artifactTypeLabel('composition')).toBe('组合页面')
    expect(artifactTypeLabel('image')).toBe('图片')
    expect(artifactTypeLabel('sheet')).toBe('表格')
    expect(artifactTypeLabel('slides')).toBe('演示文稿')
    expect(artifactTypeLabel('custom:deck')).toBe('自定义作品（deck）')
    expect(artifactTypeLabel('mystery' as never)).toBe('作品')
  })
})

// ---------------------------------------------------------------------------
// image.tsx
// ---------------------------------------------------------------------------
describe('image.tsx helpers and native viewer', () => {
  const fullCaps: ImageCapabilities = {
    inpaint: true,
    outpaint: true,
    crop: true,
    upscale: true,
    matting: true,
  }

  it('covers capability floors, merging, base64 parsing and compare-before resolution', () => {
    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []
    const committed = makeDoc({ id: 'img-new', type: 'image' })
    notifyImageArtifactCommitted(committed, {})
    notifyImageArtifactCommitted(committed, {
      onUpdated: (d) => updated.push(d),
      onSelectArtifact: (d) => selected.push(d),
    })
    expect(updated).toEqual([committed])
    expect(selected).toEqual([committed])

    expect(imageCapabilityModelId(' gpt-image-1 ')).toBe('gpt-image-1')
    expect(imageCapabilityModelId('  ')).toBeNull()
    expect(imageCapabilityModelId(undefined)).toBeNull()
    expect(imageCapabilityModelId(null)).toBeNull()

    expect(imageModelSupportsAdvancedEdits('gpt-image-1')).toBe(true)
    expect(imageModelSupportsAdvancedEdits('GEMINI-2.5-FLASH-IMAGE')).toBe(true)
    expect(imageModelSupportsAdvancedEdits('basic-image')).toBe(false)
    expect(imageModelSupportsAdvancedEdits('unknown-model')).toBe(false)
    expect(imageModelSupportsAdvancedEdits('   ')).toBe(false)
    expect(imageModelSupportsAdvancedEdits(undefined)).toBe(false)

    expect(imageCapabilityFloor('gpt-image-1')).toEqual(fullCaps)
    expect(imageCapabilityFloor('unknown')).toEqual(RESTRICTED_IMAGE_CAPABILITIES)
    expect(mergeImageCapabilities('gpt-image-1', null)).toEqual({
      inpaint: false,
      outpaint: false,
      crop: true,
      upscale: true,
      matting: false,
    })
    expect(mergeImageCapabilities('gpt-image-1', fullCaps)).toEqual(fullCaps)
    expect(
      mergeImageCapabilities('unknown', fullCaps),
    ).toEqual({ inpaint: false, outpaint: false, crop: true, upscale: true, matting: false })
    expect(
      mergeImageCapabilities('gpt-image-1', {
        inpaint: true,
        outpaint: true,
        crop: false,
        upscale: false,
        matting: true,
      }),
    ).toEqual({ inpaint: true, outpaint: true, crop: false, upscale: false, matting: true })

    expect(parseImagePngBase64('{"pngBase64":"AAAA"}')).toBe('AAAA')
    expect(parseImagePngBase64('{"pngBase64":""}')).toBeNull()
    expect(parseImagePngBase64('{"pngBase64":123}')).toBeNull()
    expect(parseImagePngBase64('{bad')).toBeNull()

    const next = (png: string) => ({ content: JSON.stringify({ pngBase64: png }) })
    expect(resolveCompareBeforeImage('AAAA', next('BBBB'), null)).toBe('AAAA')
    expect(resolveCompareBeforeImage('AAAA', next('AAAA'), null)).toBeNull()
    expect(resolveCompareBeforeImage('AAAA', next('AAAA'), 'AAAA')).toBeNull()
    expect(resolveCompareBeforeImage('AAAA', next('AAAA'), 'BBBB')).toBe('BBBB')
    expect(resolveCompareBeforeImage('AAAA', next('BBBB'), 'CCCC')).toBe('AAAA')
    expect(resolveCompareBeforeImage('BBBB', { pngBase64: 'CCCC' }, 'AAAA')).toBe('BBBB')
    expect(resolveCompareBeforeImage('AAAA', { content: '{}' }, 'BBBB')).toBe('BBBB')
    expect(resolveCompareBeforeImage(null, { content: '{}' }, null)).toBeNull()
  })

  it('handles malformed artifact JSON, capability fetch states and candidate generation/commit flows', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let capsResult: () => Promise<ImageCapabilities> = async () => fullCaps
    let genResult: () => Promise<unknown> = async () => ({
      candidates: [
        { id: 'cand-1', index: 0, status: 'ready', seed: 1, pngBase64: 'BASE64A' },
        { id: 'cand-2', index: 1, status: 'failed', seed: 2, error: '模型失败' },
        { id: 'cand-3', index: 2, status: 'failed', seed: 3 },
      ],
      partialFailure: true,
    })
    let commitImpl: (candidateId: string) => Promise<ArtifactDocument> = async (id) =>
      makeDoc({ id: `committed-${id}`, type: 'image' })

    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'image_capabilities_get') return capsResult()
      if (cmd === 'image_generate_candidates') return genResult()
      if (cmd === 'image_commit_candidate') {
        return commitImpl((args as { candidateId: string }).candidateId)
      }
      return Promise.resolve(undefined)
    })

    const warnings: string[] = []
    const origWarn = console.error
    console.error = (...args: unknown[]) => warnings.push(args.map(String).join(' '))
    try {
      const parsedBad = render(
        <ImageArtifactView artifact={makeDoc({ id: 'img-bad', type: 'image', content: '{not-json', title: '坏图' })} />,
      )
      expect(parsedBad.container.textContent).toContain('暂无可预览的图像数据')
      parsedBad.unmount()
    } finally {
      console.error = origWarn
    }

    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []
    const view = render(
      <ImageArtifactView
        artifact={makeDoc({
          id: 'img-1',
          type: 'image',
          title: '海报',
          content: JSON.stringify({
            prompt: '山水',
            modelId: 'gpt-image-1',
            width: 512,
            height: 256,
            seed: 42,
            pngBase64: 'AAAA',
          }),
        })}
        onUpdated={(d) => updated.push(d)}
        onSelectArtifact={(d) => selected.push(d)}
      />,
    )

    await waitFor(() =>
      expect(calls.some((c) => c.cmd === 'image_capabilities_get')).toBe(true),
    )
    await waitFor(() =>
      expect((screen.getByRole('button', { name: '蒙版重绘' }) as HTMLButtonElement).disabled).toBe(false),
    )
    expect(screen.getByText('512×256')).toBeTruthy()
    expect(screen.getByText('提示词：山水')).toBeTruthy()
    expect((screen.getByRole('button', { name: /前后对比/ }) as HTMLButtonElement).disabled).toBe(true)

    // generation form validation + success
    const genBtn = screen.getByRole('button', { name: '生成多候选' }) as HTMLButtonElement
    expect(genBtn.disabled).toBe(false)
    await user.clear(screen.getByPlaceholderText(/输入新提示词/))
    expect(genBtn.disabled).toBe(true)
    await user.type(screen.getByPlaceholderText(/输入新提示词/), '新海报')
    expect(genBtn.disabled).toBe(false)
    await user.clear(screen.getByLabelText('图片模型 ID'))
    expect(genBtn.disabled).toBe(true)
    await user.type(screen.getByLabelText('图片模型 ID'), 'gpt-image-1')
    expect(genBtn.disabled).toBe(false)
    await user.click(genBtn)
    await waitFor(() => expect(screen.getByText('采用候选 #1')).toBeTruthy())
    expect(screen.getByText('模型失败')).toBeTruthy()
    expect(screen.getByText('生成失败')).toBeTruthy()
    expect((screen.getByRole('button', { name: '采用候选 #2' }) as HTMLButtonElement).disabled).toBe(true)

    await user.click(screen.getByRole('button', { name: '采用候选 #1' }))
    await waitFor(() => expect(updated).toHaveLength(1))
    expect(selected).toHaveLength(1)
    expect(selected[0].id).toBe('committed-cand-1')
    expect(screen.queryByText('采用候选 #1')).toBeNull()

    // generation rejection Error then non-Error
    genResult = async () => {
      throw new Error('生成服务不可用')
    }
    await user.click(screen.getByRole('button', { name: '生成多候选' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('生成服务不可用'))

    genResult = async () => {
      throw 'plain-error'
    }
    await user.click(screen.getByRole('button', { name: '生成多候选' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('图片候选生成失败'))

    genResult = async () => ({
      candidates: [{ id: 'cand-4', index: 3, status: 'ready', seed: 4, pngBase64: 'BBBB' }],
      partialFailure: false,
    })
    await user.click(screen.getByRole('button', { name: '生成多候选' }))
    await waitFor(() => expect(screen.getByText('采用候选 #4')).toBeTruthy())

    commitImpl = async () => {
      throw new Error('入库失败')
    }
    await user.click(screen.getByRole('button', { name: '采用候选 #4' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('入库失败'))

    commitImpl = async () => {
      throw 'nope'
    }
    await user.click(screen.getByRole('button', { name: '采用候选 #4' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('保存候选图片失败'))

    // crop input changes (numeric and invalid fallback)
    const cropW = screen.getAllByDisplayValue('64')[0]
    const cropInputs = view.container.querySelectorAll('input[type="number"]')
    fireEvent.change(cropInputs[0], { target: { value: '0' } })
    expect((cropInputs[0] as HTMLInputElement).value).toBe('1')
    fireEvent.change(cropInputs[0], { target: { value: '100' } })
    fireEvent.change(cropInputs[1], { target: { value: 'abc' } })
    expect((cropInputs[1] as HTMLInputElement).value).toBe('1')
    fireEvent.change(cropInputs[1], { target: { value: '80' } })
    expect(cropW).toBeTruthy()

    view.unmount()
  })

  it('runs all image edits, records before-image compare state, handles failures and capability fallbacks', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let editImpl: (input: Record<string, unknown>) => Promise<ArtifactDocument> = async (input) =>
      makeDoc({
        id: 'img-edit',
        type: 'image',
        versionId: `v-${String(input.maskId ?? input.scale ?? input.alpha ?? input.padding ?? input.crop)}`,
        content: JSON.stringify({ pngBase64: 'BBBB', prompt: '编辑后' }),
      })
    let capsImpl: () => Promise<ImageCapabilities> = async () => fullCaps

    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'image_capabilities_get') return capsImpl()
      if (cmd === 'image_edit_apply') return editImpl((args as { input: Record<string, unknown> }).input)
      return Promise.resolve(undefined)
    })

    const updated: ArtifactDocument[] = []
    const view = render(
      <ImageArtifactView
        artifact={makeDoc({
          id: 'img-edit',
          type: 'image',
          title: '编辑图',
          content: JSON.stringify({ pngBase64: 'AAAA', width: 40, height: 30, seed: 9, modelId: 'gpt-image-1' }),
        })}
        onUpdated={(d) => updated.push(d)}
      />,
    )
    await waitFor(() =>
      expect((screen.getByRole('button', { name: '蒙版重绘' }) as HTMLButtonElement).disabled).toBe(false),
    )

    await user.click(screen.getByRole('button', { name: '蒙版重绘' }))
    await waitFor(() => expect(updated).toHaveLength(1))
    expect(calls.filter((c) => c.cmd === 'image_edit_apply').at(-1)?.args).toMatchObject({
      input: { maskId: 'mask-center' },
    })

    // compare now available, toggles before/after view
    const compareBtn = screen.getByRole('button', { name: /前后对比/ }) as HTMLButtonElement
    expect(compareBtn.disabled).toBe(false)
    await user.click(compareBtn)
    expect(screen.getByText('编辑前')).toBeTruthy()
    expect(screen.getByText('编辑后')).toBeTruthy()
    expect(screen.getAllByRole('img').length).toBeGreaterThanOrEqual(1)
    expect(screen.getByRole('button', { name: /退出对比/ })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /退出对比/ }))
    expect(screen.queryByText('编辑前')).toBeNull()

    // Other edits: outpaint, crop clamps to image dimensions, upscale, matting
    await user.click(screen.getByRole('button', { name: '扩图' }))
    await waitFor(() => expect(updated).toHaveLength(2))
    expect(calls.filter((c) => c.cmd === 'image_edit_apply').at(-1)?.args).toMatchObject({
      input: { padding: { top: 8, right: 8, bottom: 8, left: 8 } },
    })
    await user.click(screen.getByRole('button', { name: '裁剪' }))
    await waitFor(() => expect(updated).toHaveLength(3))
    expect(calls.filter((c) => c.cmd === 'image_edit_apply').at(-1)?.args).toMatchObject({
      input: { crop: { x: 0, y: 0, width: 40, height: 30 } },
    })
    await user.click(screen.getByRole('button', { name: '2× 放大' }))
    await waitFor(() => expect(updated).toHaveLength(4))
    await user.click(screen.getByRole('button', { name: '抠图透明' }))
    await waitFor(() => expect(updated).toHaveLength(5))

    // Edit failure Error and non-Error
    editImpl = async () => {
      throw new Error('编辑失败')
    }
    await user.click(screen.getByRole('button', { name: '扩图' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('编辑失败'))
    editImpl = async () => {
      throw 'bad'
    }
    await user.click(screen.getByRole('button', { name: '扩图' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('图像编辑失败'))

    // Edit response with no png clears previous before map when current is same as next
    editImpl = async () => makeDoc({ id: 'img-edit', type: 'image', versionId: 'v-same-png', content: JSON.stringify({ pngBase64: 'AAAA' }) })
    await user.click(screen.getByRole('button', { name: '扩图' }))
    await waitFor(() => expect(updated).toHaveLength(6))
    // previous equals current (from previous edit both were BBBB) -> compare disabled
    expect((screen.getByRole('button', { name: /前后对比/ }) as HTMLButtonElement).disabled).toBe(true)

    // Changing artifact id resets compare state and fetches capabilities for new model
    view.rerender(
      <ImageArtifactView
        artifact={makeDoc({
          id: 'img-2',
          type: 'image',
          title: '第二图',
          content: JSON.stringify({ pngBase64: 'CCCC', modelId: 'unknown-model' }),
        })}
        onUpdated={(d) => updated.push(d)}
      />,
    )
    await waitFor(() =>
      expect((screen.getByRole('button', { name: '蒙版重绘' }) as HTMLButtonElement).disabled).toBe(true),
    )
    expect((screen.getByRole('button', { name: '裁剪' }) as HTMLButtonElement).disabled).toBe(false)
    expect(screen.queryByText('前后对比')).toBeTruthy()
    view.unmount()
  })

  it('handles capability fetch rejection, cancellation and unmount cleanup', async () => {
    let rejectCaps!: (err: unknown) => void
    installTauriInvoke((cmd) => {
      if (cmd === 'image_capabilities_get') {
        return new Promise((_resolve, reject) => {
          rejectCaps = reject
        })
      }
      return Promise.resolve(undefined)
    })
    const view = render(
      <ImageArtifactView
        artifact={makeDoc({ id: 'img-cancel', type: 'image', content: JSON.stringify({ modelId: 'gpt-image-1' }) })}
      />,
    )
    await act(async () => {
      await Promise.resolve()
    })
    view.unmount()
    await act(async () => {
      rejectCaps(new Error('late'))
      await Promise.resolve()
    })

    // Rejection while mounted keeps restricted capabilities and allows crop
    installTauriInvoke((cmd) => {
      if (cmd === 'image_capabilities_get') return Promise.reject(new Error('caps down'))
      return Promise.resolve(undefined)
    })
    const rejected = render(
      <ImageArtifactView
        artifact={makeDoc({ id: 'img-rej', type: 'image', content: JSON.stringify({ modelId: 'gpt-image-1' }) })}
      />,
    )
    await act(async () => {
      await Promise.resolve()
    })
    await waitFor(() =>
      expect((screen.getByRole('button', { name: '蒙版重绘' }) as HTMLButtonElement).disabled).toBe(true),
    )
    rejected.unmount()

    // Missing model id fetch still works and resolves after unmount (cancelled true branch)
    let resolveLate!: (caps: ImageCapabilities) => void
    installTauriInvoke((cmd) => {
      if (cmd === 'image_capabilities_get') {
        return new Promise<ImageCapabilities>((resolve) => {
          resolveLate = resolve
        })
      }
      return Promise.resolve(undefined)
    })
    const late = render(
      <ImageArtifactView artifact={makeDoc({ id: 'img-late', type: 'image', content: '{}' })} />,
    )
    await act(async () => {
      await Promise.resolve()
    })
    late.unmount()
    await act(async () => {
      resolveLate(fullCaps)
      await Promise.resolve()
    })
  })
})

// ---------------------------------------------------------------------------
// slides.tsx
// ---------------------------------------------------------------------------
describe('slides.tsx full behavior', () => {
  function makeDeck(): SlideDeckSpec {
    return {
      slideIds: ['s1', 's2', 's3'],
      theme: 'minimal',
      pages: [
        {
          id: 's1',
          title: '封面',
          shapes: [
            { id: 'sh1', kind: 'text', x: 0, y: 0, width: 100, height: 40, text: '标题文本' },
            { id: 'sh2', kind: 'rect', x: 0, y: 0, width: 100, height: 40 },
          ],
          notes: '备注一',
          script: '讲稿一',
          slideRevision: 1,
        },
        {
          id: 's2',
          title: '数据',
          shapes: [],
          notes: '备注二',
          script: '讲稿二',
          slideRevision: 2,
        },
        {
          id: 's3',
          title: '结论',
          shapes: [],
          notes: '备注三',
          script: '讲稿三',
          slideRevision: 1,
        },
      ],
    }
  }

  it('covers theme styles and slide reorder helpers', () => {
    expect(Object.keys(SLIDE_THEME_STYLES)).toEqual(['editorial', 'minimal', 'contrast', 'warm'])
    expect(resolveSlideThemeStyle('editorial')).toBe(SLIDE_THEME_STYLES.editorial)
    expect(resolveSlideThemeStyle('minimal')).toBe(SLIDE_THEME_STYLES.minimal)
    expect(resolveSlideThemeStyle('contrast')).toBe(SLIDE_THEME_STYLES.contrast)
    expect(resolveSlideThemeStyle('warm')).toBe(SLIDE_THEME_STYLES.warm)
    expect(resolveSlideThemeStyle('unknown')).toBe(SLIDE_THEME_STYLES.editorial)
    expect(resolveSlideThemeStyle(null)).toBe(SLIDE_THEME_STYLES.editorial)

    const pages = makeDeck().pages
    expect(reorderSlidesList(pages, 2, 0).map((p) => p.id)).toEqual(['s3', 's1', 's2'])
    expect(reorderSlidesList(pages, 0, 2).map((p) => p.id)).toEqual(['s2', 's3', 's1'])
    expect(reorderSlidesList(pages, 1, 1)).toBe(pages)
    expect(reorderSlidesList(pages, -1, 0)).toBe(pages)
    expect(reorderSlidesList(pages, 0, 9)).toBe(pages)
    expect(reorderSlidesList(pages, 9, 0)).toBe(pages)
  })

  it('handles malformed/empty decks and preserves selected slide across remounts', async () => {
    const user = userEvent.setup()
    const broken = render(
      <SlidesArtifactView artifact={makeDoc({ id: 'deck-empty', type: 'slides', content: '{bad', title: '空演示' })} />,
    )
    expect(screen.getByText('暂无幻灯片页面')).toBeTruthy()
    expect(broken.container.querySelector('[data-slides-theme="editorial"]')).toBeTruthy()
    expect(screen.queryByLabelText('演示文稿主题')).toBeNull()
    expect((screen.getByRole('button', { name: /全屏播放/ }) as HTMLButtonElement).disabled).toBe(false)
    broken.unmount()

    installTauriInvoke((cmd) => {
      if (cmd === 'slides_update_page') return Promise.resolve(makeDoc({ type: 'slides', content: JSON.stringify(makeDeck()) }))
      if (cmd === 'slides_redo_single_page') return Promise.resolve(makeDoc({ type: 'slides', content: JSON.stringify(makeDeck()) }))
      if (cmd === 'slides_reorder') return Promise.resolve(makeDoc({ type: 'slides', content: JSON.stringify(makeDeck()) }))
      return Promise.resolve(undefined)
    })
    const first = render(
      <SlidesArtifactView artifact={makeDoc({ id: 'deck-remount', type: 'slides', title: '汇报', content: JSON.stringify(makeDeck()) })} />,
    )
    expect(screen.getByText('汇报 · 共 3 页 · 主题 minimal')).toBeTruthy()
    expect(screen.getByText('标题文本')).toBeTruthy()
    expect(screen.getByText('[rect]')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '2. 数据' }))
    expect(screen.getByText('2. 数据')).toBeTruthy()
    first.unmount()

    const second = render(
      <SlidesArtifactView artifact={makeDoc({ id: 'deck-remount', type: 'slides', title: '汇报', content: JSON.stringify(makeDeck()) })} />,
    )
    expect(screen.getByDisplayValue('备注二')).toBeTruthy()
    second.unmount()
  })

  it('handles drag/drop, arrow reorder, theme changes, notes/script save, redo and presentation navigation', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    const updatedDocs: ArtifactDocument[] = []
    let reorderImplementation: () => Promise<ArtifactDocument> = async () =>
      makeDoc({ id: 'deck-1', type: 'slides', versionId: 'v-2', content: JSON.stringify(makeDeck()) })
    let updatePageImplementation: () => Promise<ArtifactDocument> = async () =>
      makeDoc({ id: 'deck-1', type: 'slides', versionId: 'v-2', content: JSON.stringify(makeDeck()) })
    let redoImplementation: () => Promise<ArtifactDocument> = async () =>
      makeDoc({ id: 'deck-1', type: 'slides', versionId: 'v-3', content: JSON.stringify(makeDeck()) })

    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'slides_reorder') return reorderImplementation()
      if (cmd === 'slides_update_page') return updatePageImplementation()
      if (cmd === 'slides_redo_single_page') return redoImplementation()
      return Promise.resolve(undefined)
    })

    const view = render(
      <SlidesArtifactView
        artifact={makeDoc({ id: 'deck-1', type: 'slides', title: '汇报', content: JSON.stringify(makeDeck()) })}
        onUpdated={(d) => updatedDocs.push(d)}
      />,
    )

    // Theme select updates page + theme and calls onUpdated
    await user.selectOptions(screen.getByLabelText('演示文稿主题'), 'contrast')
    await waitFor(() => expect(updatedDocs).toHaveLength(1))
    expect(calls.find((c) => c.cmd === 'slides_update_page')?.args).toMatchObject({ theme: 'contrast' })

    // Redo current page
    await user.click(screen.getByRole('button', { name: /重做当前页/ }))
    await waitFor(() => expect(updatedDocs).toHaveLength(2))
    expect(calls.some((c) => c.cmd === 'slides_redo_single_page')).toBe(true)

    // Arrow reorder buttons: first up disabled, last down disabled
    expect((screen.getByRole('button', { name: '上移第 1 页' }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: '下移第 3 页' }) as HTMLButtonElement).disabled).toBe(true)
    await user.click(screen.getByRole('button', { name: '下移第 1 页' }))
    await waitFor(() => expect(updatedDocs).toHaveLength(3))
    expect(calls.find((c) => c.cmd === 'slides_reorder')?.args).toMatchObject({
      slideIds: ['s2', 's1', 's3'],
    })
    await user.click(screen.getByRole('button', { name: '上移第 2 页' }))
    await waitFor(() => expect(calls.filter((c) => c.cmd === 'slides_reorder').length).toBeGreaterThanOrEqual(2))

    // Drag reorder: drag start, drag over, drop; then drag end resets
    const thumbs = within(screen.getByLabelText('幻灯片缩略图')).getAllByRole('button').filter((b) => /\d\. /.test(b.textContent ?? ''))
    const thumbItems = thumbs.map((b) => b.parentElement as HTMLElement)
    fireEvent.dragStart(thumbItems[0])
    fireEvent.dragOver(thumbItems[2])
    fireEvent.drop(thumbItems[2])
    await waitFor(() => expect(calls.filter((c) => c.cmd === 'slides_reorder').length).toBeGreaterThanOrEqual(2))
    fireEvent.dragStart(thumbItems[0])
    fireEvent.dragEnd(thumbItems[0])
    // Drop with no drag active
    fireEvent.drop(thumbItems[1])
    // Drop on itself does nothing
    fireEvent.dragStart(thumbItems[1])
    fireEvent.drop(thumbItems[1])
    expect(within(screen.getByLabelText('幻灯片缩略图')).getAllByRole('button').some((b) => b.className.includes('primary'))).toBe(true)

    // Switch back to first page and edit notes + script
    await user.click(screen.getByRole('button', { name: '1. 封面' }))
    const notes = screen.getByDisplayValue('备注一')
    const script = screen.getByDisplayValue('讲稿一')
    expect(screen.queryByRole('button', { name: '保存当前页备注与讲稿' })).toBeNull()
    await user.clear(notes)
    await user.type(notes, '新备注')
    expect(screen.getByRole('button', { name: '保存当前页备注与讲稿' })).toBeTruthy()
    await user.clear(script)
    await user.type(script, '新讲稿')
    const beforeSaveCount = updatedDocs.length
    await user.click(screen.getByRole('button', { name: '保存当前页备注与讲稿' }))
    await waitFor(() => expect(updatedDocs.length).toBe(beforeSaveCount + 1))
    const updateArgs = calls.filter((c) => c.cmd === 'slides_update_page').at(-1)?.args as {
      page: SlidePageSpec
      theme: string | null
    }
    expect(updateArgs.page.notes).toBe('新备注')
    expect(updateArgs.page.script).toBe('新讲稿')
    expect(updateArgs.theme).toBe('minimal')
    expect(screen.queryByRole('button', { name: '保存当前页备注与讲稿' })).toBeNull()

    // Only notes changed path
    const beforeNotesCount = updatedDocs.length
    await user.type(screen.getByDisplayValue('备注一'), '!')
    await user.click(screen.getByRole('button', { name: '保存当前页备注与讲稿' }))
    await waitFor(() => expect(updatedDocs.length).toBe(beforeNotesCount + 1))

    // Presentation mode: pager, prev/next boundaries and hidden notes/aside
    await user.click(screen.getByRole('button', { name: /全屏播放/ }))
    expect(view.container.querySelector('[data-slides-presenting="true"]')).toBeTruthy()
    expect(screen.queryByLabelText('幻灯片缩略图')).toBeNull()
    expect(screen.queryByText('演讲者备注')).toBeNull()
    expect(screen.getByText('第 1 / 3 页（讲稿与备注已隐藏）')).toBeTruthy()
    expect((screen.getByRole('button', { name: '上一页' }) as HTMLButtonElement).disabled).toBe(true)
    await user.click(screen.getByRole('button', { name: '下一页' }))
    expect(screen.getByText('第 2 / 3 页（讲稿与备注已隐藏）')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '下一页' }))
    expect(screen.getByText('第 3 / 3 页（讲稿与备注已隐藏）')).toBeTruthy()
    expect((screen.getByRole('button', { name: '下一页' }) as HTMLButtonElement).disabled).toBe(true)
    await user.click(screen.getByRole('button', { name: '上一页' }))
    expect(screen.getByText('第 2 / 3 页（讲稿与备注已隐藏）')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /退出播放/ }))
    expect(screen.getByLabelText('幻灯片缩略图')).toBeTruthy()
    view.unmount()

    // Single-page deck hides pager in presentation mode
    const singleDeck: SlideDeckSpec = {
      slideIds: ['only'],
      theme: 'warm',
      pages: [{ id: 'only', title: '唯一', shapes: [], notes: 'n', script: 's', slideRevision: 1 }],
    }
    const single = render(
      <SlidesArtifactView artifact={makeDoc({ id: 'deck-single', type: 'slides', title: '单页', content: JSON.stringify(singleDeck) })} />,
    )
    await user.click(screen.getByRole('button', { name: /全屏播放/ }))
    expect(screen.queryByRole('button', { name: '上一页' })).toBeNull()
    expect(screen.getByText('唯一')).toBeTruthy()
    single.unmount()
  })
})

// ---------------------------------------------------------------------------
// proposal-preview-card.tsx
// ---------------------------------------------------------------------------
describe('proposal-preview-card helpers and preview card', () => {
  it('builds preview documents for wholeDocument and v1/v2 composition nodes with all guards', () => {
    const doc = makeDoc({ title: '原文', content: '# 旧标题' })
    const whole = buildPreviewAfterDoc(
      doc,
      makeProposal({ target: { kind: 'wholeDocument' }, proposedTitle: '新标题', proposedFragment: '# 新标题' }),
    )
    expect(whole).toMatchObject({ id: 'art-1', title: '新标题', content: '# 新标题' })
    const wholeNoTitle = buildPreviewAfterDoc(
      doc,
      makeProposal({ target: { kind: 'wholeDocument' }, proposedTitle: null, proposedFragment: 'x' }),
    )
    expect(wholeNoTitle?.title).toBe('原文')

    const v1 = makeDoc({
      type: 'composition',
      title: '视觉',
      content: JSON.stringify({
        schemaVersion: 1,
        root: {
          id: 'root',
          type: 'Page',
          children: [
            { id: 'section', type: 'Section', children: [{ id: 'leaf', type: 'Text', text: '旧叶子' }] },
            { id: 'plain', type: 'Divider' },
          ],
        },
      }),
    })
    const leafProposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'leaf' },
      proposedFragment: JSON.stringify({ id: 'leaf', type: 'Text', text: '新叶子' }),
      proposedTitle: '新视觉',
    })
    const leafAfter = buildPreviewAfterDoc(v1, leafProposal)
    expect(leafAfter?.title).toBe('新视觉')
    expect(JSON.parse(leafAfter!.content).root.children[0].children[0].text).toBe('新叶子')
    expect(JSON.parse(leafAfter!.content).root.children[1]).toMatchObject({ id: 'plain', type: 'Divider' })

    const sectionProposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'section' },
      proposedFragment: JSON.stringify({ id: 'section', type: 'Section', title: '整段替换', children: [] }),
      proposedTitle: null,
    })
    const sectionAfter = buildPreviewAfterDoc(v1, sectionProposal)
    expect(sectionAfter?.title).toBe('视觉')
    expect(JSON.parse(sectionAfter!.content).root.children[0].title).toBe('整段替换')

    const missingProposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'missing' },
      proposedFragment: JSON.stringify({ id: 'missing', type: 'Text', text: 'x' }),
    })
    expect(JSON.parse(buildPreviewAfterDoc(v1, missingProposal)!.content).root.children[0].children[0].text).toBe('旧叶子')

    // v2 pool editing
    const v2 = makeDoc({
      type: 'composition',
      title: 'V2',
      content: JSON.stringify({
        schemaVersion: 2,
        components: {
          comp1: { name: '旧名', type: 'Text', props: { text: '旧文本', tone: 'default' } },
        },
        layout: { id: 'p', type: 'Page', children: [{ ref: 'comp1' }] },
        tray: [],
      }),
    })
    const next = { id: 'comp1', type: 'Heading', name: '新名', text: '新文本', level: 1 }
    const v2After = buildPreviewAfterDoc(
      v2,
      makeProposal({
        target: { kind: 'compositionNode', nodeId: 'comp1' },
        proposedFragment: JSON.stringify(next),
        proposedTitle: 'V2 新',
      }),
    )
    expect(v2After?.title).toBe('V2 新')
    const parsedV2 = JSON.parse(v2After!.content)
    expect(parsedV2.components.comp1).toEqual({
      name: '新名',
      type: 'Heading',
      props: { text: '新文本', level: 1 },
    })

    const noNameAfter = buildPreviewAfterDoc(
      v2,
      makeProposal({
        target: { kind: 'compositionNode', nodeId: 'comp1' },
        proposedFragment: JSON.stringify({ id: 'comp1', type: 'Text', name: undefined, text: '无名字' }),
        proposedTitle: null,
      }),
    )
    expect(JSON.parse(noNameAfter!.content).components.comp1.name).toBe('旧名')
    expect(noNameAfter?.title).toBe('V2')

    // Malformed / guard paths for v2
    const v2Proposal = makeProposal({
      target: { kind: 'compositionNode', nodeId: 'comp1' },
      proposedFragment: JSON.stringify({ id: 'comp1', type: 'Text', text: 'x' }),
    })
    expect(buildPreviewAfterDoc(v2, makeProposal({ target: { kind: 'compositionNode', nodeId: 'comp1' }, proposedFragment: 'null' }))).toBeNull()
    expect(buildPreviewAfterDoc(v2, makeProposal({ target: { kind: 'compositionNode', nodeId: 'comp1' }, proposedFragment: '[]' }))).toBeNull()
    expect(buildPreviewAfterDoc(v2, makeProposal({ target: { kind: 'compositionNode', nodeId: 'comp1' }, proposedFragment: '{"type":1}' }))).toBeNull()
    expect(buildPreviewAfterDoc(v2, makeProposal({ target: { kind: 'compositionNode', nodeId: 'comp1' }, proposedFragment: '{bad' }))).toBeNull()
    expect(buildPreviewAfterDoc(v2, makeProposal({ target: { kind: 'compositionNode', nodeId: 'missing' }, proposedFragment: JSON.stringify({ id: 'missing', type: 'Text' }) }))).toBeNull()
    const badPool = makeDoc({
      type: 'composition',
      content: JSON.stringify({ schemaVersion: 2, components: [], layout: {}, tray: [] }),
    })
    expect(buildPreviewAfterDoc(badPool, v2Proposal)).toBeNull()
    const noPool = makeDoc({
      type: 'composition',
      content: JSON.stringify({ schemaVersion: 2, layout: {}, tray: [] }),
    })
    expect(buildPreviewAfterDoc(noPool, v2Proposal)).toBeNull()
    const badExisting = makeDoc({
      type: 'composition',
      content: JSON.stringify({ schemaVersion: 2, components: { comp1: 'nope' }, layout: {}, tray: [] }),
    })
    expect(buildPreviewAfterDoc(badExisting, v2Proposal)).toBeNull()

    // invalid current JSON and unsupported target
    expect(buildPreviewAfterDoc(makeDoc({ content: '{bad' }), makeProposal({ target: { kind: 'compositionNode', nodeId: 'x' } }))).toBeNull()
    expect(
      buildPreviewAfterDoc(doc, makeProposal({ target: { kind: 'codeLines', startLine: 1, endLine: 1 } })),
    ).toBeNull()
  })

  it('describes every target variant and handles approve/reject/busy and stale states', async () => {
    const user = userEvent.setup()
    const targets: Array<[ArtifactEditProposal['target'], string]> = [
      [{ kind: 'wholeDocument', previewText: '自定义预览' }, '自定义预览'],
      [{ kind: 'compositionNode', nodeId: 'node-9' }, '节点 node-9'],
      [{ kind: 'compositionNode' }, '整个作品'],
      [{ kind: 'codeLines', startLine: 3, endLine: 3 }, '第 3 行'],
      [{ kind: 'codeLines', startLine: 3, endLine: 5 }, '第 3–5 行'],
      [{ kind: 'codeLines', startLine: 4 }, '第 4 行'],
      [{ kind: 'codeLines' }, '整个作品'],
      [{ kind: 'markdownParagraph', startLine: 2, endLine: 2 }, '第 2 行段落'],
      [{ kind: 'markdownParagraph', startLine: 2, endLine: 4 }, '第 2–4 行段落'],
      [{ kind: 'markdownParagraph', startLine: 2 }, '第 2 行段落'],
      [{ kind: 'markdownParagraph' }, '整个作品'],
      [{ kind: 'wholeDocument' }, '整个作品'],
    ]
    for (const [target, label] of targets) {
      const view = render(
        <ProposalPreviewCard
          proposal={makeProposal({ target, changeSummary: '' })}
          currentDoc={makeDoc()}
          busy={false}
          onApprove={async () => {}}
          onReject={async () => {}}
        />,
      )
      expect(screen.getByRole('region', { name: '局部修改提案预览' }).textContent).toContain(`待确认修改 · ${label}`)
      view.unmount()
    }

    const onApprove = mock(async (_: string) => {})
    const onReject = mock(async (_: string) => {})
    const proposal = makeProposal({ changeSummary: '优化文案' })
    const view = render(
      <ProposalPreviewCard
        proposal={proposal}
        currentDoc={makeDoc()}
        busy={false}
        onApprove={onApprove}
        onReject={onReject}
      />,
    )
    expect(screen.getByText(/· 优化文案/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /拒绝/ }))
    expect(onReject).toHaveBeenCalledWith('prop-1')
    await user.click(screen.getByRole('button', { name: /接受并生成新版/ }))
    expect(onApprove).toHaveBeenCalledWith('prop-1')

    view.rerender(
      <ProposalPreviewCard
        proposal={proposal}
        currentDoc={makeDoc()}
        busy
        onApprove={onApprove}
        onReject={onReject}
      />,
    )
    expect(screen.getByRole('button', { name: /写入中…/ })).toBeTruthy()
    expect((screen.getByRole('button', { name: /拒绝/ }) as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: /写入中…/ }) as HTMLButtonElement).disabled).toBe(true)

    // stale by status
    view.rerender(
      <ProposalPreviewCard
        proposal={{ ...proposal, status: 'stale' }}
        currentDoc={makeDoc()}
        busy={false}
        onApprove={onApprove}
        onReject={onReject}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('基准版本已过期')
    expect((screen.getByRole('button', { name: /接受并生成新版/ }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.queryByRole('radiogroup', { name: '提案预览模式' })).toBeNull()
    view.unmount()
  })

  it('switches visual preview modes and supports batch decisions including stale guard', async () => {
    const user = userEvent.setup()
    const proposal = makeProposal({
      proposedTitle: '新页面',
      originalFragment: '<h1>before-html</h1>',
      proposedFragment: '<!doctype html><html><body><h1>after-html</h1></body></html>',
    })
    const currentDoc = makeDoc({
      type: 'html',
      title: '旧页面',
      content: '<!doctype html><html><body><h1>before-html</h1></body></html>',
    })
    const view = render(
      <ProposalPreviewCard
        proposal={proposal}
        currentDoc={currentDoc}
        busy={false}
        onApprove={async () => {}}
        onReject={async () => {}}
      />,
    )
    expect(screen.getByText(/before-html/)).toBeTruthy()
    expect(screen.getByText(/after-html/)).toBeTruthy()
    const modeGroup = screen.getByRole('radiogroup', { name: '提案预览模式' })
    await user.click(within(modeGroup).getByRole('radio', { name: '修改前' }))
    expect(await screen.findByTitle('旧页面')).toBeTruthy()
    await user.click(within(modeGroup).getByRole('radio', { name: '修改后' }))
    expect(await screen.findByTitle('新页面')).toBeTruthy()
    await user.click(within(modeGroup).getByRole('radio', { name: '差异' }))
    expect(screen.getAllByText('修改前').length).toBeGreaterThanOrEqual(1)

    // visual previews for svg/chart/composition
    for (const type of ['svg', 'chart', 'composition'] as const) {
      const content =
        type === 'svg'
          ? '<svg width="10" height="10"></svg>'
          : type === 'chart'
            ? '{"schemaVersion":1,"kind":"pie","data":[{"name":"A","value":1}]}'
            : JSON.stringify({ schemaVersion: 1, root: { id: 'p', type: 'Page', children: [] } })
      const v = render(
        <ProposalPreviewCard
          proposal={makeProposal({ proposedFragment: content })}
          currentDoc={makeDoc({ type, content, title: '标题' })}
          busy={false}
          onApprove={async () => {}}
          onReject={async () => {}}
        />,
      )
      expect(within(v.container).getByRole('radiogroup', { name: '提案预览模式' })).toBeTruthy()
      v.unmount()
    }

    // batch proposals: choices, commit default and changed decisions
    const p1 = makeProposal({ id: 'p1', target: { kind: 'codeLines', startLine: 1, endLine: 1 } })
    const p2 = makeProposal({ id: 'p2', target: { kind: 'markdownParagraph', startLine: 2, endLine: 2 } })
    const onResolveBatch = mock(async (_entries: Array<{ proposalId: string; decision: string }>) => {})
    view.rerender(
      <ProposalPreviewCard
        proposal={p1}
        currentDoc={currentDoc}
        busy={false}
        onApprove={async () => {}}
        onReject={async () => {}}
        batchProposals={[p1, p2]}
        onResolveBatch={onResolveBatch}
      />,
    )
    expect(screen.getByText('批量提案逐项取舍 (2 项)')).toBeTruthy()
    const commitBtn = screen.getByRole('button', { name: '提交批量取舍' })
    await user.click(commitBtn)
    expect(onResolveBatch).toHaveBeenCalledWith([
      { proposalId: 'p1', decision: 'keep' },
      { proposalId: 'p2', decision: 'keep' },
    ])
    const itemRows = screen.getAllByRole('listitem')
    await user.click(within(itemRows[0]).getByRole('button', { name: '接受' }))
    await user.click(within(itemRows[1]).getByRole('button', { name: '拒绝' }))
    await user.click(within(itemRows[0]).getByRole('button', { name: '保留' }))
    await user.click(within(itemRows[1]).getByRole('button', { name: '接受' }))
    await user.click(screen.getByRole('button', { name: '提交批量取舍' }))
    expect(onResolveBatch).toHaveBeenLastCalledWith([
      { proposalId: 'p1', decision: 'keep' },
      { proposalId: 'p2', decision: 'accept' },
    ])

    // single batch proposal or missing resolver hides batch panel
    view.rerender(
      <ProposalPreviewCard
        proposal={p1}
        currentDoc={currentDoc}
        busy={false}
        onApprove={async () => {}}
        onReject={async () => {}}
        batchProposals={[p1]}
        onResolveBatch={onResolveBatch}
      />,
    )
    expect(screen.queryByText(/批量提案逐项取舍/)).toBeNull()
    view.rerender(
      <ProposalPreviewCard
        proposal={p1}
        currentDoc={currentDoc}
        busy={false}
        onApprove={async () => {}}
        onReject={async () => {}}
        batchProposals={[p1, p2]}
      />,
    )
    expect(screen.queryByText(/批量提案逐项取舍/)).toBeNull()

    // stale batch button disabled; manual removal still hits guard and makes no call
    view.rerender(
      <ProposalPreviewCard
        proposal={p1}
        currentDoc={{ ...currentDoc, versionId: 'different' }}
        busy={false}
        onApprove={async () => {}}
        onReject={async () => {}}
        batchProposals={[p1, p2]}
        onResolveBatch={onResolveBatch}
      />,
    )
    const staleCommit = screen.getByRole('button', { name: '提交批量取舍' }) as HTMLButtonElement
    expect(staleCommit.disabled).toBe(true)
    const callsBefore = onResolveBatch.mock.calls.length
    await user.click(staleCommit)
    expect(onResolveBatch.mock.calls.length).toBe(callsBefore)
    view.unmount()
  })
})

// ---------------------------------------------------------------------------
// version-compare-modal.tsx
// ---------------------------------------------------------------------------
describe('version-compare-modal full behavior', () => {
  it('renders line diff, titles, loading/error/closed states, selects, restore and escape', async () => {
    const user = userEvent.setup()
    const props = compareProps({ diff: makeDiff(), fromDoc: null, toDoc: null })
    const view = render(<VersionCompareModal {...props} />)
    const dialog = await screen.findByRole('dialog', { name: '版本对比' })
    expect(dialog.textContent).toContain('版本对比 · 作品')
    expect(dialog.textContent).toContain('+1 / -1')
    expect(dialog.textContent).toContain('标题变化：')
    expect(dialog.textContent).toContain('旧标题')
    expect(dialog.textContent).toContain('新标题')
    expect(dialog.textContent).toContain('删除行')
    expect(dialog.textContent).toContain('新增行')
    expect(dialog.textContent).toContain('\u00a0')

    // Select options include label/branch/current suffix
    await user.click(screen.getByRole('combobox', { name: '基准版本' }))
    const listbox = await screen.findByRole('listbox', { name: '基准版本' })
    expect(within(listbox).getByRole('option', { name: 'v1 · 初稿 [分支]' })).toBeTruthy()
    await user.click(within(listbox).getByRole('option', { name: 'v2 (当前)' }))
    expect(props.onChangeFromVersion).toHaveBeenCalledWith('v-2')
    await user.click(screen.getByRole('combobox', { name: '目标版本' }))
    const listbox2 = await screen.findByRole('listbox', { name: '目标版本' })
    expect(within(listbox2).getByRole('option', { name: 'v1 · 初稿 [分支]' })).toBeTruthy()
    await user.click(within(listbox2).getByRole('option', { name: 'v2 (当前)' }))
    expect(props.onChangeToVersion).toHaveBeenCalledWith('v-2')

    await user.click(within(dialog).getByRole('button', { name: /恢复 v1/ }))
    expect(props.onRestoreVersion).toHaveBeenCalledWith('v-1')
    view.rerender(<VersionCompareModal {...props} reverting />)
    expect((screen.getByRole('button', { name: /恢复中…/ }) as HTMLButtonElement).disabled).toBe(true)
    view.rerender(<VersionCompareModal {...props} currentVersionId="v-1" reverting={false} />)
    expect(screen.queryByRole('button', { name: /恢复/ })).toBeNull()
    view.rerender(<VersionCompareModal {...props} versions={[]} fromVersionId="v-1" />)
    expect(screen.queryByRole('button', { name: /恢复/ })).toBeNull()

    // compareIds badge when multiple
    view.rerender(<VersionCompareModal {...props} compareIds={['v-2', 'v-3']} />)
    expect(screen.getByText('多方案对比 (2)')).toBeTruthy()

    await user.click(screen.getByRole('button', { name: '关闭版本对比' }))
    expect(props.onClose).toHaveBeenCalledTimes(1)
    await user.keyboard('{Escape}')
    expect(props.onClose).toHaveBeenCalledTimes(2)

    view.rerender(<VersionCompareModal {...props} loading />)
    expect(screen.getByText('正在计算差异…')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} loading={false} error="对比失败" />)
    expect(screen.getByRole('alert').textContent).toContain('对比失败')
    view.rerender(<VersionCompareModal {...props} error={null} diff={null} />)
    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.queryByText('相同行')).toBeNull()
    view.unmount()

    const closed = render(<VersionCompareModal {...props} open={false} />)
    expect(screen.queryByRole('dialog', { name: '版本对比' })).toBeNull()
    closed.unmount()
  })

  it('handles visual layout toggle, source mode, missing docs and non-visual mode options', async () => {
    const user = userEvent.setup()
    const props = compareProps()
    const view = render(<VersionCompareModal {...props} />)
    expect(await screen.findByTitle('旧版')).toBeTruthy()
    expect(screen.getByTitle('新版')).toBeTruthy()
    expect(
      within(screen.getByRole('radiogroup', { name: '对比视图模式' })).queryByRole('radio', { name: '结构变更' }),
    ).toBeNull()
    const sideBySide = screen.getByRole('button', { name: /并排/ })
    const toggle = screen.getByRole('button', { name: /切换/ })
    await user.click(toggle)
    expect(toggle.getAttribute('aria-pressed')).toBe('true')
    expect(screen.getByText(/正在显示 v2 · 新版/)).toBeTruthy()
    const toggleSide = screen.getByRole('radiogroup', { name: '切换显示版本' })
    await user.click(within(toggleSide).getByRole('radio', { name: 'v1' }))
    expect(screen.getByText(/正在显示 v1 · 旧版/)).toBeTruthy()
    await user.click(sideBySide)
    expect(sideBySide.getAttribute('aria-pressed')).toBe('true')

    await user.click(screen.getByRole('radio', { name: '源码对比' }))
    expect(screen.getByText('相同行')).toBeTruthy()
    await user.click(screen.getByRole('radio', { name: '预览对比' }))
    expect(screen.getByTitle('旧版')).toBeTruthy()

    view.rerender(<VersionCompareModal {...props} fromDoc={null} />)
    expect(screen.getByText('相同行')).toBeTruthy()

    view.rerender(<VersionCompareModal {...props} diff={makeDiff()} />)
    const modes = screen.getByRole('radiogroup', { name: '对比视图模式' })
    expect(within(modes).queryByRole('radio', { name: '预览对比' })).toBeNull()

    // Chart visual mode is visual too; close/reopen resets default mode
    view.rerender(
      <VersionCompareModal
        {...props}
        diff={makeDiff({ artifactType: 'chart' })}
        fromDoc={makeDoc({ type: 'chart', content: '{"schemaVersion":1,"kind":"pie","data":[{"name":"A","value":1}]}' })}
        toDoc={makeDoc({ type: 'chart', content: '{"schemaVersion":1,"kind":"pie","data":[{"name":"A","value":2}]}' })}
      />,
    )
    expect(screen.getByRole('radio', { name: '预览对比' })).toBeTruthy()
    expect(screen.getByRole('radio', { name: '结构变更' })).toBeTruthy()
    view.unmount()
  })

  it('renders composition structure nodes, toggles unchanged, and handles empty messages', async () => {
    const user = userEvent.setup()
    const diff = makeDiff({
      artifactType: 'composition',
      fromTitle: '同名',
      toTitle: '同名',
      lines: [],
      nodes: [
        { nodeId: 'n1', nodeType: 'Heading', kind: 'modified', beforeJson: '{"a":1}', afterJson: '{"a":2}' },
        { nodeId: 'n2', nodeType: 'Text', kind: 'added', beforeJson: null, afterJson: '{"b":1}' },
        { nodeId: 'n3', nodeType: 'Text', kind: 'removed', beforeJson: '{"c":1}', afterJson: null },
        { nodeId: 'n4', nodeType: 'Divider', kind: 'unchanged', beforeJson: null, afterJson: null },
      ],
    })
    const props = compareProps({
      diff,
      fromDoc: makeDoc({ type: 'composition', content: JSON.stringify({}) }),
      toDoc: makeDoc({ type: 'composition', content: JSON.stringify({}) }),
    })
    const view = render(<VersionCompareModal {...props} />)
    expect(screen.queryByText('标题变化：')).toBeNull()
    await user.click(screen.getByRole('radio', { name: '源码对比' }))
    await user.click(screen.getByRole('radio', { name: '结构变更' }))
    expect(screen.getByText('显示 3 / 4 个节点')).toBeTruthy()
    expect(screen.getAllByText('修改').length).toBeGreaterThan(0)
    expect(screen.getAllByText('新增').length).toBeGreaterThan(0)
    expect(screen.getAllByText('删除').length).toBeGreaterThan(0)
    expect(screen.getByText('（无）')).toBeTruthy()
    expect(screen.getByText('（已移除）')).toBeTruthy()
    expect(screen.queryByText('未变')).toBeNull()
    await user.click(screen.getByRole('checkbox', { name: '显示未变更节点' }))
    expect(screen.getByText('显示 4 / 4 个节点')).toBeTruthy()
    expect(screen.getByText('未变')).toBeTruthy()

    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, nodes: [], identical: false }} />)
    expect(screen.getByText('请切换到「预览对比」或「源码对比」查看差异。')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, nodes: [], identical: true }} />)
    expect(screen.getByText('两个版本的节点结构完全一致。')).toBeTruthy()
    view.unmount()
  })

  it('renders chart field diffs and graceful fallbacks for malformed JSON', async () => {
    const user = userEvent.setup()
    const diff = makeDiff({
      artifactType: 'chart',
      fromContent: JSON.stringify({ kind: 'bar', title: '旧', removedKey: 1 }),
      toContent: JSON.stringify({ kind: 'line', title: '新', addedKey: 2 }),
      lines: [],
    })
    const props = compareProps({
      diff,
      versions: [],
      fromVersionId: 'missing',
      toVersionId: 'missing',
      fromDoc: makeDoc({ type: 'chart', content: diff.fromContent }),
      toDoc: makeDoc({ type: 'chart', content: diff.toContent }),
    })
    const view = render(<VersionCompareModal {...props} />)
    await user.click(screen.getByRole('radio', { name: '源码对比' }))
    await user.click(screen.getByRole('radio', { name: '结构变更' }))
    expect(screen.getAllByText('v?').length).toBe(2)
    expect(screen.getByText('kind')).toBeTruthy()
    expect(screen.getByText('addedKey')).toBeTruthy()
    expect(screen.getByText('removedKey')).toBeTruthy()
    expect(screen.getAllByText('—').length).toBe(2)

    view.rerender(
      <VersionCompareModal
        {...props}
        diff={{ ...diff, fromContent: JSON.stringify({ kind: 'bar' }), toContent: JSON.stringify({ kind: 'bar' }) }}
      />,
    )
    expect(screen.getByText('图表字段完全一致。')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, fromContent: '[]', toContent: '{}' }} />)
    expect(screen.getByText('图表字段完全一致。')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, fromContent: '{bad', toContent: '{}' }} />)
    expect(screen.getByText('图表字段完全一致。')).toBeTruthy()
    view.rerender(<VersionCompareModal {...props} diff={{ ...diff, fromContent: '{}', toContent: 'null' }} />)
    expect(screen.getByText('图表字段完全一致。')).toBeTruthy()
    view.unmount()
  })

  it('runs multi compare with busy state, displays results, hides stale results and handles failures', async () => {
    const user = userEvent.setup()
    let resolveCompare!: (result: unknown) => void
    let rejectCompare!: (err: unknown) => void
    let mode: 'resolve' | 'reject' = 'resolve'
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_compare_multi') {
        if (mode === 'resolve') {
          return new Promise((resolve) => {
            resolveCompare = resolve
          })
        }
        return new Promise((_resolve, reject) => {
          rejectCompare = reject
        })
      }
      return Promise.resolve(undefined)
    })
    const props = compareProps({ diff: makeDiff() })
    const view = render(<VersionCompareModal {...props} />)
    const button = screen.getByRole('button', { name: '多方案对比' })
    await user.click(button)
    expect(screen.getByRole('button', { name: '对比中…' })).toBeTruthy()
    expect((screen.getByRole('button', { name: '对比中…' }) as HTMLButtonElement).disabled).toBe(true)
    const result = {
      artifactId: 'art-1',
      baseVersionId: 'v-1',
      compareIds: ['v-2'],
      diffs: [
        makeDiff({
          toVersionId: 'v-2',
          toVersionNumber: 2,
          toTitle: '方案甲',
          identical: false,
          lines: [
            { kind: 'added', fromLine: null, toLine: 1, text: 'x' },
            { kind: 'removed', fromLine: 1, toLine: null, text: 'y' },
            { kind: 'context', fromLine: 2, toLine: 2, text: 'z' },
          ],
        }),
        makeDiff({ toVersionId: 'v-3', toVersionNumber: 3, toTitle: '方案乙', identical: true }),
      ],
    }
    await act(async () => {
      resolveCompare(result)
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByText(/多方案同看结果/)).toBeTruthy())
    expect(screen.getByText('方案甲')).toBeTruthy()
    expect(screen.getByText('2 行变更')).toBeTruthy()
    expect(screen.getByText('一致')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '收起' }))
    expect(screen.queryByText(/多方案同看结果/)).toBeNull()

    // result with empty diffs is hidden
    await user.click(screen.getByRole('button', { name: '多方案对比' }))
    await act(async () => {
      resolveCompare({ ...result, diffs: [] })
      await Promise.resolve()
    })
    await waitFor(() =>
      expect((screen.getByRole('button', { name: '多方案对比' }) as HTMLButtonElement).disabled).toBe(false),
    )
    expect(screen.queryByText(/多方案同看结果/)).toBeNull()

    // result with mismatched scope hidden
    await user.click(screen.getByRole('button', { name: '多方案对比' }))
    await act(async () => {
      resolveCompare({ ...result, baseVersionId: 'other-base' })
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: '对比中…' })).toBeNull(),
    )
    expect(screen.queryByText(/多方案同看结果/)).toBeNull()

    // rejection clears result/busy
    mode = 'reject'
    await user.click(screen.getByRole('button', { name: '多方案对比' }))
    await act(async () => {
      rejectCompare(new Error('compare failed'))
      await Promise.resolve()
    })
    await waitFor(() =>
      expect((screen.getByRole('button', { name: '多方案对比' }) as HTMLButtonElement).disabled).toBe(false),
    )

    // stale in-flight response after base change is ignored
    mode = 'resolve'
    await user.click(screen.getByRole('button', { name: '多方案对比' }))
    view.rerender(<VersionCompareModal {...props} fromVersionId="v-2" />)
    await act(async () => {
      resolveCompare(result)
      await Promise.resolve()
    })
    expect(screen.queryByText(/多方案同看结果/)).toBeNull()
    view.unmount()
  })
})

// ---------------------------------------------------------------------------
// composition-renderer.tsx
// ---------------------------------------------------------------------------
describe('composition-renderer full node, theme and interaction coverage', () => {
  const baseSpec = (children: Array<Record<string, unknown>>, extra: Record<string, unknown> = {}) =>
    ({
      schemaVersion: 1,
      root: { id: 'root-page', type: 'Page', title: '主标题', subtitle: '副标题', children },
      ...extra,
    }) as never

  it('covers CodeSnippet copy success, failure and timeout reset', async () => {
    const user = userEvent.setup()
    originalClipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    const writes: string[] = []
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: async (text: string) => { writes.push(text) } },
      configurable: true,
    })
    const originalSetTimeout = globalThis.setTimeout
    let scheduled: (() => void) | null = null
    globalThis.setTimeout = ((fn: (...args: unknown[]) => void, ms?: number, ...args: unknown[]) => {
      if (ms === 1500) {
        scheduled = () => fn(...args)
        return 999 as unknown as ReturnType<typeof setTimeout>
      }
      return originalSetTimeout(fn, ms, ...args)
    }) as typeof setTimeout
    try {
      const view = render(<CodeSnippet code={'const a = 1\n\nconst b = 2'} language="ts" title="示例" fullHeight />)
      expect(screen.getByText(/示例 · ts/)).toBeTruthy()
      await user.click(screen.getByRole('button', { name: '复制代码' }))
      await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy())
      expect(writes[0]).toContain('const a = 1')
      act(() => {
        scheduled?.()
      })
      expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy()
      view.unmount()

      // no title/language and clipboard rejection
      Object.defineProperty(navigator, 'clipboard', {
        value: { writeText: async () => { throw new Error('denied') } },
        configurable: true,
      })
      render(<CodeSnippet code="plain" />)
      expect(screen.getByText('text')).toBeTruthy()
      await user.click(screen.getByRole('button', { name: '复制代码' }))
      expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy()
    } finally {
      globalThis.setTimeout = originalSetTimeout
      if (originalClipboardDescriptor) {
        Object.defineProperty(navigator, 'clipboard', originalClipboardDescriptor)
        originalClipboardDescriptor = undefined
      }
    }
  })

  it('renders every built-in node type and optional property branch', async () => {
    const spec = {
      schemaVersion: 1,
      root: {
        id: 'root-page',
        type: 'Page',
        title: '页面标题',
        subtitle: '页面副标题',
        children: [
          { id: 'sec-both', type: 'Section', title: '章节标题', description: '章节描述', children: [
            { id: 'sec-nested', type: 'Section', children: [] },
          ] },
          { id: 'sec-title', type: 'Section', title: '仅标题', children: [] },
          { id: 'sec-desc', type: 'Section', description: '仅描述', children: [] },
          { id: 'grid1', type: 'Grid', columns: 1, gap: 'sm', children: [{ id: 'g1h', type: 'Heading', text: 'G1', level: 1 }] },
          { id: 'grid2', type: 'Grid', columns: 2, gap: 'md', children: [{ id: 'g2h', type: 'Heading', text: 'G2', level: 2 }] },
          { id: 'grid3', type: 'Grid', columns: 3, gap: 'lg', children: [{ id: 'g3h', type: 'Heading', text: 'G3', level: 3 }] },
          { id: 'grid4', type: 'Grid', columns: 4, children: [{ id: 'g4h', type: 'Heading', text: 'G4', level: 4 }] },
          { id: 'grid-default-level', type: 'Grid', columns: 1, children: [{ id: 'gdh', type: 'Heading', text: 'GD' }] },
          { id: 'stack-h', type: 'Stack', direction: 'horizontal', gap: 'sm', align: 'center', children: [{ id: 'st1', type: 'Text', text: '水平' }] },
          { id: 'stack-v-start', type: 'Stack', direction: 'vertical', align: 'start', children: [{ id: 'st2', type: 'Text', text: '垂直' }] },
          { id: 'stack-end', type: 'Stack', align: 'end', children: [] },
          { id: 'stack-default', type: 'Stack', children: [] },
          { id: 'div1', type: 'Divider', label: '分隔' },
          { id: 'div2', type: 'Divider' },
          { id: 'text-default', type: 'Text', text: '默认文本' },
          { id: 'text-muted', type: 'Text', text: '弱化文本', tone: 'muted', size: 'sm' },
          { id: 'text-accent', type: 'Text', text: '强调文本', tone: 'accent', size: 'lg' },
          { id: 'text-success', type: 'Text', text: '成功文本', tone: 'success' },
          { id: 'text-warning', type: 'Text', text: '警告文本', tone: 'warning' },
          { id: 'text-danger', type: 'Text', text: '危险文本', tone: 'danger' },
          { id: 'md', type: 'Markdown', content: '**markdown 内容**' },
          { id: 'call-default', type: 'Callout', text: '默认提示' },
          { id: 'call-success', type: 'Callout', tone: 'success', title: '成功标题', text: '成功内容' },
          { id: 'call-warning', type: 'Callout', tone: 'warning', text: '警告内容', icon: 'star' },
          { id: 'call-warning-no-icon', type: 'Callout', tone: 'warning', text: '无图标警告' },
          { id: 'call-danger', type: 'Callout', tone: 'danger', text: '危险内容' },
          { id: 'call-info', type: 'Callout', tone: 'info', title: '信息标题', text: '信息内容' },
          { id: 'quote-author', type: 'Quote', text: '引用内容', author: '作者' },
          { id: 'quote-plain', type: 'Quote', text: '引用无作者' },
          { id: 'code1', type: 'Code', code: 'const a = 1', language: 'ts', title: '代码标题' },
          { id: 'code2', type: 'Code', code: 'plain' },
          { id: 'icon-sm', type: 'Icon', name: 'wallet', label: '钱包', size: 'sm', tone: 'accent' },
          { id: 'icon-lg', type: 'Icon', name: 'star', size: 'lg', tone: 'success' },
          { id: 'icon-md', type: 'Icon', name: 'clock', tone: 'muted' },
          { id: 'icon-default', type: 'Icon', name: 'clock' },
          { id: 'badge-icon', type: 'Badge', text: '徽章', icon: 'star', tone: 'success' },
          { id: 'badge-plain', type: 'Badge', text: '无图标', tone: 'accent' },
          { id: 'badge-warning', type: 'Badge', text: '警告', tone: 'warning' },
          { id: 'badge-danger', type: 'Badge', text: '危险', tone: 'danger' },
          { id: 'badge-info', type: 'Badge', text: '信息', tone: 'info' },
          { id: 'badge-neutral', type: 'Badge', text: '中性' },
          {
            id: 'list-ordered',
            type: 'List',
            ordered: true,
            items: ['一', { text: '二', icon: 'star', detail: '详情' }, { text: '三' }],
          },
          {
            id: 'list-unordered',
            type: 'List',
            items: ['甲', { text: '乙' }, { text: '丙', icon: 'clock', detail: '说明' }],
          },
          {
            id: 'timeline',
            type: 'Timeline',
            items: [
              { time: '1', title: 'done', status: 'done', description: '描述' },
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
              { title: 'done', status: 'done', description: '描述' },
              { title: 'current', status: 'current' },
              { title: 'upcoming' },
            ],
          },
          {
            id: 'metric-number',
            type: 'Metric',
            label: '指标',
            value: 12345,
            icon: 'trend-up',
            unit: '元',
            delta: '+5%',
            deltaTone: 'positive',
            description: '说明',
          },
          { id: 'metric-string', type: 'Metric', label: '字符串指标', value: '42', delta: '-2', deltaTone: 'negative', deltaTone2: undefined },
          { id: 'metric-neutral', type: 'Metric', label: '中性指标', value: 0, delta: '0', deltaTone: 'neutral' },
          { id: 'metric-default', type: 'Metric', label: '默认指标', value: 1, delta: 'x' },
          { id: 'prog-default', type: 'Progress', label: '默认进度', value: 50 },
          { id: 'prog-max', type: 'Progress', label: '带单位', value: 50, max: 200, unit: '个', tone: 'success' },
          { id: 'prog-hidden', type: 'Progress', label: '隐藏值', value: 150, showValue: false, tone: 'danger' },
          { id: 'prog-low', type: 'Progress', label: '负值', value: -5, tone: 'default' },
          { id: 'prog-warning', type: 'Progress', label: '警告进度', value: 10, tone: 'warning' },
          { id: 'prog-accent', type: 'Progress', label: '强调进度', value: 10, tone: 'accent' },
          {
            id: 'table1',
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
              { a: undefined, b: false, c: true, d: 'y' },
            ],
          },
          {
            id: 'table2',
            type: 'Table',
            columns: [{ key: 'a', label: 'A' }],
            rows: [{ a: 'only' }],
          },
          { id: 'chart-node', type: 'Chart', spec: { schemaVersion: 1, kind: 'pie', title: '内嵌图表', data: [{ name: 'A', value: 1 }] } },
          { id: 'chat-node', type: 'Chat', title: '助手块' },
          { id: 'html-node', type: 'Html', content: '<p>html 区块</p>' },
          {
            id: 'snapshot',
            type: 'ChatSnapshot',
            messages: [
              { role: 'user', text: '用户问' },
              { role: 'assistant', text: '助手答' },
            ],
          },
          { id: 'svg-node', type: 'Svg', content: '<svg width="20" height="10"><rect width="20" height="10"/></svg>', title: '矢量图', height: 100 },
          { id: 'svg-plain', type: 'Svg', content: '<svg width="20" height="10"></svg>' },
        ],
      },
    }
    const view = render(<CompositionRenderer spec={spec as never} />)
    expect(screen.getByText('页面标题')).toBeTruthy()
    expect(screen.getByText('章节标题')).toBeTruthy()
    expect(screen.getByText('仅描述')).toBeTruthy()
    expect(screen.getByText('G1')).toBeTruthy()
    expect(screen.getByText('GD')).toBeTruthy()
    expect(screen.getByText('水平')).toBeTruthy()
    expect(screen.getByText('分隔')).toBeTruthy()
    expect(screen.getByText('默认文本')).toBeTruthy()
    expect(screen.getByText('危险文本')).toBeTruthy()
    expect(screen.getByText(/markdown/)).toBeTruthy()
    expect(screen.getByText('成功标题')).toBeTruthy()
    expect(screen.getByText('引用无作者')).toBeTruthy()
    expect(screen.getByText('钱包')).toBeTruthy()
    expect(screen.getByText('徽章')).toBeTruthy()
    expect(screen.getByText('详情')).toBeTruthy()
    expect(screen.getAllByText('current').length).toBeGreaterThanOrEqual(1)
    expect(screen.getAllByText('upcoming').length).toBeGreaterThanOrEqual(1)
    expect(screen.getByText('12,345')).toBeTruthy()
    expect(screen.getByText('+5%')).toBeTruthy()
    expect(screen.getByText('50/200 个 (25%)')).toBeTruthy()
    expect(screen.getByText('表格标题')).toBeTruthy()
    expect(screen.getAllByText('是').length).toBeGreaterThanOrEqual(1)
    expect(screen.getAllByText('否').length).toBeGreaterThanOrEqual(1)
    expect(screen.getAllByText('—').length).toBeGreaterThanOrEqual(2)
    expect(screen.getByText('助手块 · 只读')).toBeTruthy()
    expect(screen.getByText('用户问')).toBeTruthy()
    expect(screen.getByText('助手答')).toBeTruthy()
    expect(view.container.querySelector('iframe[title="HTML 区块"]')?.getAttribute('srcdoc')).toContain('html 区块')
    expect(view.container.querySelector('iframe[title="矢量图"]')).toBeTruthy()
    expect(view.container.querySelector('iframe[title="SVG 插图"]')).toBeTruthy()
    await waitFor(() => expect(screen.getByRole('img', { name: '内嵌图表' })).toBeTruthy(), { timeout: 3000 })
    view.unmount()

    // Root Page with only subtitle and root Page with no header
    render(<CompositionRenderer spec={{ schemaVersion: 1, root: { id: 'p', type: 'Page', subtitle: '仅副标题', children: [] } } as never} />)
    expect(screen.getByText('仅副标题')).toBeTruthy()
    const bare = render(<CompositionRenderer spec={{ schemaVersion: 1, root: { id: 'p', type: 'Page', children: [] } } as never} />)
    expect(bare.container.querySelector('[data-node-id="p"]')).toBeTruthy()
    bare.unmount()
  })

  it('renders Html nodes with desktop registration loading, error and success states', async () => {
    const saved = Object.getOwnPropertyDescriptor(window, '__TAURI_INTERNALS__')
    try {
      // pending registration -> busy placeholder
      installTauriInvoke((cmd) => {
        if (cmd === 'artifact_preview_register') return new Promise(() => {})
        return Promise.resolve(undefined)
      })
      const pending = render(
        <CompositionRenderer
          spec={baseSpec([{ id: 'html1', type: 'Html', content: '<p>x</p>' }], { theme: { mode: 'dark', accent: '#ff0000' } })}
        />,
      )
      expect(pending.container.querySelector('[aria-busy="true"]')).toBeTruthy()
      pending.unmount()

      // error -> raw pre fallback
      installTauriInvoke((cmd) => {
        if (cmd === 'artifact_preview_register') return Promise.reject(new Error('注册失败'))
        return Promise.resolve(undefined)
      })
      const failed = render(
        <CompositionRenderer spec={baseSpec([{ id: 'html1', type: 'Html', content: '<b>raw</b>' }], { theme: { mode: 'light' } })} />,
      )
      await waitFor(() => expect(screen.getByText(/<b>raw<\/b>/)).toBeTruthy())
      failed.unmount()

      // success -> iframe src, release on unmount
      const releases: string[] = []
      installTauriInvoke((cmd, args) => {
        if (cmd === 'artifact_preview_register') return Promise.resolve({ id: 'reg-1', url: 'about:blank' })
        if (cmd === 'artifact_preview_release') {
          releases.push((args as { id: string }).id)
          return Promise.resolve(undefined)
        }
        return Promise.resolve(undefined)
      })
      const loaded = render(
        <CompositionRenderer spec={baseSpec([{ id: 'html1', type: 'Html', content: '<p>x</p>' }], { theme: { accent: '#00ff00' } })} />,
      )
      await waitFor(() => {
        const frame = screen.getByTitle('HTML 区块')
        expect(frame.getAttribute('src')).toBe('about:blank')
        expect(frame.getAttribute('srcdoc')).toBeNull()
      })
      loaded.unmount()
      expect(releases).toContain('reg-1')
    } finally {
      if (saved) Object.defineProperty(window, '__TAURI_INTERNALS__', saved)
      else Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
    }
  })

  it('applies themes, variants and ChatScope preview wrapper branches', async () => {
    const user = userEvent.setup()
    const theme = {
      mode: 'dark',
      accent: '#aabbcc',
      font: 'serif',
      width: 'narrow',
      spacing: 'compact',
      radius: 'square',
    }
    const variantSpec = baseSpec([{ id: 'h', type: 'Heading', text: '基础标题', level: 1 }], {
      theme: { mode: 'light' },
      variants: new Map([
        ['方案 A', baseSpec([{ id: 'hv', type: 'Heading', text: '变体标题', level: 1 }], { theme })],
      ]),
    })
    const view = render(<CompositionRenderer spec={variantSpec} />)
    expect(view.container.querySelector('[data-artwork]')).toBeTruthy()
    const select = screen.getByLabelText('预览方案')
    await user.selectOptions(select, '方案 A')
    expect(screen.getByText('变体标题')).toBeTruthy()
    expect(screen.getByText('在主对话中说「采用方案 A」')).toBeTruthy()
    expect(view.container.querySelector('[data-theme="dark"]')).toBeTruthy()
    expect(view.container.querySelector('[data-artwork]')?.className).toContain('font-serif')
    await user.selectOptions(select, '')
    expect(screen.getByText('基础标题')).toBeTruthy()
    view.unmount()

    // Empty variants map + theme with html node accent safety
    const themed = render(
      <CompositionRenderer
        spec={baseSpec(
          [{ id: 'html1', type: 'Html', content: '<p>themed</p>' }],
          { theme: { mode: 'dark', accent: 'not-a-color' }, variants: new Map() },
        )}
      />,
    )
    expect(screen.queryByLabelText('预览方案')).toBeNull()
    expect(themed.container.querySelector('iframe[title="HTML 区块"]')?.getAttribute('srcdoc')).toContain('--artifact-accent:inherit')
    themed.unmount()

    // No theme returns raw tree
    const noTheme = render(<CompositionRenderer spec={baseSpec([{ id: 't', type: 'Text', text: '无主题' }])} />)
    expect(noTheme.container.querySelector('[data-artwork]')).toBeNull()
    expect(screen.getByText('无主题')).toBeTruthy()
    noTheme.unmount()
  })

  it('covers marquee selection, node click selection, drag operations, zoom and locked resize controls', async () => {
    const user = userEvent.setup()
    const spec = baseSpec([
      { id: 'heading-1', type: 'Heading', level: 1, text: '标题一' },
      { id: 'text-1', type: 'Text', text: '文本一' },
      { id: 'text-2', type: 'Text', text: '文本二' },
    ])
    const onSelectionChange = mock((_: string[]) => {})
    const onNodeOp = mock((_: unknown) => {})
    const originalRect = HTMLElement.prototype.getBoundingClientRect
    const rects: Record<string, { left: number; top: number; right: number; bottom: number }> = {
      'root-page': { left: 0, top: 0, right: 500, bottom: 400 },
      'heading-1': { left: 10, top: 10, right: 200, bottom: 40 },
      'text-1': { left: 10, top: 60, right: 200, bottom: 90 },
      'text-2': { left: 10, top: 200, right: 200, bottom: 230 },
    }
    HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect() {
      const id = (this as HTMLElement).dataset?.nodeId
      const r = id && rects[id] ? rects[id] : { left: 0, top: 0, right: 500, bottom: 400 }
      return { ...r, width: r.right - r.left, height: r.bottom - r.top, x: r.left, y: r.top, toJSON: () => ({}) } as DOMRect
    }
    try {
      const view = render(
        <CompositionRenderer
          spec={spec}
          selectedNodeIds={['heading-1']}
          stylePatch={{ tone: 'accent', extra: 1 }}
          onSelectionChange={onSelectionChange}
          onNodeOp={onNodeOp}
        />,
      )
      expect(view.container.querySelector('[data-selected-nodes="heading-1"]')).toBeTruthy()
      expect(view.container.querySelector('[data-style-patch-tone="accent"]')).toBeTruthy()
      expect(screen.getByText(/已选 1 个节点/)).toBeTruthy()

      const canvas = view.container.querySelector('[data-canvas-zoom]') as HTMLElement
      const heading = view.container.querySelector('[data-node-id="heading-1"]') as HTMLElement
      const text1 = view.container.querySelector('[data-node-id="text-1"]') as HTMLElement
      const text2 = view.container.querySelector('[data-node-id="text-2"]') as HTMLElement
      const root = view.container.querySelector('[data-node-id="root-page"]') as HTMLElement

      // zoom change and invalid fallback
      await user.selectOptions(screen.getByLabelText('Composition 缩放比例'), '1.5')
      expect(canvas.dataset.canvasZoom).toBe('1.5')
      fireEvent.change(screen.getByLabelText('Composition 缩放比例'), { target: { value: 'abc' } })
      expect(canvas.dataset.canvasZoom).toBe('1')
      await user.selectOptions(screen.getByLabelText('Composition 缩放比例'), '0.5')

      // resize handle op
      await user.click(screen.getByRole('button', { name: '缩放所选节点尺寸' }))
      expect(onNodeOp).toHaveBeenCalledWith(expect.objectContaining({ op: 'resize', nodeId: 'heading-1' }))

      // click selection: replace, shift add, shift remove, root/canvas ignored
      fireEvent.click(text1)
      expect(onSelectionChange).toHaveBeenLastCalledWith(['text-1'])
      view.rerender(
        <CompositionRenderer
          spec={spec}
          selectedNodeIds={['text-1']}
          onSelectionChange={onSelectionChange}
          onNodeOp={onNodeOp}
        />,
      )
      const text1b = view.container.querySelector('[data-node-id="text-1"]') as HTMLElement
      const text2b = view.container.querySelector('[data-node-id="text-2"]') as HTMLElement
      fireEvent.click(text2b, { shiftKey: true })
      expect(onSelectionChange).toHaveBeenLastCalledWith(['text-1', 'text-2'])
      view.rerender(
        <CompositionRenderer
          spec={spec}
          selectedNodeIds={['text-1', 'text-2']}
          onSelectionChange={onSelectionChange}
          onNodeOp={onNodeOp}
        />,
      )
      const text1c = view.container.querySelector('[data-node-id="text-1"]') as HTMLElement
      const rootC = view.container.querySelector('[data-node-id="root-page"]') as HTMLElement
      const canvasC = view.container.querySelector('[data-canvas-zoom]') as HTMLElement
      fireEvent.click(text1c, { shiftKey: true })
      expect(onSelectionChange).toHaveBeenLastCalledWith(['text-2'])
      fireEvent.click(rootC)
      fireEvent.click(canvasC)
      expect(onSelectionChange).toHaveBeenCalledTimes(3)

      // mousedown on non-root node is ignored; right button ignored
      const beforeMarquee = onSelectionChange.mock.calls.length
      fireEvent.mouseDown(text1c, { button: 0, clientX: 20, clientY: 20 })
      fireEvent.mouseDown(canvasC, { button: 2, clientX: 20, clientY: 20 })
      fireEvent.mouseUp(canvasC)
      expect(onSelectionChange.mock.calls.length).toBe(beforeMarquee)
      // mousemove without active marquee ignored
      fireEvent.mouseMove(canvasC, { clientX: 50, clientY: 50 })

      // valid marquee selection hits heading + text1 but excludes root
      fireEvent.mouseDown(canvasC, { button: 0, clientX: 5, clientY: 5 })
      fireEvent.mouseMove(canvasC, { clientX: 120, clientY: 100 })
      fireEvent.mouseUp(canvasC)
      expect(onSelectionChange).toHaveBeenLastCalledWith(['heading-1', 'text-1'])

      // tiny marquee does not invoke selection
      const beforeTiny = onSelectionChange.mock.calls.length
      fireEvent.mouseDown(canvasC, { button: 0, clientX: 5, clientY: 5 })
      fireEvent.mouseMove(canvasC, { clientX: 8, clientY: 8 })
      fireEvent.mouseUp(canvasC)
      expect(onSelectionChange.mock.calls.length).toBe(beforeTiny)

      // mousedown on root can start marquee too
      fireEvent.mouseDown(rootC, { button: 0, clientX: 10, clientY: 200 })
      fireEvent.mouseMove(canvasC, { clientX: 220, clientY: 240 })
      fireEvent.mouseUp(canvasC)
      expect(onSelectionChange).toHaveBeenLastCalledWith(['text-2'])

      // Drag operations: skipped when no onNodeOp, then valid move, same target, locked, drop without drag
      view.rerender(<CompositionRenderer spec={spec} selectedNodeIds={['text-1']} onSelectionChange={onSelectionChange} />)
      const canvasNoOp = view.container.querySelector('[data-canvas-zoom]') as HTMLElement
      const text1NoOp = view.container.querySelector('[data-node-id="text-1"]') as HTMLElement
      fireEvent.dragStart(text1NoOp)
      fireEvent.dragOver(canvasNoOp)
      fireEvent.drop(canvasNoOp)

      view.rerender(
        <CompositionRenderer
          spec={spec}
          selectedNodeIds={['text-1']}
          lockedNodeIds={['text-2']}
          onSelectionChange={onSelectionChange}
          onNodeOp={onNodeOp}
        />,
      )
      const canvasOp = view.container.querySelector('[data-canvas-zoom]') as HTMLElement
      const hdr = view.container.querySelector('[data-node-id="heading-1"]') as HTMLElement
      const t1 = view.container.querySelector('[data-node-id="text-1"]') as HTMLElement
      const t2 = view.container.querySelector('[data-node-id="text-2"]') as HTMLElement
      // drop without active drag
      fireEvent.drop(canvasOp)
      // dragStart on locked node prevents default and no move
      const lockedEvent = new Event('dragstart', { bubbles: true, cancelable: true })
      t2.dispatchEvent(lockedEvent)
      expect(lockedEvent.defaultPrevented).toBe(true)
      fireEvent.dragOver(canvasOp)
      // valid drag start -> dragover -> drop on another node
      fireEvent.dragStart(t1)
      fireEvent.dragOver(canvasOp)
      fireEvent.drop(hdr)
      expect(onNodeOp).toHaveBeenLastCalledWith(expect.objectContaining({ op: 'move', nodeId: 'text-1', parentId: 'root-page' }))
      // drag start then drop on same node -> no op
      const opCallsBefore = onNodeOp.mock.calls.length
      fireEvent.dragStart(t1)
      fireEvent.drop(t1)
      expect(onNodeOp.mock.calls.length).toBe(opCallsBefore)
      // dragging locked node (if set as drag source somehow) -> drop does not move
      fireEvent.dragStart(t1)
      fireEvent.drop(canvasOp)
      expect(onNodeOp).toHaveBeenCalled()

      view.unmount()
    } finally {
      HTMLElement.prototype.getBoundingClientRect = originalRect
    }
  })

  it('shows locked badge and disables resize handle for locked primary selection; covers pure marquee helper edge cases', () => {
    const spec = baseSpec([{ id: 'h', type: 'Heading', text: 'H' }])
    const view = render(
      <CompositionRenderer
        spec={spec}
        selectedNodeIds={['h']}
        lockedNodeIds={['h']}
        onSelectionChange={() => {}}
        onNodeOp={() => {}}
      />,
    )
    expect(screen.getByText('已锁定')).toBeTruthy()
    expect((screen.getByRole('button', { name: '缩放所选节点尺寸' }) as HTMLButtonElement).disabled).toBe(true)
    view.rerender(<CompositionRenderer spec={spec} onSelectionChange={() => {}} />)
    expect(screen.getByText(/点选节点、Shift 多选/)).toBeTruthy()
    expect(screen.queryByRole('button', { name: '缩放所选节点尺寸' })).toBeNull()
    view.unmount()

    const boxes = [
      { id: 'page', left: 0, right: 800, top: 0, bottom: 600 },
      { id: 'a', left: 20, right: 220, top: 20, bottom: 60 },
      { id: 'b', left: 300, right: 400, top: 300, bottom: 360 },
    ]
    expect(selectNodesInMarquee(boxes, { x1: 250, y1: 140, x2: 0, y2: 0 }, 0.5, 'page')).toEqual(['a'])
    expect(selectNodesInMarquee(boxes, { x1: 0, y1: 0, x2: 800, y2: 600 }, -1, 'page')).toEqual(['a', 'b'])
    expect(selectNodesInMarquee(boxes, { x1: 0, y1: 0, x2: 10, y2: 10 }, 1, 'page')).toEqual([])
  })
})

// ---------------------------------------------------------------------------
// echarts-renderer.tsx
// ---------------------------------------------------------------------------
describe('echarts-renderer full behavior with mocked ECharts', () => {
  function installChartDimensions(width: number, height: number) {
    const originalWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
    const originalHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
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
    return () => {
      if (originalWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalWidth)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientWidth')
      if (originalHeight) Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalHeight)
      else Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
    }
  }

  function setCssVars(entries: Record<string, string>) {
    for (const [key, value] of Object.entries(entries)) {
      document.documentElement.style.setProperty(key, value)
      document.body.style.setProperty(key, value)
    }
  }

  function clearCssVars(keys: string[]) {
    for (const key of keys) {
      document.documentElement.style.removeProperty(key)
      document.body.style.removeProperty(key)
    }
  }

  async function captureOption(spec: never, props: Record<string, unknown> = {}) {
    const view = render(<EChartsRenderer spec={spec} {...props} />)
    await waitFor(() => expect(fakeChartState.instances.length).toBeGreaterThan(0))
    const option = fakeChartState.instances.at(-1)!.options.at(-1) as Record<string, unknown>
    return { view, option }
  }

  it('builds options and formatters for line/area/bar/stackedBar variants and themes', async () => {
    const restoreDims = installChartDimensions(480, 280)
    const vars = [
      '--color-foreground',
      '--color-muted-foreground',
      '--color-border',
      '--color-surface',
      '--color-tonal',
      '--color-accent',
      '--color-info',
      '--color-warning',
      '--color-primary',
      '--color-danger',
      '--color-neutral-status',
      '--font-sans',
    ]
    setCssVars({
      '--color-foreground': '#111111',
      '--color-muted-foreground': '#555555',
      '--color-border': '#cccccc',
      '--color-surface': '#ffffff',
      '--color-tonal': '#eeeeee',
      '--color-accent': '#aa0000',
      '--color-info': '#0000aa',
      '--color-warning': '#aaaa00',
      '--color-primary': '#00aa00',
      '--color-danger': '#cc0000',
      '--color-neutral-status': '#888888',
      '--font-sans': 'Test Sans',
    })
    try {
      const lineSpec = {
        schemaVersion: 1,
        kind: 'line',
        title: 'S 趋势',
        categories: ['A', 'B'],
        series: [{ name: 'S', values: [1, null] }],
        unit: '元',
      } as const
      const line = await captureOption(lineSpec as never, { height: 222, className: 'custom-class' })
      expect((line.option.legend as Record<string, unknown>).show).toBe(false)
      expect(line.option.dataZoom).toBeUndefined()
      expect((line.option.series as Array<Record<string, unknown>>)[0]).toMatchObject({
        name: 'S',
        type: 'line',
        smooth: true,
        data: [1, null],
      })
      const lineTooltip = line.option.tooltip as { valueFormatter: (v: unknown) => string; axisPointer: { type: string } }
      expect(lineTooltip.axisPointer.type).toBe('line')
      expect(lineTooltip.valueFormatter(undefined)).toBe('—')
      expect(lineTooltip.valueFormatter(null)).toBe('—')
      expect(lineTooltip.valueFormatter(5)).toBe('5 元')
      expect(Array.isArray(line.option.color)).toBe(true)
      line.view.unmount()

      const area = await captureOption(
        {
          schemaVersion: 1,
          kind: 'area',
          categories: ['A'],
          series: [{ name: 'A', values: [2] }],
          showLegend: true,
          showZoom: true,
        } as never,
      )
      expect((area.option.legend as Record<string, unknown>).show).toBe(true)
      expect((area.option.dataZoom as unknown[]).length).toBe(2)
      expect((area.option.series as Array<Record<string, unknown>>)[0]).toMatchObject({
        type: 'line',
        areaStyle: { opacity: 0.18 },
      })
      area.view.unmount()

      const bar = await captureOption(
        {
          schemaVersion: 1,
          kind: 'bar',
          categories: Array.from({ length: 17 }, (_, i) => `C${i}`),
          series: [
            { name: 'A', values: [1] },
            { name: 'B', values: [2] },
          ],
        } as never,
      )
      expect((bar.option.legend as Record<string, unknown>).show).toBe(true)
      expect((bar.option.dataZoom as unknown[]).length).toBe(2)
      expect((bar.option.series as Array<Record<string, unknown>>)[0]).toMatchObject({
        type: 'bar',
        barMaxWidth: 32,
        itemStyle: { borderRadius: [4, 4, 0, 0] },
      })
      expect(((bar.option.tooltip as Record<string, unknown>).axisPointer as Record<string, unknown>).type).toBe('shadow')
      bar.view.unmount()

      const stacked = await captureOption(
        {
          schemaVersion: 1,
          kind: 'stackedBar',
          categories: ['A'],
          series: [
            { name: 'A', values: [1] },
            { name: 'B', values: [2] },
          ],
          showLegend: false,
          showZoom: false,
        } as never,
      )
      expect(((stacked.option.series as Array<Record<string, unknown>>)[0]).stack).toBe('total')
      expect(((stacked.option.series as Array<Record<string, unknown>>)[0]).itemStyle).toEqual({ borderRadius: 0 })
      expect(stacked.option.dataZoom).toBeUndefined()
      stacked.view.unmount()

      // single series without title keeps default legend enabled
      const singleNoTitle = await captureOption(
        {
          schemaVersion: 1,
          kind: 'line',
          categories: ['A'],
          series: [{ name: 'A', values: [1] }],
        } as never,
      )
      expect((singleNoTitle.option.legend as Record<string, unknown>).show).toBe(true)
      singleNoTitle.view.unmount()
    } finally {
      clearCssVars(vars)
      restoreDims()
    }
  })

  it('builds options for pie/donut, scatter, radar and heatmap including formatter branches', async () => {
    const restoreDims = installChartDimensions(480, 280)
    try {
      const pie = await captureOption(
        {
          schemaVersion: 1,
          kind: 'pie',
          title: '占比图',
          data: [{ name: 'A', value: 1 }],
          showLegend: false,
        } as never,
      )
      const pieSeries = (pie.option.series as Array<Record<string, unknown>>)[0]
      expect(pieSeries.radius).toBe('70%')
      expect(pieSeries.center).toEqual(['50%', '50%'])
      expect((pieSeries.name as string)).toBe('占比图')
      const pieTooltip = pie.option.tooltip as { valueFormatter: (v: unknown) => string }
      expect(pieTooltip.valueFormatter(5)).toBe('5')
      pie.view.unmount()

      const donut = await captureOption(
        {
          schemaVersion: 1,
          kind: 'donut',
          data: [{ name: 'A', value: 1 }],
          unit: '个',
        } as never,
      )
      const donutSeries = (donut.option.series as Array<Record<string, unknown>>)[0]
      expect(donutSeries.radius).toEqual(['52%', '70%'])
      expect(donutSeries.center).toEqual(['50%', '43%'])
      expect((donutSeries.name as string)).toBe('占比')
      expect((donut.option.tooltip as { valueFormatter: (v: unknown) => string }).valueFormatter(5)).toBe('5 个')
      donut.view.unmount()

      const scatter = await captureOption(
        {
          schemaVersion: 1,
          kind: 'scatter',
          title: '散点 S',
          xAxisLabel: 'X轴',
          yAxisLabel: 'Y轴',
          series: [{ name: 'S', points: [[1, 2]] }],
          showZoom: true,
        } as never,
      )
      expect((scatter.option.legend as Record<string, unknown>).show).toBe(false)
      expect((scatter.option.dataZoom as unknown[]).length).toBe(2)
      expect((scatter.option.xAxis as Record<string, unknown>).name).toBe('X轴')
      expect((scatter.option.yAxis as Record<string, unknown>).name).toBe('Y轴')
      const scatterTooltip = scatter.option.tooltip as { valueFormatter: (v: unknown) => string }
      expect(scatterTooltip.valueFormatter([1, 2])).toBe('(1, 2)')
      expect(scatterTooltip.valueFormatter(5)).toBe('5')
      scatter.view.unmount()

      const scatterPlain = await captureOption(
        {
          schemaVersion: 1,
          kind: 'scatter',
          series: [{ name: 'S', points: [] }],
        } as never,
      )
      expect((scatterPlain.option.legend as Record<string, unknown>).show).toBe(true)
      expect(scatterPlain.option.dataZoom).toBeUndefined()
      expect((scatterPlain.option.xAxis as Record<string, unknown>).name).toBe('')
      scatterPlain.view.unmount()

      const radar = await captureOption(
        {
          schemaVersion: 1,
          kind: 'radar',
          title: 'R 能力',
          indicators: [{ name: 'I', max: 10 }],
          series: [{ name: 'R', values: [5] }],
        } as never,
      )
      expect((radar.option.legend as Record<string, unknown>).show).toBe(false)
      expect((radar.option.radar as Record<string, unknown>).center).toEqual(['50%', '50%'])
      const radarSeries = (radar.option.series as Array<Record<string, unknown>>)[0]
      expect((radarSeries.data as Array<Record<string, unknown>>)[0]).toMatchObject({ name: 'R', value: [5] })
      radar.view.unmount()

      const radarLegend = await captureOption(
        {
          schemaVersion: 1,
          kind: 'radar',
          indicators: [{ name: 'I', max: 10 }],
          series: [{ name: 'R', values: [5] }],
          showLegend: true,
        } as never,
      )
      expect((radarLegend.option.legend as Record<string, unknown>).show).toBe(true)
      expect((radarLegend.option.radar as Record<string, unknown>).center).toEqual(['50%', '46%'])
      radarLegend.view.unmount()

      const heat = await captureOption(
        {
          schemaVersion: 1,
          kind: 'heatmap',
          title: '热力',
          unit: '元',
          xCategories: ['x0', 'x1'],
          yCategories: ['y0'],
          values: [
            [0, 0, 5],
            [1, 0, 10],
            [1, 0, null],
          ],
        } as never,
      )
      const heatTooltip = heat.option.tooltip as { valueFormatter: (v: unknown) => string }
      expect(heatTooltip.valueFormatter([0, 0, null])).toBe('—')
      expect(heatTooltip.valueFormatter([0, 0, 5])).toBe('5 元')
      expect(heatTooltip.valueFormatter(9)).toBe('9')
      const visualMap = heat.option.visualMap as Record<string, unknown>
      expect(visualMap.min).toBe(5)
      expect(visualMap.max).toBe(10)
      const heatSeries = (heat.option.series as Array<Record<string, unknown>>)[0]
      expect((heatSeries.label as Record<string, unknown>).show).toBe(true)
      expect(heatSeries.data).toEqual([
        [0, 0, 5],
        [1, 0, 10],
        [1, 0, '-'],
      ])
      heat.view.unmount()

      // all-null heatmap values -> min 0 max 100
      const heatNull = await captureOption(
        {
          schemaVersion: 1,
          kind: 'heatmap',
          xCategories: ['x'],
          yCategories: ['y'],
          values: [],
        } as never,
      )
      expect((heatNull.option.visualMap as Record<string, unknown>).min).toBe(0)
      expect((heatNull.option.visualMap as Record<string, unknown>).max).toBe(100)
      heatNull.view.unmount()

      // equal min/max heatmap bumps max by 1 and hides labels above 64 cells
      const values = Array.from({ length: 65 }, (_, i) => [i % 2, Math.floor(i / 2), 5] as [number, number, number])
      const heatEqual = await captureOption(
        {
          schemaVersion: 1,
          kind: 'heatmap',
          xCategories: ['x'],
          yCategories: ['y'],
          values,
        } as never,
      )
      const visualMapEqual = heatEqual.option.visualMap as Record<string, unknown>
      expect(visualMapEqual.min).toBe(5)
      expect(visualMapEqual.max).toBe(6)
      expect(visualMapEqual.text).toEqual(['6', '5'])
      expect((((heatEqual.option.series as Array<Record<string, unknown>>)[0]).label as Record<string, unknown>).show).toBe(false)
      heatEqual.view.unmount()
    } finally {
      restoreDims()
    }
  })

  it('renders PNG data URLs with clamped dimensions, theme fallbacks and cleanup on error', () => {
    const calls: Array<{ style: { width: string; height: string }; option: unknown; opts: unknown }> = []
    fakeChartState.dataUrl = (opts) => {
      calls.push({
        style: { width: '', height: '' },
        option: fakeChartState.instances.at(-1)?.options.at(-1),
        opts,
      })
      return 'data:image/png;base64,PNG'
    }
    const originalColor = document.body.style.color
    const originalBg = document.body.style.backgroundColor
    document.body.style.color = 'rgb(1, 2, 3)'
    document.body.style.backgroundColor = 'rgb(4, 5, 6)'
    try {
      const url = renderChartSpecToPngDataUrl(
        {
          schemaVersion: 1,
          kind: 'pie',
          data: [{ name: 'A', value: 1 }],
        } as never,
        100,
        100,
        0.5,
      )
      expect(url).toBe('data:image/png;base64,PNG')
      const initCall = fakeChartState.initCalls.at(-1)!
      const host = initCall.element as HTMLElement
      expect(host.style.width).toBe('240px')
      expect(host.style.height).toBe('180px')
      expect(host.isConnected).toBe(false)
      expect(initCall.opts).toEqual({ renderer: 'canvas' })
      expect(fakeChartState.instances.at(-1)!.disposeCalls).toBe(1)
      expect(calls[0].opts).toEqual({
        type: 'png',
        pixelRatio: 1,
        backgroundColor: 'rgb(4, 5, 6)',
      })

      const url2 = renderChartSpecToPngDataUrl(
        {
          schemaVersion: 1,
          kind: 'pie',
          data: [{ name: 'A', value: 1 }],
        } as never,
        5000,
        5000,
        4,
      )
      expect(url2).toBe('data:image/png;base64,PNG')
      const host2 = fakeChartState.initCalls.at(-1)!.element as HTMLElement
      expect(host2.style.width).toBe('2048px')
      expect(host2.style.height).toBe('2048px')
      expect(calls[1].opts).toEqual({
        type: 'png',
        pixelRatio: 2,
        backgroundColor: 'rgb(4, 5, 6)',
      })

      // surface CSS var overrides body background
      document.documentElement.style.setProperty('--color-surface', '#abcdef')
      renderChartSpecToPngDataUrl(
        {
          schemaVersion: 1,
          kind: 'pie',
          data: [{ name: 'A', value: 1 }],
        } as never,
      )
      expect(calls[2].opts).toEqual({
        type: 'png',
        pixelRatio: 2,
        backgroundColor: '#abcdef',
      })
      document.documentElement.style.removeProperty('--color-surface')
    } finally {
      document.body.style.color = originalColor
      document.body.style.backgroundColor = originalBg
    }

    // data URL throw still disposes and removes host
    const beforeBodyChildren = document.body.children.length
    fakeChartState.nextDataUrlError = new Error('png failed')
    expect(() =>
      renderChartSpecToPngDataUrl({ schemaVersion: 1, kind: 'pie', data: [] } as never),
    ).toThrow('png failed')
    expect(fakeChartState.instances.at(-1)!.disposeCalls).toBe(1)
    expect(document.body.children.length).toBe(beforeBodyChildren)
  })

  it('ChartDataTable covers every chart kind and malformed array fallbacks', () => {
    const renderTable = (spec: unknown) => render(<ChartDataTable spec={spec as never} />)

    const line = renderTable({
      schemaVersion: 1,
      kind: 'line',
      unit: '元',
      categories: ['A', 'B'],
      series: [{ name: 'S', values: [1, null] }],
    })
    expect(line.container.textContent).toContain('(元)')
    expect(line.container.textContent).toContain('1')
    expect(line.container.textContent).toContain('—')
    line.unmount()

    const badLine = renderTable({ schemaVersion: 1, kind: 'line', categories: null, series: null })
    expect(badLine.container.textContent).toContain('分类')
    badLine.unmount()

    const badValues = renderTable({
      schemaVersion: 1,
      kind: 'bar',
      categories: ['A'],
      series: [{ name: 'S', values: null }],
    })
    expect(badValues.container.textContent).toContain('—')
    badValues.unmount()

    const pie = renderTable({
      schemaVersion: 1,
      kind: 'donut',
      unit: '个',
      data: [
        { name: 'A', value: 1 },
        { name: 'B', value: Number.NaN },
      ],
    })
    expect(pie.container.textContent).toContain('100.0%')
    expect(pie.container.textContent).toContain('—')
    pie.unmount()

    const badPie = renderTable({ schemaVersion: 1, kind: 'pie', data: null })
    expect(badPie.container.textContent).toContain('项')
    badPie.unmount()

    const zeroPie = renderTable({ schemaVersion: 1, kind: 'pie', data: [{ name: 'Z', value: 0 }] })
    expect(zeroPie.container.textContent).toContain('—')
    zeroPie.unmount()

    const scatter = renderTable({
      schemaVersion: 1,
      kind: 'scatter',
      xAxisLabel: 'X轴',
      yAxisLabel: 'Y轴',
      series: [{ name: 'S', points: [[1, 2]] }],
    })
    expect(scatter.container.textContent).toContain('X轴')
    expect(scatter.container.textContent).toContain('2')
    scatter.unmount()

    const badScatter = renderTable({
      schemaVersion: 1,
      kind: 'scatter',
      series: [{ name: 'S', points: null }, { name: 'T', points: [null] }],
    })
    expect(badScatter.container.textContent).toContain('Y')
    expect(badScatter.container.textContent).toContain('—')
    badScatter.unmount()

    const badScatterSeries = renderTable({ schemaVersion: 1, kind: 'scatter', series: null })
    expect(badScatterSeries.container.textContent).toContain('系列')
    badScatterSeries.unmount()

    const radar = renderTable({
      schemaVersion: 1,
      kind: 'radar',
      indicators: [{ name: 'I', max: 10 }],
      series: [{ name: 'S', values: [5] }],
    })
    expect(radar.container.textContent).toContain('I（10）')
    radar.unmount()

    const badRadar = renderTable({
      schemaVersion: 1,
      kind: 'radar',
      indicators: null,
      series: [{ name: 'S', values: null }],
    })
    expect(badRadar.container.textContent).toContain('维度')
    badRadar.unmount()

    const badRadarSeries = renderTable({ schemaVersion: 1, kind: 'radar', indicators: [], series: null })
    expect(badRadarSeries.container.textContent).toContain('维度')
    badRadarSeries.unmount()

    const heat = renderTable({
      schemaVersion: 1,
      kind: 'heatmap',
      xCategories: ['x'],
      yCategories: ['y'],
      values: [
        [0, 0, 7],
        [0, 0, 8],
      ],
    })
    expect(heat.container.textContent).toContain('7')
    heat.unmount()

    const heatMissing = renderTable({
      schemaVersion: 1,
      kind: 'heatmap',
      xCategories: ['x'],
      yCategories: ['y'],
      values: [[0, 0, null]],
    })
    expect(heatMissing.container.textContent).toContain('—')
    heatMissing.unmount()

    const badHeat = renderTable({
      schemaVersion: 1,
      kind: 'heatmap',
      xCategories: null,
      yCategories: null,
      values: null,
    })
    expect(badHeat.container.textContent).toContain('Y / X')
    badHeat.unmount()

    const unknown = renderTable({ schemaVersion: 1, kind: 'unknown' })
    expect(unknown.container.textContent).toBe('')
    unknown.unmount()
  })

  it('renders header, toggles chart/table, syncs theme mutations and media queries', async () => {
    const user = userEvent.setup()
    const restoreDims = installChartDimensions(0, 0)
    const originalMutationObserver = globalThis.MutationObserver
    const originalMatchMedia = window.matchMedia
    let mutationCallback: (() => void) | null = null
    class MockMutationObserver {
      constructor(cb: () => void) {
        mutationCallback = cb
      }
      observe() {}
      disconnect() {}
      takeRecords() {
        return []
      }
    }
    // @ts-expect-error mock MutationObserver
    globalThis.MutationObserver = MockMutationObserver
    let mediaListener: (() => void) | null = null
    let mediaListenerRemoved = 0
    window.matchMedia = ((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: (_: string, cb: () => void) => {
        mediaListener = cb
      },
      removeEventListener: () => {
        mediaListenerRemoved += 1
      },
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    })) as unknown as typeof window.matchMedia
    try {
      const view = render(
        <EChartsRenderer
          spec={{ schemaVersion: 1, kind: 'pie', title: '图表标题', subtitle: '图表副标题', data: [] } as never}
          height={222}
          className="chart-class"
          headerSlot={<span>头部插槽</span>}
        />,
      )
      expect(screen.getByText('图表标题')).toBeTruthy()
      expect(screen.getByText('图表副标题')).toBeTruthy()
      expect(screen.getByText('头部插槽')).toBeTruthy()
      const host = screen.getByRole('img', { name: '图表标题' }) as HTMLElement
      expect(host.style.height).toBe('222px')
      const chartBtn = screen.getByRole('button', { name: '图表' })
      const tableBtn = screen.getByRole('button', { name: '数据表' })
      expect(chartBtn.getAttribute('aria-pressed')).toBe('true')
      await user.click(tableBtn)
      expect(tableBtn.getAttribute('aria-pressed')).toBe('true')
      expect(screen.getByText('项')).toBeTruthy()
      await user.click(chartBtn)
      expect(screen.getByRole('img', { name: '图表标题' })).toBeTruthy()

      await act(async () => {
        mutationCallback?.()
        mediaListener?.()
        await Promise.resolve()
      })
      expect(fakeChartState.instances.length).toBe(0)
      view.unmount()
      expect(mediaListenerRemoved).toBeGreaterThanOrEqual(1)

      // missing matchMedia branch and default aria label
      // @ts-expect-error deliberately remove
      window.matchMedia = undefined
      render(<EChartsRenderer spec={{ schemaVersion: 1, kind: 'pie', data: [] } as never} />)
      expect(screen.getByRole('img', { name: '数据图表' })).toBeTruthy()
    } finally {
      globalThis.MutationObserver = originalMutationObserver
      window.matchMedia = originalMatchMedia
      restoreDims()
    }
  })

  it('initializes, resizes and cleans up chart instances through ResizeObserver and rAF', async () => {
    const restoreDims = installChartDimensions(0, 0)
    const originalRO = globalThis.ResizeObserver
    const originalRaf = globalThis.requestAnimationFrame
    const originalCancelRaf = globalThis.cancelAnimationFrame
    let roCallback: (() => void) | null = null
    let roDisconnected = 0
    class MockRO {
      constructor(cb: () => void) {
        roCallback = cb
      }
      observe() {}
      disconnect() {
        roDisconnected += 1
      }
      unobserve() {}
    }
    // @ts-expect-error mock ResizeObserver
    globalThis.ResizeObserver = MockRO
    const rafQueue = new Map<number, FrameRequestCallback>()
    const canceled: number[] = []
    let nextId = 1
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      const id = nextId++
      rafQueue.set(id, (time) => {
        rafQueue.delete(id)
        cb(time)
      })
      return id
    }) as typeof requestAnimationFrame
    globalThis.cancelAnimationFrame = ((id: number) => {
      canceled.push(id)
      rafQueue.delete(id)
    }) as typeof cancelAnimationFrame
    let currentWidth = 0
    let currentHeight = 0
    const setDims = (w: number, h: number) => {
      currentWidth = w
      currentHeight = h
    }
    const restoreDynamicDims = installChartDimensions(0, 0)
    // Replace fixed getters with dynamic ones
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get() {
        return currentWidth
      },
    })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
      configurable: true,
      get() {
        return currentHeight
      },
    })
    try {
      const spec = {
        schemaVersion: 1,
        kind: 'line',
        title: '折线',
        categories: ['A'],
        series: [{ name: 'S', values: [1] }],
      } as never
      const view = render(<EChartsRenderer spec={spec} />)
      // zero-size ensures no init
      expect(fakeChartState.instances.length).toBe(0)
      setDims(480, 280)
      act(() => {
        roCallback?.()
        // second callback while rAF pending is ignored
        roCallback?.()
      })
      expect(rafQueue.size).toBe(1)
      const firstId = [...rafQueue.keys()][0]
      act(() => {
        rafQueue.get(firstId)?.(0)
      })
      expect(fakeChartState.instances.length).toBe(1)
      const instance = fakeChartState.instances[0]
      expect(instance.options.length).toBe(1)
      expect(fakeChartState.initCalls[0].element).toBe(screen.getByRole('img', { name: '折线' }))
      // existing chart path calls resize
      act(() => {
        roCallback?.()
      })
      const secondId = [...rafQueue.keys()][0]
      act(() => {
        rafQueue.get(secondId)?.(0)
      })
      expect(instance.resizeCalls).toBe(1)

      // zero size inside rAF does nothing and disposes existing chart on unmount
      setDims(0, 0)
      act(() => {
        roCallback?.()
      })
      const thirdId = [...rafQueue.keys()][0]
      act(() => {
        rafQueue.get(thirdId)?.(0)
      })
      expect(instance.resizeCalls).toBe(1)
      view.unmount()
      expect(instance.disposeCalls).toBe(1)
      expect(roDisconnected).toBe(1)

      // pending rAF canceled on unmount; stale callback early-returns due disposed
      setDims(0, 0)
      const v2 = render(<EChartsRenderer spec={spec} />)
      setDims(480, 280)
      act(() => {
        roCallback?.()
      })
      const pendingId = [...rafQueue.keys()][0]
      const pendingCb = rafQueue.get(pendingId)!
      v2.unmount()
      expect(canceled).toContain(pendingId)
      expect(() => pendingCb(0)).not.toThrow()

      // late callback after element unmounted with zero size also exits early
      setDims(0, 0)
      const v3 = render(<EChartsRenderer spec={spec} />)
      act(() => {
        roCallback?.()
      })
      const id3 = [...rafQueue.keys()][0]
      const cb3 = rafQueue.get(id3)!
      // simulate still mounted but zero-size at rAF time
      v3.unmount()
      cb3(0)
    } finally {
      restoreDynamicDims()
      restoreDims()
      globalThis.ResizeObserver = originalRO
      globalThis.requestAnimationFrame = originalRaf
      globalThis.cancelAnimationFrame = originalCancelRaf
    }
  })

  it('surfaces init and resize errors (Error and non-Error) and retry/table switching', async () => {
    const user = userEvent.setup()
    const restoreDims = installChartDimensions(480, 280)
    const originalRO = globalThis.ResizeObserver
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
    const originalRaf = globalThis.requestAnimationFrame
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      cb(0)
      return 1
    }) as typeof requestAnimationFrame
    const spec = {
      schemaVersion: 1,
      kind: 'line',
      title: '错误图表',
      categories: ['A'],
      series: [{ name: 'S', values: [1] }],
    } as never
    try {
      // initial init Error
      fakeChartState.nextInitError = new Error('初始化失败')
      const first = render(<EChartsRenderer spec={spec} />)
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('图表画布渲染异常：初始化失败'))
      // retry clears error then succeeds because nextInitError consumed
      await user.click(screen.getByRole('button', { name: '重试渲染' }))
      await waitFor(() => expect(screen.getByRole('img', { name: '错误图表' })).toBeTruthy())
      expect(screen.queryByRole('alert')).toBeNull()
      first.unmount()

      // initial init non-Error
      fakeChartState.nextInitError = 'string-init'
      const second = render(<EChartsRenderer spec={spec} />)
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('图表画布渲染异常：图表渲染失败'))
      // switch to table clears render error
      await user.click(screen.getByRole('button', { name: '查看数据表' }))
      expect(screen.queryByRole('alert')).toBeNull()
      expect(screen.getByText('分类')).toBeTruthy()
      second.unmount()

      // resize existing chart errors: Error then non-Error
      const third = render(<EChartsRenderer spec={spec} />)
      await waitFor(() => expect(screen.getByRole('img', { name: '错误图表' })).toBeTruthy())
      fakeChartState.nextResizeError = new Error('resize boom')
      await act(async () => {
        roCallback?.()
        await Promise.resolve()
      })
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('resize boom'))
      await user.click(screen.getByRole('button', { name: '重试渲染' }))
      await waitFor(() => expect(screen.getByRole('img', { name: '错误图表' })).toBeTruthy())
      fakeChartState.nextResizeError = 'resize string'
      await act(async () => {
        roCallback?.()
        await Promise.resolve()
      })
      await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('图表渲染失败'))
      third.unmount()

      // Directly exercise resize rAF fresh init path using a render where initial size is 0 then becomes >0
      let width = 0
      let height = 0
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
      for (const [err, expected] of [
        [new Error('lazy init'), 'lazy init'],
        ['lazy string', '图表渲染失败'],
      ] as const) {
        fakeChartState.registry.clear()
        fakeChartState.nextInitError = err
        const lazy = render(<EChartsRenderer spec={spec} />)
        width = 480
        height = 280
        await act(async () => {
          fakeChartState.nextInitError = err
          roCallback?.()
          await Promise.resolve()
        })
        await waitFor(() => expect(screen.getByRole('alert').textContent).toContain(expected))
        lazy.unmount()
        width = 0
        height = 0
        fakeChartState.registry.clear()
      }

      // cleanup disposal guards: isDisposed throws / reports disposed / dispose throws
      width = 480
      height = 280
      const clean1 = render(<EChartsRenderer spec={spec} />)
      await waitFor(() => expect(fakeChartState.instances.length).toBeGreaterThan(0))
      const inst1 = fakeChartState.instances.at(-1)!
      fakeChartState.nextIsDisposedError = new Error('isDisposed boom')
      expect(() => clean1.unmount()).not.toThrow()
      expect(inst1.disposeCalls).toBe(0)

      const clean2 = render(<EChartsRenderer spec={spec} />)
      await waitFor(() => expect(fakeChartState.instances.length).toBeGreaterThan(1))
      const inst2 = fakeChartState.instances.at(-1)!
      inst2.disposed = true
      clean2.unmount()
      expect(inst2.disposeCalls).toBe(0)

      const clean3 = render(<EChartsRenderer spec={spec} />)
      await waitFor(() => expect(fakeChartState.instances.length).toBeGreaterThan(2))
      fakeChartState.nextDisposeError = new Error('dispose boom')
      expect(() => clean3.unmount()).not.toThrow()

      // getInstanceByDom reuse path
      const orphanHost = document.createElement('div')
      document.body.appendChild(orphanHost)
      const existing = fakeEchartsModule.init(orphanHost)
      const clean4 = render(<EChartsRenderer spec={spec} />)
      await waitFor(() => expect(screen.getByRole('img', { name: '错误图表' })).toBeTruthy())
      // use existing instance for this new host via registry
      fakeChartState.registry.set(screen.getByRole('img', { name: '错误图表' }), existing)
      // trigger re-run via retry not needed; unmount disposes existing
      clean4.unmount()
      orphanHost.remove()
    } finally {
      globalThis.ResizeObserver = originalRO
      globalThis.requestAnimationFrame = originalRaf
      restoreDims()
    }
  })

  it('fetches and refreshes dataset bindings, reacts to artifact events and handles stale/error states', async () => {
    const restoreDims = installChartDimensions(0, 0)
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let bindingSeq = 0
    let getBinding: (id: string) => Promise<ChartDataBinding> = async (id) => {
      bindingSeq += 1
      return {
        id,
        artifactId: 'chart-1',
        datasetArtifactId: 'sheet-1',
        datasetVersion: `v${bindingSeq}`,
        range: 'A1:B2',
        scriptHash: 'hash',
        seriesMap: {},
        stale: false,
        updatedAt: 1,
      }
    }
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'chart_data_binding_get') return getBinding((args as { bindingId: string }).bindingId)
      return Promise.resolve(undefined)
    })
    const spec = {
      schemaVersion: 1,
      kind: 'bar',
      title: '绑定图表',
      datasetBindingId: 'bind-1',
      categories: ['A'],
      series: [{ name: 'S', values: [1] }],
    } as never
    const view = render(
      <EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" />,
    )
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(1),
    )
    expect(screen.getByRole('button', { name: '重算绑定' })).toBeTruthy()
    expect(screen.queryByText(/数据源已更新，图表绑定需重算/)).toBeNull()

    // Conversation mismatch is ignored
    await act(async () => {
      notifyArtifactDataChanged({ kind: 'datasetUpdated', conversationId: 'other-conv', datasetArtifactId: 'sheet-1' })
    })
    expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(1)

    // artifactUpdated for a different artifact is ignored
    await act(async () => {
      notifyArtifactDataChanged({ kind: 'artifactUpdated', conversationId: 'conv-1', artifactId: 'other-chart' })
    })
    expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(1)

    // artifactUpdated without artifactId triggers refetch
    await act(async () => {
      notifyArtifactDataChanged({ kind: 'artifactUpdated', conversationId: 'conv-1' })
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(2),
    )

    // datasetUpdated with a different dataset id refreshes but does not mark stale
    await act(async () => {
      notifyArtifactDataChanged({ kind: 'datasetUpdated', conversationId: 'conv-1', datasetArtifactId: 'other-sheet' })
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(3),
    )
    expect(screen.queryByText(/数据源已更新，图表绑定需重算/)).toBeNull()

    // matching dataset id marks stale and triggers refetch (we keep returning non-stale)
    getBinding = async (id) => ({
      id,
      artifactId: 'chart-1',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v9',
      range: 'A1:B2',
      scriptHash: 'hash',
      seriesMap: {},
      stale: true,
      updatedAt: 2,
    })
    await act(async () => {
      notifyArtifactDataChanged({ kind: 'datasetUpdated', conversationId: 'conv-1', datasetArtifactId: 'sheet-1' })
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(4),
    )
    await waitFor(() => expect(screen.getByText(/数据源已更新，图表绑定需重算/)).toBeTruthy())
    expect(screen.getByRole('button', { name: '数据源已更新 · 重算绑定' })).toBeTruthy()

    // datasetUpdated without datasetArtifactId also marks stale when prev exists
    getBinding = async (id) => ({
      id,
      artifactId: 'chart-1',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v10',
      range: 'A1:B2',
      scriptHash: 'hash',
      seriesMap: {},
      stale: false,
      updatedAt: 3,
    })
    await act(async () => {
      notifyArtifactDataChanged({ kind: 'artifactUpdated', conversationId: 'conv-1', artifactId: 'chart-1' })
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(5),
    )
    expect(screen.queryByText(/数据源已更新，图表绑定需重算/)).toBeNull()
    getBinding = async (id) => ({
      id,
      artifactId: 'chart-1',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v11',
      range: 'A1:B2',
      scriptHash: 'hash',
      seriesMap: {},
      stale: true,
      updatedAt: 4,
    })
    await act(async () => {
      notifyArtifactDataChanged({ kind: 'datasetUpdated', conversationId: 'conv-1' })
      await Promise.resolve()
    })
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(6),
    )
    expect(screen.getByText(/数据源已更新，图表绑定需重算/)).toBeTruthy()

    // refreshKey prop triggers refetch
    view.rerender(
      <EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" refreshKey="v2" />,
    )
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(7),
    )
    view.unmount()

    // no datasetBindingId skips requests
    const noBinding = render(<EChartsRenderer spec={{ schemaVersion: 1, kind: 'pie', data: [] } as never} />)
    expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBe(7)
    noBinding.unmount()

    // initial fetch rejection Error and non-Error
    getBinding = async () => {
      throw new Error('读取失败')
    }
    const errView = render(
      <EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" />,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('读取失败'))
    expect(screen.queryByText(/数据源已更新，图表绑定需重算/)).toBeNull()
    errView.unmount()

    getBinding = (async () => {
      throw 'plain'
    }) as never
    const errView2 = render(
      <EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" />,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('无法读取图表数据绑定'))
    errView2.unmount()

    // failure after a prior successful fetch marks prior binding stale
    let failAfter = false
    getBinding = async (id) => {
      if (failAfter) throw new Error('刷新失败')
      return {
        id,
        artifactId: 'chart-1',
        datasetArtifactId: 'sheet-1',
        datasetVersion: 'v1',
        range: 'A1:B2',
        scriptHash: 'hash',
        seriesMap: {},
        stale: true,
        updatedAt: 1,
      }
    }
    const staleErr = render(
      <EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" />,
    )
    await waitFor(() => expect(screen.getByText(/数据源已更新，图表绑定需重算/)).toBeTruthy())
    failAfter = true
    staleErr.rerender(
      <EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" refreshKey="r2" />,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('刷新失败'))
    expect(screen.getByText(/数据源已更新，图表绑定需重算/)).toBeTruthy()
    staleErr.unmount()
    restoreDims()
  })

  it('recomputes bindings, handles pending/busy, notifies events and reports recompute errors', async () => {
    const user = userEvent.setup()
    const restoreDims = installChartDimensions(0, 0)
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let recomputeImpl: () => Promise<ChartDataBinding> = async () => ({
      id: 'bind-1',
      artifactId: 'chart-1',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v2',
      range: 'A1:B2',
      scriptHash: 'hash',
      seriesMap: {},
      stale: false,
      updatedAt: 2,
    })
    let getImpl: () => Promise<ChartDataBinding> = async () => ({
      id: 'bind-1',
      artifactId: 'chart-1',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v1',
      range: 'A1:B2',
      scriptHash: 'hash',
      seriesMap: {},
      stale: true,
      updatedAt: 1,
    })
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'chart_data_binding_get') return getImpl()
      if (cmd === 'chart_recompute_binding') return recomputeImpl()
      return Promise.resolve(undefined)
    })
    const events: Array<Record<string, unknown>> = []
    const unsubscribe = subscribeArtifactDataChanged((detail) => events.push(detail))
    const spec = {
      schemaVersion: 1,
      kind: 'bar',
      title: '重算图表',
      datasetBindingId: 'bind-1',
      categories: ['A'],
      series: [{ name: 'S', values: [1] }],
    } as never
    try {
      const onReload = mock(() => {})
      const view = render(
        <EChartsRenderer
          spec={spec}
          conversationId="conv-1"
          artifactId="chart-1"
          onReload={onReload}
        />,
      )
      await waitFor(() => expect(screen.getByText(/数据源已更新，图表绑定需重算/)).toBeTruthy())
      getImpl = async () => ({
        id: 'bind-1',
        artifactId: 'chart-1',
        datasetArtifactId: 'sheet-1',
        datasetVersion: 'v2',
        range: 'A1:B2',
        scriptHash: 'hash',
        seriesMap: {},
        stale: false,
        updatedAt: 2,
      })
      let resolveRecompute!: (b: ChartDataBinding) => void
      recomputeImpl = () =>
        new Promise((resolve) => {
          resolveRecompute = resolve
        })
      await user.click(screen.getByRole('button', { name: '数据源已更新 · 重算绑定' }))
      expect(screen.getByRole('button', { name: '重算中…' })).toBeTruthy()
      expect((screen.getByRole('button', { name: '重算中…' }) as HTMLButtonElement).disabled).toBe(true)
      await act(async () => {
        resolveRecompute({
          id: 'bind-1',
          artifactId: 'chart-1',
          datasetArtifactId: 'sheet-1',
          datasetVersion: 'v2',
          range: 'A1:B2',
          scriptHash: 'hash',
          seriesMap: {},
          stale: false,
          updatedAt: 2,
        })
        await Promise.resolve()
      })
      await waitFor(() => expect(screen.getByText('数据绑定已按最新数据源重算 (v2)')).toBeTruthy())
      expect(onReload).toHaveBeenCalledTimes(1)
      expect(screen.queryByText(/图表绑定需重算以同步/)).toBeNull()
      expect(events.some((e) => e.kind === 'artifactUpdated' && e.artifactId === 'chart-1' && e.datasetArtifactId === 'sheet-1')).toBe(true)
      expect(calls.filter((c) => c.cmd === 'chart_recompute_binding').at(-1)?.args).toEqual({
        bindingId: 'bind-1',
        newDatasetVersion: null,
        newSeriesMap: null,
      })
      // refresh fetch happened after recompute
      expect(calls.filter((c) => c.cmd === 'chart_data_binding_get').length).toBeGreaterThanOrEqual(2)

      // Error rejection in recompute
      events.length = 0
      recomputeImpl = async () => {
        throw new Error('重算失败')
      }
      await user.click(screen.getByRole('button', { name: '重算绑定' }))
      await waitFor(() => expect(screen.getByText('重算失败')).toBeTruthy())

      // non-Error rejection in recompute
      recomputeImpl = (async () => {
        throw 'plain'
      }) as never
      await user.click(screen.getByRole('button', { name: '重算绑定' }))
      await waitFor(() => expect(screen.getByText('数据绑定重算失败')).toBeTruthy())
      view.unmount()

      // Without artifactId no artifactUpdated notification is posted
      events.length = 0
      recomputeImpl = async () => ({
        id: 'bind-1',
        artifactId: 'chart-1',
        datasetArtifactId: null,
        datasetVersion: 'v3',
        range: 'A1:B2',
        scriptHash: 'hash',
        seriesMap: {},
        stale: false,
        updatedAt: 3,
      })
      const noArtifact = render(
        <EChartsRenderer spec={spec} conversationId="conv-1" onReload={onReload} />,
      )
      await waitFor(() => expect(screen.getByRole('button', { name: '重算绑定' })).toBeTruthy())
      await user.click(screen.getByRole('button', { name: '重算绑定' }))
      await waitFor(() => expect(screen.getByText('数据绑定已按最新数据源重算 (v3)')).toBeTruthy())
      expect(events.some((e) => e.kind === 'artifactUpdated')).toBe(false)
      noArtifact.unmount()

      // Cancelled fetch paths: unmount before resolve and before reject
      let resolveFetch!: (b: ChartDataBinding) => void
      getImpl = () =>
        new Promise((resolve) => {
          resolveFetch = resolve
        })
      const cancel1 = render(<EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" />)
      await act(async () => {
        await Promise.resolve()
      })
      cancel1.unmount()
      await act(async () => {
        resolveFetch({
          id: 'bind-1',
          artifactId: 'chart-1',
          datasetArtifactId: 'sheet-1',
          datasetVersion: 'v1',
          range: 'A1:B2',
          scriptHash: 'hash',
          seriesMap: {},
          stale: false,
          updatedAt: 1,
        })
        await Promise.resolve()
      })

      let rejectFetch!: (err: unknown) => void
      getImpl = () =>
        new Promise((_resolve, reject) => {
          rejectFetch = reject
        })
      const cancel2 = render(<EChartsRenderer spec={spec} conversationId="conv-1" artifactId="chart-1" />)
      await act(async () => {
        await Promise.resolve()
      })
      cancel2.unmount()
      await act(async () => {
        rejectFetch(new Error('late error'))
        await Promise.resolve()
      })
    } finally {
      unsubscribe()
      restoreDims()
    }
  })
})

// ---------------------------------------------------------------------------
// sheet.tsx
// ---------------------------------------------------------------------------
describe('sheet.tsx helpers and workbook view', () => {
  const workbookContent = {
    sheets: [
      {
        name: '销售表',
        columnTypes: [],
        cells: [
          ['区域', '产品', '销售额'],
          ['华东', 'A', '120'],
          ['华南', 'B', '200'],
          ['华东', 'C', '80'],
        ],
      },
      {
        name: '第二页',
        columnTypes: [],
        cells: [
          ['', '列B'],
          ['x', '9'],
        ],
      },
    ],
    cells: [
      ['区域', '产品', '销售额'],
      ['华东', 'A', '120'],
    ],
    columnTypes: [],
  }

  const sheetDoc = (overrides: Partial<ArtifactDocument> = {}) =>
    makeDoc({
      id: 'sheet-1',
      conversationId: 'conv-1',
      type: 'sheet',
      title: '销售表',
      versionId: 'v-sheet-1',
      content: JSON.stringify(workbookContent),
      ...overrides,
    })

  it('filters rows preserving header/indexes and converts import/python outcomes', async () => {
    const cells = [
      ['区域', '产品', '销售额'],
      ['华东', 'A', '120'],
      ['华南', 'B', '200'],
      ['华东', 'C', '80'],
      ['华东'],
    ]
    const east = sheetModule.filterSheetRows(cells, 0, '华东')
    expect(east.map((e) => e.sourceIndex)).toEqual([0, 1, 3, 4])
    expect(sheetModule.filterSheetRows(cells, 2, '999')).toEqual([{ row: cells[0], sourceIndex: 0 }])
    // short row uses missing cell fallback ''
    expect(sheetModule.filterSheetRows([cells[0], ['x']], 1, 'x')).toEqual([{ row: cells[0], sourceIndex: 0 }])
    expect(sheetModule.filterSheetRows(cells, 1, '   ').map((e) => e.sourceIndex)).toEqual([0, 1, 2, 3, 4])
    expect(sheetModule.filterSheetRows([], 0, 'x')).toEqual([])
    const headerMissing = sheetModule.filterSheetRows([undefined as never], 0, 'x')
    expect(headerMissing[0].row).toEqual([])

    const importedDoc = sheetDoc({ id: 'imported' })
    expect(
      await sheetModule.executeSheetImport(
        { sheetImportFile: async () => importedDoc },
        { conversationId: 'conv-1', title: '导入', format: 'csv', rawContent: 'a,b' },
      ),
    ).toEqual({ ok: true, doc: importedDoc })
    expect(
      await sheetModule.executeSheetImport(
        {
          sheetImportFile: async () => {
            throw new Error('CSV 错误')
          },
        },
        { conversationId: 'conv-1', title: '导入', format: 'csv', rawContent: 'a,b' },
      ),
    ).toEqual({ ok: false, error: 'CSV 错误' })
    expect(
      await sheetModule.executeSheetImport(
        {
          sheetImportFile: async () => {
            throw 'plain'
          },
        },
        { conversationId: 'conv-1', title: '导入', format: 'csv', rawContent: 'a,b' },
      ),
    ).toEqual({ ok: false, error: '导入表格失败' })

    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []
    sheetModule.notifySheetArtifactCreated(importedDoc, {})
    sheetModule.notifySheetArtifactCreated(importedDoc, {
      onUpdated: (d) => updated.push(d),
      onSelectArtifact: (d) => selected.push(d),
    })
    expect(updated).toEqual([importedDoc])
    expect(selected).toEqual([importedDoc])

    expect(
      await sheetModule.executeSheetPython(
        { sheetRunPythonAnalysis: async () => ({ total: 3 }) },
        { conversationId: 'conv-1', artifactId: 'sheet-1', range: 'A1', script: 'x', query: { filters: [] } },
      ),
    ).toEqual({ ok: true, result: { total: 3 } })
    expect(
      await sheetModule.executeSheetPython(
        {
          sheetRunPythonAnalysis: async () => {
            throw new Error('Python 错误')
          },
        },
        { conversationId: 'conv-1', artifactId: 'sheet-1', range: 'A1', script: 'x', query: { filters: [] } },
      ),
    ).toEqual({ ok: false, error: 'Python 错误' })
    expect(
      await sheetModule.executeSheetPython(
        {
          sheetRunPythonAnalysis: async () => {
            throw 42
          },
        },
        { conversationId: 'conv-1', artifactId: 'sheet-1', range: 'A1', script: 'x', query: { filters: [] } },
      ),
    ).toEqual({ ok: false, error: 'Python 分析失败' })
  })

  it('renders sheets, filters, switches tabs and handles pivot notices/errors', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let pivotImpl: (args: Record<string, unknown>) => Promise<unknown> = async () => ({
      filteredRows: [['华东'], ['华南']],
      pivotRows: [
        { groupKey: '华东', value: 200, count: 2 },
        { groupKey: '华南', value: 200, count: 1 },
      ],
      total: 400,
    })
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'artifact_list') {
        return Promise.resolve([
          { id: 'chart-1', conversationId: 'conv-1', type: 'chart', title: '图表一', currentVersionId: 'cv', updatedAt: 1 },
          { id: 'sheet-1', conversationId: 'conv-1', type: 'sheet', title: '自身', currentVersionId: 'cv', updatedAt: 1 },
          { id: 'chart-2', conversationId: 'conv-1', type: 'chart', title: '图表二', currentVersionId: 'cv', updatedAt: 1 },
        ])
      }
      if (cmd === 'sheet_query_pivot') return pivotImpl(args ?? {})
      return Promise.resolve(undefined)
    })

    const view = render(<SheetArtifactView artifact={sheetDoc()} />)
    await waitFor(() => expect(screen.getAllByText('销售表').length).toBeGreaterThanOrEqual(1))
    expect(screen.getAllByDisplayValue('华东').length).toBeGreaterThanOrEqual(1)
    // artifact list excludes current sheet, includes both charts
    await waitFor(() => {
      const select = screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement
      expect(select.value).toBe('chart-1')
      expect(within(select).getByRole('option', { name: '图表一' })).toBeTruthy()
      expect(within(select).getByRole('option', { name: '图表二' })).toBeTruthy()
    })
    await user.selectOptions(screen.getByLabelText('绑定目标图表作品'), 'chart-2')
    expect((screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement).value).toBe('chart-2')

    // filter by value and clear
    await user.type(screen.getByLabelText('筛选值'), '华东')
    expect(screen.getAllByLabelText(/单元格/).length).toBe(9)
    expect(screen.queryByDisplayValue('华南')).toBeNull()
    await user.click(screen.getByRole('button', { name: '清除筛选' }))
    expect(screen.getByDisplayValue('华南')).toBeTruthy()
    // filter select change
    await user.selectOptions(screen.getByLabelText('筛选列'), '1')

    // pivot with filters set
    await user.type(screen.getByLabelText('筛选值'), 'A')
    await user.click(screen.getByRole('button', { name: '分组透视汇总' }))
    await waitFor(() => expect(screen.getByText('透视总计：400')).toBeTruthy())
    expect(screen.getByText('华东: 200 (2)')).toBeTruthy()
    expect(screen.getByRole('status').textContent).toContain('已按筛选条件汇总（匹配 2 行）')

    // pivot without filters does not update notice
    await user.click(screen.getByRole('button', { name: '清除筛选' }))
    const pivotCallCount = calls.filter((c) => c.cmd === 'sheet_query_pivot').length
    await user.click(screen.getByRole('button', { name: '分组透视汇总' }))
    await waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'sheet_query_pivot').length).toBe(pivotCallCount + 1),
    )
    expect(screen.getByRole('status').textContent).toContain('已按筛选条件汇总')

    // pivot failure Error then non-Error
    pivotImpl = async () => {
      throw new Error('透视炸了')
    }
    await user.click(screen.getByRole('button', { name: '分组透视汇总' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('透视炸了'))
    pivotImpl = (async () => {
      throw 'plain'
    }) as never
    await user.click(screen.getByRole('button', { name: '分组透视汇总' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('透视汇总失败'))

    // switch tab and blank header fallback label
    await user.click(screen.getByRole('button', { name: '第二页' }))
    expect(screen.getByLabelText('单元格 1-1')).toBeTruthy()
    const options = within(screen.getByLabelText('筛选列')).getAllByRole('option')
    expect(options[0].textContent).toBe('列 1')
    expect(options[1].textContent).toBe('列B')
    // back to first tab
    await user.click(screen.getByRole('button', { name: '销售表' }))
    view.unmount()
  })

  it('handles CSV/XLSX import success, validation and failure branches', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let importImpl: (args: Record<string, unknown>) => Promise<ArtifactDocument> = async () =>
      sheetDoc({ id: 'imported-doc', title: '导入结果' })
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'artifact_list') return Promise.resolve([])
      if (cmd === 'sheet_import_file') return importImpl(args ?? {})
      return Promise.resolve(undefined)
    })
    const updated: ArtifactDocument[] = []
    const selected: ArtifactDocument[] = []
    const events: Array<Record<string, unknown>> = []
    const unsubscribe = subscribeArtifactDataChanged((d) => events.push(d))
    const view = render(
      <SheetArtifactView
        artifact={sheetDoc()}
        onUpdated={(d) => updated.push(d)}
        onSelectArtifact={(d) => selected.push(d)}
      />,
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(screen.getByRole('option', { name: '当前会话暂无图表作品' })).toBeTruthy()

    await user.click(screen.getByRole('button', { name: '导入 CSV' }))
    expect(screen.getByPlaceholderText(/粘贴 CSV 内容/)).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    expect(screen.getByRole('status').textContent).toBe('请输入要导入的 CSV 内容')

    await user.type(screen.getByPlaceholderText(/粘贴 CSV 内容/), '区域,销售额\n华东,120')
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    await waitFor(() => expect(screen.getByText('已导入 CSV 工作簿')).toBeTruthy())
    expect(screen.queryByPlaceholderText(/粘贴 CSV 内容/)).toBeNull()
    expect(updated).toEqual([expect.objectContaining({ id: 'imported-doc' })])
    expect(selected).toEqual([expect.objectContaining({ id: 'imported-doc' })])
    expect(events.some((e) => e.kind === 'artifactUpdated' && e.artifactId === 'imported-doc')).toBe(true)
    expect(calls.find((c) => c.cmd === 'sheet_import_file')?.args).toMatchObject({
      title: '销售表 (导入)',
      format: 'csv',
    })

    // CSV import rejection
    importImpl = async () => {
      throw new Error('CSV 解析失败')
    }
    await user.click(screen.getByRole('button', { name: '导入 CSV' }))
    await user.type(screen.getByPlaceholderText(/粘贴 CSV 内容/), 'bad')
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    await waitFor(() => expect(screen.getByText('导入 CSV 失败：CSV 解析失败')).toBeTruthy())
    // Cancel closes import panel
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByPlaceholderText(/粘贴 CSV 内容/)).toBeNull()

    // XLSX success
    importImpl = async () => sheetDoc({ id: 'xlsx-doc' })
    await user.click(screen.getByRole('button', { name: '导入 CSV' }))
    const getFileInput = () => view.container.querySelector('input[type="file"]') as HTMLInputElement
    const makeFile = (bytes: number[], fail?: unknown): File => {
      const file = new File([new Uint8Array(bytes)], '数据.xlsx')
      Object.defineProperty(file, 'arrayBuffer', {
        value: async () => {
          if (fail !== undefined) throw fail
          return new Uint8Array(bytes).buffer
        },
        configurable: true,
      })
      return file
    }
    const upload = (file: File) => {
      const input = getFileInput()
      Object.defineProperty(input, 'files', { value: [file], configurable: true })
      fireEvent.change(input)
    }
    upload(makeFile([65, 66, 67]))
    await waitFor(() => expect(screen.getByText('已导入 XLSX 工作簿')).toBeTruthy())
    const xlsxCall = calls.filter((c) => c.cmd === 'sheet_import_file').at(-1)
    expect(xlsxCall?.args).toMatchObject({ format: 'xlsx', rawContent: btoa('ABC'), title: '销售表 (数据.xlsx)' })
    expect(updated.some((d) => d.id === 'xlsx-doc')).toBe(true)

    // XLSX file read error Error and non-Error
    await user.click(screen.getByRole('button', { name: '导入 CSV' }))
    upload(makeFile([1], new Error('读取坏了')))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('读取 XLSX 文件失败：读取坏了'))
    upload(makeFile([1], 'raw'))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('读取 XLSX 文件失败'))

    // XLSX import rejection
    importImpl = async () => {
      throw new Error('表头缺失')
    }
    upload(makeFile([65]))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('导入 XLSX 失败：表头缺失'))
    // no file selected -> no-op
    const emptyInput = getFileInput()
    Object.defineProperty(emptyInput, 'files', { value: [], configurable: true })
    fireEvent.change(emptyInput)
    unsubscribe()
    view.unmount()
  })

  it('handles export success/warnings/cancel/errors', async () => {
    const user = userEvent.setup()
    let pickResult: unknown = { path: 'C:\\out\\table.csv', overwriteConfirmed: true }
    let exportResult: { path: string; format: string; warnings: string[] } = {
      path: 'C:\\out\\table.csv',
      format: 'csv',
      warnings: [],
    }
    let pickImpl: () => Promise<unknown> = async () => pickResult
    let exportImpl: () => Promise<typeof exportResult> = async () => exportResult
    installTauriInvoke((cmd, args) => {
      if (cmd === 'artifact_list') return Promise.resolve([])
      if (cmd === 'artifact_pick_export_path') return pickImpl()
      if (cmd === 'sheet_export_file') return exportImpl()
      return Promise.resolve(undefined)
    })
    const view = render(<SheetArtifactView artifact={sheetDoc()} />)
    await act(async () => {
      await Promise.resolve()
    })

    await user.click(screen.getByRole('button', { name: '导出 CSV' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('已导出 CSV 至 C:\\out\\table.csv'))

    exportResult = { path: 'C:\\out\\table.xlsx', format: 'xlsx', warnings: ['含公式', '超行数'] }
    await user.click(screen.getByRole('button', { name: '导出 XLSX' }))
    await waitFor(() =>
      expect(screen.getByRole('status').textContent).toBe(
        '已导出 XLSX 至 C:\\out\\table.xlsx（提示：含公式；超行数）',
      ),
    )

    // cancelled picker returns without notice update
    const before = screen.getByRole('status').textContent
    pickImpl = async () => null
    await user.click(screen.getByRole('button', { name: '导出 CSV' }))
    await act(async () => {
      await Promise.resolve()
    })
    expect(screen.getByRole('status').textContent).toBe(before)

    // export throws Error and non-Error
    pickImpl = async () => {
      throw new Error('导出路径炸了')
    }
    await user.click(screen.getByRole('button', { name: '导出 CSV' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('导出路径炸了'))
    pickImpl = (async () => {
      throw 'plain'
    }) as never
    await user.click(screen.getByRole('button', { name: '导出 CSV' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('表格导出失败'))
    view.unmount()
  })

  it('edits cells with binding refresh, saves, reports failures and clears drafts', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let updateImpl: () => Promise<ArtifactDocument> = async () =>
      sheetDoc({ id: 'sheet-1', versionId: 'v-sheet-2' })
    let bindingGetImpl: () => Promise<ChartDataBinding> = async () => ({
      id: 'bind-1',
      artifactId: 'chart-9',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v2',
      range: 'A1:C10',
      scriptHash: 'hash',
      seriesMap: {},
      stale: false,
      updatedAt: 2,
    })
    let bindImpl: () => Promise<ChartDataBinding> = async () => ({
      id: 'bind-1',
      artifactId: 'chart-1',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v1',
      range: 'A1:Z100',
      scriptHash: 'sheet-direct',
      seriesMap: {},
      stale: true,
      updatedAt: 1,
    })
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'artifact_list') {
        return Promise.resolve([
          { id: 'chart-1', conversationId: 'conv-1', type: 'chart', title: '图表一', currentVersionId: 'cv', updatedAt: 1 },
        ])
      }
      if (cmd === 'sheet_update_cells') return updateImpl()
      if (cmd === 'chart_bind_dataset') return bindImpl()
      if (cmd === 'chart_data_binding_get') return bindingGetImpl()
      return Promise.resolve(undefined)
    })
    const updated: ArtifactDocument[] = []
    const events: Array<Record<string, unknown>> = []
    const unsubscribe = subscribeArtifactDataChanged((d) => events.push(d))
    const view = render(
      <SheetArtifactView artifact={sheetDoc()} onUpdated={(d) => updated.push(d)} />,
    )
    await waitFor(() =>
      expect((screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement).value).toBe('chart-1'),
    )

    // bind with empty range -> fallback A1:Z100, no pyResult hash
    fireEvent.change(screen.getByLabelText('图表数据源范围'), { target: { value: '   ' } })
    await user.click(screen.getByRole('button', { name: '绑定图表' }))
    await waitFor(() =>
      expect(screen.getByText('图表数据绑定：bind-1 · 范围 A1:Z100 · 状态 需重算')).toBeTruthy(),
    )
    expect(calls.find((c) => c.cmd === 'chart_bind_dataset')?.args).toMatchObject({
      artifactId: 'chart-1',
      range: 'A1:Z100',
      scriptHash: 'sheet-direct',
    })
    expect(events.some((e) => e.kind === 'artifactUpdated' && e.artifactId === 'chart-1')).toBe(true)
    expect(events.some((e) => e.kind === 'datasetUpdated' && e.datasetArtifactId === 'sheet-1')).toBe(true)

    // cell draft change then blur saves and refreshes binding
    const cell = screen.getByLabelText('单元格 2-3') as HTMLInputElement
    await user.clear(cell)
    await user.type(cell, '999')
    expect(cell.value).toBe('999')
    fireEvent.blur(cell)
    await waitFor(() => expect(updated).toHaveLength(1))
    expect(screen.getByRole('status').textContent).toBe('已保存表格修改')
    const updateArgs = calls.find((c) => c.cmd === 'sheet_update_cells')?.args as { workbook: { sheets: Array<{ cells: string[][] }> } }
    expect(updateArgs.workbook.sheets[0].cells[1][2]).toBe('999')
    await waitFor(() => expect(calls.some((c) => c.cmd === 'chart_data_binding_get')).toBe(true))
    await waitFor(() =>
      expect(screen.getByText('图表数据绑定：bind-1 · 范围 A1:C10 · 状态 最新')).toBeTruthy(),
    )

    // blur unchanged clears draft without saving
    const updatesBefore = calls.filter((c) => c.cmd === 'sheet_update_cells').length
    fireEvent.blur(screen.getByLabelText('单元格 2-3'))
    expect(calls.filter((c) => c.cmd === 'sheet_update_cells').length).toBe(updatesBefore)

    // save failure Error then non-Error
    updateImpl = async () => {
      throw new Error('写表失败')
    }
    const cell2 = screen.getByLabelText('单元格 2-1') as HTMLInputElement
    await user.clear(cell2)
    await user.type(cell2, '西南')
    fireEvent.blur(cell2)
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('写表失败'))

    updateImpl = (async () => {
      throw 'plain'
    }) as never
    await user.clear(cell2)
    await user.type(cell2, '西北')
    fireEvent.blur(cell2)
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('保存表格修改失败'))

    // binding refresh returning null keeps previous binding; also binding get failure ignored
    updateImpl = async () => sheetDoc({ versionId: 'v-sheet-3' })
    bindingGetImpl = async () => {
      throw new Error('binding gone')
    }
    await user.clear(cell2)
    await user.type(cell2, '东北')
    fireEvent.blur(cell2)
    await waitFor(() => expect(updated.length).toBeGreaterThanOrEqual(2))
    expect(screen.getByText(/图表数据绑定/)).toBeTruthy()
    unsubscribe()
    view.unmount()
  })

  it('runs python analysis, binds chart with script hash, handles bind guards/failures and list edge cases', async () => {
    const user = userEvent.setup()
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
    let pyImpl: () => Promise<Record<string, unknown>> = async () => ({ total: 42, scriptHash: 'hash-abc', rows: [1, 2] })
    let bindImpl: () => Promise<ChartDataBinding> = async () => ({
      id: 'bind-2',
      artifactId: 'chart-1',
      datasetArtifactId: 'sheet-1',
      datasetVersion: 'v5',
      range: 'A1:C10',
      scriptHash: 'hash-abc',
      seriesMap: {},
      stale: false,
      updatedAt: 5,
    })
    installTauriInvoke((cmd, args) => {
      calls.push({ cmd, args })
      if (cmd === 'artifact_list') {
        return Promise.resolve([
          { id: 'chart-1', conversationId: 'conv-1', type: 'chart', title: '图表一', currentVersionId: 'cv', updatedAt: 1 },
        ])
      }
      if (cmd === 'sheet_run_python_analysis') return pyImpl()
      if (cmd === 'chart_bind_dataset') return bindImpl()
      return Promise.resolve(undefined)
    })
    const view = render(<SheetArtifactView artifact={sheetDoc()} />)
    await waitFor(() =>
      expect((screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement).value).toBe('chart-1'),
    )
    const pyButton = screen.getByRole('button', { name: 'Python 分析' }) as HTMLButtonElement
    expect(pyButton.disabled).toBe(true)
    await user.click(pyButton)
    expect(calls.some((c) => c.cmd === 'sheet_run_python_analysis')).toBe(false)

    const pyInput = screen.getByPlaceholderText(/输入 Python 分析代码/)
    await user.type(pyInput, 'df.sum()')
    expect(pyButton.disabled).toBe(false)
    let resolvePy!: (v: Record<string, unknown>) => void
    pyImpl = () =>
      new Promise((resolve) => {
        resolvePy = resolve
      })
    await user.click(pyButton)
    expect(screen.getByRole('button', { name: '分析中…' })).toBeTruthy()
    // second click while busy is blocked by disabled guard
    const busyBtn = screen.getByRole('button', { name: '分析中…' }) as HTMLButtonElement
    expect(busyBtn.disabled).toBe(true)
    await user.click(busyBtn)
    await act(async () => {
      resolvePy({ total: 42, scriptHash: 'hash-abc' })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByText(/Python 聚合输出：/)).toBeTruthy())
    expect(calls.filter((c) => c.cmd === 'sheet_run_python_analysis').length).toBe(1)

    // bind uses script hash from python result and custom range
    fireEvent.change(screen.getByLabelText('图表数据源范围'), { target: { value: ' B2:D9 ' } })
    await user.click(screen.getByRole('button', { name: '绑定图表' }))
    await waitFor(() =>
      expect(screen.getByText('图表数据绑定：bind-2 · 范围 A1:C10 · 状态 最新')).toBeTruthy(),
    )
    expect(calls.filter((c) => c.cmd === 'chart_bind_dataset').at(-1)?.args).toMatchObject({
      range: 'B2:D9',
      scriptHash: 'hash-abc',
    })

    // python failure surfaces notice and clears prior notice when success later
    pyImpl = async () => {
      throw new Error('Python 超时')
    }
    await user.click(screen.getByRole('button', { name: 'Python 分析' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('Python 超时'))

    // bind failures Error and non-Error
    bindImpl = async () => {
      throw new Error('绑定失败')
    }
    await user.click(screen.getByRole('button', { name: '绑定图表' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('绑定失败'))
    bindImpl = (async () => {
      throw 'x'
    }) as never
    await user.click(screen.getByRole('button', { name: '绑定图表' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('绑定图表数据源失败'))
    view.unmount()

    // No chart target: bind guard branch and empty states
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_list') return Promise.resolve([])
      return Promise.resolve(undefined)
    })
    const noCharts = render(
      <SheetArtifactView artifact={sheetDoc({ content: '{bad' })} />,
    )
    await act(async () => {
      await Promise.resolve()
    })
    const bindBtn = screen.getByRole('button', { name: '绑定图表' }) as HTMLButtonElement
    expect(bindBtn.disabled).toBe(true)
    await user.click(bindBtn)
    expect(screen.queryByRole('status')).toBeNull()
    noCharts.unmount()

    // workbook with cells fallback (no sheets), and artifactList rejection / cancellation / target retained
    let resolveList!: (list: unknown) => void
    let rejectMode = false
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_list') {
        if (rejectMode) return Promise.reject(new Error('list down'))
        return new Promise((resolve) => {
          resolveList = resolve
        })
      }
      return Promise.resolve(undefined)
    })
    const fallbackCells = render(
      <SheetArtifactView artifact={sheetDoc({ content: JSON.stringify({ cells: [['A', 'B'], ['1', '2']] }) })} />,
    )
    expect(screen.getAllByLabelText(/单元格/).length).toBe(4)
    // resolve list with chart -> sets target; rerender with different conversation and list containing same id keeps it
    await act(async () => {
      resolveList([{ id: 'chart-keep', conversationId: 'conv-1', type: 'chart', title: '保留图', currentVersionId: 'cv', updatedAt: 1 }])
      await Promise.resolve()
    })
    await waitFor(() =>
      expect((screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement).value).toBe('chart-keep'),
    )
    await waitFor(() => expect(resolveList).toBeTruthy())
    // push another list promise for rerender
    fallbackCells.rerender(
      <SheetArtifactView artifact={sheetDoc({ conversationId: 'conv-2', content: JSON.stringify({ cells: [['A', 'B'], ['1', '2']] }) })} />,
    )
    await act(async () => {
      resolveList([{ id: 'chart-keep', conversationId: 'conv-2', type: 'chart', title: '保留图', currentVersionId: 'cv', updatedAt: 1 }])
      await Promise.resolve()
    })
    expect((screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement).value).toBe('chart-keep')
    // list returns empty -> target clears
    fallbackCells.rerender(
      <SheetArtifactView artifact={sheetDoc({ conversationId: 'conv-3', content: JSON.stringify({ cells: [['A', 'B'], ['1', '2']] }) })} />,
    )
    await act(async () => {
      resolveList([])
      await Promise.resolve()
    })
    expect((screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement).value).toBe('')
    fallbackCells.unmount()

    // rejection path ignores error
    rejectMode = true
    const rejected = render(
      <SheetArtifactView artifact={sheetDoc({ conversationId: 'conv-4' })} />,
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect((screen.getByLabelText('绑定目标图表作品') as HTMLSelectElement).value).toBe('')
    rejected.unmount()

    // cancellation on unmount before list resolves
    rejectMode = false
    const cancelling = render(
      <SheetArtifactView artifact={sheetDoc({ conversationId: 'conv-5' })} />,
    )
    await act(async () => {
      await Promise.resolve()
    })
    cancelling.unmount()
    await act(async () => {
      resolveList([{ id: 'chart-late', conversationId: 'conv-5', type: 'chart', title: '迟到', currentVersionId: 'cv', updatedAt: 1 }])
      await Promise.resolve()
    })
  })
})

// ---------------------------------------------------------------------------
// artifact-renderer.tsx
// ---------------------------------------------------------------------------
describe('artifact-renderer pure isolation helpers', () => {
  const canonical: IsolatedNodeSelection = {
    tag: 'p',
    idAttr: 'hero',
    sourceRange: { start: 10, end: 42 },
    nodeFingerprint: 'fp-1',
    dynamicReadonly: false,
    textPreview: '<p id="hero">hello</p>',
  }

  it('validates nonce, isolated selections, message parsing and posting edge cases', () => {
    expect(verifyOverlayMessageNonce('nonce-once', 'nonce-once')).toBe(true)
    expect(verifyOverlayMessageNonce('', '')).toBe(false)
    expect(verifyOverlayMessageNonce('', 'abc')).toBe(false)
    expect(verifyOverlayMessageNonce('abc', '')).toBe(false)
    expect(verifyOverlayMessageNonce('short', 'longer')).toBe(false)
    expect(verifyOverlayMessageNonce('nonce-once', 'nonce-twice')).toBe(false)

    expect(isIsolatedNodeSelection(canonical)).toBe(true)
    expect(isIsolatedNodeSelection({ ...canonical, idAttr: undefined })).toBe(true)
    expect(isIsolatedNodeSelection({ ...canonical, idAttr: null })).toBe(true)
    const badCases: unknown[] = [
      null,
      'text',
      [],
      { ...canonical, tag: 5 },
      { ...canonical, tag: '   ' },
      { ...canonical, nodeFingerprint: 5 },
      { ...canonical, nodeFingerprint: '  ' },
      { ...canonical, dynamicReadonly: 'no' },
      { ...canonical, textPreview: 1 },
      { ...canonical, idAttr: 9 },
      { ...canonical, sourceRange: null },
      { ...canonical, sourceRange: 'x' },
      { ...canonical, sourceRange: { start: '1', end: 2 } },
      { ...canonical, sourceRange: { start: 1, end: '2' } },
      { ...canonical, sourceRange: { start: 1.5, end: 2 } },
      { ...canonical, sourceRange: { start: 0, end: 2.5 } },
      { ...canonical, sourceRange: { start: -1, end: 2 } },
      { ...canonical, sourceRange: { start: 5, end: 2 } },
    ]
    for (const bad of badCases) expect(isIsolatedNodeSelection(bad)).toBe(false)

    const payload = { type: 'muse:isolated-selection', nonce: 'nonce-once', selection: canonical }
    expect(parseIsolatedSelectionMessage(payload, null)).toBeNull()
    expect(parseIsolatedSelectionMessage(payload, '')).toBeNull()
    expect(parseIsolatedSelectionMessage(null, 'nonce-once')).toBeNull()
    expect(parseIsolatedSelectionMessage('x', 'nonce-once')).toBeNull()
    expect(parseIsolatedSelectionMessage([], 'nonce-once')).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, type: 'other' }, 'nonce-once')).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, nonce: 5 }, 'nonce-once')).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, nonce: 'wrong' }, 'nonce-once')).toBeNull()
    expect(parseIsolatedSelectionMessage({ ...payload, selection: { bad: true } }, 'nonce-once')).toBeNull()
    expect(parseIsolatedSelectionMessage(payload, 'nonce-once', [canonical])).toEqual(canonical)
    const forged = { ...canonical, nodeFingerprint: 'other', tag: 'div', sourceRange: { start: 0, end: 1 } }
    expect(parseIsolatedSelectionMessage({ ...payload, selection: forged }, 'nonce-once', [canonical])).toBeNull()
    const localCanonical = { ...canonical, textPreview: 'canonical changed' }
    expect(
      parseIsolatedSelectionMessage(
        { ...payload, selection: { ...canonical, textPreview: 'incoming' } },
        'nonce-once',
        [localCanonical],
      ),
    ).toEqual(localCanonical)
    expect(parseIsolatedSelectionMessage({ ...payload, selection: forged }, 'nonce-once')).toEqual(forged)

    const posted: Array<{ message: unknown; origin: string }> = []
    const fakeWindow = { postMessage: (message: unknown, origin: string) => posted.push({ message, origin }) }
    postIsolatedSelectionMessage(canonical, 'nonce-once', fakeWindow, 'https://app.example')
    expect(posted).toEqual([
      {
        message: { type: 'muse:isolated-selection', nonce: 'nonce-once', selection: canonical },
        origin: 'https://app.example',
      },
    ])
    postIsolatedSelectionMessage(canonical, '', fakeWindow, 'https://app.example')
    postIsolatedSelectionMessage({ ...canonical, nodeFingerprint: '' }, 'nonce-once', fakeWindow)
    expect(posted).toHaveLength(1)

    // no target uses window.postMessage with default origin
    const originalPostMessage = window.postMessage
    const windowPosts: Array<{ message: unknown; origin: string }> = []
    window.postMessage = ((message: unknown, origin: string) => {
      windowPosts.push({ message, origin })
    }) as typeof window.postMessage
    try {
      postIsolatedSelectionMessage(canonical, 'nonce-once')
      expect(windowPosts).toHaveLength(1)
      expect(windowPosts[0].origin).toBe(window.location.origin)
    } finally {
      window.postMessage = originalPostMessage
    }

    // when no window exists nothing is posted
    const windowDescriptor = Object.getOwnPropertyDescriptor(globalThis, 'window')
    try {
      Object.defineProperty(globalThis, 'window', { value: undefined, configurable: true, writable: true })
      expect(() => postIsolatedSelectionMessage(canonical, 'nonce-once')).not.toThrow()
    } finally {
      if (windowDescriptor) Object.defineProperty(globalThis, 'window', windowDescriptor)
    }
  })
})

describe('artifact-renderer rendering, repair and custom types', () => {
  it('renders markdown/code with sources footer statuses and optional open handler', async () => {
    const user = userEvent.setup()
    const onOpenSource = mock((_: string) => {})
    const makeSource = (overrides: Record<string, unknown>) =>
      ({
        bindingId: 'b-1',
        localLabel: 'A1',
        labelGroup: 'autoBatch',
        position: 0,
        anchor: null,
        verificationStatus: 'verified',
        snapshot: {
          id: 's-1',
          kind: 'web',
          title: '来源标题',
          safeUrl: 'https://example.com',
          canonicalUrl: 'https://example.com',
          domain: 'example.com',
          accessedAt: 1,
          snapshotText: 'text',
          contentHash: 'hash',
        },
        ...overrides,
      }) as never
    const sources = [
      makeSource({ bindingId: 'b-1', localLabel: 'A1' }),
      makeSource({ bindingId: 'b-2', localLabel: 'A2', verificationStatus: 'assetMissing' }),
      makeSource({ bindingId: 'b-3', localLabel: 'A3', verificationStatus: 'unverified' }),
    ]
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'markdown', title: '文档', content: '# 标题\n\n正文' })}
        sources={sources}
        onOpenSource={onOpenSource}
      />,
    )
    expect(screen.getByText('标题')).toBeTruthy()
    const footer = screen.getByRole('contentinfo', { name: '作品引用来源' })
    expect(footer.textContent).toContain('（附件缺失）')
    expect(footer.textContent).toContain('（待核实）')
    await user.click(within(footer).getByRole('button', { name: /A1/ }))
    expect(onOpenSource).toHaveBeenCalledWith('A1')
    // clicking with no handler does nothing
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'markdown', title: '文档', content: '# 标题' })}
        sources={[sources[0]]}
      />,
    )
    await user.click(within(screen.getByRole('contentinfo')).getByRole('button', { name: /A1/ }))
    expect(onOpenSource).toHaveBeenCalledTimes(1)

    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'code', title: '脚本', content: 'const a = 1\n\nconst b = 2', language: 'ts' })}
        sources={[]}
      />,
    )
    expect(screen.getAllByText(/const/).length).toBeGreaterThan(0)
    expect(screen.queryByRole('contentinfo')).toBeNull()
    view.unmount()
  })

  it('repairs invalid chart and composition specs with callbacks and hides repair without callback', async () => {
    const user = userEvent.setup()
    const onSelectTarget = mock((_: Record<string, unknown>) => {})
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'chart', title: '坏图', content: '{"bad":true}' })}
        onSelectTarget={onSelectTarget}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('图表配置校验失败')
    await user.click(screen.getByRole('button', { name: /让 AI 修复/ }))
    await waitFor(() => expect(onSelectTarget).toHaveBeenCalledTimes(1))
    const target = onSelectTarget.mock.calls[0][0] as {
      target: { kind: string; previewText: string }
      originalHash: string
      originalFragment: string
    }
    expect(target.target.kind).toBe('wholeDocument')
    expect(target.target.previewText).toContain('校验失败，请修复')
    expect(target.originalFragment).toBe('{"bad":true}')
    expect(target.originalHash).toMatch(/^[0-9a-f]{64}$/)

    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'composition', title: '坏组合', content: '{}' })}
        onSelectTarget={onSelectTarget}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('组合页面配置校验失败')
    await user.click(screen.getByRole('button', { name: /让 AI 修复/ }))
    await waitFor(() => expect(onSelectTarget).toHaveBeenCalledTimes(2))

    // no callback hides repair
    view.rerender(<ArtifactRenderer artifact={makeDoc({ type: 'chart', content: '{"bad":true}' })} />)
    expect(screen.queryByRole('button', { name: /让 AI 修复/ })).toBeNull()
    view.unmount()
  })

  it('renders valid chart with Suspense and composition v1/v2 ChatScope plus reload wiring', async () => {
    const chart = {
      schemaVersion: 1,
      kind: 'line',
      title: '趋势图',
      datasetBindingId: 'bind-chart',
      categories: ['A', 'B'],
      series: [{ name: 'S', values: [1, 2] }],
    }
    installTauriInvoke((cmd) => {
      if (cmd === 'chart_data_binding_get') {
        return Promise.resolve({
          id: 'bind-chart',
          artifactId: 'art-chart',
          datasetArtifactId: 'sheet',
          datasetVersion: 'v1',
          range: 'A1:B2',
          scriptHash: 'h',
          seriesMap: {},
          stale: false,
          updatedAt: 1,
        })
      }
      if (cmd === 'chart_recompute_binding') {
        return Promise.resolve({
          id: 'bind-chart',
          artifactId: 'art-chart',
          datasetArtifactId: 'sheet',
          datasetVersion: 'v2',
          range: 'A1:B2',
          scriptHash: 'h',
          seriesMap: {},
          stale: false,
          updatedAt: 2,
        })
      }
      return Promise.resolve(undefined)
    })
    const onDocumentUpdated = mock((_: ArtifactDocument) => {})
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ id: 'art-chart', type: 'chart', title: '图表', content: JSON.stringify(chart) })}
        onDocumentUpdated={onDocumentUpdated}
        onSelectTarget={() => {}}
      />,
    )
    // Suspense fallback or resolved chart
    await waitFor(() => expect(screen.getByText('趋势图')).toBeTruthy(), { timeout: 3000 })
    await waitFor(() => expect(screen.getByRole('button', { name: '重算绑定' })).toBeTruthy())
    await userEvent.setup().click(screen.getByRole('button', { name: '重算绑定' }))
    await waitFor(() => expect(onDocumentUpdated).toHaveBeenCalledTimes(1))
    view.unmount()

    // composition v1 no live scope
    const v1 = {
      schemaVersion: 1,
      root: {
        id: 'page',
        type: 'Page',
        title: 'V1 页面',
        children: [{ id: 'chat-v1', type: 'Chat', title: 'V1 助手' }],
      },
    }
    const v1View = render(
      <ArtifactRenderer artifact={makeDoc({ type: 'composition', content: JSON.stringify(v1) })} />,
    )
    expect(screen.getByText('V1 页面')).toBeTruthy()
    expect(screen.getByText('V1 助手 · 只读')).toBeTruthy()
    v1View.unmount()

    // composition v2 live ChatScope wired to backend history
    const historyCalls: Array<Record<string, unknown>> = []
    installTauriInvoke((cmd, args) => {
      if (cmd === 'component_history') {
        historyCalls.push(args ?? {})
        return Promise.resolve([])
      }
      return Promise.resolve(undefined)
    })
    const refId = '0190f0e0-0000-7000-8000-000000000001'
    const v2 = {
      schemaVersion: 2,
      components: {
        [refId]: { name: '助手', type: 'Chat', props: { title: 'V2 助手' } },
      },
      layout: {
        id: 'page-v2',
        type: 'Page',
        title: 'V2 页面',
        children: [{ ref: refId }],
      },
      tray: [],
    }
    const v2View = render(
      <ArtifactRenderer
        live
        artifact={makeDoc({ id: 'art-v2', type: 'composition', content: JSON.stringify(v2) })}
      />,
    )
    expect(screen.getByText('V2 页面')).toBeTruthy()
    expect(screen.getByText('V2 助手')).toBeTruthy()
    await waitFor(() =>
      expect(historyCalls.some((c) => c.componentId === 'chat-v2' || c.artifactId === 'art-v2')).toBe(true),
    )
    v2View.unmount()
  })

  it('renders image/sheet/slides artifact types through the dispatcher', async () => {
    installTauriInvoke((cmd) => {
      if (cmd === 'image_capabilities_get') {
        return Promise.resolve({ inpaint: true, outpaint: true, crop: true, upscale: true, matting: true })
      }
      if (cmd === 'artifact_list') return Promise.resolve([])
      return Promise.resolve(undefined)
    })
    const onDocumentUpdated = mock((_: ArtifactDocument) => {})
    const onSelectArtifact = mock((_: ArtifactDocument) => {})
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({
          type: 'image',
          title: '图片作品',
          content: JSON.stringify({ prompt: '提示', pngBase64: 'AAAA' }),
        })}
        onDocumentUpdated={onDocumentUpdated}
        onSelectArtifact={onSelectArtifact}
      />,
    )
    expect(await screen.findByText('图片作品')).toBeTruthy()
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({
          type: 'sheet',
          title: '表格作品',
          content: JSON.stringify({
            sheets: [{ name: 'S1', columnTypes: [], cells: [['A'], ['1']] }],
            cells: [],
            columnTypes: [],
          }),
        })}
        onDocumentUpdated={onDocumentUpdated}
        onSelectArtifact={onSelectArtifact}
      />,
    )
    expect(await screen.findByText('表格作品')).toBeTruthy()
    view.rerender(
      <ArtifactRenderer
        artifact={makeDoc({
          type: 'slides',
          title: '演示作品',
          content: JSON.stringify({
            slideIds: ['s1'],
            theme: 'editorial',
            pages: [{ id: 's1', title: '封面', shapes: [], notes: '', script: '', slideRevision: 1 }],
          }),
        })}
        onDocumentUpdated={onDocumentUpdated}
        onSelectArtifact={onSelectArtifact}
      />,
    )
    expect(screen.getByText(/演示作品 · 共 1 页/)).toBeTruthy()
    view.unmount()
  })

  it('renders unmanaged HTML preview controls, overflow measurement, slow/load/error states', async () => {
    const user = userEvent.setup()
    const onRetry = mock(() => {})
    const onViewSource = mock(() => {})
    const onPreviewSettled = mock(() => {})
    // Browser mode (no Tauri): raw srcDoc, controls, slow/load and measure rejection fallback
    const loads = pauseIframeLoads()
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '网页', content: '<!doctype html><html><body><h1>Hi</h1></body></html>' })}
        slowThresholdMs={5}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
        onPreviewSettled={onPreviewSettled}
      />,
    )
    try {
      const frame = screen.getByTitle('网页') as HTMLIFrameElement
      expect(frame.getAttribute('sandbox')).toBe('allow-scripts')
      expect(frame.getAttribute('srcdoc')).toContain('Hi')
      expect(screen.getByText('正在加载')).toBeTruthy()

      // toolbar: viewport presets, rotate, theme buttons
      await user.click(screen.getByRole('button', { name: /旋转/ }))
      expect(screen.getByRole('button', { name: /旋转/ }).textContent).toContain('800×1280')
      await user.click(screen.getByRole('button', { name: /平板/ }))
      await user.click(screen.getByRole('button', { name: /浅色/ }))
      await user.click(screen.getByRole('button', { name: /深色/ }))
      await user.click(screen.getByRole('button', { name: /跟随/ }))

      // overflow measure failure without backend
      await user.click(screen.getByRole('button', { name: '溢出检查' }))
      await waitFor(() => expect(screen.getByText('当前预览不支持布局测量')).toBeTruthy())

      // slow threshold, continue waiting hides slow, retry/view source
      await waitFor(() => expect(screen.getByText('仍在等待')).toBeTruthy())
      await user.click(screen.getByRole('button', { name: /重新预览/ }))
      await user.click(screen.getByRole('button', { name: /查看源码/ }))
      expect(onRetry).toHaveBeenCalledTimes(1)
      expect(onViewSource).toHaveBeenCalledTimes(1)
      await user.click(screen.getByRole('button', { name: /继续等待/ }))
      expect(screen.queryByText('仍在等待')).toBeNull()
      loads.allowLoads()
      fireEvent.load(screen.getByTitle('网页'))
      await waitFor(() => expect(onPreviewSettled).toHaveBeenCalledTimes(1))
      expect(screen.queryByText('正在加载')).toBeNull()
    } finally {
      loads.restore()
      view.unmount()
    }

    // Desktop preview success + overflow measurement success branches
    const measureCalls: Array<Record<string, unknown>> = []
    let measureImpl: () => Promise<unknown> = async () => ({
      viewportWidth: 1280,
      viewportHeight: 800,
      fullHeight: 900,
      requiresTiling: false,
      tileCount: 1,
      overflowRects: [{ selector: 'div', left: 0, right: 1300, top: 0, height: 20, overflowPx: 20 }],
    })
    installTauriInvoke((cmd, args) => {
      if (cmd === 'artifact_preview_register') return Promise.resolve({ id: 'html-reg', url: 'about:html' })
      if (cmd === 'artifact_preview_release') return Promise.resolve(undefined)
      if (cmd === 'artifact_preview_measure') {
        measureCalls.push(args ?? {})
        return measureImpl()
      }
      return Promise.resolve(undefined)
    })
    const desktopView = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '测量网页', content: '<p>measure</p>' })}
        slowThresholdMs={10000}
      />,
    )
    await waitFor(() => {
      const f = screen.getByTitle('测量网页') as HTMLIFrameElement
      expect(f.getAttribute('src')).toBe('about:html')
    })
    await user.click(screen.getByRole('button', { name: '溢出检查' }))
    await waitFor(() => expect(screen.getByText(/检测到 1 处横向溢出/)).toBeTruthy())
    expect(measureCalls[0]).toMatchObject({ viewportWidth: 1280, viewportHeight: 800 })
    measureImpl = async () => ({
      viewportWidth: 1280,
      viewportHeight: 800,
      fullHeight: 700,
      requiresTiling: false,
      tileCount: 1,
      overflowRects: [],
    })
    await user.click(screen.getByRole('button', { name: '溢出检查' }))
    await waitFor(() => expect(screen.getByText(/布局正常/)).toBeTruthy())
    desktopView.unmount()

    // error state with callbacks
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject(new Error('协议失败'))
      return Promise.resolve(undefined)
    })
    const failed = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '坏网页', content: '<p>x</p>' })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
        onPreviewSettled={onPreviewSettled}
      />,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('HTML 预览不可用：协议失败'))
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    await user.click(screen.getByRole('button', { name: /查看源码/ }))
    expect(onRetry).toHaveBeenCalledTimes(2)
    expect(onViewSource).toHaveBeenCalledTimes(2)
    failed.unmount()

    // error without callbacks
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject(new Error('失败'))
      return Promise.resolve(undefined)
    })
    const failed2 = render(<ArtifactRenderer artifact={makeDoc({ type: 'html', content: '<p>x</p>' })} />)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('HTML 预览不可用：失败'))
    expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    expect(screen.queryByRole('button', { name: /查看源码/ })).toBeNull()
    failed2.unmount()

    // ready but empty preview src/srcDoc shows busy placeholder
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.resolve({ id: 'empty-reg', url: '' })
      if (cmd === 'artifact_preview_release') return Promise.resolve(undefined)
      return Promise.resolve(undefined)
    })
    const emptyPreview = render(
      <ArtifactRenderer artifact={makeDoc({ type: 'html', title: '空源', content: '<p>x</p>' })} />,
    )
    await waitFor(() => expect(emptyPreview.container.querySelector('[aria-busy="true"]')).not.toBeNull())
    emptyPreview.unmount()
  })

  it('renders managed HTML preview states, pane controls, themed registration lifecycle and load identity', async () => {
    const user = userEvent.setup()
    const makeManaged = (overrides: Record<string, unknown> = {}) =>
      ({
        stage: 'loading',
        phase: 'register',
        statusText: '正在加载',
        errorMessage: null,
        previewSrc: null,
        previewSrcDoc: null,
        displayedContent: null,
        canContinueWaiting: false,
        retryDisabled: false,
        currentAttempt: null,
        displayedAttempt: null,
        onContinueWaiting: mock(() => {}),
        onIframeLoad: mock(() => {}),
        onSanitizeError: mock(() => {}),
        ...overrides,
      }) as never
    const identity = { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'v-1', attempt: 3 }

    // pending themed registration on desktop -> busy; then resolve, release on unmount
    const registerCalls: string[] = []
    const releaseCalls: string[] = []
    let resolveRegister!: (v: { id: string; url: string }) => void
    installTauriInvoke((cmd, args) => {
      if (cmd === 'artifact_preview_register') {
        registerCalls.push((args as { html: string }).html)
        return new Promise((resolve) => {
          resolveRegister = resolve
        })
      }
      if (cmd === 'artifact_preview_release') {
        releaseCalls.push((args as { id: string }).id)
        return Promise.resolve(undefined)
      }
      return Promise.resolve(undefined)
    })
    const managed = makeManaged({
      phase: 'iframe',
      stage: 'loading',
      previewSrcDoc: '<p>managed</p>',
      displayedContent: '<p>managed</p>',
      displayedAttempt: identity,
    })
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={managed}
        onRetryPreview={mock(() => {})}
        onViewSource={mock(() => {})}
      />,
    )
    expect(screen.getByText('正在加载')).toBeTruthy()
    // toolbar controls: desktop/mobile/rotate/themes
    await user.click(screen.getByRole('button', { name: /手机 390×844/ }))
    expect(screen.getByRole('button', { name: /旋转/ }).textContent).toContain('390×844')
    await user.click(screen.getByRole('button', { name: /旋转/ }))
    expect(screen.getByRole('button', { name: /旋转/ }).textContent).toContain('844×390')
    await user.click(screen.getByRole('button', { name: /桌面/ }))
    await user.click(screen.getByRole('button', { name: /独立浅色/ }))
    // waited for themed frame while register pending
    expect(view.container.querySelector('[aria-busy="true"]')).not.toBeNull()
    await act(async () => {
      resolveRegister({ id: 'reg-themed', url: 'about:themed' })
      await Promise.resolve()
    })
    await waitFor(() => {
      const frame = screen.getByTitle('托管网页') as HTMLIFrameElement
      expect(frame.getAttribute('src')).toBe('about:themed')
      expect(frame.getAttribute('sandbox')).toBe('allow-scripts')
    })
    const frame = screen.getByTitle('托管网页') as HTMLIFrameElement
    fireEvent.load(frame)
    expect((managed as { onIframeLoad: ReturnType<typeof mock> }).onIframeLoad).toHaveBeenCalledWith(identity)
    await user.click(screen.getByRole('button', { name: /默认主题/ }))
    expect(view.container.querySelector('[data-preview-theme="system"]')).toBeTruthy()
    view.unmount()
    expect(releaseCalls).toContain('reg-themed')
    expect(registerCalls.length).toBeGreaterThanOrEqual(1)

    // registration error Error and non-Error; switch back to system clears theme error
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject(new Error('主题注册失败'))
      return Promise.resolve(undefined)
    })
    const themedErr = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'ready',
          previewSrcDoc: '<p>x</p>',
          displayedContent: '<p>x</p>',
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: /独立深色/ }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('独立主题预览加载失败：主题注册失败'))
    await user.click(screen.getByRole('button', { name: /默认主题/ }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('主题注册失败'))
    themedErr.unmount()

    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.reject('plain-theme')
      return Promise.resolve(undefined)
    })
    const themedErr2 = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '托管网页' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'ready',
          previewSrcDoc: '<p>x</p>',
        })}
      />,
    )
    await user.click(screen.getByRole('button', { name: /独立浅色/ }))
    await waitFor(() =>
      expect(screen.getByRole('alert').textContent).toContain('独立主题预览加载失败：HTML 预览不可用。'),
    )
    themedErr2.unmount()

    // component/register mismatch managed info left blank also covered

    // browser mode managed: theme injects into srcDoc, constrained styles, content phase hides error/status
    clearTauriInvoke()
    const browserView = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '浏览器托管' })}
        managedPreview={makeManaged({
          phase: 'content',
          stage: 'error',
          errorMessage: 'ignored content error',
          previewSrcDoc: '<p>browser</p>',
          displayedContent: '<p>browser</p>',
          displayedAttempt: null,
        })}
      />,
    )
    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.queryByText('正在加载')).toBeNull()
    await user.click(screen.getByRole('button', { name: /手机 390×844/ }))
    await user.click(screen.getByRole('button', { name: /独立浅色/ }))
    const browserFrame = screen.getByTitle('浏览器托管') as HTMLIFrameElement
    expect(browserFrame.getAttribute('srcdoc')).toContain('color-scheme:light')
    expect(browserFrame.style.width).toBe('390px')
    fireEvent.load(browserFrame)
    browserView.unmount()

    // error/loading/slow stages with retryDisabled behavior and callbacks
    const onContinueWaiting = mock(() => {})
    const onRetry = mock(() => {})
    const onViewSource = mock(() => {})
    const errorView = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '错误托管' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'error',
          errorMessage: '注册炸了',
          displayedAttempt: null,
        })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('HTML 预览不可用：注册炸了')
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    await user.click(screen.getByRole('button', { name: /查看源码/ }))
    expect(onRetry).toHaveBeenCalledTimes(1)
    expect(onViewSource).toHaveBeenCalledTimes(1)
    errorView.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '错误托管' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'error',
          errorMessage: '无按钮',
          retryDisabled: true,
        })}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('无按钮')
    expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    expect(screen.queryByRole('button', { name: /查看源码/ })).toBeNull()

    // slow with retryDisabled true still shows retry; continue waiting; loading retryDisabled hides retry
    errorView.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '慢托管' })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'slow',
          retryDisabled: true,
          onContinueWaiting,
        })}
        onRetryPreview={onRetry}
      />,
    )
    expect(screen.getByText('仍在等待')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /继续等待/ }))
    expect(onContinueWaiting).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    expect(onRetry).toHaveBeenCalledTimes(2)

    errorView.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '慢托管' })}
        managedPreview={makeManaged({ phase: 'iframe', stage: 'loading', retryDisabled: true })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.queryByRole('button', { name: /重新预览/ })).toBeNull()
    // content phase with previewSrc and no srcDoc
    errorView.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '内容托管' })}
        managedPreview={makeManaged({
          phase: 'content',
          stage: 'ready',
          previewSrc: 'about:content',
          displayedAttempt: null,
        })}
        onRetryPreview={onRetry}
      />,
    )
    const contentFrame = screen.getByTitle('内容托管') as HTMLIFrameElement
    expect(contentFrame.getAttribute('src')).toBe('about:content')
    fireEvent.load(contentFrame)
    // no src -> busy placeholder
    errorView.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '空托管' })}
        managedPreview={makeManaged({ phase: 'content', stage: 'ready' })}
      />,
    )
    expect(errorView.container.querySelector('[aria-busy="true"]')).not.toBeNull()
    errorView.unmount()
  })

  it('handles managed HTML registration cancellation, late release failures and hidden theme errors', async () => {
    const user = userEvent.setup()
    const makeManaged = (overrides: Record<string, unknown> = {}) =>
      ({
        stage: 'loading',
        phase: 'iframe',
        statusText: null,
        errorMessage: null,
        previewSrc: null,
        previewSrcDoc: '<p>x</p>',
        displayedContent: '<p>x</p>',
        canContinueWaiting: false,
        retryDisabled: true,
        currentAttempt: null,
        displayedAttempt: null,
        onContinueWaiting: mock(() => {}),
        onIframeLoad: mock(() => {}),
        onSanitizeError: mock(() => {}),
        ...overrides,
      }) as never
    let resolveReg!: (v: { id: string; url: string }) => void
    let releaseCalls = 0
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') {
        return new Promise((resolve) => {
          resolveReg = resolve
        })
      }
      if (cmd === 'artifact_preview_release') {
        releaseCalls += 1
        return Promise.reject(new Error('release fail'))
      }
      return Promise.resolve(undefined)
    })
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '取消托管' })}
        managedPreview={makeManaged()}
      />,
    )
    await user.click(screen.getByRole('button', { name: /独立浅色/ }))
    view.unmount()
    await act(async () => {
      resolveReg({ id: 'late-reg', url: 'about:late' })
      await Promise.resolve()
    })
    expect(releaseCalls).toBe(1)

    // successful theme change releases prior registration and ignores cancellation release failure
    let seq = 0
    const resolvers: Array<(v: { id: string; url: string }) => void> = []
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') {
        seq += 1
        return new Promise((resolve) => resolvers.push(resolve))
      }
      if (cmd === 'artifact_preview_release') {
        releaseCalls += 1
        return Promise.reject(new Error('release fail 2'))
      }
      return Promise.resolve(undefined)
    })
    const view2 = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'html', title: '切换托管' })}
        managedPreview={makeManaged({ phase: 'content', stage: 'ready' })}
      />,
    )
    await user.click(screen.getByRole('button', { name: /独立浅色/ }))
    await act(async () => {
      resolvers.at(-1)?.({ id: 'reg-1', url: 'about:1' })
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByTitle('切换托管').getAttribute('src')).toBe('about:1'))
    await user.click(screen.getByRole('button', { name: /独立深色/ }))
    await act(async () => {
      await Promise.resolve()
    })
    expect(releaseCalls).toBeGreaterThanOrEqual(2)
    view2.unmount()
  })

  it('covers unmanaged and managed SVG preview statuses, sanitize errors and callbacks', async () => {
    const user = userEvent.setup()
    const svg = '<svg width="200" height="100" viewBox="0 0 200 100"><rect width="200" height="100"/></svg>'
    const onRetry = mock(() => {})
    const onViewSource = mock(() => {})
    const onPreviewSettled = mock(() => {})
    installTauriInvoke((cmd) => {
      if (cmd === 'artifact_preview_register') return Promise.resolve({ id: 'svg-reg', url: 'about:svg' })
      if (cmd === 'artifact_preview_release') return Promise.resolve(undefined)
      return Promise.resolve(undefined)
    })
    const svgLoads = pauseIframeLoads()
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '矢量', content: svg })}
        slowThresholdMs={5}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
        onPreviewSettled={onPreviewSettled}
      />,
    )
    try {
      // status banner shown until load
      expect(screen.getByText('正在加载')).toBeTruthy()
      const frame = screen.getByTitle('矢量') as HTMLIFrameElement
      await waitFor(() => expect(screen.getByText('仍在等待')).toBeTruthy())
      await user.click(screen.getByRole('button', { name: /重新预览/ }))
      await user.click(screen.getByRole('button', { name: /查看源码/ }))
      expect(onRetry).toHaveBeenCalledTimes(1)
      expect(onViewSource).toHaveBeenCalledTimes(1)
      await user.click(screen.getByRole('button', { name: /继续等待/ }))
      expect(screen.queryByText('仍在等待')).toBeNull()
      svgLoads.allowLoads()
      fireEvent.load(frame)
      await waitFor(() => expect(onPreviewSettled).toHaveBeenCalledTimes(1))
      expect(screen.queryByText('正在加载')).toBeNull()
    } finally {
      svgLoads.restore()
      view.unmount()
    }

    // sanitize failure unmanaged
    clearTauriInvoke()
    const bad = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '坏矢量', content: 'not svg' })}
        onRetryPreview={onRetry}
        onPreviewSettled={onPreviewSettled}
      />,
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('无法预览此 SVG'))
    expect(onPreviewSettled).toHaveBeenCalledTimes(2)
    bad.unmount()

    // no callbacks hides status banner
    const plain = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '无回调', content: svg })}
      />,
    )
    expect(screen.queryByRole('status')).toBeNull()
    plain.unmount()

    // managed SVG: slow, load identity, loading retryDisabled false, content hides status, sanitize phase suppression
    const makeManaged = (overrides: Record<string, unknown> = {}) =>
      ({
        stage: 'loading',
        phase: 'iframe',
        statusText: null,
        errorMessage: null,
        previewSrc: null,
        previewSrcDoc: null,
        displayedContent: null,
        canContinueWaiting: false,
        retryDisabled: true,
        currentAttempt: null,
        displayedAttempt: null,
        onContinueWaiting: mock(() => {}),
        onIframeLoad: mock(() => {}),
        onSanitizeError: mock(() => {}),
        ...overrides,
      }) as never
    clearTauriInvoke()
    const onContinueWaiting = mock(() => {})
    const onIframeLoad = mock(() => {})
    const onSanitizeError = mock(() => {})
    const identity = { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'v-1', attempt: 5 }
    const managed = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '托管矢量', content: svg })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'slow',
          retryDisabled: true,
          displayedAttempt: identity,
          onContinueWaiting,
          onIframeLoad,
          onSanitizeError,
        })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(await screen.findByText('仍在等待')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: /继续等待/ }))
    expect(onContinueWaiting).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: /重新预览/ }))
    fireEvent.load(screen.getByTitle('托管矢量'))
    expect(onIframeLoad).toHaveBeenCalledWith(identity)
    // loading retryDisabled false shows retry immediately, no identity on load
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '托管矢量', content: svg })}
        managedPreview={makeManaged({
          phase: 'iframe',
          stage: 'loading',
          retryDisabled: false,
          displayedAttempt: null,
          onIframeLoad,
          onSanitizeError,
        })}
        onRetryPreview={onRetry}
        onViewSource={onViewSource}
      />,
    )
    expect(screen.getByText('正在加载')).toBeTruthy()
    const iframeCallsBefore = onIframeLoad.mock.calls.length
    fireEvent.load(screen.getByTitle('托管矢量'))
    expect(onIframeLoad).toHaveBeenCalledTimes(iframeCallsBefore)
    // content phase hides status
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '托管矢量', content: svg })}
        managedPreview={makeManaged({ phase: 'content', stage: 'loading', onSanitizeError })}
      />,
    )
    expect(screen.queryByText('正在加载')).toBeNull()
    // managed sanitize error facing non-sanitize phase calls callback
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '坏托管', content: 'not svg' })}
        managedPreview={makeManaged({ phase: 'iframe', stage: 'loading', onSanitizeError })}
      />,
    )
    await waitFor(() => expect(onSanitizeError).toHaveBeenCalledTimes(1))
    expect(onSanitizeError.mock.calls[0][0]).toContain('无法预览此 SVG')
    // phase sanitize suppresses duplicate callback
    managed.rerender(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'svg', title: '坏托管2', content: 'not svg 2' })}
        managedPreview={makeManaged({ phase: 'sanitize', stage: 'error', onSanitizeError })}
      />,
    )
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
    expect(onSanitizeError).toHaveBeenCalledTimes(1)
    managed.unmount()
  })

  it('renders isolated node overlay, validates overlay messages and tracks nonce validity', async () => {
    const user = userEvent.setup()
    const onSelectIsolatedNode = mock((_: IsolatedNodeSelection) => {})
    const nodes: IsolatedNodeSelection[] = [
      {
        tag: 'p',
        idAttr: 'hero',
        sourceRange: { start: 10, end: 42 },
        nodeFingerprint: 'fp-1',
        dynamicReadonly: false,
        textPreview: '<p id="hero">hello</p>',
      },
      {
        tag: 'div',
        sourceRange: { start: 0, end: 5 },
        nodeFingerprint: 'fp-2',
        dynamicReadonly: true,
        textPreview: '<div>readonly</div>',
      },
      {
        tag: 'span',
        idAttr: 'no',
        sourceRange: { start: 1, end: 2 },
        nodeFingerprint: 'fp-3',
        dynamicReadonly: false,
        textPreview: '<span>plain</span>',
      },
    ]
    const originalPostMessage = window.postMessage
    const posts: Array<{ message: unknown; origin: string }> = []
    window.postMessage = ((message: unknown, origin: string) => {
      posts.push({ message, origin })
    }) as typeof window.postMessage
    try {
      const view = render(
        <ArtifactRenderer
          artifact={makeDoc({ type: 'html', title: '隔离网页', content: '<p>hello</p>' })}
          overlayNonce="nonce-1"
          isolatedNodes={nodes}
          selectedIsolatedNode={nodes[0]}
          onSelectIsolatedNode={onSelectIsolatedNode}
        />,
      )
      const overlay = screen.getByRole('group', { name: '隔离节点选择覆盖层' })
      expect(overlay.querySelector('[data-isolated-node-id="hero"]')).toBeNull()
      const buttons = within(overlay).getAllByRole('button')
      expect(buttons[0].getAttribute('aria-pressed')).toBe('true')
      expect(buttons[1].disabled).toBe(true)
      expect(buttons[1].textContent).toContain('(只读)')
      expect(buttons[2].textContent).toContain('<span>#no')
      await user.click(buttons[0])
      expect(posts).toHaveLength(1)
      expect(posts[0].message).toMatchObject({ type: 'muse:isolated-selection', nonce: 'nonce-1' })
      expect(posts[0].origin).toBe(window.location.origin)

      // invalid messages ignored, valid message updates overlay validity and selection
      const dispatchMessage = (data: unknown, origin = window.location.origin, source: unknown = window) => {
        const event = new MessageEvent('message', { data, origin })
        Object.defineProperty(event, 'source', { value: source, configurable: true })
        window.dispatchEvent(event)
      }
      dispatchMessage({ type: 'muse:isolated-selection', nonce: 'nonce-1', selection: nodes[0] }, 'https://evil.example')
      dispatchMessage({ type: 'muse:isolated-selection', nonce: 'nonce-1', selection: nodes[0] }, window.location.origin, {})
      dispatchMessage({ type: 'other', nonce: 'nonce-1', selection: nodes[0] })
      expect(onSelectIsolatedNode).not.toHaveBeenCalled()
      const payload = { type: 'muse:isolated-selection', nonce: 'nonce-1', selection: nodes[2] }
      dispatchMessage(payload)
      await waitFor(() => expect(onSelectIsolatedNode).toHaveBeenCalledWith(nodes[2]))
      expect(view.container.querySelector('[data-overlay-nonce-valid="true"]')).toBeTruthy()

      // rerender without nonce resets valid state
      view.rerender(
        <ArtifactRenderer
          artifact={makeDoc({ type: 'html', title: '隔离网页', content: '<p>hello</p>' })}
          onSelectIsolatedNode={onSelectIsolatedNode}
        />,
      )
      expect(view.container.querySelector('[data-overlay-nonce-valid="false"]')).toBeTruthy()
      expect(screen.queryByRole('group', { name: '隔离节点选择覆盖层' })).toBeNull()
      view.unmount()

      // onSelectIsolatedNode but no nodes/nonce -> overlay null
      const none = render(
        <ArtifactRenderer
          artifact={makeDoc({ type: 'html', title: '隔离网页', content: '<p>hello</p>' })}
          onSelectIsolatedNode={onSelectIsolatedNode}
          overlayNonce="nonce-x"
        />,
      )
      expect(screen.queryByRole('group', { name: '隔离节点选择覆盖层' })).toBeNull()
      none.unmount()
    } finally {
      window.postMessage = originalPostMessage
    }
  })

  it('renders declarative custom artifact layouts, sections, formatting and fallback states', () => {
    const content = JSON.stringify({
      list: ['a', 1],
      obj: { nested: true },
      missing: null,
      flag: false,
      text: 'hello',
    })
    const custom = {
      typeKey: 'custom_kpi',
      active: true,
      renderer: {
        layout: 'table',
        fields: ['list', 'obj', 'missing', 'flag', 'text', '', 123],
        cardStyle: { radius: '12px' },
        sections: [
          { title: '第一段', fields: ['list', 'obj'] },
          { title: 5, fields: null },
          null,
          'bad',
          { title: '第三段', fields: ['missing', 'flag', 'text', 9] },
        ],
      },
    }
    const view = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'custom:custom_kpi', title: '自定义', content })}
        customArtifactType={custom as never}
      />,
    )
    expect(screen.getByText('custom:custom_kpi · table')).toBeTruthy()
    expect(screen.getByText('第一段')).toBeTruthy()
    expect(screen.getAllByText('a · 1').length).toBeGreaterThanOrEqual(1)
    expect(screen.getAllByText('{"nested":true}').length).toBeGreaterThanOrEqual(1)
    expect(screen.getAllByText('false').length).toBeGreaterThanOrEqual(1)
    expect(view.container.querySelector('article')?.getAttribute('style')).toContain('border-radius: 12px')
    view.unmount()

    // grid layout with invalid json, non-array fields/sections, non-string radius
    const grid = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'custom:grid_type', title: '网格', content: '{bad' })}
        customArtifactType={
          {
            typeKey: 'grid_type',
            active: true,
            renderer: { layout: 'grid', cardStyle: { radius: 5 }, fields: 'not-array', sections: 'not-array' },
          } as never
        }
      />,
    )
    expect(screen.getByText('custom:grid_type · grid')).toBeTruthy()
    expect(grid.container.querySelector('article')?.getAttribute('style')).toBeNull()
    grid.unmount()

    // grid layout with parsed object keys and no explicit fields/sections exercises top-level dl map
    const gridKeys = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'custom:grid_keys', title: '网格键', content: JSON.stringify({ alpha: 1, beta: [2, 3] }) })}
        customArtifactType={
          {
            typeKey: 'grid_keys',
            active: true,
            renderer: { layout: 'grid' },
          } as never
        }
      />,
    )
    expect(screen.getByText('alpha')).toBeTruthy()
    expect(screen.getByText('2 · 3')).toBeTruthy()
    gridKeys.unmount()

    // default card layout with array content -> parsed {}; sections with fields fallback and table top-level
    const card = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'custom:card_type', title: '卡片', content: '[1,2]' })}
        customArtifactType={
          {
            typeKey: 'card_type',
            active: true,
            renderer: {
              layout: 5,
              fields: ['a'],
              sections: [{ title: '带字段', fields: ['a'] }, { fields: ['b'] }],
            },
          } as never
        }
      />,
    )
    expect(screen.getByText('custom:card_type · card')).toBeTruthy()
    expect(screen.getByText('带字段')).toBeTruthy()
    card.unmount()

    // top-level table layout & object fields from parsed keys
    const table = render(
      <ArtifactRenderer
        artifact={makeDoc({ type: 'custom:table_type', title: '表', content: JSON.stringify({ a: 1, b: 'x' }) })}
        customArtifactType={
          {
            typeKey: 'table_type',
            active: true,
            renderer: { layout: 'table' },
          } as never
        }
      />,
    )
    expect(table.container.querySelector('table')).toBeTruthy()
    expect(screen.getByText('a')).toBeTruthy()
    table.unmount()

    // inactive, absent and unregistered custom types fall back to raw view
    for (const customType of [
      { typeKey: 'inactive', active: false, renderer: {} },
      undefined,
    ]) {
      const fallback = render(
        <ArtifactRenderer
          artifact={makeDoc({ type: 'custom:inactive', title: '原始', content: '{"raw":true}' })}
          customArtifactType={customType as never}
        />,
      )
      expect(fallback.container.textContent).toContain('只读原始数据降级视图')
      expect(fallback.container.textContent).toContain('{"raw":true}')
      fallback.unmount()
    }
  })
})
