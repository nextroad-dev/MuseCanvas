import type { AuthMode, Protocol, RemoteModel } from './contract'

export interface ProviderPreset {
  id: string
  name: string
  protocol: Protocol
  baseUrl: string
  authMode: AuthMode
  description: string
  keyHint?: string
  defaultModels?: readonly RemoteModel[]
}

export const CODEX_DEFAULT_MODELS: readonly RemoteModel[] = [
  { remoteId: 'gpt-5.4', name: 'GPT-5.4' },
  { remoteId: 'gpt-5.3-codex', name: 'GPT-5.3 Codex' },
  { remoteId: 'gpt-5.2-codex', name: 'GPT-5.2 Codex' },
  { remoteId: 'gpt-5.1-codex-mini', name: 'GPT-5.1 Codex mini' },
]

export const PROVIDER_PRESETS: readonly ProviderPreset[] = [
  {
    id: 'codex',
    name: 'ChatGPT / Codex',
    protocol: 'openai-responses',
    baseUrl: 'https://chatgpt.com/backend-api/codex',
    authMode: 'codex-oauth',
    description: '使用 ChatGPT Plus / Pro / Team 订阅登录（OAuth PKCE）',
    defaultModels: CODEX_DEFAULT_MODELS,
  },
  {
    id: 'openai',
    name: 'OpenAI',
    protocol: 'openai-responses',
    baseUrl: 'https://api.openai.com/v1',
    authMode: 'api-key',
    description: 'OpenAI 官方 Responses / Chat API',
    keyHint: 'sk-...',
  },
  {
    id: 'anthropic',
    name: 'Anthropic',
    protocol: 'anthropic',
    baseUrl: 'https://api.anthropic.com/v1',
    authMode: 'api-key',
    description: 'Claude 系列模型',
    keyHint: 'sk-ant-...',
  },
  {
    id: 'gemini',
    name: 'Google Gemini',
    protocol: 'gemini',
    baseUrl: 'https://generativelanguage.googleapis.com/v1beta',
    authMode: 'api-key',
    description: 'Google Gemini 原生 generateContent / streaming 接口',
    keyHint: 'AIza...',
  },
  {
    id: 'deepseek',
    name: 'DeepSeek',
    protocol: 'openai-chat',
    baseUrl: 'https://api.deepseek.com/v1',
    authMode: 'api-key',
    description: 'DeepSeek V3 / R1',
    keyHint: 'sk-...',
  },
  {
    id: 'moonshot',
    name: 'Moonshot (Kimi)',
    protocol: 'openai-chat',
    baseUrl: 'https://api.moonshot.cn/v1',
    authMode: 'api-key',
    description: 'Kimi / Moonshot AI',
    keyHint: 'sk-...',
  },
  {
    id: 'zhipu',
    name: '智谱 AI (GLM)',
    protocol: 'openai-chat',
    baseUrl: 'https://open.bigmodel.cn/api/paas/v4',
    authMode: 'api-key',
    description: '智谱 GLM 系列',
  },
  {
    id: 'qwen',
    name: '通义千问 (DashScope)',
    protocol: 'openai-chat',
    baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1',
    authMode: 'api-key',
    description: '阿里云百炼 OpenAI 兼容接口',
    keyHint: 'sk-...',
  },
  {
    id: 'volcengine',
    name: '火山方舟 (Doubao)',
    protocol: 'openai-chat',
    baseUrl: 'https://ark.cn-beijing.volces.com/api/v3',
    authMode: 'api-key',
    description: '字节跳动火山引擎方舟平台',
  },
  {
    id: 'openrouter',
    name: 'OpenRouter',
    protocol: 'openai-chat',
    baseUrl: 'https://openrouter.ai/api/v1',
    authMode: 'api-key',
    description: '多模型聚合网关',
    keyHint: 'sk-or-...',
  },
  {
    id: 'siliconflow',
    name: 'SiliconFlow',
    protocol: 'openai-chat',
    baseUrl: 'https://api.siliconflow.cn/v1',
    authMode: 'api-key',
    description: '硅基流动模型云服务',
    keyHint: 'sk-...',
  },
  {
    id: 'ollama',
    name: 'Ollama',
    protocol: 'openai-chat',
    baseUrl: 'http://localhost:11434/v1',
    authMode: 'api-key',
    description: '本地 Ollama 模型服务',
  },
  {
    id: 'lmstudio',
    name: 'LM Studio',
    protocol: 'openai-chat',
    baseUrl: 'http://localhost:1234/v1',
    authMode: 'api-key',
    description: '本地 LM Studio 服务',
  },
]

export function findPreset(presetId: string | null | undefined): ProviderPreset | undefined {
  if (!presetId) return undefined
  const normalized = presetId === 'openai-codex' ? 'codex' : presetId
  return PROVIDER_PRESETS.find((p) => p.id === normalized)
}
