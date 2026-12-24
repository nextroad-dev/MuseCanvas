import { afterEach, expect, it, mock, spyOn } from 'bun:test'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { StrictMode } from 'react'
import { api } from '@/lib/backend'
import type { ArtifactDocument, WebAppImportPreview } from '@/lib/contract'
import { WebAppImportButton } from '@/features/artifact/webapp/import-button'

const preview: WebAppImportPreview = {
  importId: 'import-1', entryPoint: 'index.html', totalBytes: 20, warnings: ['根路径资源未承诺兼容'], expiresAt: Date.now() + 60_000,
  files: [{ path: 'index.html', sha256: 'a'.repeat(64), sizeBytes: 20, mimeType: 'text/html', text: true }],
}
function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((a, b) => { resolve = a; reject = b })
  return { promise, resolve, reject }
}
afterEach(() => { mock.restore() })

it('preflights directory metadata and warnings, requires a title and commits then selects the new artifact', async () => {
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue(preview)
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  const doc = { id: 'new', type: 'webapp' } as ArtifactDocument
  const commit = spyOn(api, 'artifactWebappCommitImport').mockResolvedValue(doc)
  const onImported = mock(() => {})
  render(<WebAppImportButton conversationId="c" onImported={onImported} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  expect(await screen.findByText('根路径资源未承诺兼容')).toBeTruthy()
  expect(screen.getAllByText('index.html').length).toBeGreaterThan(0)
  expect(screen.getByText(/产物.*只读/)).toBeTruthy()
  fireEvent.change(screen.getByRole('textbox', { name: '网页产物标题' }), { target: { value: '' } })
  expect((screen.getByRole('button', { name: '确认导入' }) as HTMLButtonElement).disabled).toBe(true)
  fireEvent.change(screen.getByRole('textbox', { name: '网页产物标题' }), { target: { value: '我的站点' } })
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  await waitFor(() => expect(onImported).toHaveBeenCalledWith(doc))
  expect(commit).toHaveBeenCalledWith('c', 'import-1', '我的站点', null, null)
  expect(cancel).not.toHaveBeenCalled()
})

it('cancels late native picker results after Escape without committing and restores focus', async () => {
  const pending = deferred<WebAppImportPreview | null>()
  spyOn(api, 'artifactWebappPickImport').mockReturnValue(pending.promise)
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  const commit = spyOn(api, 'artifactWebappCommitImport')
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  const trigger = screen.getByRole('button', { name: '导入网页产物' })
  trigger.focus()
  await act(async () => { fireEvent.click(trigger) })
  fireEvent.keyDown(window, { key: 'Escape' })
  await act(async () => { pending.resolve(preview) })
  expect(cancel).toHaveBeenCalledWith('import-1')
  expect(commit).not.toHaveBeenCalled()
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(document.activeElement).toBe(trigger)
})

it('cancels staged imports on unmount and reimports only with the exact current base version', async () => {
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue(preview)
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  const commit = spyOn(api, 'artifactWebappCommitImport').mockRejectedValue({ message: '作品已更改，请重新加载' })
  const { unmount } = render(<WebAppImportButton conversationId="c" artifactId="web" baseVersionId="v2" title="站点" onImported={() => {}} />)
  fireEvent.click(screen.getByRole('button', { name: '重新导入产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  await waitFor(() => expect(commit).toHaveBeenCalledWith('c', 'import-1', '站点', 'web', 'v2'))
  expect(await screen.findByRole('alert')).toBeTruthy()
  unmount()
  expect(cancel).toHaveBeenCalledWith('import-1')
})

it('handles native picker cancellation and failure without creating an artifact, and can retry explicitly', async () => {
  const pick = spyOn(api, 'artifactWebappPickImport').mockResolvedValueOnce(null).mockRejectedValueOnce({ message: '所选目录没有 index.html' }).mockResolvedValueOnce(preview)
  const commit = spyOn(api, 'artifactWebappCommitImport')
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '导入网页产物' })) })
  expect(screen.queryByRole('alertdialog')).toBeNull()
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '导入网页产物' })) })
  expect(screen.getByRole('alert').textContent).toContain('没有 index.html')
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重新选择目录' })) })
  expect(screen.getByRole('textbox', { name: '网页产物标题' })).toBeTruthy()
  expect(pick).toHaveBeenCalledTimes(3)
  fireEvent.click(screen.getByRole('button', { name: '取消' }))
  expect(cancel).toHaveBeenCalledWith('import-1')
  expect(commit).not.toHaveBeenCalled()
})

it('does not resurrect a cancelled picker or select a result after a conversation switch', async () => {
  const pending = deferred<WebAppImportPreview | null>()
  const pick = spyOn(api, 'artifactWebappPickImport').mockReturnValue(pending.promise)
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  const selected = mock(() => {})
  const { rerender } = render(<WebAppImportButton conversationId="first" onImported={selected} />)
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '导入网页产物' })) })
  rerender(<WebAppImportButton conversationId="second" onImported={selected} />)
  rerender(<WebAppImportButton conversationId="first" onImported={selected} />)
  await act(async () => { pending.resolve(preview) })
  expect(pick).toHaveBeenCalledTimes(1)
  expect(cancel).toHaveBeenCalledWith('import-1')
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(selected).not.toHaveBeenCalled()
})

it('refuses an expired preflight and requires a fresh directory selection', async () => {
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue({ ...preview, expiresAt: Date.now() - 1 })
  const commit = spyOn(api, 'artifactWebappCommitImport')
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  expect((await screen.findByRole('alert')).textContent).toContain('已过期')
  expect((screen.getByRole('button', { name: '确认导入' }) as HTMLButtonElement).disabled).toBe(true)
  fireEvent.click(screen.getByRole('button', { name: '取消' }))
  expect(cancel).toHaveBeenCalledWith('import-1')
  expect(commit).not.toHaveBeenCalled()
})

it('opens the native picker only once under the application StrictMode lifecycle', async () => {
  const pick = spyOn(api, 'artifactWebappPickImport').mockResolvedValue(preview)
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  render(<StrictMode><WebAppImportButton conversationId="c" onImported={() => {}} /></StrictMode>)
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '导入网页产物' })) })
  expect(screen.getByRole('textbox', { name: '网页产物标题' })).toBeTruthy()
  expect(pick).toHaveBeenCalledTimes(1)
  expect(cancel).not.toHaveBeenCalled()
})

it('rechecks preflight expiry at confirmation even when a background timer has not fired', async () => {
  const now = Date.now()
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue({ ...preview, expiresAt: now + 60_000 })
  const commit = spyOn(api, 'artifactWebappCommitImport')
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  spyOn(Date, 'now').mockReturnValue(now + 60_001)
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  expect(screen.getByRole('alert').textContent).toContain('已过期')
  expect(commit).not.toHaveBeenCalled()
  expect(cancel).toHaveBeenCalledWith('import-1')
  expect((screen.getByRole('button', { name: '确认导入' }) as HTMLButtonElement).disabled).toBe(true)
})

it('disposes an already expired staged import without requiring a cancel click', async () => {
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue({ ...preview, expiresAt: Date.now() - 1 })
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('alert')
  expect(cancel).toHaveBeenCalledTimes(1)
  expect(cancel).toHaveBeenCalledWith('import-1')
  fireEvent.click(screen.getByRole('button', { name: '取消' }))
  expect(cancel).toHaveBeenCalledTimes(1)
})

it('does not offer to resubmit a consumed capability after a failed native commit', async () => {
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue(preview)
  const commit = spyOn(api, 'artifactWebappCommitImport').mockRejectedValue({ message: '产物文件已损坏，请重新选择目录' })
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  expect((await screen.findByRole('alert')).textContent).toContain('已损坏')
  expect((screen.getByRole('button', { name: '确认导入' }) as HTMLButtonElement).disabled).toBe(true)
  expect(screen.getByRole('button', { name: '重新选择目录' })).toBeTruthy()
  expect(cancel).toHaveBeenCalledWith('import-1')
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  expect(commit).toHaveBeenCalledTimes(1)
})

it('does not cancel an authoritative commit mid-transaction, but cleans its failed staging after unmount', async () => {
  const pending = deferred<ArtifactDocument>()
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue(preview)
  spyOn(api, 'artifactWebappCommitImport').mockReturnValue(pending.promise)
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  const selected = mock(() => {})
  const { unmount } = render(<WebAppImportButton conversationId="c" onImported={selected} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.getByRole('alertdialog')).toBeTruthy()
  unmount()
  expect(cancel).not.toHaveBeenCalled()
  await act(async () => { pending.reject({ message: '源文件损坏' }) })
  expect(cancel).toHaveBeenCalledWith('import-1')
  expect(selected).not.toHaveBeenCalled()
})

it('treats staged and late cancellation failures as disposable, never reopening a cancelled import', async () => {
  const pending = deferred<WebAppImportPreview | null>()
  spyOn(api, 'artifactWebappPickImport').mockReturnValueOnce(pending.promise).mockResolvedValueOnce(preview)
  const cancel = spyOn(api, 'artifactWebappCancelImport').mockRejectedValue({ message: '许可已不存在' })
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '导入网页产物' })) })
  fireEvent.keyDown(window, { key: 'Escape' })
  await act(async () => { pending.resolve(preview) })
  expect(screen.queryByRole('alertdialog')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '取消' })) })
  expect(cancel).toHaveBeenCalledTimes(2)
  expect(screen.queryByRole('alertdialog')).toBeNull()
})

it.each(['file', 'total'])('allows a valid larger import while explaining its %s preview limit', async (limit) => {
  const large = 16 * 1024 * 1024
  const files = limit === 'file'
    ? [{ ...preview.files[0]!, sizeBytes: large + 1 }]
    : [...preview.files, ...['assets/one.bin', 'assets/two.bin'].map((path) => ({ path, sha256: 'b'.repeat(64), sizeBytes: large, mimeType: 'application/octet-stream', text: false }))]
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue({ ...preview, files, totalBytes: files.reduce((total, file) => total + file.sizeBytes, 0) })
  const imported = { id: 'large-site', type: 'webapp' } as ArtifactDocument
  const commit = spyOn(api, 'artifactWebappCommitImport').mockResolvedValue(imported)
  const selected = mock(() => {})
  render(<WebAppImportButton conversationId="c" onImported={selected} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  const note = screen.getByRole('status')
  expect(note.textContent).toContain('超过运行预览限制')
  expect(note.textContent).toContain('仅文件浏览和导出')
  expect(note.textContent).toContain('20 MiB')
  expect(note.textContent).toContain('100 MiB')
  expect((screen.getByRole('button', { name: '确认导入' }) as HTMLButtonElement).disabled).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: '确认导入' }))
  await waitFor(() => expect(selected).toHaveBeenCalledWith(imported))
  expect(commit).toHaveBeenCalledTimes(1)
})

it('does not call an output too large when it is exactly on both preview byte limits', async () => {
  const sizeBytes = 16 * 1024 * 1024
  spyOn(api, 'artifactWebappPickImport').mockResolvedValue({ ...preview, files: [
    { ...preview.files[0]!, sizeBytes },
    { path: 'assets/exact.bin', sha256: 'b'.repeat(64), sizeBytes, mimeType: 'application/octet-stream', text: false },
  ], totalBytes: 32 * 1024 * 1024 })
  spyOn(api, 'artifactWebappCancelImport').mockResolvedValue(undefined)
  render(<WebAppImportButton conversationId="c" onImported={() => {}} />)
  fireEvent.click(screen.getByRole('button', { name: '导入网页产物' }))
  await screen.findByRole('textbox', { name: '网页产物标题' })
  expect(screen.queryByText(/超过运行预览限制/)).toBeNull()
  expect((screen.getByRole('button', { name: '确认导入' }) as HTMLButtonElement).disabled).toBe(false)
})
