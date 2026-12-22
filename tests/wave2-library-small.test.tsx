import { describe, expect, it, spyOn } from 'bun:test'
import { render } from '@testing-library/react'
import '@/types'
import { api } from '@/lib/backend'
import type { AssetSliceSelector } from '@/lib/contract'
import { GithubIcon, GoogleIcon } from '@/components/brand-icons'
import { ModelIcon, ProviderIcon } from '@/components/icons/provider-icon'
import { defaultProjectClient, shortProjectId } from '@/features/projects/project-client'
import {
  PROJECT_ICON_OPTIONS,
  PROJECT_TEMPLATES,
  ProjectIcon,
} from '@/features/projects/project-presets'
import { defaultLibraryClient } from '@/features/library/library-client'
import {
  artifactTypeLabel,
  extractReadableSnippet,
  formatShortTimestamp,
  highlightTextSegments,
  timeRangeStartMs,
} from '@/features/library/search-helpers'

const SLICE: AssetSliceSelector = { pageStart: 1, pageEnd: 2 }

describe('search-helpers missing branch coverage', () => {
  it('handles queries with no matches and all time presets', () => {
    expect(highlightTextSegments('hello world', 'zzz')).toEqual([
      { text: 'hello world', matched: false },
    ])
    expect(highlightTextSegments('', 'hello')).toEqual([{ text: '', matched: false }])
    const now = 1_000_000_000
    expect(timeRangeStartMs('all', now)).toBeNull()
    expect(timeRangeStartMs('24h', now)).toBe(now - 86_400_000)
    expect(timeRangeStartMs('7d', now)).toBe(now - 7 * 86_400_000)
    expect(timeRangeStartMs('30d', now)).toBe(now - 30 * 86_400_000)
    expect(timeRangeStartMs('90d', now)).toBe(now - 90 * 86_400_000)
  })

  it('stops collecting readable fields at depth limit and truncates long text', () => {
    let deep: Record<string, unknown> = { title: 'deep' }
    for (let i = 0; i < 15; i++) deep = { child: deep }
    expect(extractReadableSnippet(JSON.stringify(deep), null)).toBe('')

    const long = 'x'.repeat(300)
    const out = extractReadableSnippet(JSON.stringify({ title: long }), null)
    expect(out.endsWith('…')).toBe(true)
    expect(out.length).toBeLessThanOrEqual(161)
  })

  it('decodes escaped JSON fragments when strict parsing fails', () => {
    const raw = '{"title":"line\\nbreak \\"quote\\" back\\\\slash \\q"}'
    const out = extractReadableSnippet(raw, null)
    expect(out).toContain('line break')
    expect(out).toContain('"quote"')
  })

  it('filters structural JSON fragments for composition/chart types', () => {
    expect(extractReadableSnippet('{test}', 'composition')).toBe('')
    expect(extractReadableSnippet('prefix "name":"hello"', 'chart')).toBe('hello')
    expect(extractReadableSnippet('{test}', null)).toBe('{test}')
  })

  it('formats timestamps and labels all artifact types', () => {
    const formatted = formatShortTimestamp(1_700_000_000_000)
    expect(formatted).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/)
    expect(artifactTypeLabel('markdown')).toBe('Markdown')
    expect(artifactTypeLabel('code')).toBe('代码')
    expect(artifactTypeLabel('html')).toBe('HTML')
    expect(artifactTypeLabel('svg')).toBe('SVG')
    expect(artifactTypeLabel('chart')).toBe('图表')
    expect(artifactTypeLabel('composition')).toBe('组合页面')
    expect(artifactTypeLabel('custom')).toBe('custom')
  })
})

describe('typed clients delegate to backend api', () => {
  it('defaultLibraryClient forwards all calls with defaults', async () => {
    const capabilitySpy = spyOn(api, 'librarySearchCapability').mockResolvedValue({
      mode: 'likeFallback',
      fts5Available: false,
      trigramAvailable: false,
      note: '',
    })
    const searchSpy = spyOn(api, 'librarySearch').mockResolvedValue({
      mode: 'likeFallback',
      hits: [],
      totalApprox: 0,
      hasMore: false,
      durationMs: 0,
      cancelled: false,
    })
    const cancelSpy = spyOn(api, 'librarySearchCancel').mockResolvedValue(true)
    const rebuildSpy = spyOn(api, 'librarySearchRebuild').mockResolvedValue({
      indexedMessages: 0,
      indexedArtifacts: 0,
      durationMs: 0,
      mode: 'likeFallback',
    })
    const listSpy = spyOn(api, 'libraryListArtifacts').mockResolvedValue({
      items: [],
      total: 0,
      hasMore: false,
    })
    const copySpy = spyOn(api, 'libraryCopyArtifact').mockRejectedValue(new Error('probe'))
    try {
      await defaultLibraryClient.searchCapability()
      expect(capabilitySpy).toHaveBeenCalledTimes(1)
      await defaultLibraryClient.search({
        query: 'x',
        scope: 'all',
        projectId: null,
        conversationId: null,
        entityKind: 'all',
        artifactType: null,
        includeHistoricalVersions: false,
        fromMs: null,
        toMs: null,
        limit: 25,
        offset: 0,
        searchId: 's1',
      })
      expect(searchSpy).toHaveBeenCalledTimes(1)
      await defaultLibraryClient.searchCancel('s1')
      expect(cancelSpy).toHaveBeenCalledWith('s1')
      await defaultLibraryClient.searchRebuild()
      expect(rebuildSpy).toHaveBeenCalledWith(null)
      await defaultLibraryClient.searchRebuild('s2')
      expect(rebuildSpy).toHaveBeenCalledWith('s2')
      await defaultLibraryClient.listArtifacts({ scope: 'all', limit: 40, offset: 0 } as never)
      expect(listSpy).toHaveBeenCalledTimes(1)
      await expect(defaultLibraryClient.copyArtifact('a1', null, 'c2')).rejects.toThrow('probe')
      expect(copySpy).toHaveBeenCalledWith('a1', null, 'c2')
    } finally {
      capabilitySpy.mockRestore()
      searchSpy.mockRestore()
      cancelSpy.mockRestore()
      rebuildSpy.mockRestore()
      listSpy.mockRestore()
      copySpy.mockRestore()
    }
  })

  it('defaultProjectClient forwards all calls with default arguments', async () => {
    const calls: Array<[string, unknown[]]> = []
    const record = (name: string) =>
      async (...args: unknown[]): Promise<never> => {
        calls.push([name, args])
        throw new Error(`probe:${name}`)
      }

    const spies = [
      spyOn(api, 'projectList').mockImplementation(record('list') as never),
      spyOn(api, 'projectGet').mockImplementation(record('get') as never),
      spyOn(api, 'projectCreate').mockImplementation(record('create') as never),
      spyOn(api, 'projectUpdateIcon').mockImplementation(record('updateIcon') as never),
      spyOn(api, 'projectRename').mockImplementation(record('rename') as never),
      spyOn(api, 'projectUpdateDescription').mockImplementation(record('updateDescription') as never),
      spyOn(api, 'projectSetArchived').mockImplementation(record('setArchived') as never),
      spyOn(api, 'projectUpdateStyleOverride').mockImplementation(record('updateStyleOverride') as never),
      spyOn(api, 'projectDeleteImpact').mockImplementation(record('deleteImpact') as never),
      spyOn(api, 'projectDelete').mockImplementation(record('remove') as never),
      spyOn(api, 'projectUpdateInstructions').mockImplementation(record('updateInstructions') as never),
      spyOn(api, 'projectListInstructionRevisions').mockImplementation(record('listInstructionRevisions') as never),
      spyOn(api, 'projectMoveConversation').mockImplementation(record('moveConversation') as never),
      spyOn(api, 'projectListAssets').mockImplementation(record('listAssets') as never),
      spyOn(api, 'projectAttachAsset').mockImplementation(record('attachAsset') as never),
      spyOn(api, 'projectDetachAsset').mockImplementation(record('detachAsset') as never),
      spyOn(api, 'projectSetAssetSelected').mockImplementation(record('setAssetSelected') as never),
    ]
    const ignore = async (fn: () => Promise<unknown>) => {
      try {
        await fn()
      } catch {
        // probe errors are expected
      }
    }
    try {
      await ignore(() => defaultProjectClient.list())
      await ignore(() => defaultProjectClient.list(true))
      await ignore(() => defaultProjectClient.get('p1'))
      await ignore(() => defaultProjectClient.create('Name'))
      await ignore(() => defaultProjectClient.create('Name', 'D', 'I', 'pen'))
      await ignore(() => defaultProjectClient.updateIcon('p1', 'pen'))
      await ignore(() => defaultProjectClient.rename('p1', 'N'))
      await ignore(() => defaultProjectClient.updateDescription('p1', 'D'))
      await ignore(() => defaultProjectClient.setArchived('p1', true))
      await ignore(() => defaultProjectClient.updateStyleOverride('p1', null))
      await ignore(() =>
        defaultProjectClient.updateStyleOverride('p1', { mode: 'pack', packId: 'x', snapshot: {} as never }),
      )
      await ignore(() => defaultProjectClient.deleteImpact('p1'))
      await ignore(() => defaultProjectClient.remove('p1'))
      await ignore(() => defaultProjectClient.updateInstructions('p1', 'I'))
      await ignore(() => defaultProjectClient.listInstructionRevisions('p1'))
      await ignore(() => defaultProjectClient.moveConversation('c1', null))
      await ignore(() => defaultProjectClient.listAssets('p1'))
      await ignore(() => defaultProjectClient.attachAsset('p1', 'a1'))
      await ignore(() => defaultProjectClient.attachAsset('p1', 'a1', 'D', SLICE, true))
      await ignore(() => defaultProjectClient.detachAsset('p1', 'a1'))
      await ignore(() => defaultProjectClient.setAssetSelected('p1', 'a1', true))
      await ignore(() => defaultProjectClient.setAssetSelected('p1', 'a1', false, SLICE))

      const byName = (name: string) => calls.filter(([n]) => n === name).map(([, args]) => args)
      expect(byName('list')).toEqual([[false], [true]])
      expect(byName('get')).toEqual([['p1']])
      expect(byName('create')).toEqual([
        ['Name', null, null, null],
        ['Name', 'D', 'I', 'pen'],
      ])
      expect(byName('updateIcon')).toEqual([['p1', 'pen']])
      expect(byName('rename')).toEqual([['p1', 'N']])
      expect(byName('updateDescription')).toEqual([['p1', 'D']])
      expect(byName('setArchived')).toEqual([['p1', true]])
      expect(byName('updateStyleOverride')[0]).toEqual(['p1', null])
      expect(byName('deleteImpact')).toEqual([['p1']])
      expect(byName('remove')).toEqual([['p1']])
      expect(byName('updateInstructions')).toEqual([['p1', 'I']])
      expect(byName('listInstructionRevisions')).toEqual([['p1']])
      expect(byName('moveConversation')).toEqual([['c1', null]])
      expect(byName('listAssets')).toEqual([['p1']])
      expect(byName('attachAsset')).toEqual([
        ['p1', 'a1', null, null, false],
        ['p1', 'a1', 'D', SLICE, true],
      ])
      expect(byName('detachAsset')).toEqual([['p1', 'a1']])
      expect(byName('setAssetSelected')).toEqual([
        ['p1', 'a1', true, null],
        ['p1', 'a1', false, SLICE],
      ])
    } finally {
      for (const spy of spies) spy.mockRestore()
    }
  })

  it('shortProjectId falls back to the first six characters for empty ids', () => {
    expect(shortProjectId('abcdefgh')).toBe('cdefgh')
    expect(shortProjectId('------')).toBe('------')
    expect(shortProjectId('')).toBe('')
  })
})

describe('icons and presets', () => {
  it('brand icons render with default and custom class names', () => {
    const { container: github } = render(<GithubIcon />)
    expect(github.querySelector('svg')?.getAttribute('class')).toBe('h-5 w-5')
    const { container: google } = render(<GoogleIcon className="custom" data-testid="g" />)
    expect(google.querySelector('svg')?.getAttribute('class')).toBe('custom')
    expect(google.querySelector('svg')?.getAttribute('data-testid')).toBe('g')
  })

  it('ProviderIcon resolves presets, protocols and fallback', () => {
    const presets = ['codex', 'openai-codex', 'openai', 'anthropic', 'gemini', 'deepseek', 'moonshot', 'zhipu', 'qwen', 'volcengine', 'openrouter', 'siliconflow', 'ollama', 'lmstudio']
    for (const presetId of presets) {
      const { container, unmount } = render(<ProviderIcon presetId={presetId} variant="color" size="sm" />)
      expect(container.querySelector('img')).not.toBeNull()
      unmount()
      const mono = render(<ProviderIcon presetId={presetId} variant="mono" />)
      expect(mono.container.querySelector('img')).not.toBeNull()
      mono.unmount()
    }
    for (const protocol of ['openai-responses', 'openai-chat', 'anthropic', 'gemini'] as const) {
      const { container, unmount } = render(<ProviderIcon protocol={protocol} />)
      expect(container.querySelector('img')).not.toBeNull()
      unmount()
    }
    const fallback = render(<ProviderIcon presetId="unknown" />)
    expect(fallback.container.querySelector('svg')).not.toBeNull()
    const noAsset = render(<ProviderIcon />)
    expect(noAsset.container.querySelector('svg')).not.toBeNull()
  })

  it('ModelIcon resolves model families, color/mono assets and fallback', () => {
    const ids = [
      'model-router/minimax/m1', 'codex-mini', 'gpt-5', 'claude-4', 'gemma-2', 'gemini-2.5', 'deepseek-v3', 'qwen-max',
      'minimax-m1', 'kimi-k2', 'glm-4', 'doubao-1.5', 'hunyuan-large', 'ernie-4', 'step-2',
      'yi-large', 'baichuan-3', 'spark-max', 'sensenova-v5', 'internlm2', 'skywork-13b',
      'mimo-7b', 'longcat-13b', 'grok-3', 'llama-3', 'mistral-7b', 'command-r', 'sonar-pro',
      'phi-4', 'nova-pro', 'jamba-1.5', 'flux-dev', 'totally-unknown-model',
    ]
    for (const remoteId of ids) {
      const { container, unmount } = render(<ModelIcon remoteId={remoteId} variant="color" size="md" />)
      const node = container.firstElementChild
      expect(node === null).toBe(false)
      unmount()
    }
    const explicit = render(<ModelIcon modelName="Claude Sonnet" presetId="anthropic" variant="mono" />)
    expect(explicit.container.querySelector('img')).not.toBeNull()
    const preset = render(<ModelIcon presetId="openai" />)
    expect(preset.container.querySelector('img')).not.toBeNull()
    const fallback = render(<ModelIcon remoteId="zzzz-unknown" />)
    expect(fallback.container.querySelector('svg')).not.toBeNull()
  })

  it('ProjectIcon renders every icon variant and default', () => {
    expect(PROJECT_ICON_OPTIONS.length).toBe(10)
    expect(PROJECT_TEMPLATES.length).toBeGreaterThanOrEqual(5)
    for (const name of [...PROJECT_ICON_OPTIONS.map((o) => o.id), undefined, 'missing']) {
      const { container, unmount } = render(<ProjectIcon name={name} className="icon" />)
      expect(container.querySelector('svg')).not.toBeNull()
      unmount()
    }
  })
})
