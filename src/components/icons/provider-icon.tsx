/**
 * Curated provider & model icons.
 *
 * Model icons are stored locally under `src/assets/models/` (sourced unmodified
 * from `@lobehub/icons-static-svg`, MIT License; see `src/assets/models/ATTRIBUTION.md`).
 * Provider-only icons are selectively imported from `@lobehub/icons-static-svg`
 * so Vite tree-shakes unused icons and never bundles the full icon catalog.
 */
import { CubeIcon, SparkleIcon } from '@phosphor-icons/react'
import anthropicMono from '@lobehub/icons-static-svg/icons/anthropic.svg'
import lmstudioMono from '@lobehub/icons-static-svg/icons/lmstudio.svg'
import moonshotMono from '@lobehub/icons-static-svg/icons/moonshot.svg'
import ollamaMono from '@lobehub/icons-static-svg/icons/ollama.svg'
import openrouterColor from '@lobehub/icons-static-svg/icons/openrouter-color.svg'
import openrouterMono from '@lobehub/icons-static-svg/icons/openrouter.svg'
import siliconcloudColor from '@lobehub/icons-static-svg/icons/siliconcloud-color.svg'
import siliconcloudMono from '@lobehub/icons-static-svg/icons/siliconcloud.svg'
import volcengineColor from '@lobehub/icons-static-svg/icons/volcengine-color.svg'
import volcengineMono from '@lobehub/icons-static-svg/icons/volcengine.svg'
import zhipuColor from '@lobehub/icons-static-svg/icons/zhipu-color.svg'
import zhipuMono from '@lobehub/icons-static-svg/icons/zhipu.svg'

import ai21Mono from '@/assets/models/ai21.svg'
import baichuanColor from '@/assets/models/baichuan-color.svg'
import baichuanMono from '@/assets/models/baichuan.svg'
import chatglmColor from '@/assets/models/chatglm-color.svg'
import chatglmMono from '@/assets/models/chatglm.svg'
import claudeColor from '@/assets/models/claude-color.svg'
import claudeMono from '@/assets/models/claude.svg'
import codexColor from '@/assets/models/codex-color.svg'
import codexMono from '@/assets/models/codex.svg'
import cohereColor from '@/assets/models/cohere-color.svg'
import cohereMono from '@/assets/models/cohere.svg'
import deepseekColor from '@/assets/models/deepseek-color.svg'
import deepseekMono from '@/assets/models/deepseek.svg'
import doubaoColor from '@/assets/models/doubao-color.svg'
import doubaoMono from '@/assets/models/doubao.svg'
import fluxMono from '@/assets/models/flux.svg'
import geminiColor from '@/assets/models/gemini-color.svg'
import geminiMono from '@/assets/models/gemini.svg'
import gemmaColor from '@/assets/models/gemma-color.svg'
import gemmaMono from '@/assets/models/gemma.svg'
import grokMono from '@/assets/models/grok.svg'
import hunyuanColor from '@/assets/models/hunyuan-color.svg'
import hunyuanMono from '@/assets/models/hunyuan.svg'
import internlmColor from '@/assets/models/internlm-color.svg'
import internlmMono from '@/assets/models/internlm.svg'
import kimiColor from '@/assets/models/kimi-color.svg'
import kimiMono from '@/assets/models/kimi.svg'
import longcatColor from '@/assets/models/longcat-color.svg'
import longcatMono from '@/assets/models/longcat.svg'
import metaColor from '@/assets/models/meta-color.svg'
import metaMono from '@/assets/models/meta.svg'
import microsoftColor from '@/assets/models/microsoft-color.svg'
import microsoftMono from '@/assets/models/microsoft.svg'
import minimaxColor from '@/assets/models/minimax-color.svg'
import minimaxMono from '@/assets/models/minimax.svg'
import mistralColor from '@/assets/models/mistral-color.svg'
import mistralMono from '@/assets/models/mistral.svg'
import novaColor from '@/assets/models/nova-color.svg'
import novaMono from '@/assets/models/nova.svg'
import nvidiaColor from '@/assets/models/nvidia-color.svg'
import nvidiaMono from '@/assets/models/nvidia.svg'
import openaiMono from '@/assets/models/openai.svg'
import perplexityColor from '@/assets/models/perplexity-color.svg'
import perplexityMono from '@/assets/models/perplexity.svg'
import qwenColor from '@/assets/models/qwen-color.svg'
import qwenMono from '@/assets/models/qwen.svg'
import sensenovaColor from '@/assets/models/sensenova-color.svg'
import sensenovaMono from '@/assets/models/sensenova.svg'
import skyworkColor from '@/assets/models/skywork-color.svg'
import skyworkMono from '@/assets/models/skywork.svg'
import sparkColor from '@/assets/models/spark-color.svg'
import sparkMono from '@/assets/models/spark.svg'
import stepfunColor from '@/assets/models/stepfun-color.svg'
import stepfunMono from '@/assets/models/stepfun.svg'
import wenxinColor from '@/assets/models/wenxin-color.svg'
import wenxinMono from '@/assets/models/wenxin.svg'
import xiaomimimoMono from '@/assets/models/xiaomimimo.svg'
import yiColor from '@/assets/models/yi-color.svg'
import yiMono from '@/assets/models/yi.svg'

import { iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import type { Protocol } from '@/lib/contract'
import { type ModelIconKey, resolveModelIconKey } from './model-icon-matcher'

interface SvgAsset {
  mono: string
  color?: string
}

const MODEL_ICON_ASSETS: Record<ModelIconKey, SvgAsset> = {
  codex: { mono: codexMono, color: codexColor },
  openai: { mono: openaiMono },
  claude: { mono: claudeMono, color: claudeColor },
  gemma: { mono: gemmaMono, color: gemmaColor },
  gemini: { mono: geminiMono, color: geminiColor },
  deepseek: { mono: deepseekMono, color: deepseekColor },
  qwen: { mono: qwenMono, color: qwenColor },
  minimax: { mono: minimaxMono, color: minimaxColor },
  kimi: { mono: kimiMono, color: kimiColor },
  chatglm: { mono: chatglmMono, color: chatglmColor },
  doubao: { mono: doubaoMono, color: doubaoColor },
  hunyuan: { mono: hunyuanMono, color: hunyuanColor },
  wenxin: { mono: wenxinMono, color: wenxinColor },
  stepfun: { mono: stepfunMono, color: stepfunColor },
  yi: { mono: yiMono, color: yiColor },
  baichuan: { mono: baichuanMono, color: baichuanColor },
  spark: { mono: sparkMono, color: sparkColor },
  sensenova: { mono: sensenovaMono, color: sensenovaColor },
  internlm: { mono: internlmMono, color: internlmColor },
  skywork: { mono: skyworkMono, color: skyworkColor },
  xiaomimimo: { mono: xiaomimimoMono },
  longcat: { mono: longcatMono, color: longcatColor },
  grok: { mono: grokMono },
  meta: { mono: metaMono, color: metaColor },
  mistral: { mono: mistralMono, color: mistralColor },
  cohere: { mono: cohereMono, color: cohereColor },
  perplexity: { mono: perplexityMono, color: perplexityColor },
  microsoft: { mono: microsoftMono, color: microsoftColor },
  nvidia: { mono: nvidiaMono, color: nvidiaColor },
  nova: { mono: novaMono, color: novaColor },
  ai21: { mono: ai21Mono },
  flux: { mono: fluxMono },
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

function resolveProviderAsset(presetId?: string | null, protocol?: Protocol): SvgAsset | undefined {
  if (presetId && PROVIDER_ICONS[presetId]) return PROVIDER_ICONS[presetId]
  if (protocol && PROTOCOL_ICONS[protocol]) return PROTOCOL_ICONS[protocol]
  return undefined
}

function resolveModelAsset(
  remoteId?: string,
  modelName?: string,
  presetId?: string | null,
): SvgAsset | undefined {
  const key = resolveModelIconKey(remoteId, modelName, presetId)
  return key ? MODEL_ICON_ASSETS[key] : undefined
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
  modelName?: string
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
  modelName,
  presetId,
  size = 'sm',
  variant = 'color',
  className,
}: ModelIconProps) {
  const asset = resolveModelAsset(remoteId, modelName, presetId)
  if (asset) return renderSvgAsset(asset, variant, size, className)
  return <CubeIcon aria-hidden="true" className={cn(iconSize[size], 'shrink-0', className)} />
}
