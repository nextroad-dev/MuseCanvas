// The api the UI talks to. Inside Tauri this is always the real `./api`.
// Only in a Vite dev server opened in a plain browser (no Tauri backend) do we
// swap in an in-memory mock; `import.meta.env.DEV` is statically false in
// production builds, so the mock branch and its chunk are dropped entirely.

import * as real from './api'

export type Api = typeof real

const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

export const api: Api =
  import.meta.env.DEV && !inTauri ? (await import('./mock-api')).createMockApi() : real

export const usingMock = api !== real
