/**
 * RA07 · 离线携带 ZIP
 * 覆盖规格 A07：含同名图片及外链的页断网解压可读、路径唯一、外链报告、零外连、拒绝越界路径。
 */
import { describe, expect, test } from 'bun:test'
import {
  contractDeclaresField,
  contractUnionIncludes,
  hasApiMethod,
  listRegisteredTauriCommands,
  MALICIOUS_HTML_FIXTURE,
  rustContractDeclares,
} from './helpers/workspace-082'

describe('RA07 · 离线便携 ZIP 打包', () => {
  test('[GREEN regression] 现有静态安全净化夹具涵盖同名资源与外链场景', () => {
    expect(MALICIOUS_HTML_FIXTURE).toContain('assets/logo.png')
    expect(MALICIOUS_HTML_FIXTURE).toContain('other/logo.png')
    expect(MALICIOUS_HTML_FIXTURE).toContain('https://cdn.example.invalid/theme.css')
  })

  test('[RED gap] ArtifactExportMode 须扩展 zip 模式并声明 entries/relativePath/sha256/blocked 契约', () => {
    expect(contractUnionIncludes('ArtifactExportMode', 'zip')).toBe(true)
    expect(rustContractDeclares('ArtifactExportMode', 'Zip')).toBe(true)
    expect(contractDeclaresField('OfflineZipEntry', 'relativePath')).toBe(true)
    expect(contractDeclaresField('OfflineZipEntry', 'sha256')).toBe(true)
    expect(contractDeclaresField('OfflineZipManifest', 'entries')).toBe(true)
    expect(contractDeclaresField('OfflineZipManifest', 'blocked')).toBe(true)
    expect(rustContractDeclares('OfflineZipManifest', 'blocked')).toBe(true)
  })

  test('[RED gap] 须注册离线 ZIP 打包命令 artifact_export_zip 且在 API 暴露', () => {
    expect(listRegisteredTauriCommands()).toContain('artifact_export_zip')
    expect(hasApiMethod('artifactExportZip')).toBe(true)
  })
})
