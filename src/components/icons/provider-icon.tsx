/**
 * Curated provider & model icons.
 *
 * Static SVGs are selectively imported from `@lobehub/icons-static-svg` (MIT License)
 * so Vite tree-shakes unused icons and never bundles the full icon catalog.
 *
 * Official asset override path: place custom `<id>.svg` overrides under
 * `src/assets/providers/` and wire them in `PROVIDER_ICONS` / `MODEL_ICONS` below.
 */
import { CubeIcon, SparkleIcon } from '@phosphor-icons/react'
import anthropicMono from '@lobehub/icons-static-svg/icons/anthropic.svg'
import chatglmColor from '@lobehub/icons-static-svg/icons/chatglm-color.svg'
import chatglmMono from '@lobehub/icons-static-svg/icons/chatglm.svg'
import claudeColor from '@lobehub/icons-static-svg/icons/claude-color.svg'
import claudeMono from '@lobehub/icons-static-svg/icons/claude.svg'
import codexColor from '@lobehub/icons-static-svg/icons/codex-color.svg'
import codexMono from '@lobehub/icons-static-svg/icons/codex.svg'
import deepseekColor from '@lobehub/icons-static-svg/icons/deepseek-color.svg'
import deepseekMono from '@lobehub/icons-static-svg/icons/deepseek.svg'
import doubaoColor from '@lobehub/icons-static-svg/icons/doubao-color.svg'
import doubaoMono from '@lobehub/icons-static-svg/icons/doubao.svg'
import geminiColor from '@lobehub/icons-static-svg/icons/gemini-color.svg'
import geminiMono from '@lobehub/icons-static-svg/icons/gemini.svg'
import kimiColor from '@lobehub/icons-static-svg/icons/kimi-color.svg'
import kimiMono from '@lobehub/icons-static-svg/icons/kimi.svg'
import lmstudioMono from '@lobehub/icons-static-svg/icons/lmstudio.svg'
import moonshotMono from '@lobehub/icons-static-svg/icons/moonshot.svg'
import ollamaMono from '@lobehub/icons-static-svg/icons/ollama.svg'
import openaiMono from '@lobehub/icons-static-svg/icons/openai.svg'
import openrouterColor from '@lobehub/icons-static-svg/icons/openrouter-color.svg'
import openrouterMono from '@lobehub/icons-static-svg/icons/openrouter.svg'
import qwenColor from '@lobehub/icons-static-svg/icons/qwen-color.svg'
import qwenMono from '@lobehub/icons-static-svg/icons/qwen.svg'
import siliconcloudColor from '@lobehub/icons-static-svg/icons/siliconcloud-color.svg'
import siliconcloudMono from '@lobehub/icons-static-svg/icons/siliconcloud.svg'
import volcengineColor from '@lobehub/icons-static-svg/icons/volcengine-color.svg'
import volcengineMono from '@lobehub/icons-static-svg/icons/volcengine.svg'
import zhipuColor from '@lobehub/icons-static-svg/icons/zhipu-color.svg'
import zhipuMono from '@lobehub/icons-static-svg/icons/zhipu.svg'
import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { Protocol } from '@/lib/contract'

interface SvgAsset {
  mono: string
  color?: string
}

const PROVIDER_ICONS: Record<string, SvgAsset> = {
  codex: { mono: codexMono, color: codexColor },
  'openai-codex': { mono: codexMono, color: codexColor },
  openai: { mono: openaiMono },
  anthropic: { mono: anthropicMono, color: claudeColor },
  gemini: { mono: geminiMono, color: geminiColor },
  deepseek: { mono: deepseekMono, color: deepseekColor },
  moonshot: { mono: moonshotMono, color: kimiColor },
  zhipu: { mono: zhipuMono, color: zhipuColor },
  qwen: { mono: qwenMono, color: qwenColor },
  volcengine: { mono: volcengineMono, color: volcengineColor },
  openrouter: { mono: openrouterMono, color: openrouterColor },
  siliconflow: { mono: siliconcloudMono, color: siliconcloudColor },
  ollama: { mono: ollamaMono },
  lmstudio: { mono: lmstudioMono },
}

const PROTOCOL_ICONS: Partial<Record<Protocol, SvgAsset>> = {
  'openai-responses': { mono: openaiMono },
  'openai-chat': { mono: openaiMono },
  anthropic: { mono: anthropicMono, color: claudeColor },
  gemini: { mono: geminiMono, color: geminiColor },
}

const MODEL_MATCHERS: readonly { match: RegExp; asset: SvgAsset }[] = [
  { match: /codex/i, asset: { mono: codexMono, color: codexColor } },
  { match: /^(?:gpt-|o1\b|o3\b|o4\b|chatgpt-)/i, asset: { mono: openaiMono } },
  { match: /^claude/i, asset: { mono: claudeMono, color: claudeColor } },
  { match: /^gemini/i, asset: { mono: geminiMono, color: geminiColor } },
  { match: /^deepseek/i, asset: { mono: deepseekMono, color: deepseekColor } },
  { match: /^(?:kimi|moonshot)/i, asset: { mono: kimiMono, color: kimiColor } },
  { match: /^(?:glm|chatglm)/i, asset: { mono: chatglmMono, color: chatglmColor } },
  { match: /^(?:qwen|qwq)/i, asset: { mono: qwenMono, color: qwenColor } },
  { match: /^doubao/i, asset: { mono: doubaoMono, color: doubaoColor } },
]

function resolveProviderAsset(presetId?: string | null, protocol?: Protocol): SvgAsset | undefined {
  if (presetId && PROVIDER_ICONS[presetId]) return PROVIDER_ICONS[presetId]
  if (protocol && PROTOCOL_ICONS[protocol]) return PROTOCOL_ICONS[protocol]
  return undefined
}

function resolveModelAsset(remoteId?: string, presetId?: string | null, protocol?: Protocol): SvgAsset | undefined {
  if (remoteId) {
    // Strip provider prefix in aggregated gateways like `anthropic/claude-3.5-sonnet`
    const normalized = remoteId.includes('/') ? remoteId.slice(remoteId.indexOf('/') + 1) : remoteId
    for (const entry of MODEL_MATCHERS) {
      if (entry.match.test(normalized) || entry.match.test(remoteId)) return entry.asset
    }
  }
  return resolveProviderAsset(presetId, protocol)
}

function renderSvgAsset(
  asset: SvgAsset,
  variant: 'color' | 'mono',
  size: keyof typeof iconSize,
  className?: string,
) {
  const useMono = variant === 'mono' || !asset.color
  const src = useMono ? asset.mono : asset.color!
  return (
    <img
      src={src}
      alt=""
      aria-hidden="true"
      draggable={false}
      className={cn(iconSize[size], 'shrink-0 object-contain select-none', useMono && 'dark:invert', className)}
    />
  )
}

export interface ProviderIconProps {
  presetId?: string | null
  protocol?: Protocol
  size?: keyof typeof iconSize
  variant?: 'color' | 'mono'
  className?: string
}

export interface ModelIconProps {
  remoteId?: string
  presetId?: string | null
  protocol?: Protocol
  size?: keyof typeof iconSize
  variant?: 'color' | 'mono'
  className?: string
}

export function ProviderIcon({
  presetId,
  protocol,
  size = 'md',
  variant = 'color',
  className,
}: ProviderIconProps) {
  const asset = resolveProviderAsset(presetId, protocol)
  if (asset) return renderSvgAsset(asset, variant, size, className)
  return <SparkleIcon aria-hidden="true" className={cn(iconSize[size], 'shrink-0', className)} />
}

export function ModelIcon({
  remoteId,
  presetId,
  protocol,
  size = 'sm',
  variant = 'color',
  className,
}: ModelIconProps) {
  const asset = resolveModelAsset(remoteId, presetId, protocol)
  if (asset) return renderSvgAsset(asset, variant, size, className)
  return <CubeIcon aria-hidden="true" className={cn(iconSize[size], 'shrink-0', className)} />
}
