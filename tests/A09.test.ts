/**
 * RA09 · 收藏消息和保存智能筛选
 * 覆盖规格 A09：收藏后按项目与标签交集查找、取消收藏即消失、跨项目不可见。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA09 · 收藏消息与智能筛选', () => {
  test('[GREEN regression] 现有本地搜索已支持按项目与会话范围过滤', () => {
    expect(hasApiMethod('librarySearch')).toBe(true)
    expect(contractDeclaresField('LocalSearchQuery', 'projectId')).toBe(true)
    expect(contractDeclaresField('LocalSearchQuery', 'scope')).toBe(true)
  })

  test('[RED gap] 须提供消息收藏 (messageId/favorite) 与智能筛选保存 (filterAst) 契约及命令', () => {
    expect(contractDeclaresField('Message', 'favorite')).toBe(true)
    expect(rustContractDeclares('Message', 'favorite')).toBe(true)
    expect(contractDeclaresField('SmartFilter', 'filterAst')).toBe(true)
    expect(rustContractDeclares('SmartFilter', 'filter_ast')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('message_set_favorite')
    expect(cmds).toContain('smart_filter_list')
    expect(cmds).toContain('smart_filter_save')
    expect(cmds).toContain('smart_filter_delete')
    expect(hasApiMethod('messageSetFavorite')).toBe(true)
    expect(hasApiMethod('smartFilterSave')).toBe(true)
    const sidebarSrc = readWorkspaceText('src', 'features', 'sidebar', 'sidebar.tsx')
    expect(sidebarSrc).toContain('smartFilter')
  })
})
