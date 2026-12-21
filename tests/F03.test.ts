/**
 * RF03 · 将创作过程保存为参数化流程并重复运行
 * 覆盖规格 F03：换两组参数各得独立结果、缺输入先停、每次重新检查工具授权、断点续跑不重复写。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RF03 · 参数化可重复创作流程', () => {
  test('[GREEN regression] 现有任务清单持久化支持步骤列表追踪', () => {
    expect(hasApiMethod('taskProgressList')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/projects/workflow.tsx、流程契约 (steps/params/inputRefs/runId) 及保存/参数运行/断点续跑命令', () => {
    expect(workspaceFileExists('src', 'features', 'projects', 'workflow.tsx')).toBe(true)
    expect(contractDeclaresField('ProjectWorkflow', 'steps')).toBe(true)
    expect(contractDeclaresField('ProjectWorkflow', 'params')).toBe(true)
    expect(contractDeclaresField('WorkflowRunInput', 'inputRefs')).toBe(true)
    expect(contractDeclaresField('WorkflowRunState', 'runId')).toBe(true)
    expect(rustContractDeclares('ProjectWorkflow', 'params')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('workflow_save_from_session')
    expect(cmds).toContain('workflow_list')
    expect(cmds).toContain('workflow_run_start')
    expect(cmds).toContain('workflow_run_resume')
    expect(hasApiMethod('workflowSaveFromSession')).toBe(true)
    expect(hasApiMethod('workflowRunStart')).toBe(true)
    expect(hasApiMethod('workflowRunResume')).toBe(true)
  })
})
