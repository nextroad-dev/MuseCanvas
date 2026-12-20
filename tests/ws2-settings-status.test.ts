import { describe, expect, it } from 'bun:test'
import type {
  McpServerInfo,
  SearchProviderInfo,
} from '@/lib/contract'
import {
  capabilitySourceLabel,
  capabilityStateLabel,
  deriveMcpOverviewStatus,
  deriveMcpServerStatus,
  deriveSearchProviderStatus,
  deriveWebSearchOverviewStatus,
  featureStateTone,
} from '@/features/settings/settings-status'

function makeSearchProvider(
  overrides: Partial<SearchProviderInfo> = {},
): SearchProviderInfo {
  return {
    id: 'sp1',
    kind: 'exa',
    name: 'Exa',
    revision: 1,
    hasKey: true,
    isDefault: false,
    lastTestAt: null,
    lastTestStatus: null,
    lastTestError: null,
    createdAt: 0,
    updatedAt: 0,
    ...overrides,
  }
}

const mcpServer: McpServerInfo = {
  config: {
    id: 'm1',
    name: 'Files',
    transport: 'stdio',
    enabled: true,
    command: 'files-mcp',
    args: [],
    workingDirectory: null,
    environmentVariables: [],
    url: null,
    allowPrivateNetwork: false,
  },
  connected: false,
  protocolVersion: null,
  tools: [],
  configuredCredentials: [],
  statusMessage: null,
}

describe('WS2 search provider status derivation', () => {
  it('flags missing key independently of last test result', () => {
    const missing = makeSearchProvider({ hasKey: false, lastTestStatus: 'ok' })
    const status = deriveSearchProviderStatus(missing)
    expect(status.text).toBe('缺少密钥')
    expect(status.tone).toBe('warning')
  })

  it('maps test result statuses to the correct tone', () => {
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'ok' })).tone).toBe('success')
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'authFailed' })).tone).toBe('danger')
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'rateLimited' })).tone).toBe('warning')
    expect(deriveSearchProviderStatus(makeSearchProvider({ lastTestStatus: 'error' })).tone).toBe('danger')
    expect(deriveSearchProviderStatus(makeSearchProvider({})).tone).toBe('neutral')
  })

  it('labels the default provider even without a test record', () => {
    const status = deriveSearchProviderStatus(makeSearchProvider({ isDefault: true }))
    expect(status.text).toBe('默认')
  })

  it('requires a configured provider, selected default, key, and tools for the model-assisted path', () => {
    const sp = makeSearchProvider({ id: 'sp1', hasKey: true, isDefault: true })
    const prefs = {
      webSearchMode: 'model' as const,
      defaultSearchProviderId: 'sp1',
      toolsEnabled: false,
    }
    expect(deriveWebSearchOverviewStatus(prefs, [sp]).text).toBe('Exa · 需开启工具')
    expect(
      deriveWebSearchOverviewStatus({ ...prefs, toolsEnabled: true }, [sp]).tone,
    ).toBe('success')
  })
})

describe('WS2 MCP status derivation', () => {
  it('treats a connected server with no allowed tools as not enabled', () => {
    const connected: McpServerInfo = {
      ...mcpServer,
      connected: true,
      tools: [
        {
          name: 'read',
          title: 'Read',
          description: '',
          registryName: 'mcp.m1.read',
          supported: true,
          unsupportedReason: null,
        },
      ],
    }
    expect(deriveMcpServerStatus(connected, []).text).toBe('已连接 · 未启用工具')
    expect(deriveMcpServerStatus(connected, ['mcp.m1.read']).text).toBe('已连接 · 1/1')
  })

  it('overview reports success only when a connected server exposes an allowed tool', () => {
    const connected: McpServerInfo = {
      ...mcpServer,
      connected: true,
      tools: [
        {
          name: 'read',
          title: 'Read',
          description: '',
          registryName: 'mcp.m1.read',
          supported: true,
          unsupportedReason: null,
        },
      ],
    }
    const prefs = { toolsEnabled: true, allowedTools: ['mcp.m1.read'] }
    expect(deriveMcpOverviewStatus([connected], prefs).tone).toBe('success')
    expect(deriveMcpOverviewStatus([connected], { ...prefs, allowedTools: [] }).text).toBe('未启用工具')
  })
})

describe('WS2 generic capability helpers', () => {
  it('maps feature states to tones without dropping disabled/unsupported states', () => {
    expect(featureStateTone('available')).toBe('success')
    expect(featureStateTone('manualOnly')).toBe('info')
    expect(featureStateTone('disabled')).toBe('neutral')
    expect(featureStateTone('unsupported')).toBe('neutral')
    expect(featureStateTone('needsSetup')).toBe('warning')
  })

  it('labels capability sources and states consistently', () => {
    expect(capabilitySourceLabel('officialRule')).toBe('官方规则')
    expect(capabilitySourceLabel('thirdPartyCatalog')).toBe('模型能力库')
    expect(capabilitySourceLabel('protocolDefault')).toBe('协议默认')
    expect(capabilityStateLabel('supported')).toBe('已支持')
    expect(capabilityStateLabel('unknown')).toBe('未知')
    expect(capabilityStateLabel('unsupported')).toBe('不支持')
  })
})
