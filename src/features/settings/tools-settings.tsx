import { GlobeIcon, PlugIcon } from '@/components/icons/muse'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { McpServerInfo, SearchProviderInfo } from '@/lib/contract'
import { useStore } from '@/state/store'
import { SettingsDrillRow } from './settings-drill-row'
import { deriveMcpOverviewStatus, deriveWebSearchOverviewStatus } from './settings-status'

export function ToolsOverview({
  mcpServers,
  searchProviders,
  onOpenWebSearch,
  onOpenMcp,
}: {
  mcpServers: McpServerInfo[]
  searchProviders: SearchProviderInfo[]
  onOpenWebSearch: () => void
  onOpenMcp: () => void
}) {
  const preferences = useStore((s) => s.preferences)
  const searchStatus = deriveWebSearchOverviewStatus(preferences, searchProviders)
  const mcpStatus = deriveMcpOverviewStatus(mcpServers, preferences)

  return (
    <section aria-label="工具与连接" className="settings-card flex flex-col">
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
        data-focus-key="tools:mcp"
        title="MCP 服务"
        icon={<PlugIcon className={iconSize.sm} aria-hidden="true" />}
        status={
          <span
            className={cn(
              searchStatus.tone === 'neutral' ? '' : '',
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
