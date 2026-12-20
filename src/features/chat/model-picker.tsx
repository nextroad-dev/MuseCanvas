import { useMemo } from 'react'
import { ModelIcon, ProviderIcon } from '@/components/icons/provider-icon'
import { Select, type SelectGroup } from '@/components/ui/select'
import type { Model, Provider } from '@/lib/contract'

const PROTOCOL_LABEL: Record<string, string> = {
  'openai-chat': 'OpenAI',
  'openai-responses': 'OpenAI',
  anthropic: 'Anthropic',
  gemini: 'Gemini',
}

interface ModelPickerProps {
  groups: { provider: Provider; models: Model[] }[]
  value: string | null
  onChange: (id: string) => void
}

/** Composer model menu, grouped by provider, built on the unified Select primitive. */
export function ModelPicker({ groups, value, onChange }: ModelPickerProps) {
  const selectGroups: SelectGroup<string>[] = useMemo(
    () =>
      groups.map(({ provider, models }) => {
        const protocolLabel = PROTOCOL_LABEL[provider.protocol] ?? provider.protocol
        const meta = provider.name.toLowerCase().includes(protocolLabel.toLowerCase()) ? undefined : protocolLabel
        return {
          id: provider.id,
          label: provider.name,
          meta,
          icon: <ProviderIcon presetId={provider.presetId} protocol={provider.protocol} size="xs" />,
          options: models.map((m) => ({
            value: m.id,
            label: m.name,
            secondary: m.name !== m.remoteId ? m.remoteId : undefined,
            icon: (
              <ModelIcon
                remoteId={m.remoteId}
                modelName={m.name}
                presetId={provider.presetId}
                protocol={provider.protocol}
                size="sm"
              />
            ),
          })),
        }
      }),
    [groups],
  )

  return (
    <Select
      aria-label="选择模型"
      value={value ?? ''}
      onChange={onChange}
      groups={selectGroups}
      placeholder="选择模型"
      emptyLabel="暂无可用模型"
      variant="ghost"
      placement="top"
      menuWidth="model"
      className="composer-ghost-control h-(--control-composer) max-w-full min-w-0 shrink overflow-hidden rounded-popover px-2 text-sm font-normal text-foreground"
    />
  )
}
