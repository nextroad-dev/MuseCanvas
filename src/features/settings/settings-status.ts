/**
 * Pure status derivation helpers shared across Settings pages and unit tests.
 * Keeps copy concise and state distinctions accurate without mutating backend semantics.
 */

import type {
  CapabilitySource,
  CapabilityState,
  FeatureState,
  FetchCostTier,
  FetchOverview,
  FetchProviderInfo,
  McpServerInfo,
  RuntimePreferences,
  SearchProviderInfo,
} from '@/lib/contract'

export type StatusTone = 'success' | 'warning' | 'danger' | 'neutral' | 'info'

export interface DerivedStatus {
  text: string
  tone: StatusTone
}

export function capabilityStateLabel(state: CapabilityState): string {
  switch (state) {
    case 'supported':
      return '已支持'
    case 'unsupported':
      return '不支持'
    case 'unknown':
      return '未知'
  }
}

export function capabilitySourceLabel(source: CapabilitySource): string {
  switch (source) {
    case 'officialRule':
      return '官方规则'
    case 'providerMetadata':
      return '厂商接口'
    case 'thirdPartyCatalog':
      return '模型能力库'
    case 'protocolDefault':
      return '协议默认'
    case 'unknown':
      return '未知'
  }
}

export function featureStateTone(state: FeatureState): StatusTone {
  switch (state) {
    case 'available':
      return 'success'
    case 'manualOnly':
      return 'info'
    case 'disabled':
    case 'unsupported':
      return 'neutral'
    case 'needsSetup':
    case 'disconnected':
    case 'noEnabledTools':
      return 'warning'
  }
}

export function deriveWebSearchOverviewStatus(
  preferences: Pick<RuntimePreferences, 'webSearchMode' | 'defaultSearchProviderId' | 'toolsEnabled'>,
  searchProviders: SearchProviderInfo[],
): DerivedStatus {
  if (preferences.webSearchMode === 'off') return { text: '已关闭', tone: 'neutral' }
  if (searchProviders.length === 0) return { text: '未配置', tone: 'warning' }
  const chosen = searchProviders.find((sp) => sp.id === preferences.defaultSearchProviderId)
  if (!chosen) return { text: '未选默认', tone: 'warning' }
  if (!chosen.hasKey) return { text: `${chosen.name} · 缺少密钥`, tone: 'warning' }
  if (preferences.webSearchMode === 'model' && !preferences.toolsEnabled) {
    return { text: `${chosen.name} · 需开启工具`, tone: 'warning' }
  }
  return { text: chosen.name, tone: 'success' }
}

export function deriveSearchProviderStatus(sp: SearchProviderInfo): DerivedStatus {
  if (!sp.hasKey) return { text: '缺少密钥', tone: 'warning' }
  switch (sp.lastTestStatus) {
    case 'ok':
      return { text: sp.isDefault ? '默认 · 可用' : '可用', tone: 'success' }
    case 'authFailed':
      return { text: '认证失败', tone: 'danger' }
    case 'rateLimited':
      return { text: '已限流', tone: 'warning' }
    case 'error':
      return { text: '连接失败', tone: 'danger' }
    default:
      return { text: sp.isDefault ? '默认' : '已配置', tone: 'neutral' }
  }
}

export function fetchCostTierLabel(tier: FetchCostTier): string {
  switch (tier) {
    case 'freeLocal':
      return '免费 · 本地'
    case 'freeRemote':
      return '免费 · 云端限额'
    case 'reusedQuota':
      return '复用额度'
    case 'paidApi':
      return '独立付费'
  }
}

export function fetchCostTierVariant(tier: FetchCostTier): 'success' | 'info' | 'warning' | 'neutral' {
  switch (tier) {
    case 'freeLocal':
      return 'success'
    case 'freeRemote':
      return 'info'
    case 'reusedQuota':
      return 'warning'
    case 'paidApi':
      return 'neutral'
  }
}

export function deriveWebFetchOverviewStatus(overview: FetchOverview | null): DerivedStatus {
  if (!overview) return { text: '本地优先', tone: 'neutral' }
  const enabledSteps = overview.config.steps.filter((s) => s.enabled)
  if (enabledSteps.length === 0) return { text: '已全部停用', tone: 'warning' }
  if (overview.config.paidFallbackPolicy === 'localOnly') {
    return { text: '仅免费本地', tone: 'neutral' }
  }
  const hasRemote = enabledSteps.some(
    (s) => s.target.kind !== 'localHttp' && s.target.kind !== 'localBrowser',
  )
  if (!hasRemote) return { text: '本地优先', tone: 'success' }
  return { text: `已启用 ${enabledSteps.length} 个源`, tone: 'success' }
}

export function deriveToolProvidersOverviewStatus(
  searchProviders: SearchProviderInfo[],
  overview: FetchOverview | null,
): DerivedStatus {
  const modelCount = overview?.modelCandidates.length ?? 0
  const fetchCount = overview?.fetchProviders.length ?? 0
  const total = modelCount + searchProviders.length + fetchCount
  if (total === 0) return { text: '未配置', tone: 'neutral' }
  return { text: `已配置 ${total} 项`, tone: 'success' }
}

export function deriveFetchProviderStatus(fp: FetchProviderInfo): DerivedStatus {
  if (!fp.hasKey && !fp.authOptional) return { text: '缺少密钥', tone: 'warning' }
  switch (fp.lastTestStatus) {
    case 'ok':
      return { text: '可用', tone: 'success' }
    case 'authFailed':
      return { text: '认证失败', tone: 'danger' }
    case 'rateLimited':
      return { text: '已限流', tone: 'warning' }
    case 'error':
      return { text: '连接失败', tone: 'danger' }
    default:
      return { text: fp.hasKey ? '已配置' : '无密钥模式', tone: 'neutral' }
  }
}

export function deriveMcpOverviewStatus(
  servers: McpServerInfo[],
  preferences: Pick<RuntimePreferences, 'toolsEnabled' | 'allowedTools'>,
): DerivedStatus {
  if (servers.length === 0) return { text: '未配置', tone: 'neutral' }
  const enabledServers = servers.filter((s) => s.config.enabled)
  if (enabledServers.length === 0) return { text: '已关闭', tone: 'neutral' }
  const connected = enabledServers.filter((s) => s.connected)
  if (connected.length === 0) return { text: '未连接', tone: 'warning' }
  const allowedCount = connected.reduce(
    (sum, s) => sum + s.tools.filter((t) => t.registryName && preferences.allowedTools.includes(t.registryName)).length,
    0,
  )
  if (allowedCount === 0) return { text: '未启用工具', tone: 'warning' }
  return { text: `已连接 · ${connected.length} 个`, tone: 'success' }
}

export function deriveMcpServerStatus(
  server: McpServerInfo,
  allowedTools: readonly string[],
): DerivedStatus {
  if (!server.config.enabled) return { text: '已关闭', tone: 'neutral' }
  if (!server.connected) return { text: '未连接', tone: 'neutral' }
  if (server.tools.length === 0) return { text: '已连接', tone: 'success' }
  const allowedCount = server.tools.filter((t) => t.registryName && allowedTools.includes(t.registryName)).length
  if (allowedCount === 0) return { text: '已连接 · 未启用工具', tone: 'warning' }
  return { text: `已连接 · ${allowedCount}/${server.tools.length}`, tone: 'success' }
}
