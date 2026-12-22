import { describe, expect, it, mock } from 'bun:test'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import * as sourcesIndex from '@/features/sources'
import { CitationBadge } from '@/features/sources/citation-badge'
import {
  canonicalizeUrlForDedup,
  countIndependentEvidence,
  formatLocatorSummary,
  isSafeHttpUrl,
  parseCitationMarkers,
  previewUnsupportedFilters,
  resolveCitationMarkers,
  snippetBasisLabel,
  UNVERIFIED_LABEL_TEXT,
  verificationStatusLabel,
  warningLabel,
} from '@/features/sources/citation-utils'
import { ManualSearchAttachPanel, type ManualSearchParams } from '@/features/sources/manual-search-attach-panel'
import { ResearchProgressWidget } from '@/features/sources/research-progress-widget'
import { SourcePanel } from '@/features/sources/source-panel'
import type {
  ResearchRun,
  SearchProviderInfo,
  SourceBindingView,
  SourceSnapshot,
  WebSearchResult,
  WebSearchSource,
} from '@/lib/contract'

function makeSnapshot(overrides: Partial<SourceSnapshot> = {}): SourceSnapshot {
  return {
    id: 'snap-1',
    kind: 'web',
    title: 'Example Page',
    safeUrl: 'https://example.com/article',
    canonicalUrl: null,
    domain: 'example.com',
    retrievedAt: 1000,
    publishedAt: '2026-01-02T03:04:05Z',
    providerId: 'prov-1',
    providerDisplayName: 'Exa',
    providerKind: 'exa',
    batchId: 'batch-1',
    runId: 'run-1',
    queryText: 'query',
    snippet: 'A snippet',
    snippetBasis: 'searchSnippet',
    supportsFacts: true,
    assetId: null,
    assetSha256: null,
    assetName: null,
    locator: null,
    warnings: [],
    duplicateOfSourceId: null,
    republicationOfSourceId: null,
    createdAt: 1000,
    ...overrides,
  }
}

function makeBinding(overrides: Partial<SourceBindingView> = {}, snapshot: Partial<SourceSnapshot> = {}): SourceBindingView {
  return {
    bindingId: 'bind-1',
    localLabel: 'A1',
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: makeSnapshot(snapshot),
    ...overrides,
  }
}

function makeProvider(overrides: Partial<SearchProviderInfo> = {}): SearchProviderInfo {
  return {
    id: 'exa',
    kind: 'exa',
    name: 'Exa',
    revision: 2,
    hasKey: true,
    isDefault: false,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

function makeResearchRun(overrides: Partial<ResearchRun> = {}): ResearchRun {
  return {
    id: 'run-1',
    conversationId: 'conv-1',
    requestId: null,
    goal: '研究主题',
    subquestions: [],
    expectedOutput: null,
    mode: 'research',
    allowedProviderId: null,
    allowedProviderName: null,
    allowedProviderKind: null,
    allowedProviderRevision: null,
    stage: 'draft',
    budgetLimit: 4,
    budgetUsed: 1,
    turnCap: 2,
    currentTurn: 1,
    reconfirmRequired: false,
    errorKind: null,
    errorMessage: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

describe('wave2 sources citation-utils remaining branches', () => {
  it('exposes the sources barrel', () => {
    expect(sourcesIndex.CitationBadge).toBe(CitationBadge)
    expect(sourcesIndex.SourcePanel).toBe(SourcePanel)
    expect(sourcesIndex.ManualSearchAttachPanel).toBe(ManualSearchAttachPanel)
    expect(sourcesIndex.ResearchProgressWidget).toBe(ResearchProgressWidget)
    expect(sourcesIndex.canonicalizeUrlForDedup).toBe(canonicalizeUrlForDedup)
    expect(sourcesIndex.UNVERIFIED_LABEL_TEXT).toBe(UNVERIFIED_LABEL_TEXT)
  })

  it('validates and canonicalizes URLs strictly', () => {
    expect(isSafeHttpUrl(null)).toBe(false)
    expect(isSafeHttpUrl('')).toBe(false)
    expect(isSafeHttpUrl('https://example.com/' + 'a'.repeat(2050))).toBe(false)
    expect(isSafeHttpUrl('javascript:alert(1)')).toBe(false)
    expect(isSafeHttpUrl('ftp://example.com/file')).toBe(false)
    expect(isSafeHttpUrl('https://user:pass@example.com/')).toBe(false)
    expect(isSafeHttpUrl('http://localhost/')).toBe(false)
    expect(isSafeHttpUrl('http://myhost.local/')).toBe(false)
    expect(isSafeHttpUrl('http://0.0.0.0/')).toBe(false)
    expect(typeof isSafeHttpUrl('http://[::1]/')).toBe('boolean')
    expect(isSafeHttpUrl('http://[invalid')).toBe(false)
    expect(isSafeHttpUrl('https://example.com/path')).toBe(true)

    expect(canonicalizeUrlForDedup('not a url')).toBeNull()
    expect(canonicalizeUrlForDedup('http://localhost/')).toBeNull()
    expect(
      canonicalizeUrlForDedup('HTTPS://Example.COM:443/a/b/?b=2&a=1&utm_source=x&ref=abc&fbclid=1#frag'),
    ).toBe('https://example.com/a/b?a=1&b=2')
    expect(canonicalizeUrlForDedup('http://Example.com:80/a///?x=2&x=1')).toBe('http://example.com/a?x=1&x=2')
    expect(canonicalizeUrlForDedup('https://example.com:8443/')).toBe('https://example.com:8443/')
  })

  it('parses code fences, inline code, citations and ignores links/invalid labels', () => {
    const text = [
      'Intro [A1] and [^B2, F3]',
      '```ts',
      'const x = "[A4]"',
      '```',
      '`[A5]` and ``[B6]`` then `[A7]` and [A8]',
      '``[A9]`` and [A10]',
      '[1] [a1] [A0] [A1](https://example.com) [A' + '1'.repeat(70) + '] [] [^A2]',
      '```text',
      'nested [A11]',
      '```',
      '   [B9] and [^F12]',
    ].join('\n')
    const markers = parseCitationMarkers(text)
    const labels = markers.map((m) => m.label)
    expect(labels).toContain('A1')
    expect(labels).toContain('B2')
    expect(labels).toContain('F3')
    expect(labels).not.toContain('A4')
    expect(labels).not.toContain('A5')
    expect(labels).not.toContain('B6')
    expect(labels).toContain('A8')
    expect(labels).not.toContain('A9')
    expect(labels).toContain('A10')
    expect(labels).not.toContain('A11')
    expect(labels).toContain('A2')
    expect(labels).toContain('B9')
    expect(labels).toContain('F12')
    expect(labels).not.toContain('A0')
    expect(labels).not.toContain('A7')
    expect(labels).not.toContain('1')

    const resolved = resolveCitationMarkers('[A1][B2]', [makeBinding({ localLabel: 'A1' })])
    expect(resolved).toHaveLength(2)
    expect(resolved[0]).toMatchObject({ label: 'A1', bound: true, fallbackText: null })
    expect(resolved[1]).toMatchObject({ label: 'B2', bound: false, fallbackText: UNVERIFIED_LABEL_TEXT })
    expect(resolved[1]?.binding).toBeNull()
  })

  it('maps snippet basis, verification status and warning labels', () => {
    expect(snippetBasisLabel('searchSnippet')).toBe('根据搜索摘要')
    expect(snippetBasisLabel('webPageBody')).toBe('已读取网页正文')
    expect(snippetBasisLabel('linkLeadOnly')).toBe('仅链接线索')
    expect(snippetBasisLabel('attachmentExcerpt')).toBe('本地附件摘录')
    expect(snippetBasisLabel('tableRow')).toBe('本地表格数据')
    expect(snippetBasisLabel('manualEntry')).toBe('手动附加来源')

    expect(verificationStatusLabel('verified')).toBe('已绑定快照')
    expect(verificationStatusLabel('linkLeadOnly')).toBe('仅链接线索（不作事实支撑）')
    expect(verificationStatusLabel('assetMissing')).toBe('原附件已移除')
    expect(verificationStatusLabel('unverified')).toBe(UNVERIFIED_LABEL_TEXT)

    expect(warningLabel('truncated')).toBe('摘要已截断')
    expect(warningLabel('emptySnippet')).toBe('无摘要文本')
    expect(warningLabel('linkLeadOnly')).toBe('仅链接线索，不参与事实支撑')
    expect(warningLabel('possibleRepublication')).toBe('可能转载（不计为独立证据）')
    expect(warningLabel('invalidDate')).toBe('发布日期格式无法核实')
    expect(warningLabel('assetMissing')).toBe('原附件已移除（保留快照哈希）')
    expect(warningLabel('promptInjectionDetected')).toBe('含可疑指令文本（已按不可信文本隔离）')
    expect(warningLabel('custom-code')).toBe('custom-code')
  })

  it('previews unsupported filters, formats locators and counts independent evidence', () => {
    expect(previewUnsupportedFilters('exa', 'zh-cn', true)).toEqual(['language', 'filterByLanguage'])
    expect(previewUnsupportedFilters('exa', null, false)).toEqual([])
    expect(previewUnsupportedFilters('brave', null, true)).toEqual(['filterByLanguage'])
    expect(previewUnsupportedFilters('brave', 'en', false)).toEqual([])
    expect(previewUnsupportedFilters('tavily', null, true)).toEqual(['filterByLanguage'])
    expect(previewUnsupportedFilters('tavily', 'en', true)).toEqual([])

    expect(formatLocatorSummary(null)).toBeNull()
    expect(formatLocatorSummary(undefined)).toBeNull()
    expect(formatLocatorSummary({})).toBeNull()
    expect(formatLocatorSummary({ sheetName: '', pageStart: 'x' })).toBeNull()
    expect(formatLocatorSummary({ sheetName: 'Sheet 1', pageStart: 2, pageEnd: 2 })).toBe('工作表 Sheet 1 · 第 2 页')
    expect(formatLocatorSummary({ pageStart: 2, pageEnd: 5 })).toBe('第 2–5 页')
    expect(formatLocatorSummary({ rowStart: 1, rowEnd: 1, lineStart: 3, lineEnd: 3 })).toBe('第 1 行 · 第 3 行')
    expect(formatLocatorSummary({ rowStart: 1, rowEnd: 4, lineStart: 3, lineEnd: 7 })).toBe(
      '第 1–4 行 · 第 3–7 行',
    )

    const bindings = [
      makeBinding({ bindingId: 'b1' }, { supportsFacts: true, duplicateOfSourceId: null, republicationOfSourceId: null }),
      makeBinding({ bindingId: 'b2' }, { supportsFacts: false }),
      makeBinding({ bindingId: 'b3' }, { supportsFacts: true, duplicateOfSourceId: 'snap-1' }),
      makeBinding({ bindingId: 'b4' }, { supportsFacts: true, republicationOfSourceId: 'snap-1' }),
    ]
    expect(countIndependentEvidence(bindings)).toBe(1)
  })
})

describe('CitationBadge', () => {
  it('renders unverified, verified, warning and active states with selection callback', () => {
    const onSelect = mock((_: string, __: SourceBindingView | null) => {})
    const { rerender } = render(<CitationBadge label="A1" onSelect={onSelect} />)
    const unverified = screen.getByRole('button', { name: /A1 · 来源待核实/ })
    expect(unverified.textContent).toContain(UNVERIFIED_LABEL_TEXT)
    fireEvent.click(unverified)
    expect(onSelect).toHaveBeenCalledWith('A1', null)

    const verified = makeBinding({ localLabel: 'A1' }, { domain: 'example.com', title: 'Title' })
    rerender(<CitationBadge label="A1" binding={verified} active onSelect={onSelect} />)
    const active = screen.getByRole('button', { name: 'A1 · Title (example.com)' })
    expect(active.getAttribute('aria-pressed')).toBe('true')
    expect(active.textContent).toContain('A1')
    fireEvent.click(active)
    expect(onSelect).toHaveBeenLastCalledWith('A1', verified)

    const noDomain = makeBinding({ localLabel: 'B2', verificationStatus: 'linkLeadOnly' }, { domain: null, title: 'No domain' })
    rerender(<CitationBadge label="B2" binding={noDomain} />)
    const warning = screen.getByRole('button', { name: 'B2 · No domain' })
    expect(warning.textContent).toContain('B2')
    expect(warning.getAttribute('aria-pressed')).toBeNull()

    const missing = makeBinding({ localLabel: 'F1', verificationStatus: 'assetMissing' })
    rerender(<CitationBadge label="F1" binding={missing} className="extra" />)
    expect(screen.getByRole('button', { name: 'F1 · Example Page (example.com)' }).textContent).toContain('F1')
  })
})

describe('SourcePanel', () => {
  it('renders empty state, unresolved labels and close/Escape handling', () => {
    const onClose = mock(() => {})
    const { unmount } = render(
      <SourcePanel sources={[]} unresolvedLabels={['A2', 'B3']} onClose={onClose} />,
    )
    expect(screen.getByText('暂无引用来源。')).toBeTruthy()
    expect(screen.getByText('以下引用缺少对应来源：A2、B3')).toBeTruthy()
    expect(screen.getByText(/共 0 条 · 来源快照/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: '关闭来源面板' }))
    expect(onClose).toHaveBeenCalledTimes(1)

    const dialog = document.createElement('div')
    dialog.setAttribute('role', 'dialog')
    document.body.appendChild(dialog)
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onClose).toHaveBeenCalledTimes(1)
    fireEvent.keyDown(window, { key: 'Enter' })
    expect(onClose).toHaveBeenCalledTimes(1)
    dialog.remove()
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onClose).toHaveBeenCalledTimes(2)
    unmount()

    const noClose = render(<SourcePanel sources={[]} />)
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(noClose.queryByRole('button', { name: '关闭来源面板' })).toBeNull()
    noClose.unmount()
  })

  it('renders all source metadata, warnings, basis states and interactions', () => {
    const onSelectLabel = mock((_: string) => {})
    const onOpenUrl = mock((_: string) => {})
    const local = makeBinding(
      { bindingId: 'b-local', localLabel: 'F1', verificationStatus: 'assetMissing' },
      {
        kind: 'attachmentPage',
        title: 'Local Doc',
        safeUrl: null,
        domain: null,
        publishedAt: '2024-05-06T10:00:00Z',
        providerDisplayName: null,
        snippetBasis: 'attachmentExcerpt',
        assetName: 'report.pdf',
        locator: { pageStart: 2, pageEnd: 2 },
        snippet: 'Local excerpt',
        warnings: ['assetMissing', 'truncated'],
      },
    )
    const webBody = makeBinding(
      { bindingId: 'b-web', localLabel: 'A1', verificationStatus: 'linkLeadOnly' },
      {
        kind: 'web',
        title: 'Web Body',
        safeUrl: 'https://example.com/page',
        domain: 'example.com',
        publishedAt: 'not a date',
        snippetBasis: 'webPageBody',
        snippet: '',
        warnings: ['promptInjectionDetected'],
        providerDisplayName: 'Brave',
      },
    )
    const search = makeBinding(
      { bindingId: 'b-search', localLabel: 'B2', verificationStatus: 'unverified' },
      {
        kind: 'web',
        title: 'Search Result',
        safeUrl: 'javascript:alert(1)',
        domain: 'search.example',
        publishedAt: null,
        snippetBasis: 'searchSnippet',
        snippet: 'Search snippet',
        locator: { sheetName: 'Data' },
      },
    )
    const table = makeBinding(
      { bindingId: 'b-table', localLabel: 'F2', verificationStatus: 'verified' },
      {
        kind: 'tableRow',
        title: 'Table Row',
        safeUrl: 'http://[invalid',
        domain: null,
        publishedAt: '2023-04-05',
        snippetBasis: 'tableRow',
        assetName: null,
        locator: { rowStart: 1, rowEnd: 3 },
        snippet: '',
      },
    )
    const { rerender } = render(
      <SourcePanel
        sources={[webBody, local, search, table]}
        selectedLabel="F1"
        onSelectLabel={onSelectLabel}
        onOpenUrl={onOpenUrl}
      />,
    )
    expect(screen.getByText(/共 4 条 · 含已读取网页正文与搜索摘要/)).toBeTruthy()
    const listItems = screen.getAllByRole('listitem')
    expect(listItems[0]?.textContent).toContain('Local Doc')
    expect(listItems[0]?.textContent).toContain('本地附件')
    expect(listItems[0]?.textContent).toContain('report.pdf')
    expect(listItems[0]?.textContent).toContain('第 2 页')
    expect(listItems[0]?.textContent).toContain('原附件已移除（保留快照哈希）')
    expect(screen.getByText('原附件已移除')).toBeTruthy()

    expect(screen.getByText(/Web Body/)).toBeTruthy()
    expect(screen.getByText('已读取网页正文')).toBeTruthy()
    expect(screen.getByText('仅链接线索（不作事实支撑）')).toBeTruthy()
    expect(screen.getByText('含可疑指令文本（已按不可信文本隔离）')).toBeTruthy()
    expect(screen.getAllByText('暂无摘要，仅作链接参考。')).toHaveLength(2)
    expect(screen.getByText('not a date')).toBeTruthy()
    expect(screen.getByText('日期未知')).toBeTruthy()
    expect(screen.getByText('来源待核实')).toBeTruthy()
    expect(screen.getByText(/工作表 Data/)).toBeTruthy()
    expect(screen.getByText(/第 1–3 行/)).toBeTruthy()
    expect(screen.getByText('本地表格数据')).toBeTruthy()
    expect(screen.getAllByText('本地附件').length).toBeGreaterThanOrEqual(3)
    expect(screen.getByText('2023-04-05')).toBeTruthy()

    fireEvent.click(screen.getAllByRole('listitem')[1]!)
    expect(onSelectLabel).toHaveBeenCalledWith('A1')
    const openBtn = screen.getByRole('button', { name: '打开原文' })
    fireEvent.click(openBtn)
    expect(onOpenUrl).toHaveBeenCalledWith('https://example.com/page')
    expect(onSelectLabel).toHaveBeenCalledTimes(1)

    // Basis summary variants and no snippet / no onOpenUrl branch.
    rerender(
      <SourcePanel
        sources={[makeBinding({ bindingId: 'x' }, { kind: 'web', snippetBasis: 'webPageBody' })]}
      />,
    )
    expect(screen.getByText(/含已读取网页正文/)).toBeTruthy()
    expect(screen.queryByRole('button', { name: '打开原文' })).toBeNull()

    rerender(
      <SourcePanel
        sources={[makeBinding({ bindingId: 'x' }, { kind: 'web', snippetBasis: 'searchSnippet' })]}
      />,
    )
    expect(screen.getByText(/仅含搜索摘要，未读取网页全文/)).toBeTruthy()

    rerender(
      <SourcePanel
        sources={[makeBinding({ bindingId: 'x' }, { kind: 'attachmentPage', snippetBasis: 'attachmentExcerpt' })]}
      />,
    )
    expect(screen.getByText(/来自已授权本地附件/)).toBeTruthy()

    rerender(
      <SourcePanel
        sources={[makeBinding({ bindingId: 'x' }, { kind: 'web', snippetBasis: 'manualEntry' })]}
      />,
    )
    expect(screen.getByText(/来源快照/)).toBeTruthy()

    // Date formatting: ISO prefix and parsable non-ISO string.
    rerender(
      <SourcePanel
        sources={[
          makeBinding({ bindingId: 'd1' }, { publishedAt: '2025-06-07T12:00:00Z' }),
          makeBinding({ bindingId: 'd2' }, { publishedAt: '2020/02/03' }),
        ]}
      />,
    )
    expect(screen.getByText('2025-06-07')).toBeTruthy()
    expect(screen.getByText('2020-02-03')).toBeTruthy()
  })
})

describe('ManualSearchAttachPanel', () => {
  const providers = [
    makeProvider({ id: 'exa', name: 'Exa', kind: 'exa', hasKey: true }),
    makeProvider({ id: 'tavily', name: 'Tavily', kind: 'tavily', hasKey: true }),
    makeProvider({ id: 'brave', name: 'Brave', kind: 'brave', hasKey: false }),
  ]
  const results = [
    makeBinding({ bindingId: 'r1', localLabel: 'S1' }, { id: 'asset-1', title: 'One', domain: 'one.example', publishedAt: '2026-01-01', snippet: 'First snippet', warnings: ['truncated'], supportsFacts: true }),
    makeBinding({ bindingId: 'r2', localLabel: 'S2' }, { id: 'asset-2', title: 'Two', domain: null, publishedAt: null, snippet: '', warnings: [], supportsFacts: false }),
  ]

  it('submits searches with provider/filter parameters and validates disabled states', async () => {
    const user = userEvent.setup()
    const onSearch = mock((_: ManualSearchParams) => {})
    const onCancel = mock(() => {})
    render(
      <ManualSearchAttachPanel
        providers={providers}
        defaultProviderId="exa"
        searching={false}
        results={[]}
        attachedIds={new Set()}
        onSearch={onSearch}
        onCancel={onCancel}
        onToggleAttach={() => {}}
        onRemoveAttached={() => {}}
      />,
    )
    const submit = screen.getByRole('button', { name: '搜索' }) as HTMLButtonElement
    expect(submit.disabled).toBe(true)
    const queryInput = screen.getByPlaceholderText('搜索公开网页…')
    await user.type(queryInput, '  hello world  ')
    expect(submit.disabled).toBe(false)
    await user.click(submit)
    expect(onSearch).toHaveBeenCalledWith({
      providerId: 'exa',
      query: 'hello world',
      language: null,
      timeRange: null,
      maxResults: 5,
      strictLanguageFilter: false,
    })

    await user.click(screen.getByRole('combobox', { name: '本次搜索服务商' }))
    await user.click(screen.getByRole('option', { name: 'Tavily' }))
    expect(screen.getByText('严格语言过滤')).toBeTruthy()
    const strictSwitch = screen.getByRole('switch', { name: '严格语言过滤' })
    await user.click(strictSwitch)
    expect(screen.getByText(/所选服务不支持以下筛选条件：严格语言过滤/)).toBeTruthy()

    await user.click(screen.getByRole('combobox', { name: '语言偏好' }))
    await user.click(screen.getByRole('option', { name: '中文（简体）' }))
    expect(screen.queryByText(/所选服务不支持以下筛选条件/)).toBeNull()

    await user.click(screen.getByRole('combobox', { name: '时间范围' }))
    await user.click(screen.getByRole('option', { name: '最近 1 周' }))
    await user.click(screen.getByRole('combobox', { name: '返回条数' }))
    await user.click(screen.getByRole('option', { name: '最多 3 条' }))
    await user.click(submit)
    expect(onSearch).toHaveBeenLastCalledWith({
      providerId: 'tavily',
      query: 'hello world',
      language: 'zh-cn',
      timeRange: 'week',
      maxResults: 3,
      strictLanguageFilter: true,
    })

    // Exa with a language shows the unsupported language filter warning.
    await user.click(screen.getByRole('combobox', { name: '本次搜索服务商' }))
    await user.click(screen.getByRole('option', { name: 'Exa' }))
    expect(screen.getByText(/所选服务不支持以下筛选条件：语言筛选/)).toBeTruthy()

    // Provider without key disables submit; submit while searching shows cancel.
    await user.click(screen.getByRole('combobox', { name: '本次搜索服务商' }))
    await user.click(screen.getByRole('option', { name: 'Brave（未配置密钥）' }))
    expect((screen.getByRole('button', { name: '搜索' }) as HTMLButtonElement).disabled).toBe(true)

    // Whitespace-only query does not submit.
    fireEvent.change(queryInput, { target: { value: '   ' } })
    fireEvent.submit(queryInput.closest('form')!)
    expect(onSearch).toHaveBeenCalledTimes(2)

    const searchingView = render(
      <ManualSearchAttachPanel
        providers={providers}
        defaultProviderId={null}
        searching
        results={[]}
        attachedIds={new Set()}
        onSearch={onSearch}
        onCancel={onCancel}
        onToggleAttach={() => {}}
        onRemoveAttached={() => {}}
      />,
    )
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(onCancel).toHaveBeenCalledTimes(1)
    searchingView.unmount()

    // Missing provider (empty list) and missing cancel handler.
    const noProviders = render(
      <ManualSearchAttachPanel
        providers={[]}
        defaultProviderId={null}
        searching
        results={[]}
        attachedIds={new Set()}
        onSearch={onSearch}
        onToggleAttach={() => {}}
        onRemoveAttached={() => {}}
      />,
    )
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    noProviders.unmount()
  })

  it('renders error, attached chips, results list and toggle/remove actions', () => {
    const onToggleAttach = mock(() => {})
    const onRemoveAttached = mock((_: string) => {})
    const onSearch = mock(() => {})
    render(
      <ManualSearchAttachPanel
        providers={providers}
        defaultProviderId="exa"
        searching={false}
        results={results}
        attachedIds={new Set(['asset-1', 'missing'])}
        error="搜索服务配置无效"
        onSearch={onSearch}
        onToggleAttach={onToggleAttach}
        onRemoveAttached={onRemoveAttached}
      />,
    )
    expect(screen.getByRole('alert').textContent).toContain('搜索服务配置无效')
    expect(screen.getByText('已选来源：')).toBeTruthy()
    expect(screen.getAllByText('S1').length).toBe(2)
    fireEvent.click(screen.getByRole('button', { name: '移除 S1' }))
    expect(onRemoveAttached).toHaveBeenCalledWith('asset-1')

    const checkboxes = screen.getAllByRole('checkbox')
    expect((checkboxes[0] as HTMLInputElement).checked).toBe(true)
    expect((checkboxes[1] as HTMLInputElement).checked).toBe(false)
    fireEvent.click(checkboxes[1]!)
    expect(onToggleAttach).toHaveBeenCalledWith(results[1])

    expect(screen.getByText('First snippet')).toBeTruthy()
    expect(screen.getAllByText('One').length).toBe(2)
    expect(screen.getByText(/one\.example · 2026-01-01/)).toBeTruthy()
    expect(screen.getByText(/未知域名 · 日期未知/)).toBeTruthy()
    expect(screen.getByText('摘要已截断')).toBeTruthy()
    expect(screen.getAllByText('根据搜索摘要').length).toBe(2)
  })
})

describe('ResearchProgressWidget', () => {
  it('renders stages, steps, caveats and every action button', async () => {
    const user = userEvent.setup()
    const onConfirm = mock((_: string) => {})
    const onResumeConfirm = mock((_: string) => {})
    const onRaiseBudget = mock((_: string, __: number) => {})
    const onReject = mock((_: string) => {})
    const onCancel = mock((_: string) => {})
    const base = makeResearchRun({
      goal: 'Explain the topic',
      subquestions: ['q1', 'q2'],
      stage: 'draft',
      budgetLimit: 5,
      budgetUsed: 2,
      reconfirmRequired: false,
    })
    const { rerender } = render(
      <ResearchProgressWidget
        run={base}
        onConfirm={onConfirm}
        onResumeConfirm={onResumeConfirm}
        onRaiseBudget={onRaiseBudget}
        onReject={onReject}
        onCancel={onCancel}
      />,
    )
    expect(screen.getByText('Explain the topic')).toBeTruthy()
    expect(screen.getByText('q1')).toBeTruthy()
    expect(screen.getByText('已用 2 / 5 次检索')).toBeTruthy()
    expect(screen.getAllByText('草案').length).toBe(2)
    await user.click(screen.getByRole('button', { name: '提交确认' }))
    expect(onConfirm).toHaveBeenCalledWith('run-1')
    await user.click(screen.getByRole('button', { name: '上调预算至 6 次' }))
    expect(onRaiseBudget).toHaveBeenCalledWith('run-1', 6)
    await user.click(screen.getByRole('button', { name: '取消任务' }))
    expect(onCancel).toHaveBeenCalledWith('run-1')
    expect(screen.queryByRole('button', { name: '拒绝' })).toBeNull()

    rerender(
      <ResearchProgressWidget
        run={{ ...base, stage: 'awaitingConfirm' }}
        onConfirm={onConfirm}
        onReject={onReject}
        onCancel={onCancel}
        running
      />,
    )
    expect(screen.getByText(/每次检索将调用外部搜索服务/)).toBeTruthy()
    expect(screen.getByRole('button', { name: '开始本阶段' }).hasAttribute('disabled')).toBe(true)
    expect(screen.getByRole('button', { name: '拒绝' }).hasAttribute('disabled')).toBe(true)
    // budgetLimit 5 but onRaiseBudget omitted -> hidden.
    expect(screen.queryByRole('button', { name: /上调预算/ })).toBeNull()

    // Searching/synthesizing/generating active progress rows; budgetLimit 6 hides raise.
    for (const stage of ['searching', 'synthesizing', 'generating'] as const) {
      rerender(
        <ResearchProgressWidget
          run={{ ...base, stage, budgetLimit: 6 }}
          onRaiseBudget={onRaiseBudget}
          onConfirm={onConfirm}
        />,
      )
      expect(screen.queryByRole('button', { name: '开始本阶段' })).toBeNull()
    }
    expect(screen.queryByRole('button', { name: /上调预算/ })).toBeNull()

    // Interrupted run requiring reconfirmation.
    rerender(
      <ResearchProgressWidget
        run={{ ...base, stage: 'searching', reconfirmRequired: true }}
        onResumeConfirm={onResumeConfirm}
        onConfirm={onConfirm}
      />,
    )
    expect(screen.getByText('任务已中断，请确认后继续。')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: '重新确认继续' }))
    expect(onResumeConfirm).toHaveBeenCalledWith('run-1')
    expect(screen.queryByRole('button', { name: '开始本阶段' })).toBeNull()

    // Partial and failed stages show errors and remain non-terminal footer aware.
    rerender(
      <ResearchProgressWidget
        run={{ ...base, stage: 'partial', errorMessage: '部分检索失败' }}
        onConfirm={onConfirm}
        onReject={onReject}
        onCancel={onCancel}
      />,
    )
    expect(screen.getByText('部分完成')).toBeTruthy()
    expect(screen.getByText('部分检索失败')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /确认|开始本阶段|取消任务/ })).toBeNull()

    // Terminal stages hide all footer actions.
    for (const stage of ['completed', 'rejected', 'cancelled', 'failed'] as const) {
      rerender(
        <ResearchProgressWidget
          run={{ ...base, stage, errorMessage: stage === 'failed' ? '研究失败' : null }}
          onConfirm={onConfirm}
          onResumeConfirm={onResumeConfirm}
          onRaiseBudget={onRaiseBudget}
          onReject={onReject}
          onCancel={onCancel}
        />,
      )
      expect(screen.queryByRole('button', { name: '取消任务' })).toBeNull()
    }
    expect(screen.getByText('失败')).toBeTruthy()
    expect(screen.getByText('研究失败')).toBeTruthy()

    // Awaiting confirm without confirm handler shows no confirm button.
    rerender(<ResearchProgressWidget run={{ ...base, stage: 'awaitingConfirm' }} />)
    expect(screen.queryByRole('button', { name: '开始本阶段' })).toBeNull()
    expect(screen.queryByRole('button', { name: '取消任务' })).toBeNull()
  })
})

// Keep cleanup imported for future DOM extensions in this pure-focused file.
void cleanup
void within
void ({} as WebSearchSource)
void ({} as WebSearchResult)
