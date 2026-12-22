import { afterEach, mock } from 'bun:test'
import { GlobalRegistrator } from '@happy-dom/global-registrator'
import { MotionGlobalConfig } from 'motion-utils'
import * as actualReactDomServer from 'react-dom/server'

// Register a real DOM (window, document, HTMLElement, Event, KeyboardEvent,
// MouseEvent, localStorage, matchMedia, etc.) once per test process before any
// test module is imported.
if (!GlobalRegistrator.isRegistered) {
  GlobalRegistrator.register({ url: 'http://localhost/' })
}

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

// Make Motion transitions instant in tests: no background rAF/WAAPI work
// leaking outside act(), and no exit timers keeping the test process alive.
MotionGlobalConfig.skipAnimations = true

// Import Testing Library only after the DOM globals exist: its `screen` helper
// binds to `document.body` at module-evaluation time.
const { cleanup } = await import('@testing-library/react')

// happy-dom exposes storage globals as getter-only. Several legacy unit tests
// intentionally swap `globalThis.localStorage` with an in-memory double, so make
// the globals writable while keeping the DOM-backed storage as the default.
for (const key of ['localStorage', 'sessionStorage'] as const) {
  const value = globalThis[key]
  Object.defineProperty(globalThis, key, {
    value,
    writable: true,
    configurable: true,
    enumerable: true,
  })
}

// happy-dom intentionally omits layout; stub APIs that floating menus call.
if (typeof HTMLElement !== 'undefined' && typeof HTMLElement.prototype.scrollIntoView !== 'function') {
  HTMLElement.prototype.scrollIntoView = () => {}
}

// happy-dom ships a partial Web Animations implementation whose cancelled
// animations reject `finished` promises. Motion probes
// `Element.prototype.animate` to decide whether to use WAAPI; removing it makes
// Motion use its deterministic rAF/JS animation path in tests.
if (typeof Element !== 'undefined' && Object.prototype.hasOwnProperty.call(Element.prototype, 'animate')) {
  delete (Element.prototype as unknown as { animate?: unknown }).animate
}

// Legacy unit tests call `renderToStaticMarkup` expecting a non-DOM (SSR)
// environment, where client-only portal shells (e.g. AnimatedModalShell) render
// a null fallback. Temporarily hide the DOM global for server-render calls so
// those tests keep their original contract while DOM tests get real globals.
const actualRenderToStaticMarkup = actualReactDomServer.renderToStaticMarkup
mock.module('react-dom/server', () => ({
  ...actualReactDomServer,
  renderToStaticMarkup(element: Parameters<typeof actualRenderToStaticMarkup>[0]): string {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'document')
    // Legacy SSR tests expect client-only portals to render their null fallback when no
    // browser Document exists. Newer tests may intentionally install a lightweight fake
    // document (with createPortal stubbed) and expect it to stay visible during SSR.
    const hasBrowserDocument =
      typeof globalThis.document !== 'undefined' &&
      typeof (globalThis.document as { createElement?: unknown }).createElement === 'function' &&
      typeof (globalThis.document as { nodeType?: unknown }).nodeType === 'number'
    if (hasBrowserDocument) Reflect.deleteProperty(globalThis, 'document')
    try {
      return actualRenderToStaticMarkup(element)
    } finally {
      if (hasBrowserDocument && descriptor) Object.defineProperty(globalThis, 'document', descriptor)
    }
  },
}))

afterEach(() => {
  cleanup()
  try {
    localStorage.clear()
    sessionStorage.clear()
  } catch {
    // Storage can be unavailable in exotic environments.
  }
})
