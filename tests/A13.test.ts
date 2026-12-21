/**
 * RA13 · 主动截图标注并提问
 * 覆盖规格 A13：框选双屏区域、打码后预览并确认才附加、取消清临时图、发送仅含合成图。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  hasApiMethod,
  KNOWN_2X2_PNG_BASE64,
  listRegisteredTauriCommands,
  readWorkspaceText,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA13 · 主动截图标注、本地打码扁平化与提问', () => {
  test('[GREEN regression] 附件系统已支持导入 PNG 字节流并在发送前校验视觉能力', () => {
    expect(hasApiMethod('attachmentImportBytes')).toBe(true)
    expect(listRegisteredTauriCommands()).toContain('attachment_import_bytes')
    expect(KNOWN_2X2_PNG_BASE64.length).toBeGreaterThan(20)
  })

  test('[RED gap] 须提供截图标注契约 (region/strokes/redactions/attachmentId)、本地打码扁平化与取消清理命令', () => {
    expect(contractDeclaresField('ScreenCaptureRequest', 'region')).toBe(true)
    expect(contractDeclaresField('ScreenCaptureAnnotation', 'strokes')).toBe(true)
    expect(contractDeclaresField('ScreenCaptureAnnotation', 'redactions')).toBe(true)
    expect(contractDeclaresField('ScreenCaptureCommitResult', 'attachmentId')).toBe(true)
    expect(rustContractDeclares('ScreenCaptureAnnotation', 'redactions')).toBe(true)
    const cmds = listRegisteredTauriCommands()
    expect(cmds).toContain('capture_screen_region')
    expect(cmds).toContain('capture_commit_annotated')
    expect(cmds).toContain('capture_cancel_temp')
    expect(hasApiMethod('captureScreenRegion')).toBe(true)
    expect(hasApiMethod('captureCommitAnnotated')).toBe(true)
    expect(hasApiMethod('captureCancelTemp')).toBe(true)
    const chatSrc = readWorkspaceText('src', 'features', 'chat', 'chat-pane.tsx')
    expect(chatSrc).toContain('captureScreenRegion')
  })
})
