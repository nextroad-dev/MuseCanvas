import { describe, expect, it } from 'bun:test'

// Minimal localStorage stub so store module initializes cleanly under Bun's non-DOM test runner.
if (typeof globalThis.localStorage === 'undefined') {
  const map = new Map<string, string>()
  globalThis.localStorage = {
    get length() { return map.size },
    clear: () => map.clear(),
    getItem: (k: string) => map.get(k) ?? null,
    key: (i: number) => [...map.keys()][i] ?? null,
    removeItem: (k: string) => { map.delete(k) },
    setItem: (k: string, v: string) => { map.set(k, v) },
  } as Storage
}

describe('per-conversation draft isolation', () => {
  it('keeps draft text, sources, and temporary search override isolated per conversation key', async () => {
    const {
      getDraft,
      NEW_DRAFT_KEY,
      updateDraftSources,
      updateDraftTempSearchProvider,
      updateDraftText,
    } = await import('@/state/store')

    const convA = 'conv-a-test'
    const convB = 'conv-b-test'

    updateDraftText(convA, 'Draft for A')
    updateDraftTempSearchProvider(convA, 'brave-1')
    updateDraftSources(convA, [
      {
        id: 'S1',
        title: 'June Report',
        url: 'https://example.org/june',
        snippet: 'Sales grew 18%',
        publishedAt: '2026-12-01',
        retrievedAt: 1000,
        providerId: 'brave-1',
        providerName: 'Brave Backup',
        query: 'June sales',
      },
    ])

    updateDraftText(convB, 'Draft for B')
    updateDraftText(NEW_DRAFT_KEY, 'Draft for new chat')

    const a = getDraft(convA)
    const b = getDraft(convB)
    const n = getDraft(NEW_DRAFT_KEY)

    expect(a.text).toBe('Draft for A')
    expect(a.tempSearchProviderId).toBe('brave-1')
    expect(a.sources.length).toBe(1)
    expect(a.textRev).toBeGreaterThan(0)

    expect(b.text).toBe('Draft for B')
    expect(b.tempSearchProviderId).toBeNull()
    expect(b.sources).toEqual([])

    expect(n.text).toBe('Draft for new chat')
    expect(n.sources).toEqual([])
  })
})
