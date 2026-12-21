/**
 * RA10 · 批量归档、移动、打标签及导出
 * 覆盖规格 A10：三会话跨项目移动预检拒绝越权项，其余归档及贴标后导出两份，重试不重复。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA10 · 批量归档、移动、打标签与批量导出', () => {
  test('[GREEN regression] 单个会话跨项目移动 API 已存在', () => {
    expect(hasApiMethod('projectMoveConversation')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('project_move_conversation')
  })

  test('[RED gap] Conversation 须支持 archived/tags 字段并提供带 requestId 幂等和逐项 itemResults 的批处理命令', () => {
    expect(contractDeclaresField('Conversation', 'archived')).toBe(true)
    expect(contractDeclaresField('Conversation', 'tags')).toBe(true)
    expect(rustContractDeclares('Conversation', 'archived')).toBe(true)
    expect(rustContractDeclares('Conversation', 'tags')).toBe(true)
    expect(contractDeclaresField('ConversationBatchInput', 'ids')).toBe(true)
    expect(contractDeclaresField('ConversationBatchInput', 'action')).toBe(true)
    expect(contractDeclaresField('ConversationBatchInput', 'requestId')).toBe(true)
    expect(contractDeclaresField('ConversationBatchResult', 'itemResults')).toBe(true)
    expect(rustContractDeclares('ConversationBatchResult', 'item_results')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('conversation_batch_action')
    expect(hasApiMethod('conversationBatchAction')).toBe(true)
    const sidebarSrc = readWorkspaceText('src', 'features', 'sidebar', 'sidebar.tsx')
    expect(sidebarSrc).toContain('conversationBatchAction')
  })
})
