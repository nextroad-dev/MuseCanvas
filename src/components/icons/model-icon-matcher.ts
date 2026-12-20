/**
 * Pure keyword matching & fallback resolution for model icons.
 * Kept free of React / asset imports so it can be unit-tested directly.
 */

export type ModelIconKey =
  | 'codex'
  | 'openai'
  | 'claude'
  | 'gemma'
  | 'gemini'
  | 'deepseek'
  | 'qwen'
  | 'minimax'
  | 'kimi'
  | 'chatglm'
  | 'doubao'
  | 'hunyuan'
  | 'wenxin'
  | 'stepfun'
  | 'yi'
  | 'baichuan'
  | 'spark'
  | 'sensenova'
  | 'internlm'
  | 'skywork'
  | 'xiaomimimo'
  | 'longcat'
  | 'grok'
  | 'meta'
  | 'mistral'
  | 'cohere'
  | 'perplexity'
  | 'microsoft'
  | 'nvidia'
  | 'nova'
  | 'ai21'
  | 'flux'

/**
 * Single-vendor official presets that may safely act as a fallback when a
 * newly released model ID is not yet listed in MODEL_KEYWORD_RULES.
 * Aggregators (openrouter, siliconflow), local runners (ollama, lmstudio),
 * and custom OpenAI-compatible gateways are intentionally excluded so unknown
 * models fall back to a neutral icon instead of an OpenAI / gateway logo.
 */
export const OFFICIAL_PRESET_MODEL_FALLBACK: Readonly<Record<string, ModelIconKey>> = {
  codex: 'codex',
  'openai-codex': 'codex',
  openai: 'openai',
  anthropic: 'claude',
  gemini: 'gemini',
  deepseek: 'deepseek',
  moonshot: 'kimi',
  zhipu: 'chatglm',
  qwen: 'qwen',
  volcengine: 'doubao',
}

interface ModelKeywordRule {
  key: ModelIconKey
  match: RegExp
}

// Order matters: more specific sub-brands (codex, gemma, kimi, nemotron) come
// before broader parent names (openai, gemini, meta).
const MODEL_KEYWORD_RULES: readonly ModelKeywordRule[] = [
  { key: 'codex', match: /(?:^|[-_.:/\s])codex(?:$|[-_.:/\s])/i },
  {
    key: 'openai',
    match: /^(?:gpt(?:[-_.\d]|$)|chatgpt|o[134](?:$|[-_.])|dall-e|whisper|tts-\d|text-embedding|omni-moderation|openai)|(?:^|[-_.:/\s])(?:gpt(?:[-_.\d]|$)|chatgpt|dall-e|whisper|tts-\d|text-embedding|omni-moderation|openai)/i,
  },
  { key: 'claude', match: /(?:^|[-_.:/\s])(?:claude|anthropic)/i },
  { key: 'gemma', match: /(?:^|[-_.:/\s])gemma/i },
  { key: 'gemini', match: /(?:^|[-_.:/\s])(?:gemini|imagen|veo)/i },
  { key: 'deepseek', match: /(?:^|[-_.:/\s])deepseek|深度求索/i },
  { key: 'qwen', match: /(?:^|[-_.:/\s])(?:qwen|qwq|qvq|wanx|wan\d)|千问|通义/i },
  { key: 'minimax', match: /(?:^|[-_.:/\s])(?:minimax|abab\d)|海螺/i },
  { key: 'kimi', match: /(?:^|[-_.:/\s])(?:kimi|moonshot)/i },
  { key: 'chatglm', match: /(?:^|[-_.:/\s])(?:chatglm|glm(?:[-_.\d]|$)|codegeex|cogview|cogvideo|zhipu|bigmodel)|智谱/i },
  { key: 'doubao', match: /(?:^|[-_.:/\s])(?:doubao|seed(?:[-_.\d]|$)|skylark|bytedance)|豆包/i },
  { key: 'hunyuan', match: /(?:^|[-_.:/\s])hunyuan|混元/i },
  { key: 'wenxin', match: /(?:^|[-_.:/\s])(?:ernie|wenxin|qianfan)|文心/i },
  { key: 'stepfun', match: /(?:^|[-_.:/\s])(?:stepfun|step-\d|step\d)|阶跃/i },
  { key: 'yi', match: /(?:^|[-_.:/\s])(?:yi-(?:large|medium|spark|vision|lightning|vl|coder|1\.5|34b|6b|9b)|01-ai)/i },
  { key: 'baichuan', match: /(?:^|[-_.:/\s])baichuan|百川/i },
  { key: 'spark', match: /(?:^|[-_.:/\s])(?:spark(?:[-_.\d]|$|desk|lite|pro|max|ultra)|xinghuo|iflytek)|星火/i },
  { key: 'sensenova', match: /(?:^|[-_.:/\s])(?:sensenova|sensechat|sensetime)|日日新|商汤/i },
  { key: 'internlm', match: /(?:^|[-_.:/\s])(?:internlm|internvl)|书生/i },
  { key: 'skywork', match: /(?:^|[-_.:/\s])skywork|天工/i },
  { key: 'xiaomimimo', match: /(?:^|[-_.:/\s])(?:mimo|xiaomimimo)/i },
  { key: 'longcat', match: /(?:^|[-_.:/\s])longcat/i },
  { key: 'grok', match: /(?:^|[-_.:/\s])(?:grok|x-?ai)/i },
  { key: 'nvidia', match: /(?:^|[-_.:/\s])(?:nemotron|nvidia)/i },
  { key: 'meta', match: /(?:^|[-_.:/\s])(?:meta-llama|llama|codellama)/i },
  {
    key: 'mistral',
    match: /(?:^|[-_.:/\s])(?:mistral|mixtral|codestral|pixtral|ministral|magistral|devstral|mathstral)/i,
  },
  { key: 'cohere', match: /(?:^|[-_.:/\s])(?:cohere|c4ai-command|command-(?:r|a|light|nightly)|aya-)/i },
  { key: 'perplexity', match: /(?:^|[-_.:/\s])(?:perplexity|pplx|sonar)/i },
  { key: 'microsoft', match: /(?:^|[-_.:/\s])(?:phi-?\d|mai-\d|wizardlm)/i },
  { key: 'nova', match: /(?:^|[-_.:/\s])(?:nova-(?:pro|lite|micro|premier|canvas|reel)|amazon\.nova|titan-)/i },
  { key: 'ai21', match: /(?:^|[-_.:/\s])(?:jamba|ai21)/i },
  { key: 'flux', match: /(?:^|[-_.:/\s])(?:flux|black-forest-labs)/i },
]

function matchCandidate(text: string): ModelIconKey | undefined {
  const trimmed = text.trim()
  if (!trimmed) return undefined
  for (const rule of MODEL_KEYWORD_RULES) {
    if (rule.match.test(trimmed)) return rule.key
  }
  return undefined
}

/**
 * Resolve a model icon key from `remoteId` and optional display `modelName`.
 * Splits multi-segment gateway paths (e.g. `Pro/deepseek-ai/DeepSeek-V3`) and
 * matches from the leaf model segment outward so the model itself takes
 * precedence over upstream org/platform prefixes.
 */
export function matchModelIconKey(remoteId?: string, modelName?: string): ModelIconKey | undefined {
  if (remoteId) {
    const segments = remoteId
      .split('/')
      .map((s) => s.trim())
      .filter(Boolean)

    // 1. Check leaf segment first (strip Ollama-style `:tag` if present).
    if (segments.length > 0) {
      const leaf = segments[segments.length - 1]
      const leafMatch = matchCandidate(leaf) ?? matchCandidate(leaf.split(':')[0])
      if (leafMatch) return leafMatch
    }

    // 2. Check preceding path segments from nearest to outermost (e.g. `minimax/m1`).
    for (let i = segments.length - 2; i >= 0; i--) {
      const segMatch = matchCandidate(segments[i])
      if (segMatch) return segMatch
    }

    // 3. Fallback to full raw string in case a pattern spans delimiters.
    const fullMatch = matchCandidate(remoteId)
    if (fullMatch) return fullMatch
  }

  // 4. Match against user-visible display name (e.g. Volcengine `ep-xxx` named "豆包 Pro").
  if (modelName) {
    const nameMatch = matchCandidate(modelName)
    if (nameMatch) return nameMatch
  }

  return undefined
}

/**
 * Resolve the effective model icon key with official-preset fallback.
 * Returns `undefined` for unrecognized models on custom / aggregator providers
 * so callers render a neutral icon instead of an OpenAI default.
 */
export function resolveModelIconKey(
  remoteId?: string,
  modelName?: string,
  presetId?: string | null,
): ModelIconKey | undefined {
  const matched = matchModelIconKey(remoteId, modelName)
  if (matched) return matched
  if (presetId && OFFICIAL_PRESET_MODEL_FALLBACK[presetId]) {
    return OFFICIAL_PRESET_MODEL_FALLBACK[presetId]
  }
  return undefined
}
