import { Field } from '@/components/ui/field'
import { inputClass } from '@/components/ui/button'
import { PreferenceRow } from '@/components/ui/preference-row'
import { SegmentedControl, type SegmentedOption } from '@/components/ui/segmented-control'
import { Select, type SelectOption } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { cn } from '@/lib/cn'
import type {
  CustomStylePack,
  EmojiPolicy,
  LanguageStyle,
  ProjectStyleOverride,
  ReplyLanguage,
  ResponseLength,
  StyleConfig,
  StyleProfile,
  WorkStyle,
} from '@/lib/contract'

export const MAX_STYLE_PACKS = 30
export const MAX_PACK_NAME_CHARS = 40
export const MAX_PACK_DESCRIPTION_CHARS = 120
export const MAX_EXTRA_NOTE_CHARS = 500

export const DEFAULT_STYLE_CONFIG: StyleConfig = {
  languageStyle: 'default',
  workStyle: 'default',
  responseLength: 'default',
  replyLanguage: 'auto',
  directConclusion: false,
  proactiveCritique: false,
  emojiPolicy: 'default',
  extraNote: '',
}

export const DEFAULT_STYLE_PROFILE: StyleProfile = {
  activePackId: null,
  config: DEFAULT_STYLE_CONFIG,
}

export interface BuiltinStylePreset {
  id: string
  name: string
  description: string
  config: StyleConfig
}

export const BUILTIN_STYLE_PRESETS: readonly BuiltinStylePreset[] = [
  {
    id: 'builtin:balanced',
    name: '默认平衡',
    description: '自然自适应，不注入额外风格限制',
    config: DEFAULT_STYLE_CONFIG,
  },
  {
    id: 'builtin:efficient',
    name: '高效搭档',
    description: '干练直接、直接交付、精简结论先行',
    config: {
      languageStyle: 'direct',
      workStyle: 'actionFirst',
      responseLength: 'concise',
      replyLanguage: 'auto',
      directConclusion: true,
      proactiveCritique: false,
      emojiPolicy: 'minimal',
      extraNote: '',
    },
  },
  {
    id: 'builtin:advisor',
    name: '深度顾问',
    description: '直率犀利、系统拆解、主动指出盲区与风险',
    config: {
      languageStyle: 'candid',
      workStyle: 'structured',
      responseLength: 'default',
      replyLanguage: 'auto',
      directConclusion: true,
      proactiveCritique: true,
      emojiPolicy: 'minimal',
      extraNote: '',
    },
  },
  {
    id: 'builtin:creative',
    name: '创意伙伴',
    description: '生动启发、发散共创、适合方案构思与文案',
    config: {
      languageStyle: 'expressive',
      workStyle: 'exploratory',
      responseLength: 'default',
      replyLanguage: 'auto',
      directConclusion: false,
      proactiveCritique: false,
      emojiPolicy: 'moderate',
      extraNote: '',
    },
  },
  {
    id: 'builtin:mentor',
    name: '耐心协作者',
    description: '温和亲切、先对齐再执行、详尽展开细节',
    config: {
      languageStyle: 'warm',
      workStyle: 'clarifyFirst',
      responseLength: 'detailed',
      replyLanguage: 'auto',
      directConclusion: false,
      proactiveCritique: false,
      emojiPolicy: 'default',
      extraNote: '',
    },
  },
]

export const LANGUAGE_STYLE_OPTIONS: readonly SelectOption<LanguageStyle>[] = [
  { value: 'default', label: '默认', description: '随语境自然调整' },
  { value: 'direct', label: '干练直接', description: '省去客套寒暄，直奔重点' },
  { value: 'warm', label: '温和亲切', description: '友善耐心，像可靠的协作者' },
  { value: 'professional', label: '专业书面', description: '客观克制，措辞规范严谨' },
  { value: 'candid', label: '直率犀利', description: '减少委婉修饰，直击关键问题' },
  { value: 'expressive', label: '生动启发', description: '富有画面感与联想，适合创作构思' },
]

export const WORK_STYLE_OPTIONS: readonly SelectOption<WorkStyle>[] = [
  { value: 'default', label: '默认', description: '按任务复杂度自适应推进' },
  { value: 'actionFirst', label: '直接交付', description: '优先直接给出可用方案或初稿' },
  { value: 'clarifyFirst', label: '先对齐再执行', description: '目标不明或改动较大时先确认再动手' },
  { value: 'structured', label: '系统拆解', description: '先理清框架与步骤，再逐层落地' },
  { value: 'exploratory', label: '发散共创', description: '先提供多方向对比，再协助收敛' },
]

export const RESPONSE_LENGTH_OPTIONS: readonly SegmentedOption<ResponseLength>[] = [
  { value: 'concise', label: '精简' },
  { value: 'default', label: '默认' },
  { value: 'detailed', label: '详尽' },
]

export const REPLY_LANGUAGE_OPTIONS: readonly SegmentedOption<ReplyLanguage>[] = [
  { value: 'auto', label: '跟随提问' },
  { value: 'zhCn', label: '简体中文' },
  { value: 'en', label: 'English' },
]

export const EMOJI_POLICY_OPTIONS: readonly SegmentedOption<EmojiPolicy>[] = [
  { value: 'minimal', label: '尽量不用' },
  { value: 'default', label: '默认' },
  { value: 'moderate', label: '适度' },
]

const LANGUAGE_LABELS: Record<LanguageStyle, string> = {
  default: '默认',
  direct: '干练直接',
  warm: '温和亲切',
  professional: '专业书面',
  candid: '直率犀利',
  expressive: '生动启发',
}

const WORK_LABELS: Record<WorkStyle, string> = {
  default: '默认',
  actionFirst: '直接交付',
  clarifyFirst: '先对齐再执行',
  structured: '系统拆解',
  exploratory: '发散共创',
}

const LENGTH_LABELS: Record<ResponseLength, string> = {
  default: '默认',
  concise: '精简',
  detailed: '详尽',
}

const REPLY_LANGUAGE_LABELS: Record<ReplyLanguage, string> = {
  auto: '跟随提问',
  zhCn: '简体中文',
  en: 'English',
}

const EMOJI_LABELS: Record<EmojiPolicy, string> = {
  default: '默认',
  minimal: '少用 Emoji',
  moderate: '适度 Emoji',
}

export function isDefaultStyleConfig(config: StyleConfig): boolean {
  return (
    config.languageStyle === 'default' &&
    config.workStyle === 'default' &&
    config.responseLength === 'default' &&
    config.replyLanguage === 'auto' &&
    !config.directConclusion &&
    !config.proactiveCritique &&
    config.emojiPolicy === 'default' &&
    config.extraNote.trim().length === 0
  )
}

export function styleConfigEquals(a: StyleConfig, b: StyleConfig): boolean {
  return (
    a.languageStyle === b.languageStyle &&
    a.workStyle === b.workStyle &&
    a.responseLength === b.responseLength &&
    a.replyLanguage === b.replyLanguage &&
    a.directConclusion === b.directConclusion &&
    a.proactiveCritique === b.proactiveCritique &&
    a.emojiPolicy === b.emojiPolicy &&
    a.extraNote.trim() === b.extraNote.trim()
  )
}

export function findBuiltinPreset(packId: string | null | undefined): BuiltinStylePreset | null {
  if (!packId) return null
  return BUILTIN_STYLE_PRESETS.find((p) => p.id === packId) ?? null
}

export function matchBuiltinPresetId(config: StyleConfig): string | null {
  for (const preset of BUILTIN_STYLE_PRESETS) {
    if (styleConfigEquals(config, preset.config)) return preset.id
  }
  return null
}

export function describeStyleConfigTags(config: StyleConfig): string[] {
  const tags: string[] = []
  if (config.languageStyle !== 'default') tags.push(LANGUAGE_LABELS[config.languageStyle])
  if (config.workStyle !== 'default') tags.push(WORK_LABELS[config.workStyle])
  if (config.responseLength !== 'default') tags.push(LENGTH_LABELS[config.responseLength])
  if (config.replyLanguage !== 'auto') tags.push(REPLY_LANGUAGE_LABELS[config.replyLanguage])
  if (config.directConclusion) tags.push('结论先行')
  if (config.proactiveCritique) tags.push('主动纠偏')
  if (config.emojiPolicy !== 'default') tags.push(EMOJI_LABELS[config.emojiPolicy])
  if (config.extraNote.trim().length > 0) tags.push('含补充说明')
  return tags
}

export function formatStyleSummary(
  profile: StyleProfile,
  customPacks: readonly CustomStylePack[],
): string {
  if (profile.activePackId) {
    const builtin = findBuiltinPreset(profile.activePackId)
    if (builtin) {
      return builtin.id === 'builtin:balanced' ? '默认' : builtin.name
    }
    if (profile.activePackId.startsWith('custom:')) {
      const id = profile.activePackId.slice('custom:'.length)
      const custom = customPacks.find((p) => p.id === id)
      if (custom) return custom.name
    }
  }
  const tags = describeStyleConfigTags(profile.config)
  if (tags.length === 0) return '默认'
  if (tags.length <= 2) return tags.join(' · ')
  return `${tags.slice(0, 2).join(' · ')} 等 ${tags.length} 项`
}

export function resolvePackConfig(
  packId: string,
  customPacks: readonly CustomStylePack[],
  fallback: StyleConfig = DEFAULT_STYLE_CONFIG,
): StyleConfig {
  const builtin = findBuiltinPreset(packId)
  if (builtin) return builtin.config
  if (packId.startsWith('custom:')) {
    const id = packId.slice('custom:'.length)
    const custom = customPacks.find((p) => p.id === id)
    if (custom) return custom.config
  }
  return fallback
}

export function resolveProjectStyleConfig(
  override: ProjectStyleOverride | null,
  globalProfile: StyleProfile,
  customPacks: readonly CustomStylePack[],
): { source: 'global' | 'project'; config: StyleConfig } {
  if (!override) {
    const config = globalProfile.activePackId
      ? resolvePackConfig(globalProfile.activePackId, customPacks, globalProfile.config)
      : globalProfile.config
    return { source: 'global', config }
  }
  if (override.mode === 'pack') {
    return {
      source: 'project',
      config: resolvePackConfig(override.packId, customPacks, override.snapshot),
    }
  }
  return { source: 'project', config: override.config }
}

/** Mirrors `src-tauri/src/style.rs::render_style_instructions` for read-only preview. */
export function renderStylePreview(
  config: StyleConfig,
  scope: 'global' | 'project' = 'global',
): string | null {
  if (isDefaultStyleConfig(config)) return null
  const lines: string[] = [
    scope === 'project' ? '## 项目互动风格偏好' : '## 全局互动风格偏好',
    '以下为默认沟通与协作偏好，请自然融入回答，勿机械复述这些设定。若具体指令或本轮用户要求与此冲突，以后者为准；此偏好不授予任何额外工具权限。',
  ]
  if (config.languageStyle === 'direct') {
    lines.push('- 语言风格：干练直接——省去寒暄和客套，表达平实利落，直切重点。')
  } else if (config.languageStyle === 'warm') {
    lines.push('- 语言风格：温和亲切——语气自然友善、有耐心，像可靠的协作者，温和而不浮夸。')
  } else if (config.languageStyle === 'professional') {
    lines.push('- 语言风格：专业书面——客观克制、措辞规范、术语准确，减少口语与情绪化修辞。')
  } else if (config.languageStyle === 'candid') {
    lines.push('- 语言风格：直率犀利——减少委婉修饰，直言不讳地指出核心矛盾、代价与优劣取舍。')
  } else if (config.languageStyle === 'expressive') {
    lines.push('- 语言风格：生动启发——富有画面感与表现力，善用类比和具体意象激发灵感，同时保持清晰可读。')
  }

  if (config.workStyle === 'actionFirst') {
    lines.push('- 做事风格：直接交付——优先直接给出可用方案、代码或初稿；仅存在会改变整体方向的关键歧义时简短提问，其余按合理默认假设推进并简述假设。')
  } else if (config.workStyle === 'clarifyFirst') {
    lines.push('- 做事风格：先对齐再执行——面对目标模糊、约束缺失或改动面较大的任务，先提出 1–3 个关键确认问题或简短方案，确认后再展开落地。')
  } else if (config.workStyle === 'structured') {
    lines.push('- 做事风格：系统拆解——先梳理目标、约束与步骤框架，按清晰层次逐步展开并给出可验证要点。')
  } else if (config.workStyle === 'exploratory') {
    lines.push('- 做事风格：发散共创——面对开放问题先提供 2–3 个差异化方向并对比取舍，再协助收敛定稿。')
  }

  if (config.responseLength === 'concise') {
    lines.push('- 回复详略：精简——压缩背景铺垫与重复总结，只保留核心判断、关键依据与必要步骤。')
  } else if (config.responseLength === 'detailed') {
    lines.push('- 回复详略：详尽——补充完整推理依据、边界条件、具体示例或关键细节。')
  }

  if (config.replyLanguage === 'zhCn') {
    lines.push('- 默认回复语言：简体中文——默认使用自然流畅的简体中文回复（专有名词、代码标识符或用户明确要求其他语言时除外）。')
  } else if (config.replyLanguage === 'en') {
    lines.push('- 默认回复语言：English——默认使用自然、清晰的英文回复（用户明确要求使用其他语言时除外）。')
  }

  if (config.directConclusion) {
    lines.push('- 结论先行：优先在开头给出明确结论、判断或建议，再展开依据与细节。')
  }
  if (config.proactiveCritique) {
    lines.push('- 主动纠偏：若发现用户前提有误、存在明显风险或有更优替代方案，直接、客观地指出并说明原因，不盲目迎合。')
  }

  if (config.emojiPolicy === 'minimal') {
    lines.push('- 表情符号：尽量不使用 Emoji，保持纯文本与规范排版。')
  } else if (config.emojiPolicy === 'moderate') {
    lines.push('- 表情符号：可在标题或重点提示处克制点缀少量 Emoji，避免过度堆砌。')
  }

  const cleanNote = config.extraNote
    .trim()
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0)
    .join('；')
  if (cleanNote.length > 0) {
    lines.push(`- 补充偏好：${cleanNote}`)
  }

  return lines.join('\n')
}

export interface StyleConfigFieldsProps {
  config: StyleConfig
  onChange: (next: StyleConfig) => void
  idPrefix: string
  showExtraNote?: boolean
  disabled?: boolean
}

/** Shared flat preference controls for editing a `StyleConfig` across Settings, Pack Modal, and Projects. */
export function StyleConfigFields({
  config,
  onChange,
  idPrefix,
  showExtraNote = false,
  disabled = false,
}: StyleConfigFieldsProps) {
  const patch = (partial: Partial<StyleConfig>) => {
    if (disabled) return
    onChange({ ...config, ...partial })
  }

  return (
    <div className="flex flex-col gap-4">
      <section aria-label="核心风格" className="settings-card">
        <PreferenceRow title="语言风格">
          <Select<LanguageStyle>
            id={`${idPrefix}-language-style`}
            aria-label="语言风格"
            disabled={disabled}
            value={config.languageStyle}
            onChange={(languageStyle) => patch({ languageStyle })}
            options={LANGUAGE_STYLE_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>

        <PreferenceRow title="做事风格">
          <Select<WorkStyle>
            id={`${idPrefix}-work-style`}
            aria-label="做事风格"
            disabled={disabled}
            value={config.workStyle}
            onChange={(workStyle) => patch({ workStyle })}
            options={WORK_STYLE_OPTIONS}
            variant="field"
            menuWidth="auto"
            align="end"
            className="w-48"
          />
        </PreferenceRow>

        <PreferenceRow title="回复详略">
          <SegmentedControl<ResponseLength>
            aria-label="回复详略"
            value={config.responseLength}
            onChange={(responseLength) => patch({ responseLength })}
            options={RESPONSE_LENGTH_OPTIONS}
          />
        </PreferenceRow>

        <PreferenceRow title="默认回复语言">
          <SegmentedControl<ReplyLanguage>
            aria-label="默认回复语言"
            value={config.replyLanguage}
            onChange={(replyLanguage) => patch({ replyLanguage })}
            options={REPLY_LANGUAGE_OPTIONS}
          />
        </PreferenceRow>
      </section>

      <section aria-label="协作微调" className="settings-card">
        <PreferenceRow title="结论先行">
          <Switch
            id={`${idPrefix}-direct-conclusion`}
            aria-label="结论先行"
            disabled={disabled}
            checked={config.directConclusion}
            onCheckedChange={(directConclusion) => patch({ directConclusion })}
          />
        </PreferenceRow>

        <PreferenceRow title="主动指出盲区与风险">
          <Switch
            id={`${idPrefix}-proactive-critique`}
            aria-label="主动指出盲区与风险"
            disabled={disabled}
            checked={config.proactiveCritique}
            onCheckedChange={(proactiveCritique) => patch({ proactiveCritique })}
          />
        </PreferenceRow>

        <PreferenceRow title="Emoji 使用">
          <SegmentedControl<EmojiPolicy>
            aria-label="Emoji 使用"
            value={config.emojiPolicy}
            onChange={(emojiPolicy) => patch({ emojiPolicy })}
            options={EMOJI_POLICY_OPTIONS}
          />
        </PreferenceRow>
      </section>

      {showExtraNote && (
        <Field
          label="补充风格说明（可选）"
          htmlFor={`${idPrefix}-extra-note`}
          hint={`${config.extraNote.length} / ${MAX_EXTRA_NOTE_CHARS} · 用于补充结构模板或细颗粒度偏好`}
        >
          <textarea
            id={`${idPrefix}-extra-note`}
            disabled={disabled}
            value={config.extraNote}
            maxLength={MAX_EXTRA_NOTE_CHARS}
            rows={3}
            onChange={(e) => patch({ extraNote: e.target.value })}
            placeholder="例如：优先用对比表格呈现权衡；代码示例附简洁中文注释。"
            className={cn(inputClass, 'h-auto resize-y py-2 select-text')}
          />
        </Field>
      )}
    </div>
  )
}
