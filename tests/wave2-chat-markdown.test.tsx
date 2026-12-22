import { afterEach, describe, expect, it, mock } from 'bun:test'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import React from 'react'
import {
  CodeBlock,
  MarkdownView,
  renderInlineCitations,
  staticComponents,
} from '@/features/chat/markdown'
import type { SourceBindingView } from '@/lib/contract'

const originalSetTimeout = window.setTimeout
const originalClearTimeout = window.clearTimeout
const originalClipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, 'clipboard')

afterEach(() => {
  cleanup()
  window.setTimeout = originalSetTimeout
  window.clearTimeout = originalClearTimeout
  if (originalClipboardDescriptor) {
    Object.defineProperty(navigator, 'clipboard', originalClipboardDescriptor)
  } else {
    try {
      delete (navigator as unknown as { clipboard?: unknown }).clipboard
    } catch {
      // ignore
    }
  }
})

function setClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, 'clipboard', {
    value: { writeText },
    configurable: true,
  })
}

function makeSource(overrides: Partial<SourceBindingView> = {}): SourceBindingView {
  return {
    bindingId: 'bind-1',
    localLabel: 'A1',
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: {
      id: 'snap-1',
      kind: 'web',
      title: 'Example',
      safeUrl: 'https://example.com',
      canonicalUrl: null,
      domain: 'example.com',
      retrievedAt: 1,
      publishedAt: null,
      providerId: null,
      providerDisplayName: null,
      providerKind: null,
      batchId: null,
      runId: null,
      queryText: null,
      snippet: 'snippet',
      snippetBasis: 'searchSnippet',
      supportsFacts: true,
      assetId: null,
      assetSha256: null,
      assetName: null,
      locator: null,
      warnings: [],
      duplicateOfSourceId: null,
      republicationOfSourceId: null,
      createdAt: 1,
    },
    ...overrides,
  }
}

describe('MarkdownView static rendering and code block', () => {
  it('renders every static markdown element and copies code with timer feedback', async () => {
    setClipboard(mock(async () => {}))
    const manualTimers: Array<{ id: number; fn: () => void }> = []
    let timerId = 0
    window.setTimeout = ((fn: TimerHandler, ms?: number, ...args: unknown[]) => {
      if (ms === 1500 && typeof fn === 'function') {
        timerId += 1
        manualTimers.push({ id: timerId, fn: () => (fn as () => void)(...args) })
        return timerId
      }
      return originalSetTimeout(fn, ms, ...args)
    }) as typeof window.setTimeout

    const markdown = [
      '# Heading One',
      '',
      '## Heading Two',
      '',
      '### Heading Three',
      '',
      '#### Heading Four',
      '',
      'Paragraph with **bold**, *italic*, [link](https://example.com), `inline code`, and ![alt text](https://example.com/a.png) and ![](https://example.com/b.png).',
      '',
      '> A blockquote',
      '',
      '---',
      '',
      '- [x] done task',
      '- [ ] open task',
      '- plain bullet',
      '',
      '1. first',
      '2. second',
      '',
      '| Col A | Col B |',
      '| --- | --- |',
      '| val 1 | val 2 |',
      '',
      '```ts',
      'const x = 1',
      '```',
      '',
      '```',
      'plain fence',
      '```',
    ].join('\n')

    const { container } = render(<MarkdownView text={markdown} className="extra" />)
    expect(container.querySelector('h1')?.textContent).toBe('Heading One')
    expect(container.querySelector('h2')?.textContent).toBe('Heading Two')
    expect(container.querySelector('h3')?.textContent).toBe('Heading Three')
    expect(container.querySelector('h4')?.textContent).toBe('Heading Four')
    expect(container.querySelector('a')?.getAttribute('target')).toBe('_blank')
    expect(container.querySelector('a')?.getAttribute('rel')).toBe('noreferrer noopener')
    expect(container.querySelector('blockquote')?.textContent).toContain('A blockquote')
    expect(container.querySelector('hr')).toBeTruthy()
    expect(container.querySelector('table')).toBeTruthy()
    expect(container.querySelectorAll('th')).toHaveLength(2)
    expect(container.querySelectorAll('td')).toHaveLength(2)
    expect(container.textContent).toContain('[图片：alt text]')
    expect(container.textContent).toContain('[图片]')
    expect(screen.getByText('ts')).toBeTruthy()
    expect(screen.getByText('text')).toBeTruthy()
    expect(screen.getAllByRole('checkbox')).toHaveLength(2)

    const copyButton = screen.getAllByRole('button', { name: '复制代码' })[0]!
    await act(async () => {
      fireEvent.click(copyButton)
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy())
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith('const x = 1')

    // Timer callback resets copied state.
    expect(manualTimers.length).toBeGreaterThan(0)
    act(() => {
      manualTimers[0]!.fn()
    })
    expect(screen.getAllByRole('button', { name: '复制代码' }).length).toBeGreaterThan(0)

    // Non-checkbox inputs render nothing.
    const Input = staticComponents.input as unknown as (props: { type?: string; checked?: boolean }) => React.ReactNode
    expect(Input({ type: 'text' })).toBeNull()
    const checkboxEl = Input({ type: 'checkbox', checked: true })
    expect(checkboxEl).toBeTruthy()
  })

  it('ignores clipboard failures and clears pending copy timers on unmount', async () => {
    setClipboard(mock(async () => Promise.reject(new Error('clipboard unavailable'))))
    const failView = render(<MarkdownView text={'```\ncode\n```'} />)
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '复制代码' }))
      await Promise.resolve()
    })
    expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy()
    failView.unmount()

    setClipboard(mock(async () => {}))
    let clearedArg: number | null = null
    const originalClear = window.clearTimeout
    window.clearTimeout = ((id?: number) => {
      if (id === 777) clearedArg = 777
      return originalClear(id)
    }) as typeof window.clearTimeout
    window.setTimeout = ((fn: TimerHandler, ms?: number, ...args: unknown[]) => {
      if (ms === 1500) return 777
      return originalSetTimeout(fn, ms, ...args)
    }) as typeof window.setTimeout

    const pendingView = render(<MarkdownView text={'```\ncode\n```'} />)
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '复制代码' }))
      await Promise.resolve()
    })
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy())
    act(() => {
      pendingView.unmount()
    })
    expect(clearedArg).toBe(777)
  })

  it('renders standalone CodeBlock without a node', () => {
    setClipboard(mock(async () => {}))
    render(<CodeBlock />)
    expect(screen.getByText('text')).toBeTruthy()
    expect(screen.getByRole('button', { name: '复制代码' })).toBeTruthy()
  })
})

describe('MarkdownView citations', () => {
  it('renders inline citations inside paragraphs, lists, emphasis and tables', async () => {
    const onOpenSource = mock((_: string) => {})
    const sources = [makeSource()]
    const text = [
      'Plain paragraph with no brackets.',
      '',
      'Paragraph with **bold [A1]** and *italic [B2]* and [B2] trailing text and invalid [x] bracket.',
      '',
      '- list item [A1]',
      '- list item plain',
      '',
      '| Head [A1] | Plain |',
      '| --- | --- |',
      '| Cell [B2] | none |',
      '',
      '> quote [A1]',
      '',
      '1. ordered [B2]',
    ].join('\n')
    const first = render(<MarkdownView text={text} sources={sources} onOpenSource={onOpenSource} />)
    const badges = screen.getAllByRole('button', { name: /A1|B2/ })
    expect(badges.length).toBeGreaterThan(0)
    const unverified = screen.getAllByText('来源待核实')
    expect(unverified.length).toBeGreaterThan(0)

    const a1 = screen.getAllByRole('button', { name: 'A1 · Example (example.com)' })[0]!
    fireEvent.click(a1)
    expect(onOpenSource).toHaveBeenCalledWith('A1')

    first.unmount()

    // Without onOpenSource, sources still enable citation components.
    const { unmount } = render(<MarkdownView text={'Text [A1]'} sources={sources} />)
    expect(screen.getByRole('button', { name: 'A1 · Example (example.com)' })).toBeTruthy()
    unmount()

    // No sources and no handler disables citation components.
    const plain = render(<MarkdownView text={'Text [A1]'} sources={[]} />)
    expect(within(plain.container).queryByRole('button', { name: /A1/ })).toBeNull()
    expect(plain.container.textContent).toContain('[A1]')
    plain.unmount()
  })

  it('returns element children untouched from renderInlineCitations', () => {
    const map = new Map([['A1', makeSource()]])
    const element = React.createElement('em', null, 'child')
    const result = renderInlineCitations(element, map, () => {})
    expect(result).toBe(element)
    expect(renderInlineCitations(null, map)).toBeNull()
    expect(renderInlineCitations('plain', map)).toBe('plain')
    const arr = renderInlineCitations(
      ['text [A1]', React.createElement('span', { key: 'x' }, 'el')],
      map,
    )
    expect(Array.isArray(arr)).toBe(true)
  })
})
