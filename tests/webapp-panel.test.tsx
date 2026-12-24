import { afterEach, beforeEach, expect, it, mock, spyOn } from 'bun:test'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { api } from '@/lib/backend'
import type { ArtifactDocument, WebAppPreviewRegistration } from '@/lib/contract'
import { ArtifactPanel, type ArtifactPanelProps } from '@/features/artifact/artifact-panel'

const file = { path: 'index.html', sha256: 'a'.repeat(64), sizeBytes: 20, mimeType: 'text/html', text: true }
const doc: ArtifactDocument = {
  id: 'site', conversationId: 'c', type: 'webapp', title: '站点', versionId: 'v2', versionNumber: 2,
  parentVersionId: 'v1', source: 'user', messageId: null, language: null, sha256: 'hash', createdAt: 1,
  changeSummary: null, revertedFromVersionId: null,
  content: JSON.stringify({ formatVersion: 1, payloadKind: 'importedDist', entryPoint: 'index.html', treeHash: 'b'.repeat(64), files: [file] }),
}
function props(overrides: Partial<ArtifactPanelProps> = {}): ArtifactPanelProps {
  return {
    loading: false, error: null, artifacts: [{ id: 'site', conversationId: 'c', type: 'webapp', title: '站点', currentVersionId: 'v2', updatedAt: 1 }],
    current: doc, displayed: doc, activeId: 'site', versions: [], expanded: false,
    conversationId: 'c', onToggleExpand() {}, onRetryLoad() {}, onSelect() {}, onSelectVersion() {},
    onSave: mock(async () => doc), onRevert: mock(async () => {}), onClose: mock(() => {}), ...overrides,
  }
}
beforeEach(() => {
  spyOn(api, 'artifactTabsGet').mockResolvedValue({ conversationId: 'c', tabIds: [], pinned: [], split: false, activeId: null, expanded: false })
  spyOn(api, 'customArtifactTypeList').mockResolvedValue([])
  spyOn(api, 'artifactWebappPreviewRegister').mockRejectedValue({ message: '原生隔离验证尚未完成，当前仅文件浏览和导出' })
  spyOn(api, 'artifactWebappReadFile').mockImplementation(async (_c, _a, _v, path) => ({ path, mimeType: 'text/html', sizeBytes: 20, text: '<script>displayOnly()</script>', truncated: false }))
})
afterEach(() => { mock.restore() })

it('keeps one main toolbar, switches to read-only files by keyboard and never saves manifests or titles', async () => {
  const input = props()
  const { container, rerender } = render(<ArtifactPanel {...input} />)
  await screen.findByRole('alert')
  expect(screen.getByRole('button', { name: '导入网页产物' })).toBeTruthy()
  const mode = screen.getByRole('radio', { name: '预览' })
  mode.focus()
  fireEvent.keyDown(mode, { key: 'ArrowRight' })
  expect((await screen.findByLabelText('文件内容（只读）')).textContent).toContain('<script>displayOnly()</script>')
  expect(container.querySelector('textarea')).toBeNull()
  expect(screen.queryByRole('textbox', { name: '作品标题' })).toBeNull()
  expect(screen.queryByRole('button', { name: '立即保存' })).toBeNull()
  expect(screen.queryByRole('button', { name: '导出作品' })).toBeNull()
  expect(screen.queryByText('可视化编辑与区域批注')).toBeNull()
  fireEvent.keyDown(window, { key: 's', ctrlKey: true })
  rerender(<ArtifactPanel {...input} displayed={{ ...doc, versionId: 'v1', versionNumber: 1 }} />)
  await waitFor(() => expect(api.artifactWebappReadFile).toHaveBeenCalledWith('c', 'site', 'v1', 'index.html'))
  expect(screen.queryByRole('button', { name: '重新导入产物' })).toBeNull()
  expect(screen.getByRole('button', { name: '返回最新（v2）' })).toBeTruthy()
  expect(input.onSave).not.toHaveBeenCalled()
})

it('provides a compact import entry on an otherwise empty canvas and selects the committed artifact', async () => {
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue({ importId: 'i', entryPoint: 'index.html', files: [file], totalBytes: 20, warnings: [], expiresAt: Date.now() + 60_000 })
  spyOn(api, 'artifactWebappCommitImport').mockResolvedValue(doc)
  const onSelectArtifact = mock(() => {})
  const { container } = render(<ArtifactPanel {...props({ artifacts: [], activeId: null, current: null, displayed: null, onSelectArtifact })} />)
  expect(container.querySelector('header')?.querySelectorAll('button').length).toBe(2)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  await waitFor(() => expect(onSelectArtifact).toHaveBeenCalledWith(doc))
})

it('releases late registrations when canvas is closed even if the host keeps the panel mounted for an exit animation', async () => {
  let resolve!: (result: WebAppPreviewRegistration) => void
  spyOn(api, 'artifactWebappPreviewRegister').mockImplementation(() => new Promise((r) => { resolve = r }))
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const input = props()
  const { container } = render(<ArtifactPanel {...input} />)
  await act(async () => {})
  fireEvent.click(screen.getByRole('button', { name: '关闭画布' }))
  await act(async () => { resolve({ id: 'late', url: 'musecanvas-artifact://localhost/webapp/late/index.html', expiresAt: Date.now() + 60_000 }) })
  expect(container.querySelector('iframe')).toBeNull()
  expect(release).toHaveBeenCalledWith('late')
  expect(input.onClose).toHaveBeenCalledTimes(1)
})
