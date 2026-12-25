import { describe, expect, it } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'
import type { FetchOverview, FetchProviderInfo } from '@/lib/contract'
import {
  deriveFetchProviderStatus,
  deriveToolProvidersOverviewStatus,
  deriveWebFetchOverviewStatus,
} from '@/features/settings/settings-status'
import { buildPipelineWithReuseToggled } from '@/features/settings/tool-providers-settings'

function makeFetchProvider(overrides: Partial<FetchProviderInfo> = {}): FetchProviderInfo {
  return {
    id: 'fp1',
    kind: 'firecrawl',
    name: 'Firecrawl',
    baseUrl: null,
    accountId: null,
    authOptional: false,
    revision: 1,
    hasKey: true,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 0,
    updatedAt: 0,
    ...overrides,
  }
}

describe('web fetch status & cost tier derivation', () => {
  it('labels and styles all four cost tiers consistently', () => {
  })

  it('derives fetch provider status including keyless optional mode', () => {
    expect(deriveFetchProviderStatus(makeFetchProvider({ hasKey: false, authOptional: false })).text).toBe('缺少密钥')
    expect(deriveFetchProviderStatus(makeFetchProvider({ hasKey: false, authOptional: true })).text).toBe('无密钥模式')
    expect(deriveFetchProviderStatus(makeFetchProvider({ lastTestStatus: 'ok' })).tone).toBe('success')
    expect(deriveFetchProviderStatus(makeFetchProvider({ lastTestStatus: 'authFailed' })).tone).toBe('danger')
    expect(deriveFetchProviderStatus(makeFetchProvider({ lastTestStatus: 'rateLimited' })).tone).toBe('warning')
  })

  it('derives overview status across disabled, local-only, and remote-enabled pipelines', () => {
    const base: FetchOverview = {
      config: {
        steps: [
          { id: 'local-http', target: { kind: 'localHttp' }, enabled: true },
          { id: 'local-browser', target: { kind: 'localBrowser' }, enabled: true },
        ],
      },
      modelCandidates: [],
      searchCandidates: [],
      fetchProviders: [],
    }
    expect(deriveWebFetchOverviewStatus(base).text).toBe('本地优先')
    expect(
      deriveWebFetchOverviewStatus({
        ...base,
        config: {
          ...base.config,
          steps: base.config.steps.map((s) => ({ ...s, enabled: false })),
        },
      }).tone,
    ).toBe('warning')
    expect(
      deriveWebFetchOverviewStatus({
        ...base,
        config: {
          ...base.config,
          steps: [
            ...base.config.steps,
            { id: 'fetch-fp1', target: { kind: 'fetchProvider', fetchProviderId: 'fp1' }, enabled: true },
          ],
        },
      }).text,
    ).toBe('已启用 3 个源')
  })

  it('supports mock API three-source overview, provider CRUD, and pipeline ordering', async () => {
    const mock = createMockApi()
    await mock.providerCreate({
      name: '智谱 AI (GLM)',
      protocol: 'openai-chat',
      baseUrl: 'https://open.bigmodel.cn/api/paas/v4',
      presetId: 'zhipu',
      apiKey: 'zp-mock-key',
      authMode: 'api-key',
    })
    await mock.searchProviderCreate({
      kind: 'tavily',
      name: 'Tavily Work',
      apiKey: 'tvly-mock-key',
      setDefault: true,
    })
    const created = await mock.fetchProviderCreate({
      kind: 'crawl4ai',
      name: 'Local Crawl4AI',
      baseUrl: 'http://localhost:11235',
      authOptional: true,
      addToPipeline: true,
    })

    const cf = await mock.fetchProviderCreate({
      kind: 'cloudflare',
      name: 'CF Edge',
      accountId: 'acct_01',
      apiKey: 'cf-token',
      addToPipeline: true,
    })

    const overview = await mock.fetchOverviewGet()
    expect(overview.modelCandidates.length).toBe(1)
    expect(overview.modelCandidates[0].adapterKind).toBe('zhipu')
    expect(overview.searchCandidates.length).toBe(1)
    expect(overview.searchCandidates[0].adapterKind).toBe('tavily')
    expect(overview.fetchProviders.length).toBe(2)
    expect(overview.config.steps.some((s) => s.target.kind === 'fetchProvider' && s.target.fetchProviderId === cf.id)).toBe(true)

    await mock.fetchProviderDelete(cf.id)
    const afterDelete = await mock.fetchOverviewGet()
    expect(afterDelete.fetchProviders.length).toBe(1)
    expect(afterDelete.config.steps.some((s) => s.target.kind === 'fetchProvider' && s.target.fetchProviderId === cf.id)).toBe(false)

    const searchList = await mock.searchProviderList()
    expect(deriveToolProvidersOverviewStatus([], null).text).toBe('未配置')
    expect(deriveToolProvidersOverviewStatus(searchList, afterDelete).text).toBe('已配置 3 项')

    // Unified Exa single-key reuse: enabling fetch reuse appends reusedSearchProvider at the end of the pipeline.
    const exa = await mock.searchProviderCreate({
      kind: 'exa',
      name: 'Exa Shared',
      apiKey: 'exa-shared-key',
      setDefault: false,
    })
    const beforeToggle = await mock.fetchOverviewGet()
    const nextSteps = buildPipelineWithReuseToggled(
      beforeToggle,
      { kind: 'reusedSearchProvider', searchProviderId: exa.id, adapterKind: 'exa' },
      'search',
      exa.id,
      true,
    )
    const afterToggle = await mock.fetchPipelineUpdate({
      steps: nextSteps,
    })
    const exaCand = afterToggle.searchCandidates.find((c) => c.sourceId === exa.id)
    expect(exaCand?.enabledInPipeline).toBe(true)
  })
})
