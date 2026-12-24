import { afterEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { api } from '@/lib/backend'
import type {
  ArtifactCopyResult,
  ArtifactSummary,
  Conversation,
  CustomArtifactTypeDefinition,
  LibraryArtifactItem,
  LibraryListQuery,
  LibraryListResult,
  LocalSearchCapability,
  LocalSearchQuery,
  LocalSearchRebuildResult,
  LocalSearchResult,
  LocalTemplate,
  ShortcutBinding,
  TemplateSaveInput,
} from '@/lib/contract'
import {
  CommandPalette,
  formatKeyEventChord,
  type CommandPaletteAction,
} from '@/features/commands/command-palette'
import {
  LibraryView,
  normalizeCustomTypeKey,
} from '@/features/library/library-view'
import type { LibraryClient } from '@/features/library/library-client'
import { TemplatesView } from '@/features/library/templates'

const activeSpies: Array<{ mockRestore: () => void }> = []

function track<T extends { mockRestore: () => void }>(spy: T): T {
  activeSpies.push(spy)
  return spy
}

afterEach(() => {
  for (const spy of activeSpies.splice(0).reverse()) spy.mockRestore()
})

async function waitUntil(check: () => boolean, timeout = 6000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
}

async function settle(ms = 20) {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms))
  })
}

function makeTemplate(overrides: Partial<LocalTemplate> = {}): LocalTemplate {
  return {
    id: 't1',
    name: '周报',
    schemaVersion: 1,
    artifactType: 'markdown',
    content: '# {{title}}',
    params: [
      { key: 'title', label: '标题', kind: 'text', required: true, defaultValue: null },
      { key: 'accent', label: '颜色', kind: 'text', required: false, defaultValue: 'brand-accent' },
    ],
    defaults: { accent: 'brand-accent' },
    assetHashes: ['asset-1'],
    createdAt: 1000,
    updatedAt: 2000,
    ...overrides,
  }
}

function makeConversation(overrides: Partial<Conversation> = {}): Conversation {
  return {
    id: 'c1',
    title: '会话一',
    projectId: null,
    systemPromptMode: 'inherit',
    systemPromptOverride: null,
    contextBudgetTokens: null,
    preferredModelId: null,
    toolApprovalPolicy: 'ask',
    webSearchEnabled: true,
    archived: false,
    archivedAt: null,
    createdAt: 1000,
    updatedAt: 2000,
    ...overrides,
  }
}

function makeItem(overrides: Partial<LibraryArtifactItem> = {}): LibraryArtifactItem {
  return {
    artifactId: 'a1',
    conversationId: 'c1',
    conversationTitle: '会话一',
    projectId: 'p1',
    projectName: '项目一',
    type: 'markdown',
    title: '报告',
    currentVersionId: 'v1',
    versionCount: 1,
    updatedAt: 1_700_000_000_000,
    copiedFromArtifactId: null,
    copiedFromVersionId: null,
    ...overrides,
  }
}

function makeCopyResult(title = '报告副本'): ArtifactCopyResult {
  return {
    artifact: {
      id: 'copied-1',
      conversationId: 'c2',
      type: 'markdown',
      title,
      versionId: 'v-copy',
      versionNumber: 1,
      parentVersionId: null,
      source: 'assistant',
      messageId: null,
      language: null,
      content: 'hello',
      sha256: 'x',
      changeSummary: null,
      revertedFromVersionId: null,
      createdAt: 1,
    },
    copiedFromArtifactId: 'a1',
    copiedFromVersionId: 'v1',
    copiedFromConversationId: 'c1',
  }
}

function makeClient(overrides: Partial<LibraryClient> = {}): LibraryClient {
  return {
    searchCapability: mock(async (): Promise<LocalSearchCapability> => ({
      mode: 'likeFallback',
      fts5Available: false,
      trigramAvailable: false,
      note: '',
    })),
    search: mock(async (_q: LocalSearchQuery): Promise<LocalSearchResult> => ({
      mode: 'likeFallback',
      hits: [],
      totalApprox: 0,
      hasMore: false,
      durationMs: 0,
      cancelled: false,
    })),
    searchCancel: mock(async () => true),
    searchRebuild: mock(async (): Promise<LocalSearchRebuildResult> => ({
      indexedMessages: 0,
      indexedArtifacts: 0,
      durationMs: 0,
      mode: 'likeFallback',
    })),
    listArtifacts: mock(async (_q: LibraryListQuery): Promise<LibraryListResult> => ({
      items: [],
      total: 0,
      hasMore: false,
    })),
    copyArtifact: mock(async (): Promise<ArtifactCopyResult> => makeCopyResult()),
    ...overrides,
  }
}

function makeArtifactSummary(overrides: Partial<ArtifactSummary> = {}): ArtifactSummary {
  return {
    id: 'a1',
    conversationId: 'c1',
    type: 'markdown',
    title: '作品一',
    currentVersionId: 'v1',
    updatedAt: 1_700_000_000_000,
    ...overrides,
  }
}

function pressKey(
  init: KeyboardEventInit & { keyCode?: number; isComposing?: boolean },
) {
  const event = new KeyboardEvent('keydown', {
    bubbles: true,
    cancelable: true,
    ...init,
  })
  if (init.keyCode !== undefined) {
    Object.defineProperty(event, 'keyCode', { value: init.keyCode })
  }
  if (init.isComposing !== undefined) {
    Object.defineProperty(event, 'isComposing', { value: init.isComposing })
  }
  act(() => {
    window.dispatchEvent(event)
  })
  return event
}

describe('TemplatesView', () => {
  it('handles empty loads and both load error fallbacks', async () => {
    const listSpy = track(spyOn(api, 'templateList'))
    listSpy.mockResolvedValueOnce([])
    const first = render(<TemplatesView />)
    await waitUntil(() => listSpy.mock.calls.length === 1)
    await settle()
    expect(screen.queryByRole('listbox', { name: '模板列表' })).toBeNull()
    expect(screen.queryByRole('button', { name: '渲染预览' })).toBeNull()
    first.unmount()

    listSpy.mockRejectedValueOnce(new Error('加载模板失败详情'))
    const second = render(<TemplatesView />)
    await waitUntil(() => screen.queryByText('加载模板失败详情') !== null)
    second.unmount()

    listSpy.mockRejectedValueOnce('non-error-load')
    const third = render(<TemplatesView />)
    await waitUntil(() => screen.queryByText('加载本地模板失败') !== null)
    third.unmount()
  })

  it('renders, selects, previews, exports, edits, saves, creates and imports templates', async () => {
    const user = userEvent.setup()
    const tpl1 = makeTemplate()
    const tpl2 = makeTemplate({
      id: 't2',
      name: '页面',
      artifactType: 'html',
      content: '<h1>{{title}}</h1>',
      params: [],
      defaults: {},
      assetHashes: ['asset-2'],
    })
    let currentList: LocalTemplate[] = [tpl1, tpl2]

    const listSpy = track(spyOn(api, 'templateList'))
    listSpy.mockImplementation(async () => currentList)
    const renderSpy = track(spyOn(api, 'templateRender'))
    const exportSpy = track(spyOn(api, 'templateExport'))
    const importSpy = track(spyOn(api, 'templateImport'))
    const saveSpy = track(spyOn(api, 'templateSave'))
    saveSpy.mockImplementation(async (input: TemplateSaveInput) => {
      const existing = currentList.find((t) => t.id === input.id)
      const saved = makeTemplate({
        id: input.id ?? existing?.id ?? 'created-1',
        name: input.name,
        artifactType: input.artifactType,
        content: input.content,
        params: input.params ?? [],
        defaults: input.defaults ?? {},
        assetHashes: input.assetHashes ?? [],
      })
      currentList = currentList.map((t) => (t.id === saved.id ? saved : t))
      if (!currentList.some((t) => t.id === saved.id)) currentList = [saved, ...currentList]
      return saved
    })

    render(<TemplatesView />)
    await waitUntil(() => screen.queryByRole('option', { name: '周报' }) !== null)

    expect(
      screen.getByRole('option', { name: '周报' }).getAttribute('aria-selected'),
    ).toBe('true')
    expect(
      screen.getByRole('option', { name: '页面' }).getAttribute('aria-selected'),
    ).toBe('false')
    expect((screen.getByLabelText('模板名称') as HTMLInputElement).value).toBe('周报')
    expect((screen.getByLabelText('模板目标作品类型') as HTMLSelectElement).value).toBe('markdown')
    expect((screen.getByLabelText('模板内容') as HTMLTextAreaElement).value).toBe('# {{title}}')
    expect((screen.getByLabelText('模板参数定义 JSON') as HTMLTextAreaElement).value).toBe(
      JSON.stringify(tpl1.params, null, 2),
    )
    expect((screen.getByLabelText('模板默认值 JSON') as HTMLTextAreaElement).value).toBe(
      JSON.stringify(tpl1.defaults, null, 2),
    )

    const titleInput = screen
      .getByText('标题 *')
      .closest('label')!
      .querySelector('input') as HTMLInputElement
    const accentInput = screen
      .getByText(/^颜色/)
      .closest('label')!
      .querySelector('input') as HTMLInputElement
    expect(titleInput.value).toBe('')
    expect(accentInput.value).toBe('brand-accent')
    fireEvent.change(titleInput, { target: { value: '你好' } })

    renderSpy.mockResolvedValueOnce({
      content: '# 你好',
      artifactType: 'markdown',
      escapedParams: { title: '你好' },
    })
    await user.click(screen.getByRole('button', { name: '渲染预览' }))
    await waitUntil(() => screen.queryByText('# 你好') !== null)
    expect(renderSpy).toHaveBeenCalledWith('t1', { title: '你好' })

    fireEvent.change(accentInput, { target: { value: 'red' } })
    renderSpy.mockResolvedValueOnce({
      content: '# 你好 red',
      artifactType: 'markdown',
      escapedParams: {},
    })
    await user.click(screen.getByRole('button', { name: '渲染预览' }))
    await waitUntil(() => screen.queryByText('# 你好 red') !== null)
    expect(renderSpy).toHaveBeenLastCalledWith('t1', { title: '你好', accent: 'red' })

    renderSpy.mockRejectedValueOnce(new Error('替换出错'))
    await user.click(screen.getByRole('button', { name: '渲染预览' }))
    await waitUntil(() => screen.queryByText('替换出错') !== null)
    renderSpy.mockRejectedValueOnce('raw-render')
    await user.click(screen.getByRole('button', { name: '渲染预览' }))
    await waitUntil(() => screen.queryByText('参数替换失败') !== null)

    exportSpy.mockResolvedValueOnce('{"name":"周报"}')
    await user.click(screen.getByRole('button', { name: '导出 JSON' }))
    await waitUntil(() => screen.queryByText('{"name":"周报"}') !== null)
    exportSpy.mockRejectedValueOnce(new Error('导出出错'))
    await user.click(screen.getByRole('button', { name: '导出 JSON' }))
    await waitUntil(() => screen.queryByText('导出出错') !== null)
    exportSpy.mockRejectedValueOnce('raw-export')
    await user.click(screen.getByRole('button', { name: '导出 JSON' }))
    await waitUntil(() => screen.queryByText('导出模板失败') !== null)

    // Selecting another template resets editor/preview/param values and clears error.
    await user.click(screen.getByRole('option', { name: '页面' }))
    await waitUntil(() => screen.queryByText('导出模板失败') === null)
    expect((screen.getByLabelText('模板名称') as HTMLInputElement).value).toBe('页面')
    expect((screen.getByLabelText('模板目标作品类型') as HTMLSelectElement).value).toBe('html')
    expect((screen.getByLabelText('模板内容') as HTMLTextAreaElement).value).toBe('<h1>{{title}}</h1>')
    expect(screen.queryByText('# 你好 red')).toBeNull()

    const nameInput = screen.getByLabelText('模板名称') as HTMLInputElement
    const typeSelect = screen.getByLabelText('模板目标作品类型') as HTMLSelectElement
    const contentInput = screen.getByLabelText('模板内容') as HTMLTextAreaElement
    const paramsInput = screen.getByLabelText('模板参数定义 JSON') as HTMLTextAreaElement
    const defaultsInput = screen.getByLabelText('模板默认值 JSON') as HTMLTextAreaElement
    const saveButton = screen.getByRole('button', { name: '保存模板编辑' }) as HTMLButtonElement

    fireEvent.change(nameInput, { target: { value: '   ' } })
    expect(saveButton.disabled).toBe(true)
    fireEvent.change(nameInput, { target: { value: '页面改' } })
    fireEvent.change(contentInput, { target: { value: '   ' } })
    expect(saveButton.disabled).toBe(true)
    fireEvent.change(contentInput, { target: { value: '新内容' } })
    expect(saveButton.disabled).toBe(false)
    fireEvent.change(typeSelect, { target: { value: 'slides' } })
    fireEvent.change(paramsInput, {
      target: { value: JSON.stringify([{ key: 'k', label: 'K', kind: 'text' }]) },
    })
    fireEvent.change(defaultsInput, { target: { value: '{"k":"v"}' } })

    let resolvePendingSave: ((value: LocalTemplate) => void) | undefined
    let pendingInput: TemplateSaveInput | undefined
    saveSpy.mockImplementationOnce((input: TemplateSaveInput) => {
      pendingInput = input
      return new Promise<LocalTemplate>((resolve) => {
        resolvePendingSave = resolve
      })
    })
    await user.click(saveButton)
    expect(screen.getByRole('button', { name: '保存中…' }).hasAttribute('disabled')).toBe(true)
    const savedTemplate = makeTemplate({
      id: 't2',
      name: '页面改',
      artifactType: 'slides',
      content: '新内容',
      params: [{ key: 'k', label: 'K', kind: 'text' }],
      defaults: { k: 'v' },
      assetHashes: ['asset-2'],
    })
    currentList = [tpl1, savedTemplate]
    await act(async () => {
      resolvePendingSave?.(savedTemplate)
    })
    await waitUntil(() => screen.queryByText('已保存模板「页面改」') !== null)
    expect(pendingInput).toEqual({
      id: 't2',
      name: '页面改',
      artifactType: 'slides',
      content: '新内容',
      params: [{ key: 'k', label: 'K', kind: 'text' }],
      defaults: { k: 'v' },
      assetHashes: ['asset-2'],
    })
    expect(screen.queryByRole('button', { name: '保存中…' })).toBeNull()

    // Invalid editor JSON variants.
    const saveCallsBeforeErrors = saveSpy.mock.calls.length
    fireEvent.change(paramsInput, { target: { value: '{bad' } })
    await user.click(screen.getByRole('button', { name: '保存模板编辑' }))
    await waitUntil(() => screen.queryByText(/^编辑器 JSON 无效：/) !== null)

    fireEvent.change(paramsInput, { target: { value: '{}' } })
    await user.click(screen.getByRole('button', { name: '保存模板编辑' }))
    await waitUntil(
      () => screen.queryByText('编辑器 JSON 无效：参数定义必须是 JSON 数组') !== null,
    )

    fireEvent.change(paramsInput, { target: { value: '[]' } })
    fireEvent.change(defaultsInput, { target: { value: 'not-json' } })
    await user.click(screen.getByRole('button', { name: '保存模板编辑' }))
    await waitUntil(() => screen.queryByText(/^编辑器 JSON 无效：/) !== null)

    for (const badDefaults of ['[]', 'null', '"text"']) {
      fireEvent.change(defaultsInput, { target: { value: badDefaults } })
      await user.click(screen.getByRole('button', { name: '保存模板编辑' }))
      await waitUntil(
        () => screen.queryByText('编辑器 JSON 无效：默认值必须是 JSON 对象') !== null,
      )
    }
    expect(saveSpy.mock.calls.length).toBe(saveCallsBeforeErrors)

    // Valid JSON again, then save failures (Error + non-Error).
    fireEvent.change(defaultsInput, { target: { value: '{"k":"v2"}' } })
    saveSpy.mockRejectedValueOnce(new Error('保存出错'))
    await user.click(screen.getByRole('button', { name: '保存模板编辑' }))
    await waitUntil(() => screen.queryByText('保存出错') !== null)
    saveSpy.mockRejectedValueOnce('raw-save')
    await user.click(screen.getByRole('button', { name: '保存模板编辑' }))
    await waitUntil(() => screen.queryByText('保存模板失败') !== null)
    expect(
      (screen.getByRole('button', { name: '保存模板编辑' }) as HTMLButtonElement).disabled,
    ).toBe(false)

    // Quick create success.
    saveSpy.mockImplementation(async (input: TemplateSaveInput) => {
      const existing = currentList.find((t) => t.id === input.id)
      const saved = makeTemplate({
        id: input.id ?? 'created-quick',
        name: input.name,
        artifactType: input.artifactType,
        content: input.content,
        params: input.params ?? [],
        defaults: input.defaults ?? {},
        assetHashes: input.assetHashes ?? [],
      })
      currentList = currentList.some((t) => t.id === saved.id)
        ? currentList.map((t) => (t.id === saved.id ? saved : t))
        : [saved, ...currentList]
      return saved ?? existing
    })
    saveSpy.mockClear()
    await user.click(screen.getByRole('button', { name: '新建模板' }))
    await waitUntil(() => screen.queryByRole('option', { name: '新模板 3' }) !== null)
    expect(saveSpy).toHaveBeenCalledWith({
      name: '新模板 3',
      artifactType: 'markdown',
      content: '# {{title}}\n\n主色：{{accent}}',
      params: [
        { key: 'title', label: '标题', kind: 'text', required: true, defaultValue: null },
        { key: 'accent', label: '颜色', kind: 'text', required: false, defaultValue: 'brand-accent' },
      ],
      defaults: { accent: 'brand-accent' },
      assetHashes: [],
    })
    expect((screen.getByLabelText('模板名称') as HTMLInputElement).value).toBe('新模板 3')

    // Quick create failures.
    saveSpy.mockRejectedValueOnce(new Error('创建出错'))
    await user.click(screen.getByRole('button', { name: '新建模板' }))
    await waitUntil(() => screen.queryByText('创建出错') !== null)
    saveSpy.mockRejectedValueOnce('raw-create')
    await user.click(screen.getByRole('button', { name: '新建模板' }))
    await waitUntil(() => screen.queryByText('创建模板失败') !== null)

    // Import: empty payload guard, whitespace guard, success, errors, cancel/toggle.
    await user.click(screen.getByRole('button', { name: /导入 JSON/ }))
    expect(
      screen.getByPlaceholderText('粘贴导出的模板 JSON，撞名时将自动另存'),
    ).toBeTruthy()
    const importArea = screen.getByPlaceholderText(
      '粘贴导出的模板 JSON，撞名时将自动另存',
    ) as HTMLTextAreaElement
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    fireEvent.change(importArea, { target: { value: '   ' } })
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    expect(importSpy).not.toHaveBeenCalled()

    fireEvent.change(importArea, { target: { value: '  {"name":"导入模板"}  ' } })
    importSpy.mockImplementationOnce(async () => {
      const imported = makeTemplate({
        id: 'imported-1',
        name: '导入模板',
        artifactType: 'markdown',
        content: '导入内容',
        params: [],
        defaults: {},
        assetHashes: [],
      })
      currentList = [imported, ...currentList]
      return imported
    })
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    await waitUntil(() => screen.queryByText('已导入模板「导入模板」') !== null)
    expect(importSpy).toHaveBeenLastCalledWith('{"name":"导入模板"}')
    expect(
      screen.queryByPlaceholderText('粘贴导出的模板 JSON，撞名时将自动另存'),
    ).toBeNull()
    expect((screen.getByLabelText('模板名称') as HTMLInputElement).value).toBe('导入模板')

    await user.click(screen.getByRole('button', { name: /导入 JSON/ }))
    const importArea2 = screen.getByPlaceholderText(
      '粘贴导出的模板 JSON，撞名时将自动另存',
    ) as HTMLTextAreaElement
    fireEvent.change(importArea2, { target: { value: 'bad-json' } })
    importSpy.mockRejectedValueOnce(new Error('导入出错'))
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    await waitUntil(() => screen.queryByText('导入出错') !== null)
    importSpy.mockRejectedValueOnce('raw-import')
    await user.click(screen.getByRole('button', { name: '确认导入' }))
    await waitUntil(() => screen.queryByText('导入模板 JSON 失败') !== null)

    // Toggle import panel closed via header button, then reopen and cancel.
    await user.click(screen.getByRole('button', { name: /导入 JSON/ }))
    expect(
      screen.queryByPlaceholderText('粘贴导出的模板 JSON，撞名时将自动另存'),
    ).toBeNull()
    await user.click(screen.getByRole('button', { name: /导入 JSON/ }))
    expect(
      screen.queryByPlaceholderText('粘贴导出的模板 JSON，撞名时将自动另存'),
    ).not.toBeNull()
    await user.click(screen.getByRole('button', { name: '取消' }))
    expect(
      screen.queryByPlaceholderText('粘贴导出的模板 JSON，撞名时将自动另存'),
    ).toBeNull()

    // Selecting a template clears the success notice too.
    await user.click(screen.getByRole('option', { name: '周报' }))
    await waitUntil(() => screen.queryByText('已导入模板「导入模板」') === null)
    expect((screen.getByLabelText('模板名称') as HTMLInputElement).value).toBe('周报')
  }, 20_000)
})

describe('formatKeyEventChord', () => {
  it('normalizes modifier chords and ignores composing/modifier-only events', () => {
    expect(
      formatKeyEventChord({
        isComposing: false,
        keyCode: 0,
        ctrlKey: true,
        metaKey: false,
        altKey: false,
        shiftKey: true,
        key: 'p',
      } as unknown as KeyboardEvent),
    ).toBe('Mod+Shift+P')
    expect(
      formatKeyEventChord({
        isComposing: true,
        keyCode: 0,
        ctrlKey: true,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        key: 'p',
      } as unknown as KeyboardEvent),
    ).toBeNull()
    expect(
      formatKeyEventChord({
        isComposing: false,
        keyCode: 229,
        ctrlKey: false,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        key: 'p',
      } as unknown as KeyboardEvent),
    ).toBeNull()
    for (const key of ['Control', 'Shift', 'Alt', 'Meta']) {
      expect(
        formatKeyEventChord({
          isComposing: false,
          keyCode: 0,
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          shiftKey: false,
          key,
        } as unknown as KeyboardEvent),
      ).toBeNull()
    }
    expect(
      formatKeyEventChord({
        isComposing: false,
        keyCode: 0,
        ctrlKey: false,
        metaKey: true,
        altKey: true,
        shiftKey: false,
        key: ',',
      } as unknown as KeyboardEvent),
    ).toBe('Mod+Alt+,')
    expect(
      formatKeyEventChord({
        isComposing: false,
        keyCode: 0,
        ctrlKey: false,
        metaKey: false,
        altKey: true,
        shiftKey: true,
        key: 'ArrowDown',
      } as unknown as KeyboardEvent),
    ).toBe('Alt+Shift+ArrowDown')
    expect(
      formatKeyEventChord({
        isComposing: false,
        keyCode: 0,
        ctrlKey: false,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        key: 'k',
      } as unknown as KeyboardEvent),
    ).toBe('K')
  })
})

describe('CommandPalette', () => {
  const actions: CommandPaletteAction[] = [
    {
      id: 'chat.new',
      label: '新建会话',
      category: '会话',
      defaultChord: 'Mod+N',
      onRun: mock(() => {}),
    },
    {
      id: 'sidebar.toggle',
      label: '切换侧栏显示',
      category: '视图',
      defaultChord: 'Mod+B',
      onRun: mock(() => {}),
    },
    {
      id: 'settings.open',
      label: '打开设置',
      category: '应用',
      defaultChord: 'Mod+,',
      onRun: mock(() => {}),
    },
  ]

  function resetActions() {
    for (const action of actions) (action.onRun as ReturnType<typeof mock>).mockClear()
  }

  it('renders, filters commands/artifacts, focuses search and invokes callbacks', async () => {
    resetActions()
    const getSpy = track(spyOn(api, 'shortcutBindingsGet'))
    getSpy.mockResolvedValueOnce([
      { commandId: 'chat.new', scope: 'global', chord: 'Mod+Shift+N', conflictWith: null },
    ])
    const setSpy = track(spyOn(api, 'shortcutBindingsSet'))
    const onOpenArtifact = mock((_id: string) => {})
    const onClose = mock(() => {})
    const numerals = ['一', '二', '三', '四', '五', '六', '七', '八']
    const artifacts = numerals.map((numeral, index) =>
      makeArtifactSummary({
        id: `a${index + 1}`,
        title: `报告${numeral}`,
        type: index % 2 === 0 ? 'markdown' : 'html',
      }),
    )

    const { rerender } = render(
      <CommandPalette
        open={false}
        actions={actions}
        artifacts={artifacts}
        onOpenArtifact={onOpenArtifact}
        onClose={onClose}
      />,
    )
    expect(screen.queryByRole('dialog', { name: '命令面板' })).toBeNull()
    rerender(
      <CommandPalette
        open
        actions={actions}
        artifacts={artifacts}
        onOpenArtifact={onOpenArtifact}
        onClose={onClose}
      />,
    )

    await waitUntil(() => screen.queryByText('报告一') !== null)
    const search = screen.getByRole('textbox', { name: '搜索命令或作品' }) as HTMLInputElement
    await waitUntil(() => document.activeElement === search)
    expect(screen.getByText('报告六')).toBeTruthy()
    expect(screen.queryByText('报告七')).toBeNull()
    expect(getSpy).toHaveBeenCalledTimes(1)
    expect(screen.getByRole('button', { name: 'Mod+Shift+N' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Mod+B' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Mod+,' })).toBeTruthy()

    fireEvent.change(search, { target: { value: '报告八' } })
    expect(screen.getByText('报告八')).toBeTruthy()
    expect(screen.queryByText('报告一')).toBeNull()
    expect(screen.queryByText('新建会话')).toBeNull()

    fireEvent.change(search, { target: { value: '视图' } })
    expect(screen.queryByText('报告八')).toBeNull()
    expect(screen.getByText('切换侧栏显示')).toBeTruthy()
    expect(screen.queryByText('新建会话')).toBeNull()

    fireEvent.change(search, { target: { value: 'zzz' } })
    expect(screen.getByText('命令与快捷键')).toBeTruthy()
    expect(screen.queryByText('新建会话')).toBeNull()

    fireEvent.change(search, { target: { value: '' } })
    expect(screen.getByText('报告一')).toBeTruthy()

    fireEvent.click(screen.getByText('报告一').closest('button')!)
    expect(onOpenArtifact).toHaveBeenCalledWith('a1')
    expect(onClose).toHaveBeenCalledTimes(1)

    await userEvent.setup().click(screen.getByText('新建会话').closest('button')!)
    expect(actions[0]!.onRun).toHaveBeenCalledTimes(1)
    expect(onClose).toHaveBeenCalledTimes(2)

    await userEvent.setup().click(screen.getByRole('button', { name: '关闭命令面板' }))
    expect(onClose).toHaveBeenCalledTimes(3)
    expect(setSpy).not.toHaveBeenCalled()
  })

  it('closes on Escape, ignores composing/IME events and tolerates binding load failure', async () => {
    const getSpy = track(spyOn(api, 'shortcutBindingsGet'))
    getSpy.mockRejectedValueOnce(new Error('load fail'))
    const onClose = mock(() => {})
    const onOpenArtifact = mock(() => {})
    const artifacts = [makeArtifactSummary()]

    const { rerender } = render(
      <CommandPalette
        open
        actions={actions}
        artifacts={artifacts}
        onOpenArtifact={onOpenArtifact}
        onClose={onClose}
      />,
    )
    await waitUntil(() => getSpy.mock.calls.length === 1)
    await settle()

    const composingEvent = pressKey({ key: 'Escape', isComposing: true })
    expect(composingEvent.defaultPrevented).toBe(false)
    const imeEvent = pressKey({ key: 'Escape', keyCode: 229 })
    expect(imeEvent.defaultPrevented).toBe(false)
    expect(onClose).not.toHaveBeenCalled()

    const escapeEvent = pressKey({ key: 'Escape' })
    expect(escapeEvent.defaultPrevented).toBe(true)
    expect(onClose).toHaveBeenCalledTimes(1)

    rerender(
      <CommandPalette
        open={false}
        actions={actions}
        artifacts={artifacts}
        onOpenArtifact={onOpenArtifact}
        onClose={onClose}
      />,
    )
    await settle(40)
    expect(screen.queryByRole('dialog', { name: '命令面板' })).toBeNull()
  })

  it('rebinds shortcuts with saved/default conflicts, undo, persistence events and closed-state reset', async () => {
    resetActions()
    const getSpy = track(spyOn(api, 'shortcutBindingsGet'))
    const initialBindings: ShortcutBinding[] = [
      { commandId: 'chat.new', scope: 'global', chord: 'Mod+Shift+N', conflictWith: null },
    ]
    getSpy.mockResolvedValue(initialBindings)
    const setSpy = track(spyOn(api, 'shortcutBindingsSet'))
    setSpy.mockImplementation(async (bindings: ShortcutBinding[]) => bindings)
    const onClose = mock(() => {})
    const onOpenArtifact = mock(() => {})
    const artifacts = [makeArtifactSummary()]

    const dispatched: Array<{ detail: unknown }> = []
    const listener = (event: Event) => {
      dispatched.push({ detail: (event as CustomEvent).detail })
    }
    window.addEventListener('muse:shortcuts-updated', listener)

    try {
      const { rerender } = render(
        <CommandPalette
          open
          actions={actions}
          artifacts={artifacts}
          onOpenArtifact={onOpenArtifact}
          onClose={onClose}
        />,
      )
      await waitUntil(() => screen.queryByRole('button', { name: 'Mod+B' }) !== null)

      // Start rebinding sidebar, ignore modifier-only and composing keys, cancel with Escape.
      fireEvent.click(screen.getByRole('button', { name: 'Mod+B' }))
      expect(screen.getByRole('button', { name: '请按下新快捷键…' })).toBeTruthy()
      pressKey({ key: 'Control', ctrlKey: true })
      pressKey({ key: 'k', ctrlKey: true, altKey: true, isComposing: true })
      pressKey({ key: 'k', keyCode: 229 })
      expect(screen.getByRole('button', { name: '请按下新快捷键…' })).toBeTruthy()
      pressKey({ key: 'Escape' })
      expect(screen.getByRole('button', { name: 'Mod+B' })).toBeTruthy()
      expect(setSpy).not.toHaveBeenCalled()

      // Conflict against a saved binding (chat.new): detect, report, persist, no duplicate push.
      fireEvent.click(screen.getByRole('button', { name: 'Mod+B' }))
      pressKey({ key: 'N', ctrlKey: true, shiftKey: true })
      await waitUntil(() => screen.queryByText(/与「chat.new」冲突，可撤销/) !== null)
      await waitUntil(() => dispatched.length === 1)
      const firstSaved = setSpy.mock.calls[0]?.[0] as ShortcutBinding[]
      expect(firstSaved).toHaveLength(2)
      expect(firstSaved.find((b) => b.commandId === 'sidebar.toggle')).toMatchObject({
        commandId: 'sidebar.toggle',
        scope: 'global',
        chord: 'Mod+Shift+N',
        conflictWith: 'chat.new',
      })
      expect(dispatched[0]?.detail).toEqual(firstSaved)

      // Undo restores previous bindings and dispatches updated event.
      await userEvent.setup().click(screen.getByRole('button', { name: '撤销重绑' }))
      await waitUntil(() => screen.queryByRole('alert') === null)
      await waitUntil(() => dispatched.length === 2)
      expect(dispatched[1]?.detail).toEqual(initialBindings)
      expect(screen.getByRole('button', { name: 'Mod+B' })).toBeTruthy()

      // Conflict against another action's default chord: pushes placeholder conflict binding.
      fireEvent.click(screen.getByRole('button', { name: 'Mod+B' }))
      pressKey({ key: ',', ctrlKey: true })
      await waitUntil(() => screen.queryByText(/与「settings.open」冲突，可撤销/) !== null)
      await waitUntil(() => dispatched.length === 3)
      const secondSaved = setSpy.mock.calls[2]?.[0] as ShortcutBinding[]
      expect(secondSaved).toHaveLength(3)
      expect(secondSaved.find((b) => b.commandId === 'settings.open')).toMatchObject({
        commandId: 'settings.open',
        scope: 'global',
        chord: 'Mod+,',
        conflictWith: 'sidebar.toggle',
      })

      // Undo persistence failure is swallowed.
      setSpy.mockRejectedValueOnce(new Error('persist undo fail'))
      await userEvent.setup().click(screen.getByRole('button', { name: '撤销重绑' }))
      await waitUntil(() => screen.queryByRole('alert') === null)
      await settle()

      // Non-conflicting rebind of settings.open persists and clears conflict message.
      fireEvent.click(screen.getByRole('button', { name: 'Mod+,' }))
      pressKey({ key: 'k', ctrlKey: true, altKey: true })
      await waitUntil(() => screen.queryByRole('button', { name: 'Mod+Alt+K' }) !== null)
      await waitUntil(() => dispatched.length === 4)
      expect(screen.queryByRole('alert')).toBeNull()
      const thirdSaved = setSpy.mock.calls.at(-1)?.[0] as ShortcutBinding[]
      expect(thirdSaved.find((b) => b.commandId === 'settings.open')?.chord).toBe('Mod+Alt+K')
      expect(thirdSaved.find((b) => b.commandId === 'settings.open')?.conflictWith).toBeNull()

      // Persistence failure on a normal rebind is swallowed without reverting optimistic state.
      setSpy.mockRejectedValueOnce(new Error('persist save fail'))
      fireEvent.click(screen.getByRole('button', { name: 'Mod+Alt+K' }))
      pressKey({ key: 'j', ctrlKey: true, altKey: true })
      await waitUntil(() => screen.queryByRole('button', { name: 'Mod+Alt+J' }) !== null)
      await settle()
      expect(screen.queryByRole('alert')).toBeNull()

      // Closed state resets query, rebinding and conflict state.
      fireEvent.click(screen.getByRole('button', { name: 'Mod+Alt+J' }))
      expect(screen.getByRole('button', { name: '请按下新快捷键…' })).toBeTruthy()
      fireEvent.change(screen.getByRole('textbox', { name: '搜索命令或作品' }), {
        target: { value: 'abc' },
      })
      // Re-create a conflict message so closing can clear it.
      pressKey({ key: 'N', ctrlKey: true, shiftKey: true })
      await waitUntil(() => screen.queryByRole('alert') !== null)

      rerender(
        <CommandPalette
          open={false}
          actions={actions}
          artifacts={artifacts}
          onOpenArtifact={onOpenArtifact}
          onClose={onClose}
        />,
      )
      await settle(40)
      expect(screen.queryByRole('dialog', { name: '命令面板' })).toBeNull()
      rerender(
        <CommandPalette
          open
          actions={actions}
          artifacts={artifacts}
          onOpenArtifact={onOpenArtifact}
          onClose={onClose}
        />,
      )
      await waitUntil(() => screen.queryByRole('button', { name: 'Mod+,' }) !== null)
      expect(
        (screen.getByRole('textbox', { name: '搜索命令或作品' }) as HTMLInputElement).value,
      ).toBe('')
      expect(screen.queryByRole('alert')).toBeNull()
      expect(screen.queryByRole('button', { name: '请按下新快捷键…' })).toBeNull()

      // Escape when not rebinding closes the palette.
      pressKey({ key: 'Escape' })
      expect(onClose).toHaveBeenCalled()
    } finally {
      window.removeEventListener('muse:shortcuts-updated', listener)
    }
  }, 20_000)
})

describe('normalizeCustomTypeKey', () => {
  it('trims and lowercases keys', () => {
    expect(normalizeCustomTypeKey('  Brief_Card  ')).toBe('brief_card')
    expect(normalizeCustomTypeKey('\tStory-Board\n')).toBe('story-board')
    expect(normalizeCustomTypeKey('   ')).toBe('')
  })
})

describe('LibraryView', () => {
  it('loads, opens, copies, paginates and refreshes artifacts', async () => {
    const user = userEvent.setup()
    const conversations = [makeConversation(), makeConversation({ id: 'c2', title: '会话二' })]
    const items = [
      makeItem(),
      makeItem({
        artifactId: 'a2',
        projectId: null,
        projectName: null,
        conversationId: 'c2',
        conversationTitle: '会话二',
        type: 'html',
        title: '页面',
        currentVersionId: 'v2',
      }),
    ]
    let resolveFirst: ((value: LibraryListResult) => void) | undefined
    const firstPromise = new Promise<LibraryListResult>((resolve) => {
      resolveFirst = resolve
    })
    let resolvePage: ((value: LibraryListResult) => void) | undefined
    let pagePromise: Promise<LibraryListResult> | null = null

    const listArtifacts = mock(async (query: LibraryListQuery): Promise<LibraryListResult> => {
      if (query.offset === 0 && listArtifacts.mock.calls.length === 1) return firstPromise
      if (query.offset === 0) return { items, total: 2, hasMore: true }
      if (pagePromise) return pagePromise
      return { items: [], total: 2, hasMore: false }
    })
    const copyArtifact = mock(async (): Promise<ArtifactCopyResult> => makeCopyResult())
    const client = makeClient({ listArtifacts, copyArtifact })
    const onOpenArtifact = mock((_c: string, _a: string, _v: string | null) => {})
    const onArtifactCopied = mock((_c: string, _a: string) => {})

    render(
      <LibraryView
        conversations={conversations}
        activeConversationId="c1"
        activeProjectId="p1"
        client={client}
        onOpenArtifact={onOpenArtifact}
        onArtifactCopied={onArtifactCopied}
      />,
    )

    expect(screen.getByText('正在加载…')).toBeTruthy()
    expect((screen.getByRole('button', { name: /刷新/ }) as HTMLButtonElement).disabled).toBe(true)
    await act(async () => {
      resolveFirst?.({ items, total: 2, hasMore: true })
    })
    await waitUntil(() => screen.queryByText('报告') !== null)
    expect(listArtifacts.mock.calls[0]?.[0]).toMatchObject({
      scope: 'all',
      projectId: null,
      conversationId: null,
      artifactType: null,
      query: null,
      limit: 40,
      offset: 0,
    })
    expect(screen.getByText('项目一 / 会话一')).toBeTruthy()
    expect(screen.getByText('独立会话 / 会话二')).toBeTruthy()

    await user.click(screen.getByText('报告').closest('button')!)
    expect(onOpenArtifact).toHaveBeenCalledWith('c1', 'a1', 'v1')

    // Copy to another conversation.
    await user.click(screen.getAllByRole('button', { name: /复制到会话/ })[1]!)
    const dialog = await screen.findByRole('dialog', { name: '复制作品到会话' })
    const combo = within(dialog).getByRole('combobox')
    await user.click(combo)
    const listbox = await screen.findByRole('listbox')
    await user.click(within(listbox).getByText('会话一'))
    await user.click(within(dialog).getByRole('button', { name: '复制' }))
    await waitUntil(() => copyArtifact.mock.calls.length === 1)
    await waitUntil(() => screen.queryByText('已复制「报告副本」') !== null)
    expect(copyArtifact).toHaveBeenCalledWith('a2', 'v2', 'c1')
    expect(onArtifactCopied).toHaveBeenCalledWith('c1', 'copied-1')
    expect(screen.queryByRole('dialog')).toBeNull()

    // Load more with pending state.
    await waitUntil(() => screen.queryByRole('button', { name: '加载更多' }) !== null)
    pagePromise = new Promise<LibraryListResult>((resolve) => {
      resolvePage = resolve
    })
    await user.click(screen.getByRole('button', { name: '加载更多' }))
    expect(screen.getByRole('button', { name: '加载中…' }).hasAttribute('disabled')).toBe(true)
    await act(async () => {
      resolvePage?.({
        items: [makeItem({ artifactId: 'a3', title: '更多作品', type: 'chart' })],
        total: 3,
        hasMore: false,
      })
    })
    await waitUntil(() => screen.queryByText('更多作品') !== null)
    expect(listArtifacts.mock.calls.at(-1)?.[0].offset).toBe(2)
    expect(screen.queryByRole('button', { name: '加载更多' })).toBeNull()

    // Refresh resets to offset 0.
    const beforeRefresh = listArtifacts.mock.calls.length
    await user.click(screen.getByRole('button', { name: /刷新/ }))
    await waitUntil(() => listArtifacts.mock.calls.length > beforeRefresh)
    expect(listArtifacts.mock.calls.at(-1)?.[0]).toMatchObject({ offset: 0 })
  })

  it('covers filters, scope guards, empty states and load error fallbacks', async () => {
    const user = userEvent.setup()
    const listArtifacts = mock(async (_q: LibraryListQuery): Promise<LibraryListResult> => ({
      items: [],
      total: 0,
      hasMore: false,
    }))
    const client = makeClient({ listArtifacts })
    const onOpenArtifact = mock(() => {})
    const { rerender } = render(
      <LibraryView
        conversations={[]}
        activeConversationId={null}
        activeProjectId={null}
        client={client}
        onOpenArtifact={onOpenArtifact}
      />,
    )
    await waitUntil(() => screen.queryByText('暂无作品') !== null)
    expect(listArtifacts).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('radio', { name: '当前项目' }))
    await waitUntil(
      () => screen.queryByText('当前会话未归属任何项目，请切换至「全部」。') !== null,
    )
    expect(screen.getByText('没有符合条件的作品')).toBeTruthy()
    expect(listArtifacts).toHaveBeenCalledTimes(1)

    await user.click(screen.getByRole('radio', { name: '当前会话' }))
    await waitUntil(() => screen.queryByText('请先打开一个会话。') !== null)

    listArtifacts.mockRejectedValueOnce(new Error('boom'))
    await user.click(screen.getByRole('radio', { name: '全部' }))
    await waitUntil(() => screen.queryByText('boom') !== null)

    listArtifacts.mockRejectedValueOnce('raw-failure')
    fireEvent.change(screen.getByRole('searchbox', { name: '筛选作品' }), {
      target: { value: '  报告  ' },
    })
    await waitUntil(() => screen.queryByText('加载作品库失败。') !== null)
    expect(listArtifacts.mock.calls.at(-1)?.[0].query).toBe('报告')

    const clearButton = screen.getByRole('button', { name: '清空筛选词' })
    await user.click(clearButton)
    await waitUntil(() => screen.queryByRole('button', { name: '清空筛选词' }) === null)
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].query === null)

    // Whitespace-only query is treated as no filter.
    fireEvent.change(screen.getByRole('searchbox', { name: '筛选作品' }), {
      target: { value: '   ' },
    })
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].query === null)
    await waitUntil(() => screen.queryByText('暂无作品') !== null)

    await user.click(screen.getByRole('combobox', { name: '作品类型' }))
    const typeList = await screen.findByRole('listbox', { name: '作品类型' })
    await user.click(within(typeList).getByRole('option', { name: '图表' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].artifactType === 'chart')

    const before = Date.now()
    await user.click(screen.getByRole('combobox', { name: '更新时间' }))
    const timeList = await screen.findByRole('listbox', { name: '更新时间' })
    await user.click(within(timeList).getByRole('option', { name: '最近 7 天' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].fromMs != null)
    const captured = listArtifacts.mock.calls.at(-1)?.[0]
    expect(captured?.fromMs).toBeLessThanOrEqual(before - 7 * 86_400_000 + 1000)
    expect(captured?.fromMs).toBeGreaterThanOrEqual(before - 7 * 86_400_000 - 1000)

    rerender(
      <LibraryView
        conversations={[]}
        activeConversationId="conv-9"
        activeProjectId="proj-9"
        client={client}
        onOpenArtifact={onOpenArtifact}
      />,
    )
    await user.click(screen.getByRole('radio', { name: '当前项目' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].projectId === 'proj-9')
    expect(listArtifacts.mock.calls.at(-1)?.[0].conversationId).toBeNull()
    await user.click(screen.getByRole('radio', { name: '当前会话' }))
    await waitUntil(() => listArtifacts.mock.calls.at(-1)?.[0].conversationId === 'conv-9')
    expect(listArtifacts.mock.calls.at(-1)?.[0].projectId).toBeNull()
  })

  it('switches sections, renders templates, registers and unregisters custom types', async () => {
    const user = userEvent.setup()
    const listSpy = track(spyOn(api, 'templateList'))
    listSpy.mockResolvedValue([])
    const customListSpy = track(spyOn(api, 'customArtifactTypeList'))
    const initialTypes: CustomArtifactTypeDefinition[] = [
      {
        typeKey: ' brief_card ',
        schemaVersion: 1,
        renderer: { layout: 'card', fields: ['title'] },
        exportModes: ['raw'],
        active: true,
      },
      {
        typeKey: 'old_type',
        schemaVersion: 2,
        renderer: {},
        exportModes: ['raw'],
        active: false,
      },
    ]
    customListSpy.mockResolvedValueOnce(initialTypes)
    const registerSpy = track(spyOn(api, 'customArtifactTypeRegister'))
    const unregisterSpy = track(spyOn(api, 'customArtifactTypeUnregister'))
    unregisterSpy.mockResolvedValue(true)

    const listArtifacts = mock(async (): Promise<LibraryListResult> => ({
      items: [],
      total: 0,
      hasMore: false,
    }))
    const client = makeClient({ listArtifacts })
    const onOpenArtifact = mock(() => {})
    render(
      <LibraryView
        conversations={[]}
        activeConversationId={null}
        activeProjectId={null}
        client={client}
        onOpenArtifact={onOpenArtifact}
      />,
    )
    await waitUntil(() => screen.queryByText('暂无作品') !== null)
    expect(customListSpy).not.toHaveBeenCalled()

    await user.click(screen.getByRole('radio', { name: '本地模板' }))
    await waitUntil(() => screen.queryByRole('heading', { name: '本地模板' }) !== null)
    expect(listSpy).toHaveBeenCalled()

    await user.click(screen.getByRole('radio', { name: '自定义类型' }))
    await waitUntil(() => screen.queryByText(/custom:brief_card/) !== null)
    expect(customListSpy).toHaveBeenCalledTimes(1)
    expect(screen.getByText('custom:brief_card (v1) · 已启用')).toBeTruthy()
    expect(screen.getByText('custom:old_type (v2) · 已卸载（原数据只读保留）')).toBeTruthy()
    expect(screen.getAllByRole('button', { name: '卸载类型' })).toHaveLength(1)

    // Empty/whitespace key does not register.
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    const keyInput = screen.getByPlaceholderText(
      '输入声明式类型键，例如 storyboard_card',
    ) as HTMLInputElement
    fireEvent.change(keyInput, { target: { value: '   ' } })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    expect(registerSpy).not.toHaveBeenCalled()

    registerSpy.mockResolvedValueOnce({
      typeKey: ' brief_card ',
      schemaVersion: 1,
      renderer: { layout: 'grid', fields: ['title', 'summary', 'notes'] },
      exportModes: ['raw'],
      active: true,
    })
    fireEvent.change(keyInput, { target: { value: '  Brief_Card  ' } })
    fireEvent.change(screen.getByRole('combobox', { name: '自定义类型声明式布局' }), {
      target: { value: 'grid' },
    })
    fireEvent.change(screen.getByRole('textbox', { name: '自定义类型声明式字段' }), {
      target: { value: 'title, summary, , notes' },
    })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(
      () => screen.queryByText('已注册声明式自定义作品类型「brief_card」') !== null,
    )
    expect(registerSpy).toHaveBeenCalledWith({
      typeKey: 'brief_card',
      schemaVersion: 1,
      renderer: { layout: 'grid', fields: ['title', 'summary', 'notes'] },
      exportModes: ['raw'],
      active: true,
    })
    expect(keyInput.value).toBe('')
    expect(screen.getAllByText(/custom:brief_card \(v1\) · 已启用/)).toHaveLength(1)

    // Registration error fallbacks.
    registerSpy.mockRejectedValueOnce(new Error('注册出错'))
    fireEvent.change(keyInput, { target: { value: 'x' } })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(() => screen.queryByText('注册出错') !== null)
    registerSpy.mockRejectedValueOnce('raw-register')
    fireEvent.change(keyInput, { target: { value: 'y' } })
    await user.click(screen.getByRole('button', { name: '注册自定义类型' }))
    await waitUntil(() => screen.queryByText('注册自定义类型失败') !== null)

    // Unregister the active type (also exercises map over inactive item).
    await user.click(screen.getByRole('button', { name: '卸载类型' }))
    await waitUntil(() => screen.queryByRole('button', { name: '卸载类型' }) === null)
    expect(unregisterSpy).toHaveBeenCalledWith('brief_card')
    expect(screen.getByText('custom:brief_card (v1) · 已卸载（原数据只读保留）')).toBeTruthy()

    // Re-enter types section with a failing list request (catch path is swallowed).
    customListSpy.mockRejectedValueOnce(new Error('list types fail'))
    await user.click(screen.getByRole('radio', { name: '作品' }))
    await user.click(screen.getByRole('radio', { name: '自定义类型' }))
    await waitUntil(() => customListSpy.mock.calls.length === 2)
    await settle()
    expect(screen.getByText('custom:brief_card (v1) · 已卸载（原数据只读保留）')).toBeTruthy()
  }, 15_000)
})
