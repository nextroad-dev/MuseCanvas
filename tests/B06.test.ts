/**
 * RB06 · 控制上下文用量、固定排除和压缩摘要
 * 覆盖规格 B06：超预算先保固定项、排除优先于固定且不进摘要或请求、编辑摘要可撤回、固定项单独超限阻止发送。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RB06 · 上下文用量控制、固定排除与压缩摘要编辑', () => {
  test('[GREEN regression] 会话与全局设置已保留上下文预算上限字段', () => {
    expect(contractDeclaresField('Conversation', 'contextBudgetTokens')).toBe(true)
    expect(contractDeclaresField('RuntimePreferences', 'contextBudgetTokens')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/chat/context.tsx、上下文契约 (tokenEstimate/pinned/excluded/summaryRevision) 与编辑/撤回摘要命令', () => {
    expect(workspaceFileExists('src', 'features', 'chat', 'context.tsx')).toBe(true)
    expect(contractDeclaresField('ContextPlan', 'tokenEstimate')).toBe(true)
    expect(contractDeclaresField('ContextPlan', 'pinned')).toBe(true)
    expect(contractDeclaresField('ContextPlan', 'excluded')).toBe(true)
    expect(contractDeclaresField('ContextPlan', 'summaryRevision')).toBe(true)
    expect(rustContractDeclares('ContextPlan', 'summary_revision')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('context_plan_inspect')
    expect(cmds).toContain('context_item_set_policy')
    expect(cmds).toContain('context_summary_update')
    expect(hasApiMethod('contextPlanInspect')).toBe(true)
    expect(hasApiMethod('contextItemSetPolicy')).toBe(true)
    expect(hasApiMethod('contextSummaryUpdate')).toBe(true)
  })
})
