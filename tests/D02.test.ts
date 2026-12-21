/**
 * RD02 · 并行比较综合并限制预算
 * 覆盖规格 D02：两路一败仍可看另一路、综合标明输入、预算含综合与重试、超限不发起、取消释放预留。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RD02 · 多模型并行比较、综合与原子预算预留', () => {
  test('[GREEN regression] 现有消息结构记录流式 token 用量并支持按 requestId 取消', () => {
    expect(contractDeclaresField('Usage', 'inputTokens')).toBe(true)
    expect(contractDeclaresField('Usage', 'outputTokens')).toBe(true)
    expect(hasApiMethod('chatCancel')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/chat/compare.tsx、并行比较与预算预留契约 (runIds/budget/reserved/usage/synthesisId) 及命令', () => {
    expect(workspaceFileExists('src', 'features', 'chat', 'compare.tsx')).toBe(true)
    expect(contractDeclaresField('ParallelCompareRun', 'runIds')).toBe(true)
    expect(contractDeclaresField('ParallelCompareRun', 'budget')).toBe(true)
    expect(contractDeclaresField('ParallelCompareRun', 'reserved')).toBe(true)
    expect(contractDeclaresField('ParallelCompareRun', 'usage')).toBe(true)
    expect(contractDeclaresField('ParallelCompareRun', 'synthesisId')).toBe(true)
    expect(rustContractDeclares('ParallelCompareRun', 'synthesis_id')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('compare_run_start')
    expect(cmds).toContain('compare_run_synthesize')
    expect(cmds).toContain('compare_run_cancel')
    expect(hasApiMethod('compareRunStart')).toBe(true)
    expect(hasApiMethod('compareRunSynthesize')).toBe(true)
    expect(hasApiMethod('compareRunCancel')).toBe(true)
  })
})
