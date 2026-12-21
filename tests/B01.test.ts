/**
 * RB01 · 固定、排序、恢复及并排画布标签
 * 覆盖规格 B01：可展开标签区默认收起、固定甲拖动乙并排后重启顺序不变、缺失标签可关闭、窄窗退单页。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RB01 · 画布标签页固定、排序、恢复与并排', () => {
  test('[GREEN regression] App 已持久化会话级活动作品与分栏宽度', () => {
    const appSrc = readWorkspaceText('src', 'App.tsx')
    expect(appSrc).toContain('ARTIFACT_UI_KEY')
    expect(appSrc).toContain('activeArtifact')
  })

  test('[RED gap] 须提供画布标签布局契约 (tabIds/pinned/split/activeId) 与持久化命令，标签区默认收起且支持并排与窄窗退单页', () => {
    expect(contractDeclaresField('ArtifactTabLayout', 'tabIds')).toBe(true)
    expect(contractDeclaresField('ArtifactTabLayout', 'pinned')).toBe(true)
    expect(contractDeclaresField('ArtifactTabLayout', 'split')).toBe(true)
    expect(contractDeclaresField('ArtifactTabLayout', 'activeId')).toBe(true)
    expect(rustContractDeclares('ArtifactTabLayout', 'tab_ids')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_tabs_get')
    expect(listRegisteredTauriCommands()).toContain('artifact_tabs_save')
    expect(hasApiMethod('artifactTabsGet')).toBe(true)
    expect(hasApiMethod('artifactTabsSave')).toBe(true)
    const panelSrc = readWorkspaceText('src', 'features', 'artifact', 'artifact-panel.tsx')
    expect(panelSrc).toContain('pinned')
    expect(panelSrc).toContain('tabIds')
  })
})
