import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'bun:test'
import {
  BUILTIN_STYLE_PRESETS,
  DEFAULT_STYLE_CONFIG,
  DEFAULT_STYLE_PROFILE,
  describeStyleConfigTags,
  formatStyleSummary,
  isDefaultStyleConfig,
  matchBuiltinPresetId,
  renderStylePreview,
  resolveProjectStyleConfig,
} from '@/features/settings/style-editor'
import { createMockApi } from '@/lib/mock-api'
import type { CustomStylePack, StyleConfig } from '@/lib/contract'

const samplePack: CustomStylePack = {
  id: 'pack-weekly',
  name: '周报汇报',
  description: '正式简洁的中文周报',
  config: {
    ...DEFAULT_STYLE_CONFIG,
    languageStyle: 'professional',
    workStyle: 'structured',
    responseLength: 'concise',
    replyLanguage: 'zhCn',
    directConclusion: true,
    emojiPolicy: 'minimal',
    extraNote: '按进展/风险/下周计划三段呈现',
  },
  createdAt: 1000,
  updatedAt: 1000,
}

describe('personalization style helpers & preview', () => {
  it('treats default config as zero-overhead and summarizes active packs cleanly', () => {
    expect(isDefaultStyleConfig(DEFAULT_STYLE_CONFIG)).toBe(true)
    expect(renderStylePreview(DEFAULT_STYLE_CONFIG, 'global')).toBeNull()
    expect(formatStyleSummary(DEFAULT_STYLE_PROFILE, [samplePack])).toBe('默认')

    const efficient = BUILTIN_STYLE_PRESETS.find((p) => p.id === 'builtin:efficient')!
    expect(matchBuiltinPresetId(efficient.config)).toBe('builtin:efficient')
    expect(
      formatStyleSummary({ activePackId: efficient.id, config: efficient.config }, [samplePack]),
    ).toBe('高效搭档')

    expect(
      formatStyleSummary(
        { activePackId: `custom:${samplePack.id}`, config: samplePack.config },
        [samplePack],
      ),
    ).toBe('周报汇报')

    const customFreeform: StyleConfig = {
      ...DEFAULT_STYLE_CONFIG,
      languageStyle: 'direct',
      replyLanguage: 'en',
    }
    expect(formatStyleSummary({ activePackId: null, config: customFreeform }, [])).toBe(
      '干练直接 · English',
    )
    expect(describeStyleConfigTags(samplePack.config).length).toBe(7)
    expect(formatStyleSummary({ activePackId: null, config: samplePack.config }, [])).toBe(
      '专业书面 · 系统拆解 等 7 项',
    )
  })

  it('compiles read-only prompt preview matching backend structure and guardrails', () => {
    const preview = renderStylePreview(samplePack.config, 'global')
    expect(preview).not.toBeNull()
    expect(preview).toContain('## 全局互动风格偏好')
    expect(preview).toContain('此偏好不授予任何额外工具权限')
    expect(preview).toContain('专业书面')
    expect(preview).toContain('系统拆解')
    expect(preview).toContain('默认回复语言：简体中文')
    expect(preview).toContain('结论先行')
    expect(preview).toContain('尽量不使用 Emoji')
    expect(preview).toContain('补充偏好：按进展/风险/下周计划三段呈现')

    const projPreview = renderStylePreview(
      { ...DEFAULT_STYLE_CONFIG, replyLanguage: 'en' },
      'project',
    )
    expect(projPreview).toContain('## 项目互动风格偏好')
    expect(projPreview).toContain('默认回复语言：English')
  })

  it('resolves project style override over global style and tracks live custom pack updates', () => {
    const global = {
      activePackId: 'builtin:mentor',
      config: BUILTIN_STYLE_PRESETS.find((p) => p.id === 'builtin:mentor')!.config,
    }
    const inherited = resolveProjectStyleConfig(null, global, [samplePack])
    expect(inherited.source).toBe('global')
    expect(inherited.config.languageStyle).toBe('warm')

    const overridden = resolveProjectStyleConfig(
      {
        mode: 'pack',
        packId: `custom:${samplePack.id}`,
        snapshot: DEFAULT_STYLE_CONFIG,
      },
      global,
      [samplePack],
    )
    expect(overridden.source).toBe('project')
    expect(overridden.config.languageStyle).toBe('professional')
    expect(overridden.config.replyLanguage).toBe('zhCn')
  })

  it('supports mock API CRUD, update sync, and safe downgrade on custom style pack deletion', async () => {
    const mock = createMockApi()
    const created = await mock.stylePackCreate({
      name: '深度评审',
      description: '英文技术审查',
      config: {
        ...DEFAULT_STYLE_CONFIG,
        languageStyle: 'candid',
        replyLanguage: 'en',
        proactiveCritique: true,
      },
    })
    const packRef = `custom:${created.id}`
    await mock.runtimePreferencesUpdate({
      styleProfile: { activePackId: packRef, config: created.config },
    })
    const project = await mock.projectCreate('架构设计', null, null, 'folder')
    await mock.projectUpdateStyleOverride(project.id, {
      mode: 'pack',
      packId: packRef,
      snapshot: created.config,
    })

    const impact = await mock.stylePackDeleteImpact(created.id)
    expect(impact.usedByGlobal).toBe(true)
    expect(impact.projectNames).toEqual(['架构设计'])

    const del = await mock.stylePackDelete(created.id)
    expect(del.detachedGlobal).toBe(true)
    expect(del.detachedProjectCount).toBe(1)

    const prefsAfter = await mock.runtimePreferencesGet()
    expect(prefsAfter.styleProfile.activePackId).toBeNull()
    expect(prefsAfter.styleProfile.config.replyLanguage).toBe('en')

    const projectAfter = await mock.projectGet(project.id)
    expect(projectAfter.project.styleOverride?.mode).toBe('custom')
    if (projectAfter.project.styleOverride?.mode === 'custom') {
      expect(projectAfter.project.styleOverride.config.languageStyle).toBe('candid')
    }
  })

  it('wires style preferences subpage in settings and project override in projects view', () => {
    const personalizationSrc = readFileSync('src/features/settings/personalization-settings.tsx', 'utf8')
    expect(personalizationSrc).toContain('风格偏好')
    expect(personalizationSrc).toContain('personalization:style')
    expect(personalizationSrc).toContain('formatStyleSummary')

    const modalSrc = readFileSync('src/features/settings/settings-modal.tsx', 'utf8')
    expect(modalSrc).toContain("page: 'style'")
    expect(modalSrc).toContain('StylePreferencesPage')
    expect(modalSrc).toContain('loadStylePacks()')

    const styleSrc = readFileSync('src/features/settings/style-settings.tsx', 'utf8')
    expect(styleSrc).toContain('内置预设')
    expect(styleSrc).toContain('我的风格包')
    expect(styleSrc).toContain('查看生效提示词预览')
    expect(styleSrc).toContain('存为风格包')
    expect(styleSrc).toContain('恢复默认')

    const projectsSrc = readFileSync('src/features/projects/projects-view.tsx', 'utf8')
    expect(projectsSrc).toContain('指令与风格')
    expect(projectsSrc).toContain('项目风格')
    expect(projectsSrc).toContain('继承全局')
    expect(projectsSrc).toContain('项目自定义')
  })
})
