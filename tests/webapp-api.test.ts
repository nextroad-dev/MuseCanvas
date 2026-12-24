import { afterEach, expect, it } from 'bun:test'
import * as api from '@/lib/api'

afterEach(() => { Reflect.deleteProperty(window, '__TAURI_INTERNALS__') })

it('sends webapp IPC parameters without host import paths or nested input envelopes', async () => {
  const calls: Array<[string, unknown]> = []
  Object.defineProperty(window, '__TAURI_INTERNALS__', {
    configurable: true,
    value: { invoke: async (name: string, args: unknown) => { calls.push([name, args]); return null } },
  })
  await api.artifactWebappPickImport('c')
  await api.artifactWebappCommitImport('c', 'i', '网页')
  await api.artifactWebappCommitImport('c', 'i2', '更新', 'a', 'v')
  await api.artifactWebappCancelImport('i')
  await api.artifactWebappReadFile('c', 'a', 'v', 'assets/main.js')
  await api.artifactWebappPreviewRegister('c', 'a', 'v')
  await api.artifactWebappPreviewRelease('registration')
  await api.artifactWebappExport('c', 'a', 'v', '/chosen/site.zip', false)
  expect(calls).toEqual([
    ['artifact_webapp_pick_import', { conversationId: 'c' }],
    ['artifact_webapp_commit_import', { conversationId: 'c', importId: 'i', title: '网页', artifactId: null, baseVersionId: null }],
    ['artifact_webapp_commit_import', { conversationId: 'c', importId: 'i2', title: '更新', artifactId: 'a', baseVersionId: 'v' }],
    ['artifact_webapp_cancel_import', { importId: 'i' }],
    ['artifact_webapp_read_file', { conversationId: 'c', artifactId: 'a', versionId: 'v', path: 'assets/main.js' }],
    ['artifact_webapp_preview_register', { conversationId: 'c', artifactId: 'a', versionId: 'v' }],
    ['artifact_webapp_preview_release', { id: 'registration' }],
    ['artifact_webapp_export', { conversationId: 'c', artifactId: 'a', versionId: 'v', path: '/chosen/site.zip', allowOverwrite: false }],
  ])
})
