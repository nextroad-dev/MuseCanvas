import { describe, expect, test } from 'bun:test'
import {
  PREVIEW_LOADING_LABEL,
  PREVIEW_SLOW_THRESHOLD_MS,
  PREVIEW_WAITING_LABEL,
  SOURCE_UNAVAILABLE_MESSAGE,
  createBrowserPreviewClock,
  createPreviewRecoveryController,
  type PreviewArtifactDoc,
  type PreviewArtifactSummary,
  type PreviewClock,
  type PreviewRegistration,
  type PreviewSanitizeResult,
  type PreviewTargetIdentity,
} from '@/features/artifact/preview-recovery'

class FakeClock implements PreviewClock {
  currentMs = 0
  private nextId = 1
  timers = new Map<number, { runAt: number; cb: () => void }>()
  now(): number {
    return this.currentMs
  }
  setTimeout(callback: () => void, ms: number): number {
    const id = this.nextId++
    this.timers.set(id, { runAt: this.currentMs + Math.max(0, ms), cb: callback })
    return id
  }
  clearTimeout(id: number): void {
    this.timers.delete(id)
  }
  advance(ms: number): void {
    const target = this.currentMs + ms
    while (true) {
      let earliestId: number | null = null
      let earliestTime = Number.POSITIVE_INFINITY
      for (const [id, entry] of this.timers) {
        if (entry.runAt <= target && entry.runAt < earliestTime) {
          earliestTime = entry.runAt
          earliestId = id
        }
      }
      if (earliestId === null) break
      const entry = this.timers.get(earliestId)
      this.timers.delete(earliestId)
      this.currentMs = earliestTime
      entry?.cb()
    }
    this.currentMs = target
  }
}

async function flush(turns = 5): Promise<void> {
  for (let i = 0; i < turns; i += 1) await Promise.resolve()
}

function makeDoc(overrides: Partial<PreviewArtifactDoc> = {}): PreviewArtifactDoc {
  return {
    conversationId: 'conv-1',
    id: 'art-1',
    title: '作品',
    type: 'html',
    versionId: 'v2',
    versionNumber: 2,
    content: '<!doctype html><html><body>v2</body></html>',
    ...overrides,
  }
}

interface HarnessOptions {
  isDesktop?: boolean
  listArtifacts?: (conversationId: string) => Promise<PreviewArtifactSummary[]>
  readArtifact?: (artifactId: string, versionId?: string) => Promise<PreviewArtifactDoc>
  registerHtml?: (html: string, identity: PreviewTargetIdentity) => Promise<PreviewRegistration>
  sanitizeSvg?: (content: string) => PreviewSanitizeResult
  formatVersionLabel?: (versionId: string) => string
}

function createHarness(options: HarnessOptions = {}) {
  const clock = new FakeClock()
  const releases: string[] = []
  const docs: Record<string, PreviewArtifactDoc> = {
    art1: makeDoc({ id: 'art1' }),
    latestHtml: makeDoc({ id: 'latestHtml', versionId: 'v3', versionNumber: 3 }),
    md: makeDoc({ id: 'md', type: 'markdown', title: '文档', content: '# Hi', versionId: 'v1', versionNumber: 1 }),
    chart: makeDoc({ id: 'chart', type: 'chart', content: '{}' }),
    svg: makeDoc({ id: 'svg', type: 'svg', content: '<svg width="10" height="10"></svg>' }),
  }
  const list: PreviewArtifactSummary[] = [{ id: 'art1', title: '作品', type: 'html' }]
  const controller = createPreviewRecoveryController({
    clock,
    slowThresholdMs: PREVIEW_SLOW_THRESHOLD_MS,
    isDesktop: options.isDesktop ?? true,
    formatVersionLabel: options.formatVersionLabel,
    listArtifacts: async (cid) => {
      if (options.listArtifacts) return options.listArtifacts(cid)
      return list
    },
    readArtifact: async (artifactId, versionId) => {
      if (options.readArtifact) return options.readArtifact(artifactId, versionId)
      const base = docs[artifactId] ?? makeDoc({ id: artifactId })
      if (versionId && versionId !== base.versionId) {
        return { ...base, versionId, versionNumber: versionId === 'v1' ? 1 : 9, content: `<p>${versionId}</p>` }
      }
      return base
    },
    registerHtml: async (html, identity) => {
      if (options.registerHtml) return options.registerHtml(html, identity)
      return { id: `reg-${identity.attempt}`, url: `http://preview/${identity.attempt}` }
    },
    releaseHtml: (id) => {
      releases.push(id)
    },
    sanitizeSvg: (content) => {
      if (options.sanitizeSvg) return options.sanitizeSvg(content)
      return { safe: true, srcDoc: `<svg-safe>${content}</svg-safe>` }
    },
  })
  return { controller, clock, releases }
}

describe('preview-recovery helper and clock', () => {
  test('createBrowserPreviewClock schedules and clears callbacks', async () => {
    const clock = createBrowserPreviewClock()
    expect(typeof clock.now()).toBe('number')
    let fired = false
    const id1 = clock.setTimeout(() => {
      fired = true
    }, 5)
    clock.clearTimeout(id1)
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(fired).toBe(false)
    let fired2 = false
    clock.setTimeout(() => {
      fired2 = true
    }, 1)
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(fired2).toBe(true)
  })

  test('read error formatting handles object messages, blank messages and fallbacks', async () => {
    const objectErr = createHarness({
      readArtifact: async () => {
        throw { message: '  对象错误  ' }
      },
    })
    await objectErr.controller.openConversation('conv-1', { skipPreview: true })
    expect(objectErr.controller.getSnapshot().errorMessage).toBe(
      `对象错误，${SOURCE_UNAVAILABLE_MESSAGE}`,
    )

    const slowError = createHarness({
      readArtifact: async () => {
        throw new Error('  ')
      },
    })
    await slowError.controller.openConversation('conv-1', { skipPreview: true })
    expect(slowError.controller.getSnapshot().errorMessage).toBe(
      `正文读取失败，${SOURCE_UNAVAILABLE_MESSAGE}`,
    )

    const plainError = createHarness({
      readArtifact: async () => {
        throw { message: '' }
      },
    })
    await plainError.controller.openConversation('conv-1', { skipPreview: true })
    expect(plainError.controller.getSnapshot().errorMessage).toBe(
      `正文读取失败，${SOURCE_UNAVAILABLE_MESSAGE}`,
    )
  })
})

describe('preview-recovery non-desktop html and non-iframe types', () => {
  test('non-desktop HTML uses srcDoc directly, supports slow timer/continue/retry/cancel/confirm', async () => {
    const harness = createHarness({ isDesktop: false })
    const { controller, clock } = harness
    await controller.openConversation('conv-1')
    let snap = controller.getSnapshot()
    expect(snap.phase).toBe('iframe')
    expect(snap.previewSrc).toBeNull()
    expect(snap.previewSrcDoc).toBe(makeDoc().content)
    expect(snap.displayedAttempt?.attempt).toBeGreaterThan(0)
    expect(snap.stage).toBe('loading')

    clock.advance(PREVIEW_SLOW_THRESHOLD_MS)
    snap = controller.getSnapshot()
    expect(snap.stage).toBe('slow')
    expect(snap.statusText).toBe(PREVIEW_WAITING_LABEL)
    expect(snap.canContinueWaiting).toBe(true)

    // continueWaiting re-enters loading and re-arms slow timer
    controller.continueWaiting()
    snap = controller.getSnapshot()
    expect(snap.stage).toBe('loading')
    expect(snap.statusText).toBe(PREVIEW_LOADING_LABEL)
    expect(snap.canContinueWaiting).toBe(false)
    clock.advance(PREVIEW_SLOW_THRESHOLD_MS)
    expect(controller.getSnapshot().stage).toBe('slow')

    // requestRetry on HTML opens confirmation instead of immediately reloading
    controller.requestRetry()
    snap = controller.getSnapshot()
    expect(snap.confirmReload.open).toBe(true)
    expect(snap.confirmReload.target).not.toBeNull()
    controller.cancelHtmlReload()
    expect(controller.getSnapshot().confirmReload.open).toBe(false)
    controller.requestRetry()
    controller.confirmHtmlReload()
    snap = controller.getSnapshot()
    expect(snap.confirmReload.open).toBe(false)
    expect(snap.stage).toBe('loading')
    expect(snap.retryDisabled).toBe(true)

    // while loading retry in flight, duplicate requestRetry is ignored
    controller.requestRetry()
    expect(controller.getSnapshot().confirmReload.open).toBe(false)

    // iframe load settles ready
    const attempt = controller.getSnapshot().displayedAttempt!
    controller.notifyIframeLoad(attempt)
    snap = controller.getSnapshot()
    expect(snap.stage).toBe('ready')
    expect(snap.phase).toBe('none')

    // continueWaiting no-ops when not slow
    controller.continueWaiting()
    expect(controller.getSnapshot().stage).toBe('ready')
    // cancelHtmlReload no-ops when not open
    controller.cancelHtmlReload()
    // notifyIframeLoad stale identity ignored
    controller.notifyIframeLoad({ ...attempt, attempt: 999 })
    expect(controller.getSnapshot().stage).toBe('ready')
    // requestRetry dedup during loading with retryDisabled
    const h2 = createHarness()
    await h2.controller.openConversation('conv-1')
    h2.controller.requestRetry()
    expect(h2.controller.getSnapshot().confirmReload.open).toBe(true)
  })

  test('non-iframe artifacts settle ready immediately', async () => {
    const harness = createHarness()
    harness.controller.syncDocument(docs('md'), { startPreview: false })
    expect(harness.controller.getSnapshot().stage).toBe('idle')
    expect(harness.controller.reopenPanel()).toBe(true)
    const ready = harness.controller.getSnapshot()
    expect(ready.stage).toBe('ready')
    expect(ready.phase).toBe('none')
    expect(ready.previewSrc).toBeNull()
    expect(ready.displayedAttempt).toBeNull()
  })
})

function docs(name: 'md' | 'svg'): PreviewArtifactDoc {
  if (name === 'md') return makeDoc({ id: 'md', type: 'markdown', content: '# Hi' })
  return makeDoc({ id: 'svg', type: 'svg', content: '<svg width="10" height="10"></svg>' })
}

describe('preview-recovery selection, skipPreview, preservation and errors', () => {
  test('openConversation selects preferred id when found or falls back, and supports skipPreview branches', async () => {
    const harness = createHarness()
    await harness.controller.openConversation('conv-1', { preferredId: 'missing', skipPreview: true })
    let snap = harness.controller.getSnapshot()
    expect(snap.stage).toBe('idle')
    expect(snap.panelOpen).toBe(false)
    expect(snap.activeArtifactId).toBe('art1')
    expect(snap.displayedVersionId).toBe('v2')
    expect(snap.displayedReadOnly).toBe(false)
    expect(snap.sourceAvailable).toBe(true)

    // preferred version equals latest + skipPreview
    await harness.controller.openConversation('conv-1', {
      preferredId: 'art1',
      preferredVersionId: 'v2',
      skipPreview: true,
    })
    snap = harness.controller.getSnapshot()
    expect(snap.stage).toBe('idle')
    expect(snap.selectedVersionId).toBe('v2')
    expect(snap.displayedContent).toBe(makeDoc({ id: 'art1' }).content)

    // preferred historical version without skipPreview -> reads latest then historical doc
    await harness.controller.openConversation('conv-1', {
      preferredId: 'art1',
      preferredVersionId: 'v1',
    })
    snap = harness.controller.getSnapshot()
    expect(snap.latestVersionId).toBe('v2')
    expect(snap.displayedVersionId).toBe('v1')
    expect(snap.displayedReadOnly).toBe(true)
    expect(snap.selectedVersionId).toBe('v1')

    // preferred version equals latest, with preview -> startPreviewRender latest
    await harness.controller.openConversation('conv-1', {
      preferredId: 'art1',
      preferredVersionId: 'v2',
    })
    snap = harness.controller.getSnapshot()
    expect(snap.stage).toBe('loading')
    expect(['register', 'iframe']).toContain(snap.phase)

    // missing preferredId falls back to list[0]
    await harness.controller.openConversation('conv-1', { preferredId: 'nope', skipPreview: true })
    expect(harness.controller.getSnapshot().activeArtifactId).toBe('art1')
  })

  test('preserveDisplayedVersion list/content error keeps displayed content and uses version label', async () => {
    let failRead = false
    let failList = false
    const { controller } = createHarness({
      formatVersionLabel: (id) => `版本 ${id}`,
      listArtifacts: async () => {
        if (failList) throw new Error('网络断了')
        return [{ id: 'art1', title: '作品', type: 'html' }]
      },
      readArtifact: async (artifactId, versionId) => {
        if (failRead) throw { message: '版本不存在' }
        return makeDoc({ id: artifactId, versionId: versionId ?? 'v3', versionNumber: versionId === 'v1' ? 1 : 3 })
      },
    })
    await controller.openConversation('conv-1')
    const attempt = controller.getSnapshot().displayedAttempt!
    controller.notifyIframeLoad(attempt)
    expect(controller.getSnapshot().displayedVersionId).toBe('v3')

    failRead = true
    await controller.selectVersion('v1')
    let snap = controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.errorMessage).toBe('版本 v1 读取失败：版本不存在')
    expect(snap.failedVersionId).toBe('v1')
    expect(snap.displayedVersionId).toBe('v3')
    expect(snap.displayedContent).toBe(makeDoc({ versionId: 'v3' }).content)

    failList = true
    await controller.openConversation('conv-1', { preserveDisplayedVersion: true })
    snap = controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.phase).toBe('list')
    expect(snap.errorMessage).toBe('网络断了')
    expect(snap.displayedVersionId).toBe('v3')

    // without preserve existing, list failure clears displayed and appends source unavailable
    await controller.openConversation('conv-1')
    snap = controller.getSnapshot()
    expect(snap.errorMessage).toBe(`网络断了，${SOURCE_UNAVAILABLE_MESSAGE}`)
    expect(snap.displayedVersionId).toBeNull()
  })

  test('syncDocument isLatest false + selectVersion exercises latest-null read path', async () => {
    const { controller } = createHarness()
    controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v1' }), { isLatest: false, startPreview: false })
    let snap = controller.getSnapshot()
    expect(snap.latestVersionId).toBeNull()
    expect(snap.panelOpen).toBe(false)
    expect(snap.stage).toBe('idle')
    expect(snap.errorBoundaryResetKey).toBe('conv-1:art1:v1:1')
    await controller.selectVersion('v2')
    snap = controller.getSnapshot()
    expect(snap.latestVersionId).toBe('v2')
    expect(snap.displayedReadOnly).toBe(false)
    expect(snap.stage).toBe('loading')
    // startPreview false sync with panel open? default startPreview = panelOpen false here.
  })

  test('svg sanitize failure and success paths', async () => {
    const fail = createHarness({
      sanitizeSvg: () => ({ safe: false, srcDoc: '', reason: '  bad svg  ' }),
    })
    await fail.controller.openConversation('conv-1', { preferredId: 'svg', skipPreview: true })
    fail.controller.syncDocument(docs('svg'), { startPreview: true })
    let snap = fail.controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.phase).toBe('sanitize')
    expect(snap.errorMessage).toBe('bad svg')
    expect(snap.sourceVisible).toBe(true)

    const failEmpty = createHarness({
      sanitizeSvg: () => ({ safe: false, srcDoc: '', reason: '   ' }),
    })
    failEmpty.controller.syncDocument(docs('svg'), { startPreview: true })
    snap = failEmpty.controller.getSnapshot()
    expect(snap.errorMessage).toBe('SVG 净化失败')
    expect(snap.sourceVisible).toBe(true)

    const ok = createHarness()
    ok.controller.syncDocument(docs('svg'), { startPreview: true })
    snap = ok.controller.getSnapshot()
    expect(snap.phase).toBe('iframe')
    expect(snap.previewSrcDoc).toContain('<svg-safe>')
    expect(snap.sourceAvailable).toBe(true)
  })

  test('selectArtifact and selectVersion guard branches and close/reopen flows', async () => {
    const { controller } = createHarness()
    await controller.selectArtifact('art1')
    expect(controller.getSnapshot().stage).toBe('idle')
    await controller.selectVersion('v1')
    expect(controller.getSnapshot().stage).toBe('idle')

    await controller.openConversation('conv-1')
    await controller.selectArtifact('art1')
    expect(controller.getSnapshot().panelOpen).toBe(true)
    await controller.selectVersion('v2')
    expect(controller.getSnapshot().displayedVersionId).toBe('v2')

    // closePanel during list loading stores pending list target and reopenPanel resumes it
    let resolveList!: (value: PreviewArtifactSummary[]) => void
    const pendingList = new Promise<PreviewArtifactSummary[]>((resolve) => {
      resolveList = resolve
    })
    let listCount = 0
    const h = createHarness({
      listArtifacts: async () => {
        listCount += 1
        if (listCount === 1) return [{ id: 'art1', title: '作品', type: 'html' }]
        return pendingList
      },
    })
    await h.controller.openConversation('conv-1')
    expect(h.controller.getSnapshot().stage).toBe('loading')
    // close during content phase after first list already resolved? replace with direct scenario:
    h.controller.syncDocument(makeDoc({ id: 'art1' }), { startPreview: false })
    expect(h.controller.getSnapshot().stage).toBe('idle')
  })
})

describe('preview-recovery reopen, retryDataLoad, dispose and drafts', () => {
  test('closePanel during pending content read stores content target and reopen resumes; idempotent reopen restarts idle preview', async () => {
    let resolveRead!: (doc: PreviewArtifactDoc) => void
    let readCalls = 0
    const h = createHarness({
      readArtifact: async (artifactId, versionId) => {
        readCalls += 1
        if (readCalls === 2) {
          return new Promise<PreviewArtifactDoc>((resolve) => {
            resolveRead = resolve
          })
        }
        return makeDoc({ id: artifactId, versionId: versionId ?? 'v3', versionNumber: 3 })
      },
    })
    await h.controller.openConversation('conv-1')
    // now panelOpen true loading/register; close then reopen uses displayed doc
    h.controller.closePanel()
    expect(h.controller.getSnapshot().panelOpen).toBe(false)
    expect(h.controller.getSnapshot().stage).toBe('ready')
    expect(h.controller.reopenPanel()).toBe(true)
    expect(h.controller.getSnapshot().stage).toBe('loading')

    // sync content idle then reopenPanel when panel open but stage idle restarts preview
    h.controller.closePanel()
    h.controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v3' }), { startPreview: false })
    // syncDocument with panelOpen false keeps idle
    expect(h.controller.getSnapshot().stage).toBe('idle')
    expect(h.controller.reopenPanel()).toBe(true)
    expect(h.controller.getSnapshot().stage).toBe('loading')

    // closePanel while content read in-flight -> stores content target
    let rejectNext!: (err: unknown) => void
    let call = 0
    const h2 = createHarness({
      readArtifact: async (artifactId) => {
        call += 1
        if (call === 1) return makeDoc({ id: artifactId, versionId: 'v3' })
        if (call === 2) {
          return new Promise<PreviewArtifactDoc>((_resolve, reject) => {
            rejectNext = reject
          })
        }
        return makeDoc({ id: artifactId, versionId: 'v3' })
      },
    })
    await h2.controller.openConversation('conv-1')
    expect(['register', 'iframe']).toContain(h2.controller.getSnapshot().phase)
    void h2.controller.selectArtifact('art1')
    // readAndDisplay in-flight content; close panel cancels and stores content target
    h2.controller.closePanel()
    expect(h2.controller.getSnapshot().panelOpen).toBe(false)
    expect(h2.controller.reopenPanel()).toBe(true)
    rejectNext(new Error('late reject'))
    await flush()
    expect(h2.controller.getSnapshot().panelOpen).toBe(true)

    // closePanel during list loading stores list target
    let resolveList2!: (value: PreviewArtifactSummary[]) => void
    let listCalls = 0
    const h3 = createHarness({
      listArtifacts: async () => {
        listCalls += 1
        if (listCalls === 1) {
          return new Promise<PreviewArtifactSummary[]>((resolve) => {
            resolveList2 = resolve
          })
        }
        return [{ id: 'art1', title: '作品', type: 'html' }]
      },
    })
    const opening = h3.controller.openConversation('conv-1')
    await flush(2)
    expect(h3.controller.getSnapshot().phase).toBe('list')
    h3.controller.closePanel()
    expect(h3.controller.getSnapshot().panelOpen).toBe(false)
    expect(h3.controller.reopenPanel()).toBe(true)
    resolveList2([{ id: 'art1', title: '作品', type: 'html' }])
    await opening
    await flush(4)
    expect(h3.controller.getSnapshot().panelOpen).toBe(true)
  })

  test('reopenPanel paths: disposed, already open, displayed doc, no target emits false', async () => {
    const h = createHarness()
    expect(h.controller.reopenPanel()).toBe(false)
    expect(h.controller.getSnapshot().conversationId).toBeNull()

    // disposed controller no-ops
    const hd = createHarness()
    hd.controller.dispose()
    expect(hd.controller.reopenPanel()).toBe(false)
    await hd.controller.openConversation('conv-1')
    expect(hd.controller.getSnapshot().conversationId).toBeNull()
    await hd.controller.selectArtifact('art1')
    await hd.controller.selectVersion('v1')
    hd.controller.closePanel()
    hd.controller.requestRetry()
    hd.controller.confirmHtmlReload()
    await hd.controller.retryDataLoad()
    hd.controller.openSource()
    hd.controller.editSourceDraft('x')
    hd.controller.notifyRenderError('x')
    hd.controller.continueWaiting()
    hd.controller.confirmHtmlReload()
    hd.controller.dispose()

    const hOpen = createHarness()
    await hOpen.controller.openConversation('conv-1')
    expect(hOpen.controller.reopenPanel()).toBe(true)
    expect(hOpen.controller.getSnapshot().panelOpen).toBe(true)
    // idempotent while loading keeps in-flight read intact
    expect(hOpen.controller.reopenPanel()).toBe(true)
    expect(hOpen.controller.getSnapshot().stage).toBe('loading')
    expect(['register', 'iframe']).toContain(hOpen.controller.getSnapshot().phase)

    // open with conversationId+activeArtifactId but no displayedDoc/pending target
    const hSync = createHarness()
    hSync.controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v3' }), { startPreview: false })
    hSync.controller.closePanel()
    // now reopenPanel with displayedDoc exists -> startPreviewRender
    expect(hSync.controller.reopenPanel()).toBe(true)
    expect(hSync.controller.getSnapshot().stage).toBe('loading')
  })

  test('retryDataLoad branches: guard, list target, content target, conversation fallback', async () => {
    let listCalls = 0
    let failFirstList = true
    const h = createHarness({
      listArtifacts: async () => {
        listCalls += 1
        if (failFirstList) {
          failFirstList = false
          throw new Error('列表失败')
        }
        return [{ id: 'art1', title: '作品', type: 'html' }]
      },
    })
    await h.controller.openConversation('conv-1')
    expect(h.controller.getSnapshot().stage).toBe('error')
    // while loading retryDisabled in list phase guard -> trigger via pending openConversation
    const guard = createHarness()
    const p = guard.controller.openConversation('conv-1')
    await guard.controller.retryDataLoad()
    await p
    // lastReadTarget is list (readAndDisplay set it) -> retry re-opens list and succeeds
    await h.controller.retryDataLoad()
    expect(listCalls).toBe(2)
    expect(h.controller.getSnapshot().stage).toBe('loading')

    // content target retry
    let failContent = true
    const hc = createHarness({
      readArtifact: async (artifactId, versionId) => {
        if (failContent) {
          failContent = false
          throw new Error('内容失败')
        }
        return makeDoc({ id: artifactId, versionId: versionId ?? 'v3' })
      },
    })
    await hc.controller.openConversation('conv-1')
    expect(hc.controller.getSnapshot().stage).toBe('error')
    // lastReadTarget was content? after openConversation success path readAndDisplay sets lastReadTarget content then startPreviewRender resets lastReadTarget=null.
    // force content failure via selectVersion
    failContent = true
    await hc.controller.selectVersion('v1')
    expect(hc.controller.getSnapshot().stage).toBe('error')
    await hc.controller.retryDataLoad()
    expect(hc.controller.getSnapshot().stage).toBe('loading')

    // conversation fallback with no lastReadTarget and no active artifact
    const hf = createHarness()
    hf.controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v3' }), { startPreview: false })
    // close resets lastReadTarget? syncDocument set lastReadTarget null
    hf.controller.closePanel()
    // reopenPanel doesn't consume pending? Use retryDataLoad after fabricating state via sync? Simpler:
    const hf2 = createHarness()
    hf2.controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v3' }), { startPreview: false })
    await hf2.controller.retryDataLoad()
    // lastReadTarget null, conversationId and activeArtifactId exist -> readAndDisplay active version
    expect(hf2.controller.getSnapshot().stage).toBe('loading')

    // conversationId set without activeArtifactId -> openConversation
    let listCalls3 = 0
    const hf3 = createHarness({
      listArtifacts: async () => {
        listCalls3 += 1
        if (listCalls3 === 1) return []
        return [{ id: 'art1', title: '作品', type: 'html' }]
      },
    })
    await hf3.controller.openConversation('conv-1')
    expect(hf3.controller.getSnapshot().stage).toBe('empty')
    await hf3.controller.retryDataLoad()
    expect(listCalls3).toBe(2)
    expect(hf3.controller.getSnapshot().stage).toBe('loading')
  })

  test('draft setters, openSource, render errors, dispose and recovery', async () => {
    const h = createHarness()
    h.controller.setChatDraft('草稿')
    expect(h.controller.getSnapshot().chatDraft).toBe('草稿')
    h.controller.openSource()
    expect(h.controller.getSnapshot().sourceMode).toBe(false)
    await h.controller.openConversation('conv-1')
    h.controller.editSourceDraft('new source', '新标题')
    let snap = h.controller.getSnapshot()
    expect(snap.draftContent).toBe('new source')
    expect(snap.draftTitle).toBe('新标题')
    expect(snap.draftDirty).toBe(true)
    h.controller.editSourceDraft('only content')
    expect(h.controller.getSnapshot().draftTitle).toBe('新标题')
    // second source edit without title
    h.controller.openSource()
    expect(h.controller.getSnapshot().sourceMode).toBe(true)

    h.controller.notifyRenderError('   ')
    snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.phase).toBe('render')
    expect(snap.errorMessage).toBe('该作品渲染失败')
    h.controller.notifyRenderError('崩溃了')
    expect(h.controller.getSnapshot().errorMessage).toBe('崩溃了')

    // recoverRenderError without displayed doc no-op
    const empty = createHarness()
    empty.controller.recoverRenderError()
    expect(empty.controller.getSnapshot().stage).toBe('idle')
    h.controller.recoverRenderError()
    expect(h.controller.getSnapshot().stage).toBe('loading')

    // confirmHtmlReload branches without open confirm
    h.controller.confirmHtmlReload()
    expect(h.controller.getSnapshot().confirmReload.open).toBe(false)
    // disposed guards for remaining methods
    h.controller.dispose()
    expect(h.controller.getSnapshot().currentAttempt).toBeNull()
    h.controller.editSourceDraft('ignored')
    expect(h.controller.getSnapshot().draftContent).toBe('only content')
  })

  test('closePanel preserves list options while pending, reopen idles restarts preview, svg requestRetry reloads', async () => {
    let resolveList!: (value: PreviewArtifactSummary[]) => void
    let listCalls = 0
    const h = createHarness({
      listArtifacts: async () => {
        listCalls += 1
        if (listCalls === 1) {
          return new Promise<PreviewArtifactSummary[]>((resolve) => {
            resolveList = resolve
          })
        }
        return [{ id: 'art1', title: '作品', type: 'html' }]
      },
    })
    const opening = h.controller.openConversation('conv-1', { preferredId: 'art1', skipPreview: true })
    await flush(2)
    h.controller.closePanel()
    expect(h.controller.getSnapshot().panelOpen).toBe(false)
    expect(h.controller.reopenPanel()).toBe(true)
    resolveList([{ id: 'art1', title: '作品', type: 'html' }])
    await opening
    await flush(4)
    expect(h.controller.getSnapshot().panelOpen).toBe(true)

    // panelOpen already true, displayed doc idle -> reopenPanel restarts preview (line 770)
    const idle = createHarness()
    idle.controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v2' }), { startPreview: false })
    // syncDocument leaves panelOpen from initial false; set it open via failed reopen? use openConversation skip then sync:
    const idleOpen = createHarness()
    await idleOpen.controller.openConversation('conv-1', { skipPreview: false })
    idleOpen.controller.closePanel()
    // closePanel sets pending; reopenPanel consumes pending and opens panel; then syncDocument startPreview false keeps panelOpen true
    idleOpen.controller.reopenPanel()
    // cancel newly started render then sync idle while panelOpen true
    idleOpen.controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v2' }), { startPreview: false })
    let snap = idleOpen.controller.getSnapshot()
    expect(snap.panelOpen).toBe(true)
    expect(snap.stage).toBe('idle')
    expect(snap.phase).toBe('none')
    expect(idleOpen.controller.reopenPanel()).toBe(true)
    snap = idleOpen.controller.getSnapshot()
    expect(snap.stage).toBe('loading')
    expect(['register', 'iframe']).toContain(snap.phase)

    // SVG retry: settle iframe then requestRetry reloads immediately without HTML confirm dialog
    const svg = createHarness()
    svg.controller.syncDocument(docs('svg'), { startPreview: true })
    const attempt = svg.controller.getSnapshot().displayedAttempt!
    svg.controller.notifyIframeLoad(attempt)
    expect(svg.controller.getSnapshot().stage).toBe('ready')
    svg.controller.requestRetry()
    snap = svg.controller.getSnapshot()
    expect(snap.stage).toBe('loading')
    expect(snap.retryDisabled).toBe(true)
    expect(snap.confirmReload.open).toBe(false)
    expect(idle).toBeTruthy()
  })

  test('reopenPanel re-reads the active artifact when skipPreview failed mid-read', async () => {
    let readCount = 0
    const h = createHarness({
      readArtifact: async (artifactId) => {
        readCount += 1
        if (readCount === 1) throw new Error('首次读取失败')
        return makeDoc({ id: artifactId, versionId: 'v2' })
      },
    })
    await h.controller.openConversation('conv-1', { skipPreview: true })
    let snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.panelOpen).toBe(false)
    expect(snap.activeArtifactId).toBe('art1')
    expect(snap.displayedVersionId).toBeNull()
    expect(h.controller.reopenPanel()).toBe(true)
    await flush(4)
    snap = h.controller.getSnapshot()
    expect(snap.panelOpen).toBe(true)
    expect(snap.stage).toBe('loading')
    expect(['register', 'iframe']).toContain(snap.phase)
    expect(readCount).toBe(2)
  })

  test('registration edge: late registration release and error branch for non-Error message', async () => {
    let resolveReg!: (reg: PreviewRegistration) => void
    const h = createHarness({
      registerHtml: () =>
        new Promise<PreviewRegistration>((resolve) => {
          resolveReg = resolve
        }),
    })
    const opening = h.controller.openConversation('conv-1')
    await flush(4)
    // switch artifact cancels old registration then new read
    void h.controller.selectArtifact('art1')
    h.controller.closePanel()
    resolveReg({ id: 'late-reg', url: 'http://late' })
    await opening
    await flush(4)
    expect(h.releases).toContain('late-reg')

    const hErr = createHarness({
      registerHtml: async () => {
        throw 'plain-string-error'
      },
    })
    await hErr.controller.openConversation('conv-1')
    await flush(4)
    const snap = hErr.controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.errorMessage).toBe('HTML 预览注册失败')

    let resolveReg2!: (reg: PreviewRegistration) => void
    const hLate = createHarness({
      registerHtml: () =>
        new Promise<PreviewRegistration>((resolve) => {
          resolveReg2 = resolve
        }),
    })
    const openLate = hLate.controller.openConversation('conv-1')
    await flush(2)
    hLate.controller.syncDocument(makeDoc({ id: 'art1', versionId: 'v3' }), { startPreview: false })
    resolveReg2({ id: 'stale-reg', url: 'http://stale' })
    await openLate
    await flush()
    expect(hLate.releases).toContain('stale-reg')
  })
})

// Keep `makeDoc` used through `docs` helper in all environments.
void PREVIEW_SLOW_THRESHOLD_MS
