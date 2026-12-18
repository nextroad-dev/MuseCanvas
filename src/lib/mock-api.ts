// Dev-only in-memory stand-in for `./api`, used when `bun run dev` runs in a plain
// browser. Never imported in production (see ./backend.ts).
//
// Handy triggers: a message containing `/error` fails mid-stream with a
// rateLimit error (retrying it succeeds). Open the app with `?seed` to start
// with a provider, models and a sample conversation.

import type { Api } from './backend'
import type {
  AppError,
  ChatEvent,
  ChatSendResult,
  CodexAuthStart,
  CodexAuthStatus,
  Conversation,
  Message,
  Model,
  NewProvider,
  Provider,
  ProviderPatch,
  RemoteModel,
  SettingEntry,
} from './contract'

const CHUNK_MS = 45

const REPLY = `好的，下面是一个简短的示例，演示 **Markdown** 渲染与流式输出。

## 要点

1. 回复会逐字出现，可以随时点击「停止」。
2. 停止后，已生成的内容会保留。
3. 代码块右上角有复制按钮。

\`\`\`ts
export function greet(name: string): string {
  return \`你好，\${name}！\`
}
\`\`\`

| 协议 | 默认地址 |
| --- | --- |
| OpenAI Chat | https://api.openai.com/v1 |
| Anthropic | https://api.anthropic.com/v1 |

> 提示：在设置中可以添加更多厂商与模型。

希望这些对你有帮助，如有其他问题请继续提问。`

const REMOTE: Record<string, RemoteModel[]> = {
  'openai-chat': [
    { remoteId: 'gpt-4o', name: 'GPT-4o' },
    { remoteId: 'gpt-4o-mini', name: 'GPT-4o mini' },
    { remoteId: 'o3-mini', name: 'o3-mini' },
    { remoteId: 'gpt-4.1', name: 'GPT-4.1' },
  ],
  anthropic: [
    { remoteId: 'claude-sonnet-4-20250514', name: 'Claude Sonnet 4' },
    { remoteId: 'claude-3-5-haiku-latest', name: 'Claude 3.5 Haiku' },
  ],
}

const err = (kind: AppError['kind'], message: string): AppError => ({ kind, message })

let seq = 0
const id = () => `mock-${Date.now().toString(36)}-${(seq++).toString(36)}`
const later = <T,>(value: T, ms = 60) => new Promise<T>((r) => setTimeout(() => r(structuredClone(value)), ms))
const fail = (e: AppError, ms = 60) => new Promise<never>((_, j) => setTimeout(() => j(e), ms))

export function createMockApi(): Api {
  const providers: Provider[] = []
  const keys = new Map<string, string>()
  const models: Model[] = []
  const conversations: Conversation[] = []
  const messages: Message[] = []
  const inflight = new Map<string, { cancelled: boolean }>()
  const settings = new Map<string, string>()
  const codexLogins = new Map<string, CodexAuthStatus & { providerId?: string; timer?: ReturnType<typeof setTimeout> }>()

  const findConv = (cid: string) => conversations.find((c) => c.id === cid)
  const findProvider = (pid: string) => providers.find((p) => p.id === pid)

  function stream(msg: Message, userContent: string, onEvent: (e: ChatEvent) => void, requestId: string, failMidway: boolean) {
    const flag = { cancelled: false }
    inflight.set(requestId, flag)
    msg.status = 'streaming'
    let pos = 0
    const tick = () => {
      if (flag.cancelled) {
        msg.status = 'cancelled'
        inflight.delete(requestId)
        onEvent({ type: 'done' })
        return
      }
      if (failMidway && pos > 40) {
        msg.status = 'error'
        msg.error = err('rateLimit', '429 Too Many Requests：请求过于频繁，请稍后重试。')
        inflight.delete(requestId)
        onEvent({ type: 'error', error: msg.error })
        return
      }
      if (pos >= REPLY.length) {
        msg.status = 'done'
        msg.usage = { inputTokens: 12 + userContent.length, outputTokens: Math.round(REPLY.length / 1.6) }
        inflight.delete(requestId)
        onEvent({ type: 'usage', ...msg.usage })
        onEvent({ type: 'done' })
        return
      }
      const text = REPLY.slice(pos, pos + 3)
      pos += 3
      msg.content += text
      onEvent({ type: 'delta', text })
      setTimeout(tick, CHUNK_MS)
    }
    setTimeout(tick, 300)
  }

  function requireModel(modelId: string): Model | AppError {
    const model = models.find((m) => m.id === modelId)
    if (!model) return err('notFound', '模型不存在')
    const provider = findProvider(model.providerId)
    if (!provider || !keys.has(provider.id)) return err('auth', '该厂商尚未设置 API Key')
    return model
  }

  const mock: Api = {
    conversationList: () => later([...conversations].sort((a, b) => b.updatedAt - a.updatedAt)),
    conversationCreate: (title) => {
      const now = Date.now()
      const c: Conversation = { id: id(), title: title?.trim() || '新会话', agentId: null, createdAt: now, updatedAt: now }
      conversations.push(c)
      return later(c)
    },
    conversationRename: (cid, title) => {
      const c = findConv(cid)
      if (!c) return fail(err('notFound', '会话不存在'))
      c.title = title
      c.updatedAt = Date.now()
      return later(c)
    },
    conversationDelete: (cid) => {
      const i = conversations.findIndex((c) => c.id === cid)
      if (i >= 0) conversations.splice(i, 1)
      for (let j = messages.length - 1; j >= 0; j--) if (messages[j].conversationId === cid) messages.splice(j, 1)
      return later(undefined)
    },
    messageList: (cid) => later(messages.filter((m) => m.conversationId === cid)),

    providerList: () => later(providers.map((p) => ({ ...p, hasKey: keys.has(p.id) }))),
    providerCreate: (input: NewProvider) => {
      const p: Provider = {
        id: id(),
        presetId: input.presetId ?? null,
        name: input.name,
        protocol: input.protocol,
        baseUrl: input.baseUrl,
        authMode: input.authMode ?? 'api-key',
        accountMeta: null,
        enabled: true,
        hasKey: false,
        createdAt: Date.now(),
      }
      providers.push(p)
      if (input.apiKey) keys.set(p.id, input.apiKey)
      return later({ ...p, hasKey: keys.has(p.id) })
    },
    providerUpdate: (pid, patch: ProviderPatch) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      Object.assign(p, Object.fromEntries(Object.entries(patch).filter(([, v]) => v !== undefined)))
      return later({ ...p, hasKey: keys.has(p.id) })
    },
    providerDelete: (pid) => {
      const i = providers.findIndex((p) => p.id === pid)
      if (i >= 0) providers.splice(i, 1)
      keys.delete(pid)
      for (let j = models.length - 1; j >= 0; j--) if (models[j].providerId === pid) models.splice(j, 1)
      return later(undefined)
    },
    providerSetKey: (pid, key) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      keys.set(pid, key)
      return later({ ...p, hasKey: true })
    },
    providerClearKey: (pid) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      keys.delete(pid)
      return later({ ...p, hasKey: false })
    },
    providerFetchModels: (pid) => {
      const p = findProvider(pid)
      if (!p) return fail(err('notFound', '厂商不存在'))
      if (!keys.has(pid)) return fail(err('auth', '401 Unauthorized：未设置 API Key'), 400)
      return later(REMOTE[p.protocol] ?? [], 500)
    },
    modelList: (pid) => later(models.filter((m) => m.providerId === pid)),
    modelAdd: (pid, remoteId, name) => {
      if (models.some((m) => m.providerId === pid && m.remoteId === remoteId))
        return fail(err('invalid', `模型 ${remoteId} 已存在`))
      const m: Model = { id: id(), providerId: pid, remoteId, name: name?.trim() || remoteId }
      models.push(m)
      return later(m)
    },
    modelDelete: (mid) => {
      const i = models.findIndex((m) => m.id === mid)
      if (i >= 0) models.splice(i, 1)
      return later(undefined)
    },

    chatSend: (cid, modelId, content, onEvent) => {
      const c = findConv(cid)
      if (!c) return fail(err('notFound', '会话不存在'))
      const model = requireModel(modelId)
      if ('kind' in model) return fail(model)
      const now = Date.now()
      const user: Message = {
        id: id(), conversationId: cid, role: 'user', content, status: 'done',
        modelId: null, usage: null, error: null, createdAt: now,
      }
      const assistant: Message = {
        id: id(), conversationId: cid, role: 'assistant', content: '', status: 'pending',
        modelId, usage: null, error: null, createdAt: now + 1,
      }
      messages.push(user, assistant)
      c.updatedAt = now
      const requestId = id()
      const result: ChatSendResult = { requestId, userMessageId: user.id, assistantMessageId: assistant.id }
      stream(assistant, content, onEvent, requestId, content.includes('/error'))
      return later(result, 30)
    },
    chatRetry: (assistantMessageId, modelId, onEvent) => {
      const msg = messages.find((m) => m.id === assistantMessageId)
      if (!msg) return fail(err('notFound', '消息不存在'))
      const model = requireModel(modelId)
      if ('kind' in model) return fail(model)
      const idx = messages.indexOf(msg)
      const prevUser = messages.slice(0, idx).reverse().find((m) => m.role === 'user')
      Object.assign(msg, { content: '', status: 'pending', error: null, usage: null, modelId })
      const requestId = id()
      stream(msg, prevUser?.content ?? '', onEvent, requestId, false)
      return later({ requestId, userMessageId: prevUser?.id ?? '', assistantMessageId: msg.id }, 30)
    },
    chatCancel: (requestId) => {
      const flag = inflight.get(requestId)
      if (flag) flag.cancelled = true
      return later(undefined, 10)
    },

    settingsGet: (key) => later(settings.get(key) ?? null, 15),
    settingsSet: (key, value) => {
      settings.set(key, value)
      return later(undefined, 15)
    },
    settingsGetAll: () => {
      const entries: SettingEntry[] = [...settings.entries()]
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([key, value]) => ({ key, value }))
      return later(entries, 15)
    },

    openExternalUrl: (url) => {
      window.open(url, '_blank', 'noopener,noreferrer')
      return later(undefined, 10)
    },

    codexLoginStart: (providerId) => {
      const loginId = id()
      const redirectUri = 'http://localhost:1455/auth/callback'
      const finish = () => {
        const entry = codexLogins.get(loginId)
        if (!entry || entry.state !== 'pending') return
        let target = providerId ? findProvider(providerId) : providers.find((p) => p.presetId === 'codex')
        if (!target) {
          target = {
            id: id(),
            presetId: 'codex',
            name: 'ChatGPT / Codex',
            protocol: 'openai-responses',
            baseUrl: 'https://chatgpt.com/backend-api/codex',
            authMode: 'codex-oauth',
            accountMeta: null,
            enabled: true,
            hasKey: true,
            createdAt: Date.now(),
          }
          providers.push(target)
        }
        target.authMode = 'codex-oauth'
        target.accountMeta = {
          email: 'dev@musecanvas.local',
          planType: 'plus',
          accountId: 'acct_mock_codex',
          expiresAt: Date.now() + 3600_000,
        }
        keys.set(target.id, 'mock-codex-token')
        entry.state = 'succeeded'
        entry.provider = { ...target, hasKey: true }
      }
      const timer = setTimeout(finish, 1200)
      codexLogins.set(loginId, { state: 'pending', provider: null, error: null, providerId: providerId ?? undefined, timer })
      const res: CodexAuthStart = {
        loginId,
        authUrl: `https://auth.openai.com/oauth/authorize?state=${loginId}`,
        redirectUri,
      }
      return later(res, 40)
    },
    codexLoginStatus: (loginId) => {
      const entry = codexLogins.get(loginId)
      if (!entry) return fail(err('notFound', '登录会话不存在'))
      return later({ state: entry.state, provider: entry.provider, error: entry.error }, 20)
    },
    codexLoginCompleteUrl: (loginId, callbackUrl) => {
      const entry = codexLogins.get(loginId)
      if (!entry) return fail(err('notFound', '登录会话不存在'))
      if (!callbackUrl.includes('code=')) return fail(err('invalid', '回调 URL 缺少 code 参数'))
      if (entry.timer) clearTimeout(entry.timer)
      let target = entry.providerId ? findProvider(entry.providerId) : providers.find((p) => p.presetId === 'codex')
      if (!target) {
        target = {
          id: id(),
          presetId: 'codex',
          name: 'ChatGPT / Codex',
          protocol: 'openai-responses',
          baseUrl: 'https://chatgpt.com/backend-api/codex',
          authMode: 'codex-oauth',
          accountMeta: null,
          enabled: true,
          hasKey: true,
          createdAt: Date.now(),
        }
        providers.push(target)
      }
      target.accountMeta = {
        email: 'dev@musecanvas.local',
        planType: 'plus',
        accountId: 'acct_mock_codex',
        expiresAt: Date.now() + 3600_000,
      }
      keys.set(target.id, 'mock-codex-token')
      entry.state = 'succeeded'
      entry.provider = { ...target, hasKey: true }
      return later(entry.provider, 40)
    },
    codexLoginCancel: (loginId) => {
      const entry = codexLogins.get(loginId)
      if (entry) {
        if (entry.timer) clearTimeout(entry.timer)
        entry.state = 'cancelled'
      }
      return later(undefined, 20)
    },
    codexLogout: (providerId) => {
      const p = findProvider(providerId)
      if (!p) return fail(err('notFound', '厂商不存在'))
      keys.delete(providerId)
      p.accountMeta = null
      p.hasKey = false
      return later({ ...p }, 30)
    },
  }

  if (new URLSearchParams(location.search).has('seed')) seed()

  function seed() {
    const now = Date.now()
    const p1: Provider = {
      id: id(), presetId: null, name: 'OpenAI', protocol: 'openai-chat', baseUrl: 'https://api.openai.com/v1',
      authMode: 'api-key', accountMeta: null, enabled: true, hasKey: true, createdAt: now,
    }
    const p2: Provider = {
      id: id(), presetId: null, name: 'Anthropic', protocol: 'anthropic', baseUrl: 'https://api.anthropic.com/v1',
      authMode: 'api-key', accountMeta: null, enabled: true, hasKey: false, createdAt: now + 1,
    }
    providers.push(p1, p2)
    keys.set(p1.id, 'sk-mock')
    models.push(
      { id: id(), providerId: p1.id, remoteId: 'gpt-4o', name: 'GPT-4o' },
      { id: id(), providerId: p1.id, remoteId: 'gpt-4o-mini', name: 'GPT-4o mini' },
      { id: id(), providerId: p2.id, remoteId: 'claude-sonnet-4-20250514', name: 'Claude Sonnet 4' },
    )
    const titles = ['产品发布计划', '周报润色', 'SQL 查询优化']
    titles.forEach((title, i) => {
      const c: Conversation = { id: id(), title, agentId: null, createdAt: now - (i + 1) * 3.6e6, updatedAt: now - (i + 1) * 3.6e6 }
      conversations.push(c)
      messages.push(
        {
          id: id(), conversationId: c.id, role: 'user', content: `帮我起草一份「${title}」的提纲。`, status: 'done',
          modelId: null, usage: null, error: null, createdAt: c.createdAt,
        },
        {
          id: id(), conversationId: c.id, role: 'assistant',
          content: `当然，以下是「${title}」的提纲：\n\n1. 背景与目标\n2. 关键里程碑\n3. 风险与应对\n\n需要我展开其中某一部分吗？`,
          status: 'done', modelId: models[0].id, usage: { inputTokens: 38, outputTokens: 64 }, error: null,
          createdAt: c.createdAt + 1,
        },
      )
    })
  }

  return mock
}
