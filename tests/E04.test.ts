/**
 * RE04 · 用 Python 分析并绑定图表
 * 覆盖规格 E04：授权聚合结果与透视一致、改源提示重算、绑定图导出 PNG 和数据、超时终止且原表不变。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RE04 · Python 隔离分析与图表数据绑定', () => {
  test('[GREEN regression] 现有 WASM Python 计算状态与 ECharts 渲染器已存在', () => {
    expect(hasApiMethod('computePlatformStatus')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('compute_platform_status')
    const echartsSrc = readWorkspaceText('src', 'features', 'artifact', 'echarts-renderer.tsx')
    expect(echartsSrc).toContain('renderChartSpecToPngDataUrl')
  })

  test('[RED gap] 须提供 Python 数据分析与图表绑定契约 (datasetVersion/range/scriptHash/seriesMap) 及源变更过期重算命令', () => {
    expect(contractDeclaresField('ChartDataBinding', 'datasetVersion')).toBe(true)
    expect(contractDeclaresField('ChartDataBinding', 'range')).toBe(true)
    expect(contractDeclaresField('ChartDataBinding', 'scriptHash')).toBe(true)
    expect(contractDeclaresField('ChartDataBinding', 'seriesMap')).toBe(true)
    expect(rustContractDeclares('ChartDataBinding', 'dataset_version')).toBe(true)
    expect(rustContractDeclares('ChartDataBinding', 'series_map')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('sheet_run_python_analysis')
    expect(cmds).toContain('chart_bind_dataset')
    expect(cmds).toContain('chart_recompute_binding')
    expect(hasApiMethod('sheetRunPythonAnalysis')).toBe(true)
    expect(hasApiMethod('chartBindDataset')).toBe(true)
    expect(hasApiMethod('chartRecomputeBinding')).toBe(true)
  })
})
