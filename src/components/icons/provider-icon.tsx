import { CpuIcon, SparkleIcon } from '@phosphor-icons/react'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { Protocol } from '@/lib/contract'

export interface ProviderIconProps {
  presetId?: string | null
  protocol?: Protocol
  size?: keyof typeof iconSize
  className?: string
}

export interface ModelIconProps {
  modelId?: string
  presetId?: string | null
  protocol?: Protocol
  size?: keyof typeof iconSize
  className?: string
}

export function ProviderIcon({ size = 'md', className }: ProviderIconProps) {
  return <SparkleIcon aria-hidden="true" className={cn(iconSize[size], 'shrink-0', className)} />
}

export function ModelIcon({ size = 'sm', className }: ModelIconProps) {
  return <CpuIcon aria-hidden="true" className={cn(iconSize[size], 'shrink-0', className)} />
}
