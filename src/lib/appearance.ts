import { useSyncExternalStore } from 'react'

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

let current: AppearanceSettings = { ...DEFAULT_APPEARANCE }
const listeners = new Set<() => void>()

function emit() {
  for (const l of listeners) l()
}

export function resolveEffectiveTheme(mode: ThemeMode): 'light' | 'dark' {
  if (mode === 'light' || mode === 'dark') return mode
  if (typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: dark)').matches) {
    return 'dark'
  }
  return 'light'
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

export async function initAppearance(): Promise<void> {
  // Phase 0 stub: Phase 1 wires localStorage + SQLite settings sync and DOM attributes.
}

export async function updateAppearance(patch: Partial<AppearanceSettings>): Promise<void> {
  current = { ...current, ...patch }
  emit()
}

export async function resetAppearance(): Promise<void> {
  current = { ...DEFAULT_APPEARANCE }
  emit()
}
