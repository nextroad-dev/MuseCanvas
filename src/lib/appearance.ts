import { useSyncExternalStore } from 'react'
import { api as defaultApi, type Api } from '@/lib/backend'

type AppearanceApi = Pick<Api, 'settingsGet' | 'settingsSet'>
let api: AppearanceApi = defaultApi

/** @internal Test hook to override backend appearance persistence without global module mocks. */
export function __setAppearanceApiForTest(override: Partial<AppearanceApi> | null) {
  api = override ? { ...defaultApi, ...override } : defaultApi
}

export type ThemeMode = 'system' | 'light' | 'dark'
export type PalettePreset = 'paper' | 'slate' | 'warm'
export type FontScale = 'compact' | 'default' | 'comfortable'
export type FontFamilyPreset = 'sans' | 'cjk-serif'
export type DensityPreset = 'compact' | 'default' | 'relaxed'
export type RadiusPreset = 'sharp' | 'default' | 'soft'
export type ReadingWidthPreset = 'narrow' | 'default' | 'wide' | 'full'

export interface AppearanceSettings {
  theme: ThemeMode
  palette: PalettePreset
  fontScale: FontScale
  fontFamily: FontFamilyPreset
  density: DensityPreset
  radius: RadiusPreset
  readingWidth: ReadingWidthPreset
}

export const DEFAULT_APPEARANCE: AppearanceSettings = {
  theme: 'system',
  palette: 'paper',
  fontScale: 'default',
  fontFamily: 'sans',
  density: 'default',
  radius: 'default',
  readingWidth: 'default',
}

const STORAGE_KEY = 'muse-appearance'
const LEGACY_THEME_KEY = 'muse-theme'
const SETTINGS_KEY = 'appearance'

const VALID_THEME = new Set<ThemeMode>(['system', 'light', 'dark'])
const VALID_PALETTE = new Set<PalettePreset>(['paper', 'slate', 'warm'])
const VALID_FONT_SCALE = new Set<FontScale>(['compact', 'default', 'comfortable'])
const VALID_FONT_FAMILY = new Set<FontFamilyPreset>(['sans', 'cjk-serif'])
const VALID_DENSITY = new Set<DensityPreset>(['compact', 'default', 'relaxed'])
const VALID_RADIUS = new Set<RadiusPreset>(['sharp', 'default', 'soft'])
const VALID_READING_WIDTH = new Set<ReadingWidthPreset>(['narrow', 'default', 'wide', 'full'])

function sanitizeAppearance(raw: unknown): AppearanceSettings {
  if (!raw || typeof raw !== 'object') return { ...DEFAULT_APPEARANCE }
  const obj = raw as Record<string, unknown>
  return {
    theme: VALID_THEME.has(obj.theme as ThemeMode) ? (obj.theme as ThemeMode) : DEFAULT_APPEARANCE.theme,
    palette: VALID_PALETTE.has(obj.palette as PalettePreset)
      ? (obj.palette as PalettePreset)
      : DEFAULT_APPEARANCE.palette,
    fontScale: VALID_FONT_SCALE.has(obj.fontScale as FontScale)
      ? (obj.fontScale as FontScale)
      : DEFAULT_APPEARANCE.fontScale,
    fontFamily: VALID_FONT_FAMILY.has(obj.fontFamily as FontFamilyPreset)
      ? (obj.fontFamily as FontFamilyPreset)
      : DEFAULT_APPEARANCE.fontFamily,
    density: VALID_DENSITY.has(obj.density as DensityPreset)
      ? (obj.density as DensityPreset)
      : DEFAULT_APPEARANCE.density,
    radius: VALID_RADIUS.has(obj.radius as RadiusPreset)
      ? (obj.radius as RadiusPreset)
      : DEFAULT_APPEARANCE.radius,
    readingWidth: VALID_READING_WIDTH.has(obj.readingWidth as ReadingWidthPreset)
      ? (obj.readingWidth as ReadingWidthPreset)
      : DEFAULT_APPEARANCE.readingWidth,
  }
}

export function resolveEffectiveTheme(mode: ThemeMode): 'light' | 'dark' {
  if (mode === 'light' || mode === 'dark') return mode
  if (typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: dark)').matches) {
    return 'dark'
  }
  return 'light'
}

function applyToDom(settings: AppearanceSettings) {
  if (typeof document === 'undefined') return
  const root = document.documentElement
  root.dataset.theme = resolveEffectiveTheme(settings.theme)
  root.dataset.palette = settings.palette
  root.dataset.fontScale = settings.fontScale
  root.dataset.fontFamily = settings.fontFamily
  root.dataset.density = settings.density
  root.dataset.radius = settings.radius
  root.dataset.readingWidth = settings.readingWidth
}

function readLocalCache(): AppearanceSettings | null {
  if (typeof localStorage === 'undefined') return null
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (raw) return sanitizeAppearance(JSON.parse(raw))
    const legacyTheme = localStorage.getItem(LEGACY_THEME_KEY)
    if (legacyTheme === 'light' || legacyTheme === 'dark') {
      return { ...DEFAULT_APPEARANCE, theme: legacyTheme }
    }
  } catch {
    // Ignore malformed storage or private-mode access errors.
  }
  return null
}

function writeLocalCache(settings: AppearanceSettings) {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(settings))
  } catch {
    // Ignore private-mode or quota errors.
  }
}

let current: AppearanceSettings = readLocalCache() ?? { ...DEFAULT_APPEARANCE }
const listeners = new Set<() => void>()
let mediaListenerAttached = false

/** @internal Test-only reset for appearance module-level state and listener attachment. */
export function __resetAppearanceForTest() {
  current = { ...DEFAULT_APPEARANCE }
  listeners.clear()
  mediaListenerAttached = false
  applyToDom(current)
}

function emit() {
  for (const l of listeners) l()
}

function ensureSystemThemeListener() {
  if (mediaListenerAttached || typeof window === 'undefined' || !window.matchMedia) return
  mediaListenerAttached = true
  const mq = window.matchMedia('(prefers-color-scheme: dark)')
  const onChange = () => {
    if (current.theme === 'system') {
      applyToDom(current)
      emit()
    }
  }
  mq.addEventListener('change', onChange)
}

if (typeof document !== 'undefined') {
  applyToDom(current)
  ensureSystemThemeListener()
}

export function getAppearance(): AppearanceSettings {
  return current
}

export function useAppearance(): AppearanceSettings {
  return useSyncExternalStore(
    (onStoreChange) => {
      listeners.add(onStoreChange)
      return () => listeners.delete(onStoreChange)
    },
    getAppearance,
    () => DEFAULT_APPEARANCE,
  )
}

async function persistToBackend(settings: AppearanceSettings): Promise<void> {
  try {
    await api.settingsSet(SETTINGS_KEY, JSON.stringify(settings))
  } catch {
    // Backend persistence is best-effort; local cache + DOM remain active.
  }
}

export async function initAppearance(): Promise<void> {
  ensureSystemThemeListener()
  const cached = readLocalCache()
  if (cached) {
    current = cached
    applyToDom(current)
    emit()
  }

  try {
    const stored = await api.settingsGet(SETTINGS_KEY)
    if (stored) {
      current = sanitizeAppearance(JSON.parse(stored))
      writeLocalCache(current)
      applyToDom(current)
      emit()
    } else if (cached) {
      // Migrate local/legacy preference into SQLite if SQLite has no entry yet.
      await persistToBackend(cached)
    }
  } catch {
    // Keep local cache if SQLite read fails.
  }
}

export async function updateAppearance(patch: Partial<AppearanceSettings>): Promise<void> {
  current = sanitizeAppearance({ ...current, ...patch })
  applyToDom(current)
  writeLocalCache(current)
  emit()
  await persistToBackend(current)
}

export async function resetAppearance(): Promise<void> {
  current = { ...DEFAULT_APPEARANCE }
  applyToDom(current)
  writeLocalCache(current)
  emit()
  await persistToBackend(current)
}
