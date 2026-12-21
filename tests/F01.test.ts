/**
 * RF01 · 在项目自由画布组织素材便签连线并框选交给 AI
 * 覆盖规格 F01：缩放平移后连两便签和素材、框选仅两项预览并授权发送、重启位置连线一致。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RF01 · 项目级自由画布、便签连线与框选交 AI', () => {
  test('[GREEN regression] 项目与资产查询基础命令已存在', () => {
    expect(hasApiMethod('projectGet')).toBe(true)
    expect(hasApiMethod('projectListAssets')).toBe(true)
  })

  test('[RED gap] 须提供 src/features/projects/board.tsx、自由画布契约 (nodes/edges/transform/selection) 与保存/框选预览命令', () => {
    expect(workspaceFileExists('src', 'features', 'projects', 'board.tsx')).toBe(true)
    expect(contractDeclaresField('ProjectBoardState', 'nodes')).toBe(true)
    expect(contractDeclaresField('ProjectBoardState', 'edges')).toBe(true)
    expect(contractDeclaresField('ProjectBoardState', 'transform')).toBe(true)
    expect(contractDeclaresField('ProjectBoardSelectionPayload', 'selection')).toBe(true)
    expect(rustContractDeclares('ProjectBoardState', 'transform')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('project_board_get')
    expect(cmds).toContain('project_board_save')
    expect(cmds).toContain('project_board_build_ai_preview')
    expect(hasApiMethod('projectBoardGet')).toBe(true)
    expect(hasApiMethod('projectBoardSave')).toBe(true)
    expect(hasApiMethod('projectBoardBuildAiPreview')).toBe(true)
  })
})
