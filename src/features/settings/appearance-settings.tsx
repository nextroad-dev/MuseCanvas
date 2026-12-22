import { useEffect, useState } from 'react'
import { ArrowCounterClockwiseIcon, MonitorIcon, MoonIcon, SunIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { PreferenceRow } from '@/components/ui/preference-row'
import { SegmentedControl, type SegmentedOption } from '@/components/ui/segmented-control'
import { Select, type SelectOption } from '@/components/ui/select'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { GlobalShortcutConfig } from '@/lib/contract'
import {
  DEFAULT_APPEARANCE,
  resetAppearance,
  updateAppearance,
  useAppearance,
  type DensityPreset,
  type FontFamilyPreset,
  type FontScale,
  type PalettePreset,
  type RadiusPreset,
  type ReadingWidthPreset,
  type ThemeMode,
} from '@/lib/appearance'

const THEME_OPTIONS: readonly SegmentedOption<ThemeMode>[] = [
  { value: 'system', label: '跟随系统', icon: <MonitorIcon className={iconSize.xs} aria-hidden="true" /> },
  { value: 'light', label: '浅色', icon: <SunIcon className={iconSize.xs} aria-hidden="true" /> },
  { value: 'dark', label: '深色', icon: <MoonIcon className={iconSize.xs} aria-hidden="true" /> },
]

const PALETTE_OPTIONS: readonly SelectOption<PalettePreset>[] = [
  {
    value: 'paper',
    label: '宣纸墨黑',
    icon: <span aria-hidden="true" className="palette-swatch-paper inline-block h-(--icon-xs) w-(--icon-xs) shrink-0 rounded-pill border border-border/80" />,
  },
  {
    value: 'slate',
    label: '石板冷灰',
    icon: <span aria-hidden="true" className="palette-swatch-slate inline-block h-(--icon-xs) w-(--icon-xs) shrink-0 rounded-pill border border-border/80" />,
  },
  {
    value: 'warm',
    label: '柔暖羊皮',
    icon: <span aria-hidden="true" className="palette-swatch-warm inline-block h-(--icon-xs) w-(--icon-xs) shrink-0 rounded-pill border border-border/80" />,
  },
]

const FONT_SCALE_OPTIONS: readonly SelectOption<FontScale>[] = [
  { value: 'compact', label: '紧凑 14px' },
  { value: 'default', label: '标准 16px' },
  { value: 'comfortable', label: '舒适 18px' },
]

const FONT_FAMILY_OPTIONS: readonly SelectOption<FontFamilyPreset>[] = [
  { value: 'sans', label: '默认无衬线' },
  { value: 'cjk-serif', label: '衬线混排' },
]

const DENSITY_OPTIONS: readonly SelectOption<DensityPreset>[] = [
  { value: 'compact', label: '紧凑' },
  { value: 'default', label: '标准' },
  { value: 'relaxed', label: '宽松' },
]

const RADIUS_OPTIONS: readonly SelectOption<RadiusPreset>[] = [
  { value: 'sharp', label: '利落' },
  { value: 'default', label: '克制' },
  { value: 'soft', label: '柔和' },
]

const READING_WIDTH_OPTIONS: readonly SelectOption<ReadingWidthPreset>[] = [
  { value: 'narrow', label: '窄栏' },
  { value: 'default', label: '标准' },
  { value: 'wide', label: '宽屏' },
  { value: 'full', label: '铺满' },
]

export function AppearanceSettings() {
  const appearance = useAppearance()
  const [globalShortcut, setGlobalShortcut] = useState<GlobalShortcutConfig>({
    enabled: false,
    chord: 'Ctrl+Alt+M',
    registered: false,
    lastError: null,
  })
  const [chordDraft, setChordDraft] = useState('Ctrl+Alt+M')
  const [shortcutBusy, setShortcutBusy] = useState(false)
  const [shortcutNotice, setShortcutNotice] = useState<string | null>(null)
  const [shortcutError, setShortcutError] = useState<string | null>(null)

  useEffect(() => {
    void api.windowGlobalShortcutGet().then((cfg) => {
      setGlobalShortcut(cfg)
      setChordDraft(cfg.chord)
      setShortcutError(cfg.lastError ?? null)
    }).catch(() => {})
  }, [])

  const applyGlobalShortcut = async (nextEnabled: boolean, nextChord: string) => {
    setShortcutBusy(true)
    setShortcutError(null)
    setShortcutNotice(null)
    try {
      const updated = await api.windowGlobalShortcutSet(nextEnabled, nextChord)
      setGlobalShortcut(updated)
      setChordDraft(updated.chord)
      setShortcutNotice(
        updated.enabled
          ? `已注册系统全局唤起快捷键 ${updated.chord}`
          : '已停用并注销系统全局唤起快捷键',
      )
    } catch (err) {
      const msg = err && typeof err === 'object' && 'message' in err
        ? String((err as { message: unknown }).message)
        : '全局快捷键设置失败'
      setShortcutError(msg)
      setGlobalShortcut((prev) => ({ ...prev, enabled: false, registered: false, lastError: msg }))
    } finally {
      setShortcutBusy(false)
    }
  }

  const isDefault =
    appearance.theme === DEFAULT_APPEARANCE.theme &&
    appearance.palette === DEFAULT_APPEARANCE.palette &&
    appearance.fontScale === DEFAULT_APPEARANCE.fontScale &&
    appearance.fontFamily === DEFAULT_APPEARANCE.fontFamily &&
    appearance.density === DEFAULT_APPEARANCE.density &&
    appearance.radius === DEFAULT_APPEARANCE.radius &&
    appearance.readingWidth === DEFAULT_APPEARANCE.readingWidth

  return (
    <div className="flex flex-col gap-4">
      {/* Grouped surface card for appearance preferences */}
      <section aria-label="界面偏好" className="settings-card">
        <PreferenceRow title="主题模式">
          <SegmentedControl
            aria-label="主题模式"
            value={appearance.theme}
            onChange={(theme) => void updateAppearance({ theme })}
            options={THEME_OPTIONS}
          />
        </PreferenceRow>

        <PreferenceRow title="色彩预设">
          <Select<PalettePreset>
            id="appearance-palette"
            aria-label="色彩预设"
            value={appearance.palette}
            onChange={(palette) => void updateAppearance({ palette })}
            options={PALETTE_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>

        <PreferenceRow title="界面字号">
          <Select<FontScale>
            id="appearance-font-scale"
            aria-label="界面字号"
            value={appearance.fontScale}
            onChange={(fontScale) => void updateAppearance({ fontScale })}
            options={FONT_SCALE_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>

        <PreferenceRow title="中文阅读字体">
          <Select<FontFamilyPreset>
            id="appearance-font-family"
            aria-label="中文阅读字体"
            value={appearance.fontFamily}
            onChange={(fontFamily) => void updateAppearance({ fontFamily })}
            options={FONT_FAMILY_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>

        <PreferenceRow title="界面密度">
          <Select<DensityPreset>
            id="appearance-density"
            aria-label="界面密度"
            value={appearance.density}
            onChange={(density) => void updateAppearance({ density })}
            options={DENSITY_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>

        <PreferenceRow title="圆角风格">
          <Select<RadiusPreset>
            id="appearance-radius"
            aria-label="圆角风格"
            value={appearance.radius}
            onChange={(radius) => void updateAppearance({ radius })}
            options={RADIUS_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>

        <PreferenceRow title="阅读宽度">
          <Select<ReadingWidthPreset>
            id="appearance-reading-width"
            aria-label="阅读宽度"
            value={appearance.readingWidth}
            onChange={(readingWidth) => void updateAppearance({ readingWidth })}
            options={READING_WIDTH_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>
      </section>

      {/* Window management & opt-in OS global summon hotkey (A12) */}
      <section aria-label="窗口与快捷唤起" className="settings-card">
        <PreferenceRow title="系统级快捷唤起">
          <label
            title="主动启用后在任意应用按下组合键唤起同一 MuseCanvas 实例；冲突安全报错，关闭即注销。"
            className="inline-flex cursor-pointer items-center gap-2 text-xs text-foreground"
          >
            <input
              type="checkbox"
              aria-label="启用系统级快捷唤起"
              disabled={shortcutBusy}
              checked={globalShortcut.enabled}
              onChange={(e) => void applyGlobalShortcut(e.target.checked, chordDraft)}
            />
            <span>{globalShortcut.registered ? '已注册' : '未启用'}</span>
          </label>
        </PreferenceRow>

        <PreferenceRow title="唤起组合键">
          <div className="flex items-center gap-2">
            <input
              type="text"
              aria-label="全局唤起组合键"
              value={chordDraft}
              onChange={(e) => setChordDraft(e.target.value)}
              placeholder="Ctrl+Alt+M"
              className={`${inputClass} h-8 w-36 font-mono text-xs`}
            />
            <button
              type="button"
              disabled={shortcutBusy}
              onClick={() => void applyGlobalShortcut(globalShortcut.enabled, chordDraft)}
              className={buttonClass('tonal', 'sm')}
            >
              应用
            </button>
          </div>
        </PreferenceRow>

        <PreferenceRow title="多屏与主窗口控制">
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => void api.windowSummonMain().then(() => setShortcutNotice('已唤起并聚焦主窗口')).catch(() => {})}
              className={buttonClass('tonal', 'sm')}
            >
              唤起主窗口
            </button>
            <button
              type="button"
              onClick={() =>
                void api
                  .windowReclaimBounds('main', {
                    x: Math.round(window.screenX || 0),
                    y: Math.round(window.screenY || 0),
                    width: Math.round(window.outerWidth || 1280),
                    height: Math.round(window.outerHeight || 820),
                  })
                  .then(() => setShortcutNotice('已校验并找回窗口可见边界'))
                  .catch(() => {})
              }
              className={buttonClass('tonal', 'sm')}
            >
              找回窗口位置
            </button>
          </div>
        </PreferenceRow>

        {shortcutError && (
          <div role="alert" className="mx-4 mb-3 rounded-control bg-danger-soft px-3 py-2 text-xs text-danger">
            {shortcutError}
          </div>
        )}
        {shortcutNotice && !shortcutError && (
          <div role="status" className="mx-4 mb-3 rounded-control bg-tonal px-3 py-2 text-xs text-muted-foreground">
            {shortcutNotice}
          </div>
        )}
      </section>

      <div className="flex justify-end border-t border-border pt-4">
        <button
          type="button"
          disabled={isDefault}
          onClick={() => void resetAppearance()}
          className={buttonClass('ghost', 'sm')}
        >
          <ArrowCounterClockwiseIcon className={iconSize.xs} aria-hidden="true" />
          恢复默认
        </button>
      </div>
    </div>
  )
}
