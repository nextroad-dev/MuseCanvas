import type { Api } from './backend'
import type { ArtifactDocument, WebAppFile, WebAppImportPreview, WebAppManifest } from './contract'
import { parseWebAppManifest } from '@/features/artifact/webapp/manifest'

interface Context {
  hasConversation: (id: string) => boolean
  read: (artifactId: string, versionId?: string) => ArtifactDocument | undefined
  create: (conversationId: string, title: string, content: string) => ArtifactDocument
  update: (artifactId: string, title: string, content: string) => ArtifactDocument
  isStrictOffline: () => boolean
}

type WebAppApi = Pick<Api, 'artifactWebappPickImport' | 'artifactWebappCommitImport' | 'artifactWebappCancelImport' | 'artifactWebappReadFile' | 'artifactWebappPreviewRegister' | 'artifactWebappPreviewRelease' | 'artifactWebappExport'>
function invalid(message: string): never { throw { kind: 'invalid', message } }
async function hash(text: string): Promise<string> {
  const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))
  return Array.from(new Uint8Array(bytes), (value) => value.toString(16).padStart(2, '0')).join('')
}

/** Browser-only metadata demo. Imported site scripts are never executed or injected into srcDoc. */
export function createWebAppMock(ctx: Context): WebAppApi {
  const imports = new Map<string, { conversationId: string; preview: WebAppImportPreview; manifest: WebAppManifest; texts: Map<string, string | null> }>()
  const snapshots = new Map<string, Map<string, string | null>>()
  function pruneImports() {
    for (const [id, pending] of imports) if (pending.preview.expiresAt <= Date.now()) imports.delete(id)
  }
  function read(conversationId: string, artifactId: string, versionId: string) {
    if (!ctx.hasConversation(conversationId)) invalid('会话不存在或已在回收站中')
    const doc = ctx.read(artifactId, versionId)
    if (!doc || doc.id !== artifactId || doc.conversationId !== conversationId || doc.type !== 'webapp') invalid('网页产物版本不存在或不属于此会话')
    const parsed = parseWebAppManifest(doc.content)
    if (!parsed.ok) invalid(parsed.error)
    return parsed.value
  }
  return {
    async artifactWebappPickImport(conversationId) {
      if (!ctx.hasConversation(conversationId)) invalid('会话不存在')
      const texts = new Map<string, string | null>([
        ['index.html', '<!doctype html><html lang="zh"><head><meta charset="UTF-8"><link rel="stylesheet" href="./assets/site.css"></head><body><h1>网页产物演示</h1><script type="module" src="./assets/main.js"></script></body></html>'],
        ['assets/site.css', 'body { font-family: sans-serif; padding: 2rem; }'],
        ['assets/main.js', 'document.querySelector("h1").textContent = "此代码仅展示，不在浏览器 mock 执行";'],
        ['assets/logo.png', null],
      ])
      const files: WebAppFile[] = await Promise.all([...texts].map(async ([path, text]) => ({
        path, sha256: await hash(text ?? 'mock-binary-logo'), sizeBytes: new TextEncoder().encode(text ?? 'mock-binary-logo').length,
        mimeType: path.endsWith('.html') ? 'text/html' : path.endsWith('.css') ? 'text/css' : path.endsWith('.js') ? 'text/javascript' : 'image/png', text: text !== null,
      })))
      const manifest: WebAppManifest = { formatVersion: 1, payloadKind: 'importedDist', entryPoint: 'index.html', treeHash: await hash(JSON.stringify(files)), files }
      const preview: WebAppImportPreview = {
        importId: crypto.randomUUID(), entryPoint: 'index.html', files, totalBytes: files.reduce((total, file) => total + file.sizeBytes, 0), expiresAt: Date.now() + 10 * 60_000,
        warnings: ['浏览器演示仅使用内置示例文件，没有读取本机 dist。真实目录选择和文件导出仅在桌面端可用。', '原生隔离验证尚未完成，当前仅文件浏览和导出；浏览器不会运行示例站点。', '仅承诺相对 base 与 hash 路由，不保证根路径资源或 history 路由。'],
      }
      // Recheck after asynchronous hashing, so simultaneous picks share the same bound.
      if (!ctx.hasConversation(conversationId)) invalid('会话不存在或已在回收站中')
      pruneImports()
      if (imports.size >= 4) invalid('待确认的网页导入已达上限，请先确认或取消其他导入')
      imports.set(preview.importId, { conversationId, preview, manifest, texts })
      return structuredClone(preview)
    },
    async artifactWebappCommitImport(conversationId, importId, title, artifactId = null, baseVersionId = null) {
      const staged = imports.get(importId)
      if (!staged || staged.conversationId !== conversationId) invalid('导入预检不存在或不属于此会话')
      if (staged.preview.expiresAt <= Date.now()) { imports.delete(importId); invalid('导入预检已过期，请重新选择目录') }
      // Native confirmation takes an owned capability before validating publication.
      // Even a failed commit must use a fresh preflight, but a foreign owner cannot consume it.
      imports.delete(importId)
      if (!ctx.hasConversation(conversationId)) invalid('会话不存在或已在回收站中')
      if (!title.trim() || Array.from(title.trim()).length > 256) invalid('标题须为 1–256 个字符')
      if (Boolean(artifactId) !== Boolean(baseVersionId)) invalid('重新导入必须同时指定作品和基版本')
      if (artifactId) {
        const current = ctx.read(artifactId)
        if (!current || current.type !== 'webapp' || current.conversationId !== conversationId) invalid('网页产物不存在或不属于此会话')
        if (current.versionId !== baseVersionId) invalid('作品已更改，请重新加载')
      }
      const content = JSON.stringify(staged.manifest)
      const doc = artifactId ? ctx.update(artifactId, title.trim(), content) : ctx.create(conversationId, title.trim(), content)
      snapshots.set(staged.manifest.treeHash, staged.texts)
      return doc
    },
    async artifactWebappCancelImport(importId) { imports.delete(importId); pruneImports() },
    async artifactWebappReadFile(conversationId, artifactId, versionId, path) {
      const manifest = read(conversationId, artifactId, versionId)
      const file = manifest.files.find((item) => item.path === path)
      if (!file) invalid('文件不在当前冻结清单中')
      const raw = snapshots.get(manifest.treeHash)?.get(path)
      if (raw === undefined) invalid('产物文件缺失')
      const bytes = raw === null ? null : new TextEncoder().encode(raw)
      // Decode in streaming mode to omit, rather than replace, an incomplete final UTF-8 sequence.
      const text = bytes ? new TextDecoder().decode(bytes.slice(0, 256 * 1024), { stream: bytes.length > 256 * 1024 }) : null
      return { path, mimeType: file.mimeType, sizeBytes: file.sizeBytes, text, truncated: Boolean(bytes && bytes.length > 256 * 1024) }
    },
    async artifactWebappPreviewRegister(conversationId, artifactId, versionId) {
      read(conversationId, artifactId, versionId)
      if (ctx.isStrictOffline()) invalid('严格离线模式已停用网页产物预览；仅文件浏览和导出可用。')
      invalid('原生隔离验证尚未完成，当前仅文件浏览和导出。浏览器演示不会执行导入的站点。')
    },
    async artifactWebappPreviewRelease(_id) {},
    async artifactWebappExport(conversationId, artifactId, versionId, path, _allowOverwrite) {
      const manifest = read(conversationId, artifactId, versionId)
      return { path, bytesWritten: manifest.files.reduce((total, file) => total + file.sizeBytes, 0), sha256: manifest.treeHash, mode: 'zip', sidecarPath: null, warnings: ['浏览器仅模拟导出，没有写入磁盘；真实导出为包含可运行脚本的站点 ZIP。'] }
    },
  }
}
