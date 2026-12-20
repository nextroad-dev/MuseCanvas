import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { UserMemory } from '../src/lib/contract'
import { formatMemoriesPreview, MAX_MEMORIES, MAX_MEMORY_CHARS } from '../src/features/settings/memory-settings'

const ROOT = join(import.meta.dir, '..')

function read(relPath: string): string {
  return readFileSync(join(ROOT, relPath), 'utf8')
}

function makeMemory(overrides: Partial<UserMemory> = {}): UserMemory {
  return {
    id: '01950000-0000-7000-8000-000000000001',
    category: 'name',
    content: '称呼我为 Jude',
    enabled: true,
    sendToModel: true,
    hitCount: 1, sourceSessionId: null, sourceSessionTitle: null,
    sourceConversationId: null,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_000_000,
    ...overrides,
  }
}

describe('memory preview formatting', () => {
  test('returns null when empty', () => {
    expect(formatMemoriesPreview([])).toBeNull()
  })

  test('includes all saved memories regardless of legacy flags and groups by four dimensions', () => {
    const preview = formatMemoriesPreview([
      makeMemory({ id: '1', category: 'name', content: '称呼我为 Jude', enabled: true, sendToModel: true }),
      makeMemory({ id: '2', category: 'style', content: '偏好极简插画', enabled: true, sendToModel: false }),
      makeMemory({ id: '3', category: 'language', content: '默认使用中文', enabled: false, sendToModel: true }),
      makeMemory({ id: '4', category: 'preference', content: '优先给可运行示例', enabled: false, sendToModel: false }),
      makeMemory({ id: '5', category: 'constraints', content: '避免使用高饱和渐变', enabled: true, sendToModel: true }),
    ])

    expect(preview).not.toBeNull()
    expect(preview?.startsWith('用户记忆摘要')).toBe(true)
    expect(preview).toContain('个人与项目 · 称呼我为 Jude')
    expect(preview).toContain('创作与审美 · 偏好极简插画')
    expect(preview).toContain('研究与格式 · 默认使用中文 优先给可运行示例')
    expect(preview).toContain('禁忌与约束 · 避免使用高饱和渐变')
    expect(preview).toContain('以本轮指令为准')
    expect(preview).toContain('不授予工具权限')
  })

  test('enforces expected limits', () => {
    expect(MAX_MEMORIES).toBe(30)
    expect(MAX_MEMORY_CHARS).toBe(200)
  })
})

describe('memory UI privacy disclosures and design-token guards', () => {
  const settingsSrc = read('src/features/settings/memory-settings.tsx')
  const cardSrc = read('src/features/chat/memory-proposal-card.tsx')

  test('memory-settings discloses storage, backup exclusion, turn priority, gates preview by master switch, and removes per-item switches', () => {
    expect(settingsSrc).toContain('开启长期记忆')
    expect(settingsSrc).toContain('本机数据库')
    expect(settingsSrc).toContain('默认不包含在备份导出中')
    expect(settingsSrc).toContain('始终以本轮指令为准')
    expect(settingsSrc).toContain('无痕会话')
    expect(settingsSrc).toContain('ConfirmDialog')
    expect(settingsSrc).toContain('Switch')
    expect(settingsSrc).toContain('Select')
    expect(settingsSrc).toContain('PreferenceRow')
    expect(settingsSrc).toContain('Field')
    expect(settingsSrc).toContain('enabled && memories.length > 0 && promptPreview')

    expect(settingsSrc).not.toContain('启用记忆：')
    expect(settingsSrc).not.toContain('发送给模型：')
    expect(settingsSrc).not.toContain('发给模型')
  })

  test('memory-proposal-card requires explicit confirmation and displays conflict comparison', () => {
    expect(cardSrc).toContain('确认后将保存在本机，并在开启长期记忆的普通会话中作为记忆摘要注入系统提示词')
    expect(cardSrc).toContain('当前已有：')
    expect(cardSrc).toContain('拒绝')
    expect(cardSrc).toContain('确认保存')
    expect(cardSrc).toContain("proposal.status !== 'pending'")
  })

  test('components use only Phosphor icons, strict TS, and valid design tokens', () => {
    for (const [name, src] of [
      ['memory-settings.tsx', settingsSrc],
      ['memory-proposal-card.tsx', cardSrc],
    ] as const) {
      expect(src, `${name} should use Phosphor icons`).toContain('@phosphor-icons/react')
      expect(src, `${name} should not use lucide-react`).not.toContain('lucide-react')
      expect(src, `${name} should not contain hex colors`).not.toMatch(/#[0-9a-fA-F]{3,8}\b/)
      expect(src, `${name} should not contain ': any'`).not.toMatch(/:\s*any\b/)
      expect(src, `${name} should not contain 'as any'`).not.toContain('as any')
      expect(src, `${name} should not use undefined rounded-chip`).not.toContain('rounded-chip')
      expect(src, `${name} should not use undefined bg-muted`).not.toContain('bg-muted')
    }
  })
})

describe('memory backend safety invariants', () => {
  const migrationSrc = read('src-tauri/migrations/0016_user_memories.sql')
  const toolSrc = read('src-tauri/src/tools/memory.rs')
  const repoSrc = read('src-tauri/src/repo/memory.rs')

  test('migration defines user_memories and memory_proposals with FKs and CHECKs', () => {
    expect(migrationSrc).toContain('CREATE TABLE user_memories')
    expect(migrationSrc).toContain('CREATE TABLE memory_proposals')
    expect(migrationSrc).toContain("CHECK (category IN ('name', 'language', 'style', 'preference'))")
    expect(migrationSrc).toContain("CHECK (status IN ('pending', 'confirmed', 'rejected'))")
    expect(migrationSrc).toContain('ON DELETE SET NULL')
    expect(migrationSrc).toContain('ON DELETE CASCADE')
  })

  test('memory.propose tool never writes directly to user_memories', () => {
    expect(toolSrc).toContain('repo::memory::create_proposal')
    expect(toolSrc).toContain('side_effect_committed: false')
    expect(toolSrc).toContain('compute_result: None')
    expect(toolSrc).not.toContain('repo::memory::create(')
    expect(toolSrc).not.toContain('INSERT INTO user_memories')
  })

  test('repo enforces secret filtering and explicit-only detection', () => {
    for (const marker of [
      'sk-',
      'pk_',
      'ghp_',
      'glpat-',
      'AKIA',
      'AIza',
      'xoxb-',
      'eyJ',
      '-----begin',
      'bearer ',
      'api_key=',
      'apikey=',
      'password=',
      'passwd=',
      'secret=',
      'token=',
      '密码',
      '密钥',
      '令牌',
    ]) {
      expect(repoSrc).toContain(marker)
    }
    expect(repoSrc).toContain('detect_explicit_memory_requests')
    expect(repoSrc).toContain('format_memories_for_system_prompt')
  })
})
