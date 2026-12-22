import { afterEach, describe, expect, it } from 'bun:test'
import React from 'react'
import { act, render } from '@testing-library/react'
import { renderToStaticMarkup } from 'react-dom/server'
import { CODEX_DEFAULT_MODELS, PROVIDER_PRESETS, findPreset } from '@/lib/presets'
import {
  dialogPanelVariants,
  drawerRightVariants,
  menuPanelVariants,
  messageEnterVariants,
  overlayScrimVariants,
  pillChipVariants,
  settingsDrillVariants,
  viewFadeVariants,
} from '@/lib/motion'
import { isAppError } from '@/lib/contract'
import { monthlyReportBarJson, monthlyReportJson } from '@/lib/monthly-report-demo'
import { cn } from '@/lib/cn'
import { iconSize } from '@/components/ui/size'
import {
  DEFAULT_APPEARANCE,
  __resetAppearanceForTest,
  __setAppearanceApiForTest,
  getAppearance,
  initAppearance,
  resetAppearance,
  resolveEffectiveTheme,
  updateAppearance,
  useAppearance,
} from '@/lib/appearance'

const originalMatchMedia = window.matchMedia
const originalLocalStorage = globalThis.localStorage

interface FakeMql {
  matches: boolean
  media: string
  addEventListener: (type: string, cb: (e: Event) => void) => void
  removeEventListener: () => void
  trigger: () => void
  listenerCount: () => number
}

function installMatchMedia(matches: boolean): FakeMql {
  const listeners: Array<(e: Event) => void> = []
  const mql: FakeMql = {
    matches,
    media: '(prefers-color-scheme: dark)',
    addEventListener: (type: string, cb: (e: Event) => void) => {
      if (type === 'change') listeners.push(cb)
    },
    removeEventListener: () => {},
    trigger: () => {
      for (const cb of listeners) cb(new Event('change'))
    },
    listenerCount: () => listeners.length,
  }
  window.matchMedia = (() => mql as unknown as MediaQueryList) as typeof window.matchMedia
  return mql
}

function installAppearanceApi(
  options: { stored?: string | null; failGet?: boolean; failSet?: boolean } = {},
) {
  const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = []
  __setAppearanceApiForTest({
    settingsGet: async (key: string) => {
      calls.push({ cmd: 'settings_get', args: { key } })
      if (options.failGet) throw new Error('offline')
      return options.stored ?? null
    },
    settingsSet: async (key: string, value: string) => {
      calls.push({ cmd: 'settings_set', args: { key, value } })
      if (options.failSet) throw new Error('readonly')
    },
  })
  return { calls }
}

afterEach(() => {
  __setAppearanceApiForTest(null)
  window.matchMedia = originalMatchMedia
  globalThis.localStorage = originalLocalStorage
  __resetAppearanceForTest()
})

describe('lib presets', () => {
  it('exposes provider presets and resolves normalized legacy ids', () => {
    expect(PROVIDER_PRESETS.length).toBeGreaterThanOrEqual(10)
    expect(CODEX_DEFAULT_MODELS.map((m) => m.remoteId)).toContain('gpt-5.4')
    expect(findPreset('codex')?.name).toBe('ChatGPT / Codex')
    expect(findPreset('openai-codex')?.id).toBe('codex')
    expect(findPreset('deepseek')?.protocol).toBe('openai-chat')
    expect(findPreset('missing')).toBeUndefined()
    expect(findPreset(null)).toBeUndefined()
    expect(findPreset(undefined)).toBeUndefined()
  })
})

describe('lib motion variants', () => {
  it('builds direction-aware menu variants', () => {
    const top = menuPanelVariants('top')
    const bottom = menuPanelVariants()
    expect((top.initial as { y: number }).y).toBe(4)
    expect((top.exit as { y: number }).y).toBe(2)
    expect((bottom.initial as { y: number }).y).toBe(-4)
    expect((bottom.exit as { y: number }).y).toBe(-2)
  })

  it('computes settings drill custom direction values', () => {
    const initial = settingsDrillVariants.initial as (dir: number) => Record<string, number>
    const exit = settingsDrillVariants.exit as (dir: number) => Record<string, number>
    expect(initial(1).x).toBe(16)
    expect(initial(-1).x).toBe(-16)
    expect(initial(0).x).toBe(0)
    expect(exit(1).x).toBe(-10)
    expect(exit(-1).x).toBe(10)
    expect(exit(0).x).toBe(0)
  })

  it('keeps static variant objects available', () => {
    expect(overlayScrimVariants.initial).toBeTruthy()
    expect(dialogPanelVariants.exit).toBeTruthy()
    expect(drawerRightVariants.animate).toBeTruthy()
    expect(viewFadeVariants.animate).toBeTruthy()
    expect(messageEnterVariants.exit).toBeTruthy()
    expect(pillChipVariants.animate).toBeTruthy()
  })
})

describe('lib contract, demo data, helpers', () => {
  it('recognizes AppError-shaped objects', () => {
    expect(isAppError({ kind: 'invalid', message: 'bad' })).toBe(true)
    expect(isAppError(new Error('nope'))).toBe(false)
    expect(isAppError(null)).toBe(false)
  })

  it('ships both chart variants in the monthly report demo', () => {
    const line = JSON.parse(monthlyReportJson) as { root: { children: Array<{ spec?: { kind?: string } }> } }
    const bar = JSON.parse(monthlyReportBarJson) as { root: { children: Array<{ spec?: { kind?: string } }> } }
    expect(line.root.children.some((c) => c.spec?.kind === 'line')).toBe(true)
    expect(bar.root.children.some((c) => c.spec?.kind === 'bar')).toBe(true)
  })

  it('provides cn and shared icon sizes', () => {
    expect(cn('a', false && 'b', 'c')).toBe('a c')
    expect(iconSize.sm).toBeTruthy()
  })
})

describe('lib appearance', () => {
  it('sanitizes invalid cached fields and reads legacy theme', async () => {
    localStorage.setItem(
      'muse-appearance',
      JSON.stringify({
        theme: 'dark',
        palette: 'nope',
        fontScale: 3,
        fontFamily: 'serif',
        density: 'huge',
        radius: 'round',
        readingWidth: 'giant',
      }),
    )
    const api = installAppearanceApi()
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance()).toEqual({
      theme: 'dark',
      palette: 'paper',
      fontScale: 'default',
      fontFamily: 'sans',
      density: 'default',
      radius: 'default',
      readingWidth: 'default',
    })
    expect(api.calls.some((c) => c.cmd === 'settings_set')).toBe(true)

    localStorage.clear()
    localStorage.setItem('muse-theme', 'light')
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance().theme).toBe('light')

    localStorage.clear()
    localStorage.setItem('muse-appearance', '{not-json')
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance().theme).toBe('system')
  })

  it('resolves system theme through matchMedia and reacts to system changes', async () => {
    const mql = installMatchMedia(true)
    installAppearanceApi()
    __resetAppearanceForTest()
    await initAppearance()
    expect(resolveEffectiveTheme('system')).toBe('dark')
    expect(resolveEffectiveTheme('light')).toBe('light')
    expect(resolveEffectiveTheme('dark')).toBe('dark')
    expect(mql.listenerCount()).toBeGreaterThan(0)

    let renders = 0
    function Probe() {
      renders += 1
      const appearance = useAppearance()
      return React.createElement('div', { 'data-theme-probe': appearance.theme }, appearance.theme)
    }
    const { container } = render(React.createElement(Probe))
    await act(async () => {
      mql.trigger()
    })
    expect(renders).toBeGreaterThanOrEqual(1)
    expect(container.textContent).toBe('system')

    await act(async () => {
      await updateAppearance({ theme: 'dark' })
    })
    await act(async () => {
      mql.trigger()
    })
    expect(getAppearance().theme).toBe('dark')
  })

  it('supports server snapshot during SSR rendering', async () => {
    installAppearanceApi()
    await updateAppearance({ theme: 'dark', palette: 'warm' })
    function Probe() {
      const appearance = useAppearance()
      return React.createElement('span', null, `${appearance.theme}:${appearance.palette}`)
    }
    const html = renderToStaticMarkup(React.createElement(Probe))
    expect(html).toContain('system:paper')
  })

  it('ignores local cache write failures', async () => {
    installAppearanceApi()
    const throwingStorage = {
      length: 0,
      clear: () => {},
      getItem: () => null,
      key: () => null,
      removeItem: () => {},
      setItem: () => {
        throw new Error('quota')
      },
    } as unknown as Storage
    globalThis.localStorage = throwingStorage
    await updateAppearance({ palette: 'slate' })
    expect(getAppearance().palette).toBe('slate')
  })

  it('initializes from cache and migrates to backend when SQLite has no entry', async () => {
    localStorage.setItem('muse-appearance', JSON.stringify({ theme: 'dark', palette: 'warm' }))
    const backend = installAppearanceApi({ stored: null })
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance().theme).toBe('dark')
    expect(backend.calls.some((c) => c.cmd === 'settings_get')).toBe(true)
    expect(backend.calls.some((c) => c.cmd === 'settings_set')).toBe(true)
    const write = backend.calls.find((c) => c.cmd === 'settings_set')
    expect(write?.args?.key).toBe('appearance')
    expect(String(write?.args?.value)).toContain('"palette":"warm"')
  })

  it('initializes from backend JSON and handles invalid or failing backend reads', async () => {
    const stored = JSON.stringify({
      theme: 'dark',
      palette: 'slate',
      fontScale: 'compact',
      fontFamily: 'cjk-serif',
      density: 'relaxed',
      radius: 'soft',
      readingWidth: 'full',
    })
    installAppearanceApi({ stored })
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance()).toEqual({
      theme: 'dark',
      palette: 'slate',
      fontScale: 'compact',
      fontFamily: 'cjk-serif',
      density: 'relaxed',
      radius: 'soft',
      readingWidth: 'full',
    })
    expect(document.documentElement.dataset.theme).toBe('dark')
    expect(document.documentElement.dataset.readingWidth).toBe('full')

    installAppearanceApi({ stored: '{bad json' })
    localStorage.setItem('muse-appearance', JSON.stringify({ theme: 'dark' }))
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance().theme).toBe('dark')

    installAppearanceApi({ failGet: true })
    localStorage.clear()
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance().theme).toBe('system')

    installAppearanceApi({ stored: null, failSet: true })
    localStorage.setItem('muse-appearance', JSON.stringify({ theme: 'light' }))
    __resetAppearanceForTest()
    await initAppearance()
    expect(getAppearance().theme).toBe('light')
  })

  it('resets appearance to defaults and persists it', async () => {
    const backend = installAppearanceApi()
    await updateAppearance({ theme: 'dark', palette: 'slate' })
    expect(getAppearance().palette).toBe('slate')
    await resetAppearance()
    expect(getAppearance()).toEqual(DEFAULT_APPEARANCE)
    expect(backend.calls.filter((c) => c.cmd === 'settings_set').length).toBe(2)
  })
})
