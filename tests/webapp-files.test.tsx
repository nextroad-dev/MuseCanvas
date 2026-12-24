import { afterEach, expect, it, mock, spyOn } from 'bun:test'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { WebAppFileBrowser } from '@/features/artifact/webapp/file-browser'
import { api } from '@/lib/backend'
import type { ArtifactDocument, WebAppFile } from '@/lib/contract'

const files: WebAppFile[] = [
  { path: 'index.html', sha256: 'a'.repeat(64), sizeBytes: 31, mimeType: 'text/html', text: true },
  { path: 'assets/main.js', sha256: 'b'.repeat(64), sizeBytes: 40, mimeType: 'text/javascript', text: true },
  { path: 'assets/logo.png', sha256: 'c'.repeat(64), sizeBytes: 15, mimeType: 'image/png', text: false },
]
const artifact = { id: 'site', conversationId: 'c', versionId: 'v1' } as ArtifactDocument
afterEach(() => { mock.restore() })

it('labels immutable file identity with user-facing words, never renders text as markup, and supports empty files', async () => {
  const read = spyOn(api, 'artifactWebappReadFile').mockResolvedValueOnce({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: '<img src=x onerror="bad()">', truncated: false }).mockResolvedValueOnce({ path: 'assets/main.js', mimeType: 'text/javascript', sizeBytes: 40, text: '', truncated: false })
  const { container } = render(<WebAppFileBrowser artifact={artifact} files={files} entryPoint="index.html" />)
  expect(await screen.findByLabelText('文件内容（只读）')).toBeTruthy()
  expect(screen.getByText('文件指纹')).toBeTruthy()
  expect(screen.queryByText('SHA-256')).toBeNull()
  expect(container.querySelector('img, script, textarea')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'assets/main.js' }))
  expect(await screen.findByText('（空文件）')).toBeTruthy()
  expect(read).toHaveBeenCalledTimes(2)
})

it('rejects text that does not match the selected frozen file metadata and can retry explicitly', async () => {
  const read = spyOn(api, 'artifactWebappReadFile').mockResolvedValueOnce({ path: 'index.html', mimeType: 'text/javascript', sizeBytes: 99, text: 'wrong-file-payload', truncated: false }).mockResolvedValueOnce({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: 'recovered text', truncated: false })
  render(<WebAppFileBrowser artifact={artifact} files={files} entryPoint="index.html" />)
  await act(async () => {})
  expect(screen.queryByText('wrong-file-payload')).toBeNull()
  expect(screen.getByRole('alert').textContent).toContain('不匹配')
  fireEvent.click(screen.getByRole('button', { name: '重试读取文件' }))
  expect(await screen.findByText('recovered text')).toBeTruthy()
  expect(read).toHaveBeenCalledTimes(2)
})

it('keeps directories in keyboard order and skips their descendants when collapsed', async () => {
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: 'index', truncated: false })
  render(<WebAppFileBrowser artifact={artifact} files={files} entryPoint="index.html" />)
  await screen.findByText('index')
  const main = screen.getByRole('button', { name: 'assets/main.js' })
  const folder = screen.getByText('assets/')
  main.focus()
  fireEvent.keyDown(main, { key: 'Home' })
  expect(document.activeElement === folder).toBe(true)
  fireEvent.keyDown(folder, { key: 'ArrowLeft' })
  expect((folder.parentElement as HTMLDetailsElement).open).toBe(false)
  fireEvent.keyDown(folder, { key: 'ArrowDown' })
  expect(document.activeElement === screen.getByRole('button', { name: 'index.html' })).toBe(true)
  fireEvent.keyDown(document.activeElement!, { key: 'Home' })
  fireEvent.keyDown(folder, { key: 'ArrowRight' })
  expect((folder.parentElement as HTMLDetailsElement).open).toBe(true)
  fireEvent.keyDown(folder, { key: 'ArrowDown' })
  expect(document.activeElement === screen.getByRole('button', { name: 'assets/logo.png' })).toBe(true)
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' })
  expect(document.activeElement === folder).toBe(true)
  fireEvent.keyDown(folder, { key: 'ArrowRight' })
  expect(document.activeElement === screen.getByRole('button', { name: 'assets/logo.png' })).toBe(true)
  fireEvent.keyDown(document.activeElement!, { key: 'End' })
  expect(document.activeElement === screen.getByRole('button', { name: 'index.html' })).toBe(true)
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  expect(document.activeElement === main).toBe(true)
})

it('falls back to the displayed entry when a selected file is absent from a replacement file list', async () => {
  const read = spyOn(api, 'artifactWebappReadFile').mockImplementation(async (_c, _a, _v, path) => {
    const file = files.find((entry) => entry.path === path)!
    return { path, mimeType: file.mimeType, sizeBytes: file.sizeBytes, text: path, truncated: false }
  })
  const { rerender } = render(<WebAppFileBrowser artifact={artifact} files={files} entryPoint="index.html" />)
  await waitFor(() => expect(read).toHaveBeenCalledTimes(1))
  fireEvent.click(screen.getByRole('button', { name: 'assets/main.js' }))
  await waitFor(() => expect(read).toHaveBeenCalledTimes(2))
  rerender(<WebAppFileBrowser artifact={artifact} files={[files[0]!]} entryPoint="index.html" />)
  expect(await screen.findByRole('article', { name: '只读文件 index.html' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'index.html' }).getAttribute('aria-current')).toBe('true')
})
