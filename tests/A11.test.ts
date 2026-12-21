/**
 * RA11 · 回收和恢复会话
 * 覆盖规格 A11：移入回收站后搜索与工具均隐藏，恢复带回消息和作品，原项目已删时选目标，永久删除二次确认。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA11 · 会话回收站、恢复与二次确认永久删除', () => {
  test('[GREEN regression] 现有硬删除命令已注册', () => {
    expect(hasApiMethod('conversationDelete')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('conversation_delete')
  })

  test('[RED gap] Conversation 须具备独立于归档的 deletedAt/originalProjectId 字段及回收/恢复/确认彻底删除命令', () => {
    expect(contractDeclaresField('Conversation', 'deletedAt')).toBe(true)
    expect(contractDeclaresField('Conversation', 'originalProjectId')).toBe(true)
    expect(rustContractDeclares('Conversation', 'deleted_at')).toBe(true)
    expect(rustContractDeclares('Conversation', 'original_project_id')).toBe(true)
    expect(contractDeclaresField('ConversationPurgeInput', 'purgeConfirmed')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('conversation_trash')
    expect(cmds).toContain('conversation_restore')
    expect(cmds).toContain('conversation_purge')
    expect(hasApiMethod('conversationTrash')).toBe(true)
    expect(hasApiMethod('conversationRestore')).toBe(true)
    expect(hasApiMethod('conversationPurge')).toBe(true)
    const sidebarSrc = readWorkspaceText('src', 'features', 'sidebar', 'sidebar.tsx')
    expect(sidebarSrc).toContain('conversationTrash')
  })
})
