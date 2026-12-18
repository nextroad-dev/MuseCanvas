import { ArrowCounterClockwiseIcon, MonitorIcon, MoonIcon, SunIcon } from '@phosphor-icons/react'
import { Badge } from '@/components/ui/badge'
import { buttonClass } from '@/components/ui/button'
import { SegmentedControl, type SegmentedOption } from '@/components/ui/segmented-control'
import { iconSize } from '@/components/ui/size'
import {
  DEFAULT_APPEARANCE,
  resetAppearance,
  resolveEffectiveTheme,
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
import { cn } from '@/lib/cn'

const THEME_OPTIONS: readonly SegmentedOption<ThemeMode>[] = [
  { value: 'system', label: '跟随系统', icon: <MonitorIcon className={iconSize.xs} aria-hidden="true" /> },
  { value: 'light', label: '浅色', icon: <SunIcon className={iconSize.xs} aria-hidden="true" /> },
  { value: 'dark', label: '深色', icon: <MoonIcon className={iconSize.xs} aria-hidden="true" /> },
]

const PALETTE_OPTIONS: readonly { value: PalettePreset; label: string }[] = [
  { value: 'paper', label: '宣纸墨黑' },
  { value: 'slate', label: '石板冷灰' },
  { value: 'warm', label: '柔暖羊皮' },
]

const FONT_SCALE_OPTIONS: readonly SegmentedOption<FontScale>[] = [
  { value: 'compact', label: '紧凑 14px' },
  { value: 'default', label: '标准 16px' },
  { value: 'comfortable', label: '舒适 18px' },
]

const FONT_FAMILY_OPTIONS: readonly SegmentedOption<FontFamilyPreset>[] = [
  { value: 'sans', label: '默认无衬线' },
  { value: 'cjk-serif', label: '衬线混排' },
]

const DENSITY_OPTIONS: readonly SegmentedOption<DensityPreset>[] = [
  { value: 'compact', label: '紧凑' },
  { value: 'default', label: '标准' },
  { value: 'relaxed', label: '宽松' },
]

const RADIUS_OPTIONS: readonly SegmentedOption<RadiusPreset>[] = [
  { value: 'sharp', label: '利落' },
  { value: 'default', label: '克制' },
  { value: 'soft', label: '柔和' },
]

const READING_WIDTH_OPTIONS: readonly SegmentedOption<ReadingWidthPreset>[] = [
  { value: 'narrow', label: '窄栏' },
  { value: 'default', label: '标准' },
  { value: 'wide', label: '宽屏' },
  { value: 'full', label: '铺满' },
]

export function AppearanceSettings() {
  const appearance = useAppearance()
  const effectiveTheme = resolveEffectiveTheme(appearance.theme)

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
      {/* Compact live preview strip */}
      <section aria-label="外观实时预览" className="rounded-card border border-border bg-surface p-3.5">
        <div className="mb-2.5 flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <span className="text-sm font-medium text-foreground">实时预览</span>
            <Badge variant="neutral">{effectiveTheme === 'dark' ? '深色' : '浅色'}</Badge>
          </div>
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

        <div className="flex flex-col gap-2.5 rounded-control border border-border bg-canvas p-3 select-text">
          <div className="flex justify-end">
            <div className="rounded-card bg-tonal px-3 py-1.5 text-sm text-foreground">
              Google Sans 英文与中文混排效果预览
            </div>
          </div>
          <div className="flex flex-col gap-1.5 text-sm text-foreground">
            <p className="leading-relaxed">
              Typography stays calm and legible:{' '}
              <span className="font-medium">Google Sans</span> pairs cleanly with 中文排版，代码使用{' '}
              <code className="rounded-control bg-tonal px-1.5 py-0.5 font-mono text-xs">
                Google Sans Code
              </code>
              。
            </p>
          </div>
        </div>
      </section>

      {/* Desktop preference rows */}
      <section aria-label="界面偏好" className="divide-y divide-border rounded-card border border-border bg-surface">
        <PreferenceRow label="主题模式" description="切换浅色、深色或跟随系统">
          <SegmentedControl
            aria-label="主题模式"
            value={appearance.theme}
            onChange={(theme) => void updateAppearance({ theme })}
            options={THEME_OPTIONS}
          />
        </PreferenceRow>

        <PreferenceRow label="色彩预设" description="背景纸面与中性色阶倾向">
          <div role="radiogroup" aria-label="色彩预设" className="inline-flex items-center gap-0.5 rounded-control border border-border bg-tonal p-0.5">
            {PALETTE_OPTIONS.map((opt) => {
              const selected = appearance.palette === opt.value
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  onClick={() => void updateAppearance({ palette: opt.value })}
                  className={cn(
                    'inline-flex h-(--control-xs) items-center gap-1.5 rounded-control border px-2.5 text-xs font-medium motion-press',
                    selected
                      ? 'border-selected-border bg-selected-surface text-foreground shadow-soft'
                      : 'border-transparent text-muted-foreground hover:text-foreground',
                  )}
                >
                  <span
                    aria-hidden="true"
                    data-palette={opt.value}
                    className="flex items-center gap-0.5 rounded-pill bg-surface p-0.5"
                  >
                    <span className="h-(--icon-xs) w-(--icon-xs) rounded-pill bg-primary" />
                  </span>
                  {opt.label}
                </button>
              )
            })}
          </div>
        </PreferenceRow>

        <PreferenceRow label="界面字号" description="全局正文与控件基准字号">
          <SegmentedControl
            aria-label="界面字号"
            value={appearance.fontScale}
            onChange={(fontScale) => void updateAppearance({ fontScale })}
            options={FONT_SCALE_OPTIONS}
          />
        </PreferenceRow>

        <PreferenceRow label="中文阅读字体" description="英文全应用统一为 Google Sans">
          <SegmentedControl
            aria-label="中文阅读字体"
            value={appearance.fontFamily}
            onChange={(fontFamily) => void updateAppearance({ fontFamily })}
            options={FONT_FAMILY_OPTIONS}
          />
        </PreferenceRow>

        <PreferenceRow label="界面密度" description="控制控件高度与消息留白节奏">
          <SegmentedControl
            aria-label="界面密度"
            value={appearance.density}
            onChange={(density) => void updateAppearance({ density })}
            options={DENSITY_OPTIONS}
          />
        </PreferenceRow>

        <PreferenceRow label="圆角风格" description="卡片、输入框与气泡圆角弧度">
          <SegmentedControl
            aria-label="圆角风格"
            value={appearance.radius}
            onChange={(radius) => void updateAppearance({ radius })}
            options={RADIUS_OPTIONS}
          />
        </PreferenceRow>

        <PreferenceRow label="阅读宽度" description="对话正文栏的最大阅读宽度">
          <SegmentedControl
            aria-label="阅读宽度"
            value={appearance.readingWidth}
            onChange={(readingWidth) => void updateAppearance({ readingWidth })}
            options={READING_WIDTH_OPTIONS}
          />
        </PreferenceRow>
      </section>
    </div>
  )
}

function PreferenceRow({
  label,
  description,
  children,
}: {
  label: string
  description?: string
  children: React.ReactNode
}) {
  return (
    <div className="flex flex-col gap-2 px-4 py-3 sm:flex-row sm:items-center sm:justify-between">
      <div className="min-w-0">
        <div className="text-sm font-medium text-foreground">{label}</div>
        {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  )
}
