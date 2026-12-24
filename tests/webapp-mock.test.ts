import { afterEach, expect, it, mock, spyOn } from 'bun:test'
import type { ArtifactDocument } from '@/lib/contract'
import { createWebAppMock } from '@/lib/mock-webapp'
import { parseWebAppManifest } from '@/features/artifact/webapp/manifest'

function harness() {
  const current = new Map<string, ArtifactDocument>()
  const versions = new Map<string, ArtifactDocument>()
  let offline = false
  let sequence = 0
  const conversations = new Set(['c', 'other'])
  function store(doc: ArtifactDocument) { current.set(doc.id, doc); versions.set(doc.versionId, doc); return doc }
  const api = createWebAppMock({
    hasConversation: (id) => conversations.has(id),
    isStrictOffline: () => offline,
    read: (id, versionId) => versionId ? versions.get(versionId) : current.get(id),
    create: (conversationId, title, content) => store({ id: `web-${++sequence}`, conversationId, title, content, type: 'webapp', versionId: `v${sequence}`, versionNumber: 1, parentVersionId: null, source: 'user', messageId: null, language: null, sha256: '', changeSummary: null, revertedFromVersionId: null, createdAt: 1 }),
    update: (id, title, content) => store({ ...current.get(id)!, title, content, versionId: `v${++sequence}`, versionNumber: current.get(id)!.versionNumber + 1 }),
  })
  return { api, offline: (value: boolean) => { offline = value }, removeConversation: (id: string) => conversations.delete(id) }
}

afterEach(() => { mock.restore() })

it('browser mock imports metadata, reads frozen historical files and explicitly refuses preview execution', async () => {
  const { api, offline } = harness()
  const preview = await api.artifactWebappPickImport('c')
  expect(preview?.warnings.join(' ')).toContain('浏览器')
  expect(preview && 'path' in preview).toBe(false)
  const doc = await api.artifactWebappCommitImport('c', preview!.importId, '站点')
  const parsed = parseWebAppManifest(doc.content)
  expect(parsed.ok).toBe(true)
  const text = await api.artifactWebappReadFile('c', doc.id, doc.versionId, 'assets/main.js')
  expect(text.text).toContain('仅展示')
  const binary = await api.artifactWebappReadFile('c', doc.id, doc.versionId, 'assets/logo.png')
  expect(binary.text).toBeNull()
  expect('base64' in binary).toBe(false)
  await expect(api.artifactWebappPreviewRegister('c', doc.id, doc.versionId)).rejects.toMatchObject({ message: expect.stringContaining('原生隔离验证尚未完成') })
  offline(true)
  await expect(api.artifactWebappPreviewRegister('c', doc.id, doc.versionId)).rejects.toMatchObject({ message: expect.stringContaining('严格离线') })
  await api.artifactWebappPreviewRelease('already-released')
  const replacement = await api.artifactWebappPickImport('c')
  await api.artifactWebappCommitImport('c', replacement!.importId, '站点新版', doc.id, doc.versionId)
  expect((await api.artifactWebappReadFile('c', doc.id, doc.versionId, 'index.html')).text).toContain('<html')
  const result = await api.artifactWebappExport('c', doc.id, doc.versionId, '/selected/site.zip', false)
  expect(result.mode).toBe('zip')
  expect(result.warnings.join(' ')).toContain('没有写入磁盘')
})

it('mock respects cancellation, single use, owner/version checks and frozen file allowlisting', async () => {
  const { api } = harness()
  const cancelled = (await api.artifactWebappPickImport('c'))!
  await api.artifactWebappCancelImport(cancelled.importId)
  await expect(api.artifactWebappCommitImport('c', cancelled.importId, '站点')).rejects.toMatchObject({ kind: 'invalid' })
  const staged = (await api.artifactWebappPickImport('c'))!
  await expect(api.artifactWebappCommitImport('other', staged.importId, '站点')).rejects.toMatchObject({ kind: 'invalid' })
  const doc = await api.artifactWebappCommitImport('c', staged.importId, '站点')
  await expect(api.artifactWebappCommitImport('c', staged.importId, '再次使用')).rejects.toMatchObject({ kind: 'invalid' })
  await expect(api.artifactWebappReadFile('other', doc.id, doc.versionId, 'index.html')).rejects.toMatchObject({ kind: 'invalid' })
  await expect(api.artifactWebappReadFile('c', doc.id, doc.versionId, '../index.html')).rejects.toMatchObject({ kind: 'invalid' })
  const next = (await api.artifactWebappPickImport('c'))!
  await expect(api.artifactWebappCommitImport('c', next.importId, '站点', doc.id, 'wrong-version')).rejects.toMatchObject({ message: expect.stringContaining('已更改') })
})

it('consumes an owned import capability on a failed commit, matching native single-use behavior', async () => {
  const { api } = harness()
  const preview = (await api.artifactWebappPickImport('c'))!
  await expect(api.artifactWebappCommitImport('c', preview.importId, '')).rejects.toMatchObject({ kind: 'invalid' })
  await expect(api.artifactWebappCommitImport('c', preview.importId, '不能重试旧许可')).rejects.toMatchObject({ kind: 'invalid' })
})

it('bounds pending import sessions, cancellation frees capacity, and expiry frees capacity before a new pick', async () => {
  const { api } = harness()
  const previews = await Promise.all(Array.from({ length: 4 }, () => api.artifactWebappPickImport('c')))
  await expect(api.artifactWebappPickImport('c')).rejects.toMatchObject({ message: expect.stringContaining('上限') })
  await api.artifactWebappCancelImport(previews[0]!.importId)
  expect(await api.artifactWebappPickImport('c')).toBeTruthy()
  spyOn(Date, 'now').mockReturnValue(previews[1]!.expiresAt + 1)
  expect(await api.artifactWebappPickImport('c')).toBeTruthy()
  await expect(api.artifactWebappCommitImport('c', previews[1]!.importId, '过期导入')).rejects.toMatchObject({ kind: 'invalid' })
})

it('cannot read or export an artifact whose conversation is no longer live', async () => {
  const { api, removeConversation } = harness()
  const preview = (await api.artifactWebappPickImport('c'))!
  const doc = await api.artifactWebappCommitImport('c', preview.importId, '站点')
  removeConversation('c')
  await expect(api.artifactWebappReadFile('c', doc.id, doc.versionId, 'index.html')).rejects.toMatchObject({ kind: 'invalid' })
  await expect(api.artifactWebappExport('c', doc.id, doc.versionId, '/chosen/site.zip', false)).rejects.toMatchObject({ kind: 'invalid' })
})
