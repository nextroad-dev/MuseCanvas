import { afterEach, beforeEach, expect, it, mock, spyOn } from 'bun:test'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { StrictMode } from 'react'
import { api } from '@/lib/backend'
import type { ArtifactDocument, RuntimePreferences, WebAppFileContent, WebAppPreviewRegistration } from '@/lib/contract'
import { WebAppArtifactView } from '@/features/artifact/webapp/webapp-view'
import { getState, setStrictOffline } from '@/state/store'

const files = [
  { path: 'index.html', sha256: 'a'.repeat(64), sizeBytes: 31, mimeType: 'text/html', text: true },
  { path: 'assets/main.js', sha256: 'b'.repeat(64), sizeBytes: 40, mimeType: 'text/javascript', text: true },
  { path: 'assets/logo.png', sha256: 'c'.repeat(64), sizeBytes: 15, mimeType: 'image/png', text: false },
]
const doc: ArtifactDocument = {
  id: 'web', conversationId: 'c', type: 'webapp', title: '站点', versionId: 'v2', versionNumber: 2,
  parentVersionId: 'v1', source: 'user', messageId: null, language: null, sha256: '', createdAt: 1,
  changeSummary: null, revertedFromVersionId: null,
  content: JSON.stringify({ formatVersion: 1, payloadKind: 'importedDist', entryPoint: 'index.html', treeHash: 'd'.repeat(64), files }),
}

function registration(id: string, url = `musecanvas-artifact://localhost/webapp/${id}/index.html`): WebAppPreviewRegistration {
  return { id, url, expiresAt: Date.now() + 60_000 }
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((a, b) => { resolve = a; reject = b })
  return { promise, resolve, reject }
}

let manualFrameError = false
beforeEach(() => {
  // happy-dom has no native custom-protocol loader. Keep real iframe DOM nodes, but
  // suppress its synthetic disabled-loader errors; load/error are exercised explicitly.
  const originalDispatch = HTMLIFrameElement.prototype.dispatchEvent
  manualFrameError = false
  spyOn(HTMLIFrameElement.prototype, 'dispatchEvent').mockImplementation(function (this: HTMLIFrameElement, event: Event) {
    if (event.type === 'error' && !manualFrameError) return true
    return originalDispatch.call(this, event)
  })
  const originalError = console.error
  spyOn(console, 'error').mockImplementation((...args) => {
    if (args[0] instanceof Error && args[0].message.includes('Iframe page loading is disabled')) return
    originalError(...args)
  })
})

afterEach(async () => {
  mock.restore()
  if (getState().strictOffline || getState().webappPreviewOfflineBlocked) {
    const stub = spyOn(api, 'strictOfflineSet').mockResolvedValue({ strictOffline: false } as never)
    await act(async () => { await setStrictOffline(false) })
    stub.mockRestore()
  }
})

it('shows a clear native validation gate without executing the manifest or offering an editable source', async () => {
  spyOn(api, 'artifactWebappPreviewRegister').mockRejectedValue({ message: 'webappPreviewUnavailable: 当前发行构建尚未通过原生 WebView 多文件协议与导航隔离验证，网页项目运行预览已禁用。' })
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  expect((await screen.findByRole('alert')).textContent).toContain('原生隔离验证尚未完成')
  expect(screen.getByText('产物文件·只读')).toBeTruthy()
  expect(screen.getByRole('button', { name: '导出可运行站点 ZIP' })).toBeTruthy()
  expect(container.querySelector('iframe')).toBeNull()
  expect(container.querySelector('textarea')).toBeNull()
  expect(screen.getByRole('button', { name: '重新预览' })).toBeTruthy()
})

it('isolates deferred registrations per version, retry and close; always uses the webapp release namespace', async () => {
  const first = deferred<WebAppPreviewRegistration>()
  const second = deferred<WebAppPreviewRegistration>()
  const third = deferred<WebAppPreviewRegistration>()
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise).mockReturnValueOnce(third.promise)
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const htmlRelease = spyOn(api, 'artifactPreviewRelease').mockResolvedValue(undefined)
  const { container, rerender, unmount } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  rerender(<WebAppArtifactView artifact={{ ...doc, versionId: 'v1', versionNumber: 1 }} />)
  await act(async () => { second.resolve(registration('new')) })
  expect(container.querySelector('iframe')?.getAttribute('src')).toContain('/new/')
  expect(container.querySelector('iframe')?.getAttribute('sandbox')).toBe('allow-scripts')
  expect(container.querySelector('iframe')?.hasAttribute('srcdoc')).toBe(false)
  await act(async () => { first.resolve(registration('old')) })
  expect(release).toHaveBeenCalledWith('old')
  expect(container.querySelector('iframe')?.getAttribute('src')).toContain('/new/')
  fireEvent.click(screen.getByRole('button', { name: '重新预览' }))
  expect(container.querySelector('iframe')).toBeNull()
  expect(release).toHaveBeenCalledWith('new')
  await act(async () => {})
  unmount()
  await act(async () => { third.resolve(registration('late-close')) })
  expect(release).toHaveBeenCalledWith('late-close')
  expect(register).toHaveBeenNthCalledWith(2, 'c', 'web', 'v1')
  expect(htmlRelease).not.toHaveBeenCalled()
})

it('unmounts and releases a frame on strict-offline; pending results cannot reattach and no new registration is made', async () => {
  const pending = deferred<WebAppPreviewRegistration>()
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValueOnce(registration('live')).mockReturnValueOnce(pending.promise)
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  spyOn(api, 'strictOfflineSet').mockImplementation(async (offline) => ({ strictOffline: offline }) as never)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await waitFor(() => expect(container.querySelector('iframe')).not.toBeNull())
  await act(async () => { await setStrictOffline(true) })
  expect(container.querySelector('iframe')).toBeNull()
  expect(release).toHaveBeenCalledWith('live')
  expect(screen.getByText(/严格离线.*预览/)).toBeTruthy()
  expect(register).toHaveBeenCalledTimes(1)
  await act(async () => { await setStrictOffline(false) })
  expect(register).toHaveBeenCalledTimes(2)
  await act(async () => { await setStrictOffline(true); pending.resolve(registration('late-offline')) })
  expect(container.querySelector('iframe')).toBeNull()
  expect(release).toHaveBeenCalledWith('late-offline')
})

it('removes the frame before native strict-offline acknowledgement and keeps it removed on native failure', async () => {
  const policy = deferred<never>()
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(registration('live'))
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  spyOn(api, 'strictOfflineSet').mockReturnValue(policy.promise)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await waitFor(() => expect(container.querySelector('iframe')).not.toBeNull())
  let toggle!: Promise<unknown>
  act(() => { toggle = setStrictOffline(true) })
  expect(container.querySelector('iframe')).toBeNull()
  expect(release).toHaveBeenCalledWith('live')
  await act(async () => { policy.reject({ message: 'native unavailable' }); await toggle })
  expect(container.querySelector('iframe')).toBeNull()
  expect(getState().strictOffline).toBe(false)
  expect(getState().webappPreviewOfflineBlocked).toBe(true)
  expect(register).toHaveBeenCalledTimes(1)
})

it('does not let a late disable-policy response reopen previews after a newer offline request', async () => {
  const olderDisable = deferred<RuntimePreferences>()
  const newerEnable = deferred<RuntimePreferences>()
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(registration('live'))
  spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  spyOn(api, 'strictOfflineSet').mockReturnValueOnce(olderDisable.promise).mockReturnValueOnce(newerEnable.promise)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await waitFor(() => expect(container.querySelector('iframe')).not.toBeNull())
  let older!: Promise<unknown>
  let newer!: Promise<unknown>
  act(() => { older = setStrictOffline(false); newer = setStrictOffline(true) })
  expect(container.querySelector('iframe')).toBeNull()
  await act(async () => { olderDisable.resolve({ strictOffline: false } as RuntimePreferences); await older })
  expect(container.querySelector('iframe')).toBeNull()
  expect(getState().webappPreviewOfflineBlocked).toBe(true)
  expect(register).toHaveBeenCalledTimes(1)
  await act(async () => { newerEnable.resolve({ strictOffline: true } as RuntimePreferences); await newer })
  expect(getState().strictOffline).toBe(true)
})

it('cancels a pending attempt, releases its late registration and only retries explicitly', async () => {
  const pending = deferred<WebAppPreviewRegistration>()
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockReturnValueOnce(pending.promise).mockRejectedValueOnce({ message: '原生隔离验证尚未完成' })
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  fireEvent.click(screen.getByRole('button', { name: '取消预览' }))
  await act(async () => { pending.resolve(registration('cancelled')) })
  expect(container.querySelector('iframe')).toBeNull()
  expect(release).toHaveBeenCalledWith('cancelled')
  expect(register).toHaveBeenCalledTimes(1)
  fireEvent.click(screen.getByRole('button', { name: '重新预览' }))
  expect((await screen.findByRole('alert')).textContent).toContain('原生隔离验证尚未完成')
  expect(register).toHaveBeenCalledTimes(2)
})

it('does not mount network or srcDoc URLs returned by an invalid preview provider', async () => {
  spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(registration('bad', 'https://example.com/imported/index.html'))
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  expect((await screen.findByRole('alert')).textContent).toContain('不受支持的隔离地址')
  expect(release).toHaveBeenCalledWith('bad')
  expect(container.querySelector('iframe')).toBeNull()
})

it('never registers unsupported manifests while preserving their safe file listing and runnable export', async () => {
  const register = spyOn(api, 'artifactWebappPreviewRegister')
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: 'readable', truncated: false })
  const content = JSON.stringify({ ...JSON.parse(doc.content), formatVersion: 9 })
  render(<WebAppArtifactView artifact={{ ...doc, content }} />)
  expect(screen.getByRole('alert').textContent).toContain('不支持')
  fireEvent.click(screen.getByRole('button', { name: '浏览产物文件' }))
  expect(await screen.findByText('readable')).toBeTruthy()
  expect(screen.getByRole('button', { name: '导出可运行站点 ZIP' })).toBeTruthy()
  expect(register).not.toHaveBeenCalled()
})

it('registers one preview per pane under StrictMode and releases it when switching to files', async () => {
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(registration('strict'))
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: 'only text', truncated: false })
  const { container, rerender } = render(<StrictMode><WebAppArtifactView artifact={doc} /></StrictMode>)
  await waitFor(() => expect(container.querySelector('iframe')).not.toBeNull())
  expect(register).toHaveBeenCalledTimes(1)
  rerender(<StrictMode><WebAppArtifactView artifact={doc} filesMode /></StrictMode>)
  expect(container.querySelector('iframe')).toBeNull()
  expect(release).toHaveBeenCalledTimes(1)
  expect(release).toHaveBeenCalledWith('strict')
  expect(await screen.findByText('only text')).toBeTruthy()
})

it('reads only selected text paths for the displayed historical version, ignores late reads and displays binary metadata', async () => {
  const old = deferred<WebAppFileContent>()
  const read = spyOn(api, 'artifactWebappReadFile').mockReturnValueOnce(old.promise).mockResolvedValue({ path: 'assets/main.js', mimeType: 'text/javascript', sizeBytes: 40, text: 'safeTextOnly()', truncated: true })
  const register = spyOn(api, 'artifactWebappPreviewRegister')
  const historical = { ...doc, versionId: 'v1', versionNumber: 1 }
  const { container } = render(<WebAppArtifactView artifact={historical} filesMode />)
  expect(screen.getByRole('navigation', { name: '产物文件树' })).toBeTruthy()
  await waitFor(() => expect(read).toHaveBeenCalledWith('c', 'web', 'v1', 'index.html'))
  fireEvent.click(screen.getByRole('button', { name: 'assets/main.js' }))
  expect(await screen.findByText('safeTextOnly()')).toBeTruthy()
  expect(screen.getByText(/256 KiB/)).toBeTruthy()
  await act(async () => { old.resolve({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: '<script>lateDoNotExecute()</script>', truncated: false }) })
  expect(screen.queryByText('<script>lateDoNotExecute()</script>')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'assets/logo.png' }))
  expect(screen.getByText(/二进制文件/)).toBeTruthy()
  expect(screen.getByText('image/png')).toBeTruthy()
  expect(read).toHaveBeenCalledTimes(2)
  expect(register).not.toHaveBeenCalled()
  expect(container.querySelector('textarea, iframe')).toBeNull()
})

it('exports the displayed version only after explicit runnable-script acknowledgement and native path selection', async () => {
  const pick = spyOn(api, 'artifactPickExportPath').mockResolvedValue({ path: '/chosen/site.zip', overwriteConfirmed: true })
  const exportSite = spyOn(api, 'artifactWebappExport').mockResolvedValue({ path: '/chosen/site.zip', bytesWritten: 200, sha256: 'hash', mode: 'zip', sidecarPath: null, warnings: ['保留脚本'] })
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: '', truncated: false })
  render(<WebAppArtifactView artifact={{ ...doc, versionId: 'v1', versionNumber: 1 }} filesMode />)
  fireEvent.click(screen.getByRole('button', { name: '导出可运行站点 ZIP' }))
  expect((screen.getByRole('button', { name: '选择位置并导出' }) as HTMLButtonElement).disabled).toBe(true)
  expect(pick).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('checkbox', { name: /脚本/ }))
  fireEvent.click(screen.getByRole('button', { name: '选择位置并导出' }))
  await waitFor(() => expect(exportSite).toHaveBeenCalledWith('c', 'web', 'v1', '/chosen/site.zip', true))
  expect(pick).toHaveBeenCalledWith('站点-v1-runnable.zip', 'zip')
  expect(await screen.findByText(/已导出至/)).toBeTruthy()
})

it('rejects an isolated URL that names a different capability instead of releasing the wrong live frame later', async () => {
  spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(registration('owned', 'musecanvas-artifact://localhost/webapp/unowned/index.html'))
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  expect(container.querySelector('iframe') === null).toBe(true)
  expect(screen.getByRole('alert').textContent).toContain('不受支持的隔离地址')
  expect(release).toHaveBeenCalledWith('owned')
})

it('fails closed when a provider cannot state the registration expiry', async () => {
  spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue({ id: 'no-expiry', url: 'musecanvas-artifact://localhost/webapp/no-expiry/index.html' } as WebAppPreviewRegistration)
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  expect(container.querySelector('iframe') === null).toBe(true)
  expect(screen.getByRole('alert').textContent).toContain('有效期')
  expect(release).toHaveBeenCalledWith('no-expiry')
})

it('unloads even an already loaded document when its registration expires and only retries explicitly', async () => {
  const result = { id: 'expiring', url: 'musecanvas-artifact://localhost/webapp/expiring/index.html', expiresAt: Date.now() + 30_000 }
  let expire: (() => void) | undefined
  const originalTimeout = window.setTimeout.bind(window)
  spyOn(window, 'setTimeout').mockImplementation(((callback: TimerHandler, timeout?: number, ...args: unknown[]) => {
    if (typeof callback === 'function' && timeout && timeout > 20_000 && timeout < 40_000) {
      expire = callback as () => void
      return 123_456
    }
    return originalTimeout(callback, timeout, ...args)
  }) as typeof window.setTimeout)
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(result)
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  expect(container.querySelector('iframe') !== null).toBe(true)
  fireEvent.load(container.querySelector('iframe')!)
  expect(screen.getByRole('status').textContent).toContain('未检查')
  expect(expire).toBeDefined()
  spyOn(Date, 'now').mockReturnValue(result.expiresAt + 1)
  act(() => { expire!() })
  expect(container.querySelector('iframe') === null).toBe(true)
  expect(release).toHaveBeenCalledWith('expiring')
  expect(screen.getByRole('alert').textContent).toContain('已过期')
  expect(register).toHaveBeenCalledTimes(1)
  expect(screen.getByRole('button', { name: '重新预览' })).toBeTruthy()
})

it('shows the imported output identity on demand without inventing source or build results', async () => {
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: '', truncated: false })
  render(<WebAppArtifactView artifact={doc} filesMode />)
  await screen.findByLabelText('文件内容（只读）')
  const info = screen.getByText('产物信息')
  expect(info.closest('details')?.open).toBe(false)
  expect(screen.getByText('导入 dist（不含源工程，未执行构建）')).toBeTruthy()
  expect(screen.getByText('86 B')).toBeTruthy()
  expect(screen.getByText('d'.repeat(64))).toBeTruthy()
  expect(screen.queryByText(/构建成功|运行正常|源码 v/)).toBeNull()
})

it('moves keyboard focus into the file view and restores a stable preview focus target on return', async () => {
  spyOn(api, 'artifactWebappPreviewRegister').mockRejectedValue({ message: '原生隔离验证尚未完成' })
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: 'read only', truncated: false })
  render(<WebAppArtifactView artifact={doc} />)
  const browse = await screen.findByRole('button', { name: '浏览产物文件' })
  browse.focus()
  await act(async () => { fireEvent.click(browse) })
  expect(document.activeElement === screen.getByRole('button', { name: 'index.html' })).toBe(true)
  const back = screen.getByRole('button', { name: '返回产物预览' })
  back.focus()
  await act(async () => { fireEvent.click(back) })
  expect(document.activeElement === screen.getByRole('region', { name: '站点 · 产物 v2' })).toBe(true)
})

it.each(['http://musecanvas-artifact.localhost', 'https://musecanvas-artifact.localhost'])('accepts the backend-owned platform alias %s without granting same-origin or srcDoc access', async (origin) => {
  spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(registration('platform', `${origin}/webapp/platform/index.html`))
  spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  const frame = container.querySelector('iframe')
  expect(frame?.getAttribute('src')).toBe(`${origin}/webapp/platform/index.html`)
  expect(frame?.getAttribute('sandbox')).toBe('allow-scripts')
  expect(frame?.hasAttribute('srcdoc')).toBe(false)
})

it.each(['not a URL', 'file:///webapp/provider/index.html', 'https://example.com/webapp/provider/index.html'])('rejects an invalid provider URL %s and tolerates failed idempotent release', async (url) => {
  spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(registration('provider', url))
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockRejectedValue({ message: '注册已释放' })
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  expect((await screen.findByRole('alert')).textContent).toContain('不受支持的隔离地址')
  expect(container.querySelector('iframe') === null).toBe(true)
  expect(release).toHaveBeenCalledTimes(1)
})

it('rejects a registration that has expired before its response arrives', async () => {
  const result = { ...registration('stale'), expiresAt: Date.now() - 1 }
  spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValue(result)
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  expect((await screen.findByRole('alert')).textContent).toContain('已过期')
  expect(container.querySelector('iframe') === null).toBe(true)
  expect(release).toHaveBeenCalledWith('stale')
})

it('releases a failed iframe document and offers a fresh explicit registration instead of claiming the site works', async () => {
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValueOnce(registration('document-error')).mockRejectedValueOnce({ message: '快照文件缺失' })
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  manualFrameError = true
  fireEvent.error(container.querySelector('iframe')!)
  expect(container.querySelector('iframe') === null).toBe(true)
  expect(release).toHaveBeenCalledWith('document-error')
  expect(screen.getByRole('alert').textContent).toContain('文档加载失败')
  fireEvent.click(screen.getByRole('button', { name: '重新预览' }))
  expect((await screen.findByRole('alert')).textContent).toContain('快照文件缺失')
  expect(register).toHaveBeenCalledTimes(2)
  expect(screen.queryByText(/运行正常/)).toBeNull()
})

it('removes a running frame while its pane is inactive and only registers again when activated', async () => {
  const register = spyOn(api, 'artifactWebappPreviewRegister').mockResolvedValueOnce(registration('visible')).mockResolvedValueOnce(registration('reactivated'))
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  const { container, rerender } = render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  expect(container.querySelector('iframe') !== null).toBe(true)
  rerender(<WebAppArtifactView artifact={doc} previewActive={false} />)
  expect(container.querySelector('iframe') === null).toBe(true)
  expect(release).toHaveBeenCalledWith('visible')
  expect(register).toHaveBeenCalledTimes(1)
  rerender(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  expect(container.querySelector('iframe')?.getAttribute('src')).toContain('/reactivated/')
})

it('keeps export cancellation and errors recoverable, without exporting before a native path exists', async () => {
  const pick = spyOn(api, 'artifactPickExportPath').mockResolvedValueOnce(null).mockResolvedValue({ path: '/chosen/site.zip', overwriteConfirmed: false })
  const exportSite = spyOn(api, 'artifactWebappExport').mockRejectedValueOnce({ message: '磁盘空间不足' }).mockResolvedValue({ path: '/chosen/site.zip', bytesWritten: 86, sha256: 'd'.repeat(64), mode: 'zip', sidecarPath: null, warnings: [] })
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: '', truncated: false })
  render(<WebAppArtifactView artifact={doc} filesMode />)
  await screen.findByLabelText('文件内容（只读）')
  fireEvent.click(screen.getByRole('button', { name: '导出可运行站点 ZIP' }))
  fireEvent.click(screen.getByRole('checkbox', { name: /脚本/ }))
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '选择位置并导出' })) })
  expect(exportSite).not.toHaveBeenCalled()
  expect(screen.getByRole('alertdialog')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: '选择位置并导出' }))
  expect((await screen.findByRole('alert')).textContent).toContain('磁盘空间不足')
  fireEvent.click(screen.getByRole('button', { name: '选择位置并导出' }))
  expect(await screen.findByText('已导出至 /chosen/site.zip')).toBeTruthy()
  expect(pick).toHaveBeenCalledTimes(3)
  expect(exportSite).toHaveBeenCalledTimes(2)
  expect(exportSite).toHaveBeenLastCalledWith('c', 'web', 'v2', '/chosen/site.zip', false)
})

it('does not start an export from a picker result returned after the displayed version has unmounted', async () => {
  const pending = deferred<{ path: string; overwriteConfirmed: boolean } | null>()
  spyOn(api, 'artifactPickExportPath').mockReturnValue(pending.promise)
  const exportSite = spyOn(api, 'artifactWebappExport')
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: '', truncated: false })
  const { unmount } = render(<WebAppArtifactView artifact={doc} filesMode />)
  await screen.findByLabelText('文件内容（只读）')
  fireEvent.click(screen.getByRole('button', { name: '导出可运行站点 ZIP' }))
  fireEvent.click(screen.getByRole('checkbox', { name: /脚本/ }))
  fireEvent.click(screen.getByRole('button', { name: '选择位置并导出' }))
  unmount()
  await act(async () => { pending.resolve({ path: '/late/site.zip', overwriteConfirmed: true }) })
  expect(exportSite).not.toHaveBeenCalled()
})

it('makes a slow pending preview cancellable and ignores its late registration failure', async () => {
  const pending = deferred<WebAppPreviewRegistration>()
  let slow: (() => void) | undefined
  const originalTimeout = window.setTimeout.bind(window)
  spyOn(window, 'setTimeout').mockImplementation(((callback: TimerHandler, timeout?: number, ...args: unknown[]) => {
    if (typeof callback === 'function' && timeout === 8000) {
      slow = callback as () => void
      return 123_456
    }
    return originalTimeout(callback, timeout, ...args)
  }) as typeof window.setTimeout)
  spyOn(api, 'artifactWebappPreviewRegister').mockReturnValue(pending.promise)
  const release = spyOn(api, 'artifactWebappPreviewRelease').mockResolvedValue(undefined)
  render(<WebAppArtifactView artifact={doc} />)
  await act(async () => {})
  expect(slow).toBeDefined()
  act(() => { slow!() })
  expect(screen.getByRole('status').textContent).toContain('仍在等待')
  fireEvent.click(screen.getByRole('button', { name: '取消预览' }))
  await act(async () => { pending.reject({ message: '迟到的注册失败' }) })
  expect(screen.getByRole('status').textContent).toContain('已取消')
  expect(screen.queryByRole('alert')).toBeNull()
  expect(release).not.toHaveBeenCalled()
})

it('closes an export acknowledgement with Escape, restores its opener, and requires a new acknowledgement', async () => {
  spyOn(api, 'artifactWebappReadFile').mockResolvedValue({ path: 'index.html', mimeType: 'text/html', sizeBytes: 31, text: '', truncated: false })
  const pick = spyOn(api, 'artifactPickExportPath')
  render(<WebAppArtifactView artifact={doc} filesMode />)
  await screen.findByLabelText('文件内容（只读）')
  const trigger = screen.getByRole('button', { name: '导出可运行站点 ZIP' })
  trigger.focus()
  fireEvent.click(trigger)
  fireEvent.click(screen.getByRole('checkbox', { name: /脚本/ }))
  await act(async () => { fireEvent.keyDown(window, { key: 'Escape' }) })
  await waitFor(() => expect(screen.queryByRole('alertdialog') === null).toBe(true))
  expect(document.activeElement === trigger).toBe(true)
  fireEvent.click(trigger)
  expect((screen.getByRole('button', { name: '选择位置并导出' }) as HTMLButtonElement).disabled).toBe(true)
  expect(pick).not.toHaveBeenCalled()
})
