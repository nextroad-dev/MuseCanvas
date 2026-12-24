import { afterEach, beforeEach, expect, it, mock, spyOn } from 'bun:test'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { ArtifactPanel } from '@/features/artifact/artifact-panel'
import { ArtifactRenderer } from '@/features/artifact/artifact-renderer'
import { api } from '@/lib/backend'
import type { ArtifactDocument } from '@/lib/contract'

const file = { path: 'index.html', sha256: 'a'.repeat(64), sizeBytes: 16, mimeType: 'text/html', text: true }
const document: ArtifactDocument = {
  id: 'imported-site', conversationId: 'webapp-conversation', type: 'webapp', title: 'Imported site',
  versionId: 'import-v1', versionNumber: 1, parentVersionId: null, source: 'user', messageId: null,
  language: null, sha256: 'manifest-digest', changeSummary: null, revertedFromVersionId: null, createdAt: 1,
  content: JSON.stringify({ formatVersion: 1, payloadKind: 'importedDist', entryPoint: 'index.html', treeHash: 'b'.repeat(64), files: [file] }),
}

beforeEach(() => {
  spyOn(api, 'artifactWebappPreviewRegister').mockRejectedValue({ message: 'webappPreviewUnavailable: native validation required' })
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 16, text: '<h1>frozen</h1>', truncated: false })
  spyOn(api, 'artifactTabsGet').mockResolvedValue({ conversationId: document.conversationId, tabIds: [], pinned: [], split: false, activeId: null, expanded: false })
  spyOn(api, 'customArtifactTypeList').mockResolvedValue([])
})
afterEach(() => { mock.restore() })

it('dispatches imported output through the shared renderer without falling back to executable HTML', () => {
  const onViewSource = mock(() => {})
  const { container } = render(<ArtifactRenderer artifact={document} previewActive={false} onViewSource={onViewSource} />)
  expect(screen.getByText('产物文件·只读')).toBeTruthy()
  expect(container.querySelector('iframe')).toBeNull()
  expect(api.artifactWebappPreviewRegister).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: '浏览产物文件' }))
  expect(onViewSource).toHaveBeenCalledTimes(1)
  expect(screen.queryByRole('button', { name: '重新导入产物' })).toBeNull()
})

it('opens the same read-only file mode from the panel recovery action and its toolbar', async () => {
  const onSave = mock(async () => document)
  const { container } = render(<ArtifactPanel
    loading={false} error={null}
    artifacts={[{ id: document.id, conversationId: document.conversationId, type: 'webapp', title: document.title, currentVersionId: document.versionId, updatedAt: 1 }]}
    current={document} displayed={document} activeId={document.id} versions={[]} expanded={false}
    conversationId={document.conversationId}
    onToggleExpand={() => {}} onRetryLoad={() => {}} onSelect={() => {}} onSelectVersion={() => {}}
    onSave={onSave} onRevert={async () => {}} onClose={() => {}}
  />)
  await screen.findByRole('alert')
  fireEvent.click(screen.getByRole('button', { name: '浏览产物文件' }))
  await waitFor(() => expect(screen.getByRole('radio', { name: '文件' }).getAttribute('aria-checked')).toBe('true'))
  expect((await screen.findByLabelText('文件内容（只读）')).textContent).toBe('<h1>frozen</h1>')
  expect(container.querySelector('textarea')).toBeNull()
  expect(onSave).not.toHaveBeenCalled()
})
