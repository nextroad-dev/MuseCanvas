/**
 * RE02 · 蒙版重绘、扩图、裁剪、放大、抠图、比较及复用参数
 * 覆盖规格 E02：蒙版外不变、扩边尺寸、裁剪边界、放大倍率、透明通道、比较前后并复用参数、缺能力禁用。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  listRegisteredTauriCommands,
  rustContractDeclares,
  workspaceFileExists,
} from './helpers/workspace-082'

describe('RE02 · 图片蒙版重绘、扩图、裁剪、放大、抠图与参数复用', () => {
  test('[GREEN regression] 现有 PNG 导出命令与二进制校验基线可用', () => {
    expect(hasApiMethod('artifactExportPng')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('artifact_export_png')
  })

  test('[RED gap] 须提供图像编辑契约 (maskId/crop/padding/scale/alpha/params) 及各编辑操作与能力声明命令', () => {
    expect(workspaceFileExists('src', 'features', 'artifact', 'image.tsx')).toBe(true)
    expect(contractDeclaresField('ImageEditInput', 'maskId')).toBe(true)
    expect(contractDeclaresField('ImageEditInput', 'crop')).toBe(true)
    expect(contractDeclaresField('ImageEditInput', 'padding')).toBe(true)
    expect(contractDeclaresField('ImageEditInput', 'scale')).toBe(true)
    expect(contractDeclaresField('ImageEditInput', 'alpha')).toBe(true)
    expect(contractDeclaresField('ImageEditInput', 'params')).toBe(true)
    expect(rustContractDeclares('ImageEditInput', 'mask_id')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('image_edit_apply')
    expect(cmds).toContain('image_capabilities_get')
    expect(hasApiMethod('imageEditApply')).toBe(true)
    expect(hasApiMethod('imageCapabilitiesGet')).toBe(true)
  })
})
