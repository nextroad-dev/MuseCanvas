import { ArrowCounterClockwiseIcon, MonitorIcon, MoonIcon, SunIcon } from '@/components/icons/muse'
import { buttonClass } from '@/components/ui/button'
import { PreferenceRow } from '@/components/ui/preference-row'
import { SegmentedControl, type SegmentedOption } from '@/components/ui/segmented-control'
import { Select, type SelectOption } from '@/components/ui/select'
import { iconSize } from '@/components/ui/size'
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
