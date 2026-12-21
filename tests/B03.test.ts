/**
 * RB03 · 用 @ 精确引用创作资料
 * 覆盖规格 B03：支持作品版本、文件、会话、项目、消息、来源、记忆 7 类引用，重名按 ID 区分，失权或过期阻止发送。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  contractUnionIncludes,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RB03 · @ 精确引用 7 类创作资料', () => {
  test('[GREEN regression] 现有附件、来源快照与用户记忆基础契约已就绪', () => {
    expect(hasApiMethod('attachmentBuildSendPreview')).toBe(true)
    expect(hasApiMethod('sourcesForMessage')).toBe(true)
    expect(hasApiMethod('memoryList')).toBe(true)
  })

  test('[RED gap] 须声明 7 类 MentionKind 与 MentionReference (kind/id/versionId/scope/excerptHash) 及发送前重验命令', () => {
    for (const kind of ['artifactVersion', 'file', 'conversation', 'project', 'message', 'source', 'memory']) {
      expect(contractUnionIncludes('MentionKind', kind)).toBe(true)
    }
    expect(contractDeclaresField('MentionReference', 'kind')).toBe(true)
    expect(contractDeclaresField('MentionReference', 'id')).toBe(true)
    expect(contractDeclaresField('MentionReference', 'versionId')).toBe(true)
    expect(contractDeclaresField('MentionReference', 'scope')).toBe(true)
    expect(contractDeclaresField('MentionReference', 'excerptHash')).toBe(true)
    expect(rustContractDeclares('MentionReference', 'excerpt_hash')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('mention_search_candidates')
    expect(cmds).toContain('mention_resolve_and_verify')
    expect(hasApiMethod('mentionSearchCandidates')).toBe(true)
    expect(hasApiMethod('mentionResolveAndVerify')).toBe(true)
    const chatSrc = readWorkspaceText('src', 'features', 'chat', 'chat-pane.tsx')
    expect(chatSrc).toContain('mentionSearchCandidates')
  })
})
