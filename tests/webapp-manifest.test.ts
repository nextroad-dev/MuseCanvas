import { describe, expect, it } from 'bun:test'
import { formatWebAppBytes, isWebAppPath, parseWebAppManifest, readableWebAppFiles, webAppError } from '@/features/artifact/webapp/manifest'

const file = { path: 'index.html', sha256: 'a'.repeat(64), sizeBytes: 0, mimeType: 'text/html', text: true }
const manifest = { formatVersion: 1, payloadKind: 'importedDist', entryPoint: 'index.html', treeHash: 'b'.repeat(64), files: [file] }

describe('webapp imported-dist manifest', () => {
  it('accepts only the frozen manifest, including empty text and binary metadata', () => {
    const value = { ...manifest, files: [file, { ...file, path: 'assets/logo.png', mimeType: 'image/png', text: false, sizeBytes: 42 }] }
    expect(parseWebAppManifest(JSON.stringify(value))).toEqual({ ok: true, value })
  })

  it.each([
    null, {}, { ...manifest, formatVersion: 2 }, { ...manifest, payloadKind: 'sourceProject' },
    { ...manifest, root: '/home/user/dist' }, { ...manifest, entryPoint: 'missing.html' },
    { ...manifest, treeHash: 'not-a-hash' }, { ...manifest, files: [{ ...file, sizeBytes: -1 }] },
    { ...manifest, files: [{ ...file, sizeBytes: 1.5 }] }, { ...manifest, files: [{ ...file, text: 'true' }] },
    { ...manifest, files: [{ ...file, contents: '<script>doNotRun()</script>' }] },
    { ...manifest, files: [file, file] }, { ...manifest, files: [file, { ...file, path: 'INDEX.HTML' }] },
  ])('rejects invalid or expanded payload %#', (value) => {
    expect(parseWebAppManifest(JSON.stringify(value)).ok).toBe(false)
  })

  it.each(['../secret', '/etc/passwd', 'C:/dist/a', 'a\\b', './a', 'a//b', 'a/../b', 'a/%2e%2e/b', 'a?x', 'a#x', 'a\u0000b', 'a/CON.txt', 'a.'])('rejects noncanonical file path %s', (path) => {
    expect(parseWebAppManifest(JSON.stringify({ ...manifest, files: [file, { ...file, path }] })).ok).toBe(false)
  })

  it.each([
    ...[0x202a, 0x202b, 0x202c, 0x202d, 0x202e, 0x2066, 0x2067, 0x2068, 0x2069].map((code) => `assets/a${String.fromCharCode(code)}b.txt`),
    ...['\u2215', '\u2044', '\uff0f', '\uff3c'].map((separator) => `assets/a${separator}b.txt`),
    ...['COM¹', 'COM²', 'COM³', 'LPT¹', 'LPT²', 'LPT³', 'com¹', 'lPt³'].map((name) => `assets/${name}.txt`),
  ])('mirrors native rejection of misleading or reserved Unicode path %j', (path) => {
    expect(isWebAppPath(path)).toBe(false)
    const content = JSON.stringify({ ...manifest, files: [file, { ...file, path }] })
    expect(parseWebAppManifest(content).ok).toBe(false)
    expect(readableWebAppFiles(content)).toEqual([])
  })

  it.each(['资源/文件 01.txt', 'assets/com¹notes.txt', 'assets/lpt³extra.txt', 'assets/version².txt'])('keeps ordinary Unicode path %s readable', (path) => {
    expect(isWebAppPath(path)).toBe(true)
  })

  it('does not throw for invalid JSON and can list safe files of an unsupported format read-only', () => {
    expect(parseWebAppManifest('{').ok).toBe(false)
    expect(readableWebAppFiles(JSON.stringify({ ...manifest, formatVersion: 9 }))).toEqual([file])
    expect(readableWebAppFiles(JSON.stringify({ files: [{ ...file, path: '../secret' }] }))).toEqual([])
    expect(readableWebAppFiles('{')).toEqual([])
  })

  it('formats larger output sizes and preserves actionable errors without pretending an unknown error was checked', () => {
    expect(formatWebAppBytes(1024)).toBe('1.0 KiB')
    expect(formatWebAppBytes(1024 * 1024)).toBe('1.0 MiB')
    expect(webAppError(new Error('文件缺失'), '读取失败')).toBe('文件缺失')
    expect(webAppError('导入已取消', '读取失败')).toBe('导入已取消')
    expect(webAppError(null, '读取失败')).toBe('读取失败')
  })
})
