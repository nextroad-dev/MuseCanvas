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
  { value: 'system', label: '跟随系统', icon: <MonitorIcon className={iconSize.sm} aria-hidden="true" /> },
  { value: 'light', label: '浅色', icon: <SunIcon className={iconSize.sm} aria-hidden="true" /> },
  { value: 'dark', label: '深色', icon: <MoonIcon className={iconSize.sm} aria-hidden="true" /> },
]

const PALETTE_OPTIONS: readonly { value: PalettePreset; label: string; description: string }[] = [
  { value: 'paper', label: '宣纸墨黑', description: '温润纸面与深墨主色' },
  { value: 'slate', label: '石板冷灰', description: '清冽冷灰与石板质感' },
  { value: 'warm', label: '柔暖羊皮', description: '柔和暖调与低眩对比' },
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

const PREVIEW_DENSITY_GAP: Record<DensityPreset, string> = {
  compact: 'gap-2.5',
  default: 'gap-4',
  relaxed: 'gap-5',
}

const PREVIEW_RADIUS_BUBBLE: Record<RadiusPreset, string> = {
  sharp: 'rounded-control',
  default: 'rounded-card',
  soft: 'rounded-panel',
}

const PREVIEW_WIDTH_CLASS: Record<ReadingWidthPreset, string> = {
  narrow: 'max-w-md',
  default: 'max-w-xl',
  wide: 'max-w-2xl',
  full: 'max-w-full',
}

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

  const activePalette = PALETTE_OPTIONS.find((p) => p.value === appearance.palette)

  return (
    <div className="flex flex-col gap-6">
      {/* Live preview */}
      <section
        aria-label="外观实时预览"
        data-theme={effectiveTheme}
        data-palette={appearance.palette}
        data-font-scale={appearance.fontScale}
        data-font-family={appearance.fontFamily}
        data-density={appearance.density}
        data-radius={appearance.radius}
        data-reading-width={appearance.readingWidth}
        className="rounded-card bg-surface p-6 shadow-soft"
      >
        <div className="flex flex-wrap items-center justify-between gap-2 pb-4">
          <div className="flex items-center gap-2">
            <h2 className="text-subtitle">实时预览</h2>
            <Badge variant="accent">{effectiveTheme === 'dark' ? '深色' : '浅色'}</Badge>
            {activePalette && <Badge variant="neutral">{activePalette.label}</Badge>}
          </div>
          <Badge variant="success">已即时生效</Badge>
        </div>

        <div
          className={cn(
            'mx-auto flex w-full flex-col rounded-card bg-canvas p-4 transition-all',
            PREVIEW_DENSITY_GAP[appearance.density],
            PREVIEW_WIDTH_CLASS[appearance.readingWidth],
          )}
        >
          {/* Sample user bubble */}
          <div className="flex justify-end">
            <div className={cn('max-w-md bg-tonal px-4 py-2.5 text-sm text-foreground', PREVIEW_RADIUS_BUBBLE[appearance.radius])}>
              请展示 Google Sans 英文、中文排版与行内代码样式。
            </div>
          </div>

          {/* Sample assistant bubble */}
          <div className={cn('flex flex-col bg-surface px-4 py-3 text-sm text-foreground shadow-soft', PREVIEW_DENSITY_GAP[appearance.density], PREVIEW_RADIUS_BUBBLE[appearance.radius])}>
            <p className="leading-relaxed">
              Typography stays calm and legible:{' '}
              <span className="font-medium">Google Sans</span> pairs cleanly with{' '}
              中文阅读排版，保持清晰的层级与留白。
            </p>
            <p className="leading-relaxed text-muted-foreground">
              行内代码使用 Google Sans Code：
              <code className="mx-1 rounded-control bg-tonal px-1.5 py-0.5 font-mono text-xs text-foreground">
                resolveEffectiveTheme(&apos;{appearance.theme}&apos;)
              </code>
              ，并在不同密度与圆角下自动协调。
            </p>
            <div className="flex flex-wrap items-center gap-2 pt-1">
              <button type="button" className={buttonClass('primary', 'sm')}>
                主要操作
              </button>
              <button type="button" className={buttonClass('tonal', 'sm')}>
                次级操作
              </button>
              <Badge variant="info">信息标签</Badge>
            </div>
          </div>
        </div>
      </section>

      {/* Controls */}
      <section aria-label="外观设置" className="flex flex-col gap-6 rounded-card bg-surface p-6 shadow-soft">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h2 className="text-subtitle">界面外观</h2>
            <p className="mt-1 text-xs text-muted-foreground">所有设置即时生效，并同步保存至本地配置。</p>
          </div>
          <button
            type="button"
            disabled={isDefault}
            onClick={() => void resetAppearance()}
            className={buttonClass('tonal', 'sm')}
          >
            <ArrowCounterClockwiseIcon className={iconSize.sm} aria-hidden="true" />
            恢复默认外观
          </button>
        </div>

        {/* 1. 主题模式 */}
        <SettingRow label="主题模式" description="切换浅色、深色或跟随操作系统外观。">
          <SegmentedControl
            aria-label="主题模式"
            value={appearance.theme}
            onChange={(theme) => void updateAppearance({ theme })}
            options={THEME_OPTIONS}
          />
        </SettingRow>

        {/* 2. 色彩预设 */}
        <SettingRow label="色彩预设" description="选择背景纸面与中性色阶倾向。">
          <div role="radiogroup" aria-label="色彩预设" className="grid grid-cols-1 gap-2 sm:grid-cols-3">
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
                    'flex items-center gap-3 rounded-control px-3 py-2.5 text-left motion-press',
                    selected
                      ? 'bg-tonal-selected text-foreground shadow-soft'
                      : 'bg-tonal text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                  )}
                >
                  <span
                    aria-hidden="true"
                    data-palette={opt.value}
                    className="flex shrink-0 items-center gap-1 rounded-pill bg-canvas px-2 py-1.5 shadow-soft"
                  >
                    <span className="h-(--icon-xs) w-(--icon-xs) rounded-pill bg-primary" />
                    <span className="h-(--icon-xs) w-(--icon-xs) rounded-pill bg-accent" />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-sm font-medium text-foreground">{opt.label}</span>
                    <span className="block truncate text-xs text-muted-foreground">{opt.description}</span>
                  </span>
                </button>
              )
            })}
          </div>
        </SettingRow>

        {/* 3. 界面字号 */}
        <SettingRow label="界面字号" description="调整全局正文与控件基准字号。">
          <SegmentedControl
            aria-label="界面字号"
            value={appearance.fontScale}
            onChange={(fontScale) => void updateAppearance({ fontScale })}
            options={FONT_SCALE_OPTIONS}
          />
        </SettingRow>

        {/* 4. 中文阅读字体 */}
        <SettingRow label="中文阅读字体" description="英文字体全应用统一为 Google Sans，代码统一为 Google Sans Code。">
          <SegmentedControl
            aria-label="中文阅读字体"
            value={appearance.fontFamily}
            onChange={(fontFamily) => void updateAppearance({ fontFamily })}
            options={FONT_FAMILY_OPTIONS}
          />
        </SettingRow>

        {/* 5. 界面密度 */}
        <SettingRow label="界面密度" description="控制消息气泡与面板的纵向留白节奏。">
          <SegmentedControl
            aria-label="界面密度"
            value={appearance.density}
            onChange={(density) => void updateAppearance({ density })}
            options={DENSITY_OPTIONS}
          />
        </SettingRow>

        {/* 6. 圆角风格 */}
        <SettingRow label="圆角风格" description="调整卡片、输入框与对话气泡的圆角弧度。">
          <SegmentedControl
            aria-label="圆角风格"
            value={appearance.radius}
            onChange={(radius) => void updateAppearance({ radius })}
            options={RADIUS_OPTIONS}
          />
        </SettingRow>

        {/* 7. 阅读宽度 */}
        <SettingRow label="阅读宽度" description="设置对话正文栏的最大阅读宽度。">
          <SegmentedControl
            aria-label="阅读宽度"
            value={appearance.readingWidth}
            onChange={(readingWidth) => void updateAppearance({ readingWidth })}
            options={READING_WIDTH_OPTIONS}
          />
        </SettingRow>
      </section>
    </div>
  )
}

function SettingRow({
  label,
  description,
  children,
}: {
  label: string
  description?: string
  children: React.ReactNode
}) {
  return (
    <div className="flex flex-col gap-2.5">
      <div>
        <div className="text-sm font-medium text-foreground">{label}</div>
        {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
      </div>
      <div>{children}</div>
    </div>
  )
}
