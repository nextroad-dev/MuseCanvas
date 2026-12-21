/**
 * RB02 · 分支对话并换模型重答
 * 覆盖规格 B02：同一问题换模型得到兄弟回复、续聊只带当前路径、取消保留旧回复及手选记录。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RB02 · 消息分支与换模型重答', () => {
  test('[GREEN regression] 现有消息结构记录 modelId 且支持重试命令', () => {
    expect(contractDeclaresField('Message', 'modelId')).toBe(true)
    expect(hasApiMethod('chatRetry')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('chat_retry')
  })

  test('[RED gap] Message 须扩展 parentMessageId/variantId 分支字段并提供分支重答与切换命令且不覆盖全局手选', () => {
    expect(contractDeclaresField('Message', 'parentMessageId')).toBe(true)
    expect(contractDeclaresField('Message', 'variantId')).toBe(true)
    expect(rustContractDeclares('Message', 'parent_message_id')).toBe(true)
    expect(rustContractDeclares('Message', 'variant_id')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('chat_branch_retry')
    expect(cmds).toContain('message_select_variant')
    expect(hasApiMethod('chatBranchRetry')).toBe(true)
    expect(hasApiMethod('messageSelectVariant')).toBe(true)
    const chatSrc = readWorkspaceText('src', 'features', 'chat', 'chat-pane.tsx')
    expect(chatSrc).toContain('chatBranchRetry')
  })
})
