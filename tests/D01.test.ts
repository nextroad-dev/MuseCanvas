/**
 * RD01 · 按任务选模并授权备用
 * 覆盖规格 D01：主模型限流只切获准且适配的备选、未授权停下、认证失败提示、均不改全局手选。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RD01 · 按任务选模与授权备用模型切换', () => {
  test('[GREEN regression] 错误模型已严格区分 auth 与 rateLimit 分类', () => {
    expect(contractDeclaresField('AppError', 'kind')).toBe(true)
    expect(rustContractDeclares('ErrorKind', 'RateLimit')).toBe(true)
    expect(rustContractDeclares('ErrorKind', 'Auth')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/settings/routing.tsx、路由规则契约 (taskKind/primaryId/allowedFallbacks/consent) 与路由解析命令', () => {
    expect(workspaceFileExists('src', 'features', 'settings', 'routing.tsx')).toBe(true)
    expect(contractDeclaresField('TaskRoutingRule', 'taskKind')).toBe(true)
    expect(contractDeclaresField('TaskRoutingRule', 'primaryId')).toBe(true)
    expect(contractDeclaresField('TaskRoutingRule', 'allowedFallbacks')).toBe(true)
    expect(contractDeclaresField('TaskRoutingRule', 'consent')).toBe(true)
    expect(rustContractDeclares('TaskRoutingRule', 'allowed_fallbacks')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('routing_rules_get')
    expect(cmds).toContain('routing_rules_save')
    expect(cmds).toContain('routing_resolve_fallback')
    expect(hasApiMethod('routingRulesGet')).toBe(true)
    expect(hasApiMethod('routingRulesSave')).toBe(true)
  })
})
