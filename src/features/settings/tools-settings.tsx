import { CloudArrowDownIcon, GlobeIcon, KeyIcon, PlugIcon } from '@/components/icons/muse'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { FetchOverview, McpServerInfo, SearchProviderInfo } from '@/lib/contract'
import { useStore } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import {
  deriveMcpOverviewStatus,
  deriveToolProvidersOverviewStatus,
  deriveWebFetchOverviewStatus,
  deriveWebSearchOverviewStatus,
} from './settings-status'

export function ToolsOverview({
  mcpServers,
  searchProviders,
  fetchOverview,
  onOpenToolProviders,
  onOpenWebSearch,
  onOpenWebFetch,
  onOpenMcp,
}: {
  mcpServers: McpServerInfo[]
  searchProviders: SearchProviderInfo[]
  fetchOverview: FetchOverview | null
  onOpenToolProviders: () => void
  onOpenWebSearch: () => void
  onOpenWebFetch: () => void
  onOpenMcp: () => void
}) {
  const preferences = useStore((s) => s.preferences)
  const providersStatus = deriveToolProvidersOverviewStatus(searchProviders, fetchOverview)
  const searchStatus = deriveWebSearchOverviewStatus(preferences, searchProviders)
  const fetchStatus = deriveWebFetchOverviewStatus(fetchOverview)
  const mcpStatus = deriveMcpOverviewStatus(mcpServers, preferences)

  return (
    <section aria-label="工具与连接" className="settings-card flex flex-col">
      <SettingsDrillRow
        data-focus-key="tools:providers"
        title="提供商配置"
        icon={<KeyIcon className={iconSize.sm} aria-hidden="true" />}
        status={
          <span
            className={cn(
              'inline-flex items-center gap-1.5 rounded-pill px-2 py-0.5 text-xs font-medium',
              providersStatus.tone === 'success' && 'bg-success-soft text-success',
              providersStatus.tone === 'warning' && 'bg-warning-soft text-warning',
              providersStatus.tone === 'danger' && 'bg-danger-soft text-danger',
              providersStatus.tone === 'neutral' && 'bg-tonal text-muted-foreground',
            )}
          >
            {providersStatus.text}
          </span>
        }
        onClick={onOpenToolProviders}
      />
      <SettingsDrillRow
        data-focus-key="tools:web-search"
        title="联网检索"
        icon={<GlobeIcon className={iconSize.sm} aria-hidden="true" />}
        status={
          <span
            className={cn(
              'inline-flex items-center gap-1.5 rounded-pill px-2 py-0.5 text-xs font-medium',
              searchStatus.tone === 'success' && 'bg-success-soft text-success',
              searchStatus.tone === 'warning' && 'bg-warning-soft text-warning',
              searchStatus.tone === 'danger' && 'bg-danger-soft text-danger',
              searchStatus.tone === 'neutral' && 'bg-tonal text-muted-foreground',
            )}
          >
            {searchStatus.tone === 'success' && (
              <span className="h-1.5 w-1.5 rounded-pill bg-accent" aria-hidden="true" />
            )}
            {searchStatus.text}
          </span>
        }
        onClick={onOpenWebSearch}
      />
      <SettingsDrillRow
        data-focus-key="tools:web-fetch"
        title="网页抓取"
        icon={<CloudArrowDownIcon className={iconSize.sm} aria-hidden="true" />}
        status={
          <span
            className={cn(
              'inline-flex items-center gap-1.5 rounded-pill px-2 py-0.5 text-xs font-medium',
              fetchStatus.tone === 'success' && 'bg-success-soft text-success',
              fetchStatus.tone === 'warning' && 'bg-warning-soft text-warning',
              fetchStatus.tone === 'danger' && 'bg-danger-soft text-danger',
              fetchStatus.tone === 'neutral' && 'bg-tonal text-muted-foreground',
            )}
          >
            {fetchStatus.text}
          </span>
        }
        onClick={onOpenWebFetch}
      />
      <SettingsDrillRow
        data-focus-key="tools:mcp"
        title="MCP 服务"
        icon={<PlugIcon className={iconSize.sm} aria-hidden="true" />}
        status={
          <span
            className={cn(
              mcpStatus.tone === 'success' && 'text-success',
              mcpStatus.tone === 'warning' && 'text-warning',
              mcpStatus.tone === 'danger' && 'text-danger',
            )}
          >
            {mcpStatus.text}
          </span>
        }
        onClick={onOpenMcp}
      />
    </section>
  )
}
