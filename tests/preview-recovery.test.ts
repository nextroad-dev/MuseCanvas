import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  HTML_RELOAD_CONFIRM_MESSAGE,
  PREVIEW_LOADING_LABEL,
  PREVIEW_SLOW_THRESHOLD_MS,
  PREVIEW_WAITING_LABEL,
  SOURCE_UNAVAILABLE_MESSAGE,
  createPreviewRecoveryController,
  type PreviewArtifactDoc,
  type PreviewArtifactSummary,
  type PreviewClock,
  type PreviewRegistration,
  type PreviewSanitizeResult,
  type PreviewTargetIdentity,
} from '@/features/artifact/preview-recovery'
import {
  PURE_WHITE_HTML_SAMPLE,
  PURE_WHITE_SVG_SAMPLE,
} from './fixtures/preview-recovery-samples'

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
  reject: (error: unknown) => void
}

function createDeferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

async function flushMicrotasks(turns = 4): Promise<void> {
  for (let i = 0; i < turns; i += 1) {
    await Promise.resolve()
  }
}

class FakeClock implements PreviewClock {
  private currentMs = 0
  private nextId = 1
  private timers = new Map<number, { runAt: number; cb: () => void }>()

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

  get activeCount(): number {
    return this.timers.size
  }

  advance(ms: number): void {
    const target = this.currentMs + ms
    while (true) {
      let earliestId: number | null = null
      let earliestTime = Infinity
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

interface HarnessOptions {
  listArtifacts?: (conversationId: string) => Promise<PreviewArtifactSummary[]>
  readArtifact?: (artifactId: string, versionId?: string) => Promise<PreviewArtifactDoc>
  registerHtml?: (html: string, identity: PreviewTargetIdentity) => Promise<PreviewRegistration>
  sanitizeSvg?: (content: string) => PreviewSanitizeResult
  initialHistoryVersionIds?: string[]
  initialChatDraft?: string
}

function makeDoc(overrides: Partial<PreviewArtifactDoc> = {}): PreviewArtifactDoc {
  return {
    conversationId: 'conv-1',
    id: 'art-1',
    title: '作品样本',
    type: 'html',
    versionId: 'v2',
    versionNumber: 2,
    content: '<!doctype html><html><body><p>v2</p></body></html>',
    ...overrides,
  }
}

function createHarness(options: HarnessOptions = {}) {
  const clock = new FakeClock()
  const listCalls: string[] = []
  const readCalls: Array<{ artifactId: string; versionId?: string }> = []
  const registerCalls: Array<{ html: string; identity: PreviewTargetIdentity }> = []
  const releaseCalls: string[] = []
  const sanitizeCalls: string[] = []

  const controller = createPreviewRecoveryController({
    clock,
    slowThresholdMs: PREVIEW_SLOW_THRESHOLD_MS,
    initialHistoryVersionIds: options.initialHistoryVersionIds ?? ['v1', 'v2', 'v3'],
    initialChatDraft: options.initialChatDraft ?? '',
    listArtifacts: async (conversationId) => {
      listCalls.push(conversationId)
      if (options.listArtifacts) return options.listArtifacts(conversationId)
      return [{ id: 'art-1', title: '作品样本', type: 'html' }]
    },
    readArtifact: async (artifactId, versionId) => {
      readCalls.push({ artifactId, versionId })
      if (options.readArtifact) return options.readArtifact(artifactId, versionId)
      return makeDoc({ id: artifactId, versionId: versionId ?? 'v3', versionNumber: versionId === 'v2' ? 2 : 3 })
    },
    registerHtml: async (html, identity) => {
      registerCalls.push({ html, identity: { ...identity } })
      if (options.registerHtml) return options.registerHtml(html, identity)
      return {
        id: `reg-${registerCalls.length}`,
        url: `http://musecanvas-artifact.localhost/reg-${registerCalls.length}`,
      }
    },
    releaseHtml: (registrationId) => {
      releaseCalls.push(registrationId)
    },
    sanitizeSvg: (content) => {
      sanitizeCalls.push(content)
      if (options.sanitizeSvg) return options.sanitizeSvg(content)
      return { safe: true, srcDoc: '<!doctype html><html><body><img alt="" /></body></html>' }
    },
  })

  return {
    clock,
    controller,
    listCalls,
    readCalls,
    registerCalls,
    releaseCalls,
    sanitizeCalls,
  }
}

describe('specs/001-preview-recovery · US1 behavioral examples (A01–A20)', () => {
  it('A01: keeps empty canvas without error or slow notice after 12s when list returns []', async () => {
    const h = createHarness({
      listArtifacts: async () => [],
    })

    await h.controller.openConversation('conv-empty')
    h.clock.advance(12_000)

    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('empty')
    expect(snap.errorMessage).toBeNull()
    expect(snap.statusText).toBeNull()
    expect(h.clock.activeCount).toBe(0)
    expect(snap.activeTimerCount).toBe(0)
    expect(h.registerCalls.length).toBe(0)
  })

  it('A02a: shows short reason, retry, and source-unavailable notice when list read fails without cache', async () => {
    let attempt = 0
    const h = createHarness({
      listArtifacts: async () => {
        attempt += 1
        if (attempt === 1) throw new Error('列表读取失败')
        return [{ id: 'art-1', title: '报告', type: 'html' }]
      },
      readArtifact: async () => makeDoc({ versionId: 'v1', versionNumber: 1 }),
    })

    await h.controller.openConversation('conv-1')
    const failed = h.controller.getSnapshot()
    expect(failed.stage).toBe('error')
    expect(failed.errorMessage).toContain('列表读取失败')
    expect(failed.sourceAvailable).toBe(false)
    expect(failed.errorMessage).toContain(SOURCE_UNAVAILABLE_MESSAGE)

    await h.controller.retryDataLoad()
    const recovered = h.controller.getSnapshot()
    expect(recovered.errorMessage).toBeNull()
    expect(recovered.displayedVersionId).toBe('v1')
    expect(recovered.sourceAvailable).toBe(true)
    expect(h.listCalls.length).toBe(2)
  })

  it('A02b: shows short reason, retry, and source-unavailable notice when content read fails without cache', async () => {
    let readAttempt = 0
    const h = createHarness({
      listArtifacts: async () => [{ id: 'art-1', title: '报告', type: 'html' }],
      readArtifact: async () => {
        readAttempt += 1
        if (readAttempt === 1) throw new Error('正文读取失败')
        return makeDoc({ versionId: 'v1', versionNumber: 1 })
      },
    })

    await h.controller.openConversation('conv-1')
    const failed = h.controller.getSnapshot()
    expect(failed.stage).toBe('error')
    expect(failed.errorMessage).toContain('正文读取失败')
    expect(failed.sourceAvailable).toBe(false)
    expect(failed.displayedVersionId).toBeNull()

    await h.controller.retryDataLoad()
    const recovered = h.controller.getSnapshot()
    expect(recovered.errorMessage).toBeNull()
    expect(recovered.displayedVersionId).toBe('v1')
    expect(recovered.sourceAvailable).toBe(true)
    expect(h.readCalls.length).toBe(2)
  })

  it('A03: keeps v2 displayed and retries v3 when switching from v2 to v3 fails', async () => {
    let v3Reads = 0
    const h = createHarness({
      readArtifact: async (_id, versionId) => {
        if (versionId === 'v3') {
          v3Reads += 1
          if (v3Reads === 1) throw new Error('网络超时')
          return makeDoc({ versionId: 'v3', versionNumber: 3, content: '<p>v3 body</p>' })
        }
        return makeDoc({ versionId: 'v2', versionNumber: 2, content: '<p>v2 body</p>' })
      },
    })

    await h.controller.openConversation('conv-1')
    await h.controller.selectVersion('v2')
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    await h.controller.selectVersion('v3')
    const afterFail = h.controller.getSnapshot()
    expect(afterFail.displayedVersionId).toBe('v2')
    expect(afterFail.failedVersionId).toBe('v3')
    expect(afterFail.errorMessage).toContain('v3')
    expect(afterFail.displayedContent).toBe('<p>v2 body</p>')

    await h.controller.retryDataLoad()
    const afterRetry = h.controller.getSnapshot()
    expect(v3Reads).toBe(2)
    expect(afterRetry.errorMessage).toBeNull()
    expect(afterRetry.failedVersionId).toBeNull()
    expect(afterRetry.displayedVersionId).toBe('v3')
    expect(afterRetry.displayedContent).toBe('<p>v3 body</p>')
  })

  it('A04: requires confirmation with reset warning before reloading read-only v2 HTML once', async () => {
    const regDeferred = createDeferred<PreviewRegistration>()
    let regCount = 0
    const h = createHarness({
      readArtifact: async (_id, versionId) => {
        if (versionId === 'v2') {
          return makeDoc({ versionId: 'v2', versionNumber: 2, content: '<p>v2 html</p>' })
        }
        return makeDoc({ versionId: 'v3', versionNumber: 3, content: '<p>v3 html</p>' })
      },
      registerHtml: async () => {
        regCount += 1
        if (regCount <= 2) return { id: `init-${regCount}`, url: `http://musecanvas-artifact.localhost/init-${regCount}` }
        return regDeferred.promise
      },
    })

    await h.controller.openConversation('conv-1')
    await h.controller.selectVersion('v2')
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    const beforeRegs = h.registerCalls.length

    h.controller.requestRetry()
    const confirming = h.controller.getSnapshot()
    expect(confirming.confirmReload.open).toBe(true)
    expect(confirming.confirmReload.message).toContain(HTML_RELOAD_CONFIRM_MESSAGE)
    expect(h.registerCalls.length).toBe(beforeRegs)

    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    const loading = h.controller.getSnapshot()
    expect(loading.confirmReload.open).toBe(false)
    expect(loading.stage).toBe('loading')
    expect(loading.statusText).toBe(PREVIEW_LOADING_LABEL)
    expect(h.registerCalls.length).toBe(beforeRegs + 1)
    expect(h.registerCalls.at(-1)?.identity.versionId).toBe('v2')

    regDeferred.resolve({ id: 'retry-v2', url: 'http://musecanvas-artifact.localhost/retry-v2' })
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    const done = h.controller.getSnapshot()
    expect(done.stage).toBe('ready')
    expect(done.displayedVersionId).toBe('v2')
    expect(done.displayedReadOnly).toBe(true)
    expect(done.latestVersionId).toBe('v3')
  })

  it('A05: keeps original HTML iframe and registration count when confirmation is cancelled', async () => {
    const h = createHarness()
    await h.controller.openConversation('conv-1')
    const initial = h.controller.getSnapshot()
    h.controller.notifyIframeLoad(initial.currentAttempt!)
    const beforeAttempt = h.controller.getSnapshot().currentAttempt
    const beforeGen = h.controller.getSnapshot().iframeGeneration
    const beforeRegs = h.registerCalls.length

    h.controller.requestRetry()
    expect(h.controller.getSnapshot().confirmReload.open).toBe(true)
    h.controller.cancelHtmlReload()

    const afterCancel = h.controller.getSnapshot()
    expect(afterCancel.confirmReload.open).toBe(false)
    expect(afterCancel.iframeGeneration).toBe(beforeGen)
    expect(afterCancel.currentAttempt).toEqual(beforeAttempt)
    expect(h.registerCalls.length).toBe(beforeRegs)
  })

  it('A06: rebuilds silent blank SVG in one click with loading indicator cleared on load', async () => {
    const h = createHarness({
      listArtifacts: async () => [{ id: 'svg-1', title: '架构图', type: 'svg' }],
      readArtifact: async () => makeDoc({ id: 'svg-1', type: 'svg', versionId: 'v1', versionNumber: 1, content: PURE_WHITE_SVG_SAMPLE }),
    })

    await h.controller.openConversation('conv-1')
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    const prevGen = h.controller.getSnapshot().iframeGeneration

    h.controller.requestRetry()
    const loading = h.controller.getSnapshot()
    expect(loading.confirmReload.open).toBe(false)
    expect(loading.stage).toBe('loading')
    expect(loading.statusText).toBe(PREVIEW_LOADING_LABEL)
    expect(loading.iframeGeneration).toBe(prevGen + 1)

    h.controller.notifyIframeLoad(loading.currentAttempt!)
    const ready = h.controller.getSnapshot()
    expect(ready.stage).toBe('ready')
    expect(ready.statusText).toBeNull()
    expect(h.registerCalls.length).toBe(0)
  })

  it('A07: deduplicates three rapid retry triggers into a single effective attempt', async () => {
    const h = createHarness({
      listArtifacts: async () => [{ id: 'svg-1', title: '图表', type: 'svg' }],
      readArtifact: async () => makeDoc({ id: 'svg-1', type: 'svg', versionId: 'v1', versionNumber: 1, content: PURE_WHITE_SVG_SAMPLE }),
    })

    await h.controller.openConversation('conv-1')
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    const prevGen = h.controller.getSnapshot().iframeGeneration

    h.controller.requestRetry()
    h.controller.requestRetry()
    h.controller.requestRetry()

    const loading = h.controller.getSnapshot()
    expect(loading.stage).toBe('loading')
    expect(loading.iframeGeneration).toBe(prevGen + 1)
    expect(loading.retryDisabled).toBe(true)

    h.controller.notifyIframeLoad(loading.currentAttempt!)
    expect(h.controller.getSnapshot().retryDisabled).toBe(false)
  })

  it('A08: surfaces HTML registration failure with matching source version and clears error after retry', async () => {
    let attempts = 0
    const h = createHarness({
      readArtifact: async (_id, versionId) => makeDoc({ versionId: versionId ?? 'v2', versionNumber: 2, content: '<p>v2 src</p>' }),
      registerHtml: async () => {
        attempts += 1
        if (attempts === 1) throw new Error('注册被拒绝')
        return { id: 'reg-ok', url: 'http://musecanvas-artifact.localhost/reg-ok' }
      },
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    const failed = h.controller.getSnapshot()
    expect(failed.stage).toBe('error')
    expect(failed.errorMessage).toContain('注册被拒绝')
    expect(failed.sourceAvailable).toBe(true)
    expect(failed.sourceTargetVersionId).toBe('v2')

    h.controller.openSource()
    expect(h.controller.getSnapshot().sourceMode).toBe(true)
    expect(h.controller.getSnapshot().sourceTargetVersionId).toBe('v2')

    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    const recovered = h.controller.getSnapshot()
    expect(recovered.stage).toBe('ready')
    expect(recovered.errorMessage).toBeNull()
  })

  it('A09: isolates renderer throw to preview subtree with source entry and no auto-revert', async () => {
    const h = createHarness({ initialChatDraft: '未发送消息' })
    await h.controller.openConversation('conv-1')
    const initialResetKey = h.controller.getSnapshot().errorBoundaryResetKey

    h.controller.notifyRenderError('渲染崩溃')
    const errored = h.controller.getSnapshot()
    expect(errored.stage).toBe('error')
    expect(errored.phase).toBe('render')
    expect(errored.chatDraft).toBe('未发送消息')
    expect(errored.sourceAvailable).toBe(true)
    expect(errored.revertCallCount).toBe(0)

    h.controller.recoverRenderError()
    const recovered = h.controller.getSnapshot()
    expect(recovered.errorBoundaryResetKey).not.toBe(initialResetKey)
    expect(recovered.revertCallCount).toBe(0)
  })

  it('A10a: shows failure reason and text source when SVG sanitization fails', async () => {
    const h = createHarness({
      listArtifacts: async () => [{ id: 'svg-bad', title: '危险 SVG', type: 'svg' }],
      readArtifact: async () => makeDoc({ id: 'svg-bad', type: 'svg', versionId: 'v1', versionNumber: 1, content: '<svg><script>alert(1)</script></svg>' }),
      sanitizeSvg: () => ({ safe: false, srcDoc: '', reason: '净化失败' }),
    })

    await h.controller.openConversation('conv-1')
    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.phase).toBe('sanitize')
    expect(snap.errorMessage).toContain('净化失败')
    expect(snap.previewSrcDoc).toBeNull()
    expect(snap.sourceVisible).toBe(true)
    expect(snap.displayedContent).toContain('<script>')
  })

  it('A10b: shows failure reason and text source when SVG root element is missing', async () => {
    const h = createHarness({
      listArtifacts: async () => [{ id: 'svg-missing', title: '缺根 SVG', type: 'svg' }],
      readArtifact: async () => makeDoc({ id: 'svg-missing', type: 'svg', versionId: 'v1', versionNumber: 1, content: '<div>not an svg</div>' }),
      sanitizeSvg: () => ({ safe: false, srcDoc: '', reason: '找不到 SVG 根元素' }),
    })

    await h.controller.openConversation('conv-1')
    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.errorMessage).toContain('找不到 SVG 根元素')
    expect(snap.previewSrcDoc).toBeNull()
    expect(snap.sourceVisible).toBe(true)
    expect(snap.retryDisabled).toBe(false)
  })

  it('A11a: transitions hanging content read to waiting at 10.001s without auto-resend or bogus source', async () => {
    const readDeferred = createDeferred<PreviewArtifactDoc>()
    const h = createHarness({
      readArtifact: () => readDeferred.promise,
    })

    const openPromise = h.controller.openConversation('conv-1')
    await flushMicrotasks()

    h.clock.advance(9_999)
    expect(h.controller.getSnapshot().stage).toBe('loading')
    expect(h.controller.getSnapshot().statusText).toBe(PREVIEW_LOADING_LABEL)

    h.clock.advance(2)
    const slow = h.controller.getSnapshot()
    expect(slow.stage).toBe('slow')
    expect(slow.statusText).toBe(PREVIEW_WAITING_LABEL)
    expect(slow.canContinueWaiting).toBe(true)
    expect(slow.sourceAvailable).toBe(false)
    expect(h.readCalls.length).toBe(1)

    readDeferred.resolve(makeDoc())
    await openPromise
  })

  it('A11b: transitions hanging HTML registration to waiting at 10.001s with source available and no auto-resend', async () => {
    const regDeferred = createDeferred<PreviewRegistration>()
    const h = createHarness({
      registerHtml: () => regDeferred.promise,
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()

    h.clock.advance(9_999)
    expect(h.controller.getSnapshot().stage).toBe('loading')
    expect(h.controller.getSnapshot().statusText).toBe(PREVIEW_LOADING_LABEL)

    h.clock.advance(2)
    const slow = h.controller.getSnapshot()
    expect(slow.stage).toBe('slow')
    expect(slow.statusText).toBe(PREVIEW_WAITING_LABEL)
    expect(slow.sourceAvailable).toBe(true)
    expect(h.registerCalls.length).toBe(1)

    regDeferred.resolve({ id: 'late-reg', url: 'http://musecanvas-artifact.localhost/late-reg' })
    await flushMicrotasks()
  })

  it('A11c: transitions hanging iframe load to waiting at 10.001s with source available and no auto-resend', async () => {
    const h = createHarness()
    await h.controller.openConversation('conv-1')
    await flushMicrotasks()

    h.clock.advance(9_999)
    expect(h.controller.getSnapshot().stage).toBe('loading')
    expect(h.controller.getSnapshot().statusText).toBe(PREVIEW_LOADING_LABEL)

    h.clock.advance(2)
    const slow = h.controller.getSnapshot()
    expect(slow.stage).toBe('slow')
    expect(slow.statusText).toBe(PREVIEW_WAITING_LABEL)
    expect(slow.sourceAvailable).toBe(true)
    expect(h.registerCalls.length).toBe(1)
  })

  it('A12: clears loading and waiting notice when the same slow attempt succeeds at 12s', async () => {
    const regDeferred = createDeferred<PreviewRegistration>()
    const h = createHarness({
      registerHtml: () => regDeferred.promise,
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()

    h.clock.advance(10_001)
    expect(h.controller.getSnapshot().stage).toBe('slow')

    h.clock.advance(1_999)
    regDeferred.resolve({ id: 'slow-ok', url: 'http://musecanvas-artifact.localhost/slow-ok' })
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    const done = h.controller.getSnapshot()
    expect(done.stage).toBe('ready')
    expect(done.statusText).toBeNull()
    expect(done.errorMessage).toBeNull()
  })

  it('A13: replaces waiting notice with error reason, retry, and source entry when slow register fails', async () => {
    const regDeferred = createDeferred<PreviewRegistration>()
    const h = createHarness({
      registerHtml: () => regDeferred.promise,
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    h.clock.advance(10_001)
    expect(h.controller.getSnapshot().stage).toBe('slow')

    regDeferred.reject(new Error('内存注册已满'))
    await flushMicrotasks()
    const failed = h.controller.getSnapshot()
    expect(failed.stage).toBe('error')
    expect(failed.statusText).toBeNull()
    expect(failed.errorMessage).toContain('内存注册已满')
    expect(failed.sourceAvailable).toBe(true)
    expect(failed.retryDisabled).toBe(false)
  })

  it('A14a: ignores late success from superseded attempt and releases late registration once', async () => {
    const firstReg = createDeferred<PreviewRegistration>()
    const secondReg = createDeferred<PreviewRegistration>()
    let count = 0
    const h = createHarness({
      registerHtml: () => {
        count += 1
        return count === 1 ? firstReg.promise : secondReg.promise
      },
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    h.clock.advance(10_001)
    expect(h.controller.getSnapshot().stage).toBe('slow')

    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    secondReg.resolve({ id: 'new-reg', url: 'http://musecanvas-artifact.localhost/new-reg' })
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    firstReg.resolve({ id: 'stale-reg', url: 'http://musecanvas-artifact.localhost/stale-reg' })
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('ready')
    expect(snap.previewSrc).toBe('http://musecanvas-artifact.localhost/new-reg')
    expect(h.releaseCalls).toEqual(['stale-reg'])
  })

  it('A14b: ignores late rejection from superseded attempt without showing stale error', async () => {
    const firstReg = createDeferred<PreviewRegistration>()
    const secondReg = createDeferred<PreviewRegistration>()
    let count = 0
    const h = createHarness({
      registerHtml: () => {
        count += 1
        return count === 1 ? firstReg.promise : secondReg.promise
      },
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    h.clock.advance(10_001)
    expect(h.controller.getSnapshot().stage).toBe('slow')

    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    secondReg.resolve({ id: 'new-reg', url: 'http://musecanvas-artifact.localhost/new-reg' })
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    firstReg.reject(new Error('旧尝试超时失败'))
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('ready')
    expect(snap.errorMessage).toBeNull()
    expect(snap.previewSrc).toBe('http://musecanvas-artifact.localhost/new-reg')
  })

  it('A15a: keeps valid pure-white HTML ready after 15s without errors or reload loops', async () => {
    const h = createHarness({
      readArtifact: async () => makeDoc({ type: 'html', versionId: 'v1', versionNumber: 1, content: PURE_WHITE_HTML_SAMPLE }),
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    h.clock.advance(15_000)

    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('ready')
    expect(snap.errorMessage).toBeNull()
    expect(snap.retryDisabled).toBe(false)
    expect(h.registerCalls.length).toBe(1)
  })

  it('A15b: keeps valid pure-white SVG ready after 15s without errors or reload loops', async () => {
    const h = createHarness({
      listArtifacts: async () => [{ id: 'svg-w', title: '纯白画布', type: 'svg' }],
      readArtifact: async () => makeDoc({ id: 'svg-w', type: 'svg', versionId: 'v1', versionNumber: 1, content: PURE_WHITE_SVG_SAMPLE }),
    })

    await h.controller.openConversation('conv-1')
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    const gen = h.controller.getSnapshot().iframeGeneration
    h.clock.advance(15_000)

    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('ready')
    expect(snap.errorMessage).toBeNull()
    expect(snap.iframeGeneration).toBe(gen)
    expect(snap.retryDisabled).toBe(false)
  })

  it('A16a: ignores late v2 success after switching to v3 and releases stale v2 registration', async () => {
    const v2Retry = createDeferred<PreviewRegistration>()
    let v2RegCount = 0
    const h = createHarness({
      readArtifact: async (_id, versionId) => makeDoc({
        versionId: versionId ?? 'v2',
        versionNumber: versionId === 'v3' ? 3 : 2,
        content: versionId === 'v3' ? '<p>v3</p>' : '<p>v2</p>',
      }),
      registerHtml: async (_html, identity) => {
        if (identity.versionId === 'v2') {
          v2RegCount += 1
          if (v2RegCount === 2) return v2Retry.promise
          return { id: 'v2-init', url: 'http://musecanvas-artifact.localhost/v2-init' }
        }
        return { id: 'v3-reg', url: 'http://musecanvas-artifact.localhost/v3-reg' }
      },
    })

    await h.controller.openConversation('conv-1')
    await h.controller.selectVersion('v2')
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()

    await h.controller.selectVersion('v3')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    v2Retry.resolve({ id: 'v2-stale', url: 'http://musecanvas-artifact.localhost/v2-stale' })
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.displayedVersionId).toBe('v3')
    expect(snap.previewSrc).toBe('http://musecanvas-artifact.localhost/v3-reg')
    expect(snap.stage).toBe('ready')
    expect(h.releaseCalls).toContain('v2-stale')
  })

  it('A16b: ignores late v2 error after switching to v3', async () => {
    const v2Retry = createDeferred<PreviewRegistration>()
    let v2RegCount = 0
    const h = createHarness({
      readArtifact: async (_id, versionId) => makeDoc({
        versionId: versionId ?? 'v2',
        versionNumber: versionId === 'v3' ? 3 : 2,
      }),
      registerHtml: async (_html, identity) => {
        if (identity.versionId === 'v2') {
          v2RegCount += 1
          if (v2RegCount === 2) return v2Retry.promise
          return { id: 'v2-init', url: 'http://musecanvas-artifact.localhost/v2-init' }
        }
        return { id: 'v3-reg', url: 'http://musecanvas-artifact.localhost/v3-reg' }
      },
    })

    await h.controller.openConversation('conv-1')
    await h.controller.selectVersion('v2')
    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    expect(h.registerCalls.length).toBe(3)

    await h.controller.selectVersion('v3')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    v2Retry.reject(new Error('v2 迟到失败'))
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.displayedVersionId).toBe('v3')
    expect(snap.errorMessage).toBeNull()
    expect(snap.stage).toBe('ready')
  })

  it('A16c: cancels v2 slow timer when switching to v3 so v3 never shows v2 waiting notice', async () => {
    const v2Retry = createDeferred<PreviewRegistration>()
    let v2RegCount = 0
    const h = createHarness({
      readArtifact: async (_id, versionId) => makeDoc({
        versionId: versionId ?? 'v2',
        versionNumber: versionId === 'v3' ? 3 : 2,
      }),
      registerHtml: async (_html, identity) => {
        if (identity.versionId === 'v2') {
          v2RegCount += 1
          if (v2RegCount === 2) return v2Retry.promise
          return { id: 'v2-init', url: 'http://musecanvas-artifact.localhost/v2-init' }
        }
        return { id: 'v3-reg', url: 'http://musecanvas-artifact.localhost/v3-reg' }
      },
    })

    await h.controller.openConversation('conv-1')
    await h.controller.selectVersion('v2')
    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    expect(h.registerCalls.length).toBe(3)

    await h.controller.selectVersion('v3')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    h.clock.advance(12_000)

    const snap = h.controller.getSnapshot()
    expect(snap.displayedVersionId).toBe('v3')
    expect(snap.stage).toBe('ready')
    expect(snap.statusText).toBeNull()
  })

  it('A16d: isolates versions by identity even when v2 and v3 have identical HTML content', async () => {
    const identicalHtml = '<!doctype html><html><body><p>same bytes</p></body></html>'
    const v2Retry = createDeferred<PreviewRegistration>()
    let v2RegCount = 0
    const h = createHarness({
      readArtifact: async (_id, versionId) => makeDoc({
        versionId: versionId ?? 'v2',
        versionNumber: versionId === 'v3' ? 3 : 2,
        content: identicalHtml,
      }),
      registerHtml: async (_html, identity) => {
        if (identity.versionId === 'v2') {
          v2RegCount += 1
          if (v2RegCount === 2) return v2Retry.promise
          return { id: 'v2-same-init', url: 'http://musecanvas-artifact.localhost/v2-same-init' }
        }
        return { id: 'v3-same', url: 'http://musecanvas-artifact.localhost/v3-same' }
      },
    })

    await h.controller.openConversation('conv-1')
    await h.controller.selectVersion('v2')
    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    expect(h.registerCalls.length).toBe(3)

    await h.controller.selectVersion('v3')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    v2Retry.resolve({ id: 'v2-same-stale', url: 'http://musecanvas-artifact.localhost/v2-same-stale' })
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.displayedVersionId).toBe('v3')
    expect(snap.previewSrc).toBe('http://musecanvas-artifact.localhost/v3-same')
    expect(h.releaseCalls).toContain('v2-same-stale')
  })

  it('A17: ignores late v2 iframe load while v3 read is still pending', async () => {
    const v3Read = createDeferred<PreviewArtifactDoc>()
    const h = createHarness({
      readArtifact: async (_id, versionId) => {
        if (versionId === 'v3') return v3Read.promise
        return makeDoc({ versionId: 'v2', versionNumber: 2 })
      },
    })

    await h.controller.openConversation('conv-1')
    await h.controller.selectVersion('v2')
    const v2Identity = h.controller.getSnapshot().currentAttempt!
    h.controller.notifyIframeLoad(v2Identity)

    const switchPromise = h.controller.selectVersion('v3')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(v2Identity)

    const pending = h.controller.getSnapshot()
    expect(pending.stage).toBe('loading')
    expect(pending.selectedVersionId).toBe('v3')
    expect(pending.displayedVersionId).toBe('v2')

    v3Read.resolve(makeDoc({ versionId: 'v3', versionNumber: 3 }))
    await switchPromise
  })

  it('A18a: clears timer, ignores stale result, and releases registration once when closing panel during load', async () => {
    const pendingReg = createDeferred<PreviewRegistration>()
    const h = createHarness({ registerHtml: () => pendingReg.promise })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    expect(h.controller.getSnapshot().panelOpen).toBe(true)
    expect(h.registerCalls.length).toBe(1)
    expect(h.clock.activeCount).toBe(1)
    h.controller.closePanel()
    expect(h.clock.activeCount).toBe(0)

    pendingReg.resolve({ id: 'close-stale', url: 'http://musecanvas-artifact.localhost/close-stale' })
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.panelOpen).toBe(false)
    expect(snap.errorMessage).toBeNull()
    expect(h.releaseCalls).toEqual(['close-stale'])
  })

  it('A18b: clears timer, ignores stale result, and releases registration once when switching artifact during load', async () => {
    const art1Reg = createDeferred<PreviewRegistration>()
    const h = createHarness({
      listArtifacts: async () => [
        { id: 'art-1', title: '作品一', type: 'html' },
        { id: 'art-2', title: '作品二', type: 'svg' },
      ],
      readArtifact: async (id) => makeDoc({
        id,
        type: id === 'art-2' ? 'svg' : 'html',
        versionId: 'v1',
        versionNumber: 1,
        content: id === 'art-2' ? PURE_WHITE_SVG_SAMPLE : PURE_WHITE_HTML_SAMPLE,
      }),
      registerHtml: () => art1Reg.promise,
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    expect(h.registerCalls.length).toBe(1)
    expect(h.clock.activeCount).toBe(1)
    await h.controller.selectArtifact('art-2')
    art1Reg.resolve({ id: 'art1-stale', url: 'http://musecanvas-artifact.localhost/art1-stale' })
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.activeArtifactId).toBe('art-2')
    expect(snap.previewSrc).toBeNull()
    expect(h.releaseCalls).toEqual(['art1-stale'])
  })

  it('A18c: clears timer, ignores stale result, and releases registration once when switching conversation during load', async () => {
    const conv1Reg = createDeferred<PreviewRegistration>()
    const h = createHarness({
      listArtifacts: async (convId) => (convId === 'conv-2' ? [] : [{ id: 'art-1', title: '作品一', type: 'html' }]),
      registerHtml: () => conv1Reg.promise,
    })

    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    expect(h.registerCalls.length).toBe(1)
    expect(h.clock.activeCount).toBe(1)
    await h.controller.openConversation('conv-2')
    expect(h.clock.activeCount).toBe(0)

    conv1Reg.resolve({ id: 'conv1-stale', url: 'http://musecanvas-artifact.localhost/conv1-stale' })
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.conversationId).toBe('conv-2')
    expect(snap.stage).toBe('empty')
    expect(snap.errorMessage).toBeNull()
    expect(h.releaseCalls).toEqual(['conv1-stale'])
  })

  it('A19a: preserves chat draft, version history, and zero model/save/revert calls on successful retry', async () => {
    const h = createHarness({
      initialHistoryVersionIds: ['v1', 'v2', 'v3'],
      initialChatDraft: '保持这段草稿，一字不差！',
    })
    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('ready')
    expect(snap.chatDraft).toBe('保持这段草稿，一字不差！')
    expect(snap.historyVersionIds).toEqual(['v1', 'v2', 'v3'])
    expect(snap.modelCallCount).toBe(0)
    expect(snap.saveCallCount).toBe(0)
    expect(snap.revertCallCount).toBe(0)
  })

  it('A19b: preserves chat draft, version history, and zero model/save/revert calls on failed retry', async () => {
    let calls = 0
    const h = createHarness({
      initialHistoryVersionIds: ['v1', 'v2'],
      initialChatDraft: '失败时也不能丢草稿',
      registerHtml: async () => {
        calls += 1
        if (calls >= 2) throw new Error('注册失败')
        return { id: 'reg-1', url: 'http://musecanvas-artifact.localhost/reg-1' }
      },
    })
    await h.controller.openConversation('conv-1')
    await flushMicrotasks()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    h.controller.requestRetry()
    h.controller.confirmHtmlReload()
    await flushMicrotasks()

    const snap = h.controller.getSnapshot()
    expect(snap.stage).toBe('error')
    expect(snap.chatDraft).toBe('失败时也不能丢草稿')
    expect(snap.historyVersionIds).toEqual(['v1', 'v2'])
    expect(snap.modelCallCount).toBe(0)
    expect(snap.saveCallCount).toBe(0)
    expect(snap.revertCallCount).toBe(0)
  })

  it('A20: preserves unsaved source edits and dirty flag across preview rebuild without save or discard', async () => {
    const h = createHarness({
      listArtifacts: async () => [{ id: 'svg-1', title: '矢量图', type: 'svg' }],
      readArtifact: async () => makeDoc({ id: 'svg-1', type: 'svg', versionId: 'v1', versionNumber: 1, content: PURE_WHITE_SVG_SAMPLE }),
    })

    await h.controller.openConversation('conv-1')
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)
    h.controller.editSourceDraft('<svg width="400" height="300"><rect fill="#000"/></svg>', '已修改标题')
    const prevGen = h.controller.getSnapshot().iframeGeneration

    h.controller.requestRetry()
    h.controller.notifyIframeLoad(h.controller.getSnapshot().currentAttempt!)

    const snap = h.controller.getSnapshot()
    expect(snap.iframeGeneration).toBe(prevGen + 1)
    expect(snap.draftDirty).toBe(true)
    expect(snap.draftContent).toBe('<svg width="400" height="300"><rect fill="#000"/></svg>')
    expect(snap.draftTitle).toBe('已修改标题')
    expect(snap.saveCallCount).toBe(0)
    expect(snap.discardCallCount).toBe(0)
  })
})

describe('specs/001-preview-recovery · UI wiring contract checks', () => {
  const readSource = (...parts: string[]) => readFileSync(join(process.cwd(), ...parts), 'utf8')
  const panel = readSource('src', 'features', 'artifact', 'artifact-panel.tsx')
  const renderer = readSource('src', 'features', 'artifact', 'artifact-renderer.tsx')

  it('exposes the manual "重新预览" entry and HTML reset warning in ArtifactPanel', () => {
    expect(panel).toContain('重新预览')
    expect(panel).toContain(HTML_RELOAD_CONFIRM_MESSAGE)
    expect(panel).toContain(SOURCE_UNAVAILABLE_MESSAGE)
  })

  it('exposes loading, slow waiting, and source recovery labels in ArtifactRenderer', () => {
    expect(renderer).toContain(PREVIEW_LOADING_LABEL)
    expect(renderer).toContain(PREVIEW_WAITING_LABEL)
    expect(renderer).toContain('查看源码')
  })
})
