/**
 * RD03 · 暂停恢复、跳过重试、补充、编辑步骤与保存中间产物
 * 覆盖规格 D03：暂停后重启、补充要求改后续步骤、跳过可选项/重试失败项、已保存产物可打开、已完成副作用不重放。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RD03 · 任务暂停恢复、跳过重试、中途补充、编辑步骤与中间产物', () => {
  test('[GREEN regression] 现有任务进度清单支持列表、取消与中断恢复准备', () => {
    expect(hasApiMethod('taskProgressList')).toBe(true)
    expect(hasApiMethod('taskProgressCancel')).toBe(true)
    expect(hasApiMethod('taskProgressPrepareResume')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('task_progress_prepare_resume')
  })

  test('[RED gap] 须提供 src/features/chat/task-editor.tsx、步骤检查点/版本契约 (stepId/revision/checkpoint/attempt/outputVersionId) 与控制命令', () => {
    expect(workspaceFileExists('src', 'features', 'chat', 'task-editor.tsx')).toBe(true)
    expect(contractDeclaresField('TaskProgressStep', 'revision')).toBe(true)
    expect(contractDeclaresField('TaskProgressStep', 'checkpoint')).toBe(true)
    expect(contractDeclaresField('TaskProgressStep', 'attempt')).toBe(true)
    expect(contractDeclaresField('TaskProgressStep', 'outputVersionId')).toBe(true)
    expect(rustContractDeclares('TaskProgressStep', 'output_version_id')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('task_progress_pause')
    expect(cmds).toContain('task_progress_resume')
    expect(cmds).toContain('task_progress_skip_step')
    expect(cmds).toContain('task_progress_retry_step')
    expect(cmds).toContain('task_progress_edit_steps')
    expect(cmds).toContain('task_progress_supplement')
    expect(hasApiMethod('taskProgressPause')).toBe(true)
    expect(hasApiMethod('taskProgressEditSteps')).toBe(true)
    expect(hasApiMethod('taskProgressSupplement')).toBe(true)
  })
})
