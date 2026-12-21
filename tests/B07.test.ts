/**
 * RB07 · 临时会话并检查脱敏请求
 * 覆盖规格 B07：脱敏预览匹配实际选材且遮蔽敏感段、关闭后库/日志/搜索/记忆/备份均无内容、拒绝发送无调用。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RB07 · 临时会话（零落盘）与脱敏请求预览', () => {
  test('[GREEN regression] Provider 序列化结构不向前端暴露 API Key 凭据值', () => {
    expect(contractDeclaresField('Provider', 'hasKey')).toBe(true)
    expect(contractDeclaresField('Provider', 'apiKey')).toBe(false)
    expect(rustContractDeclares('Provider', 'has_key')).toBe(true)
  })

  test('[RED gap] 须提供临时会话模式与脱敏请求预览契约 (ephemeral/redactedPreview/requestId) 及命令', () => {
    expect(contractDeclaresField('Conversation', 'ephemeral')).toBe(true)
    expect(contractDeclaresField('RedactedRequestPreview', 'redactedPreview')).toBe(true)
    expect(contractDeclaresField('RedactedRequestPreview', 'requestId')).toBe(true)
    expect(rustContractDeclares('RedactedRequestPreview', 'redacted_preview')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('chat_preview_redacted_request')
    expect(cmds).toContain('ephemeral_session_create')
    expect(cmds).toContain('ephemeral_session_close')
    expect(hasApiMethod('chatPreviewRedactedRequest')).toBe(true)
    expect(hasApiMethod('ephemeralSessionCreate')).toBe(true)
    expect(hasApiMethod('ephemeralSessionClose')).toBe(true)
    const chatSrc = readWorkspaceText('src', 'features', 'chat', 'chat-pane.tsx')
    expect(chatSrc).toContain('redactedPreview')
  })
})
