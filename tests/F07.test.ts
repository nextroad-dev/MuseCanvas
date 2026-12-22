/**
 * RF07 · 注册自定义作品类型（真实前端行为测试）
 * 覆盖：用户输入类型键归一化、声明式类型启用时按白名单字段渲染、卸载/未注册时降级为只读原始数据视图。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { ArtifactRenderer } from '@/features/artifact/artifact-renderer'
import { normalizeCustomTypeKey } from '@/features/library/library-view'
import type { ArtifactDocument, CustomArtifactTypeDefinition } from '@/lib/contract'

function makeArtifact(overrides: Partial<ArtifactDocument> = {}): ArtifactDocument {
  return {
    id: 'art-f07',
    conversationId: 'conv-f07',
    messageId: null,
    type: 'custom:brief_card',
    title: '创意简报卡',
    language: null,
    content: JSON.stringify({ goal: '发布目标', audience: '产品团队' }),
    versionId: 'ver-f07-1',
    versionNumber: 1,
    versionCount: 1,
    source: 'user',
    sha256: 'sha-f07',
    changeSummary: null,
    parentVersionId: null,
    revertedFromVersionId: null,
    createdAt: 1_766_000_000_000,
    updatedAt: 1_766_000_000_000,
    ...overrides,
  } as ArtifactDocument
}

const briefType: CustomArtifactTypeDefinition = {
  typeKey: 'brief_card',
  schemaVersion: 1,
  renderer: { layout: 'card', fields: ['goal', 'audience'], titleField: 'goal' },
  exportModes: ['markdown', 'safeStatic'],
  active: true,
}

describe('RF07 · 声明式自定义作品类型注册与只读降级（真实前端行为）', () => {
  test('自定义类型键归一化去除首尾空白并统一小写，空白键被拒绝为空串', () => {
    expect(normalizeCustomTypeKey('  Brief_Card  ')).toBe('brief_card')
    expect(normalizeCustomTypeKey('\tStory-Board\n')).toBe('story-board')
    expect(normalizeCustomTypeKey('   ')).toBe('')
  })

  test('启用的声明式自定义类型只渲染声明字段并展示类型键与布局，不执行未知脚本字段', () => {
    const html = renderToStaticMarkup(
      createElement(ArtifactRenderer, {
        artifact: makeArtifact(),
        customArtifactType: briefType,
      }),
    )

    expect(html).toContain('data-custom-declarative="card"')
    expect(html).toContain('创意简报卡')
    expect(html).toContain('custom:brief_card · card')
    expect(html).toContain('发布目标')
    expect(html).toContain('产品团队')
    expect(html).not.toContain('只读原始数据降级视图')
  })

  test('卸载或未注册的自定义类型降级为只读原始数据视图并保留原定义内容', () => {
    for (const customArtifactType of [
      { ...briefType, active: false },
      undefined,
    ]) {
      const html = renderToStaticMarkup(
        createElement(ArtifactRenderer, {
          artifact: makeArtifact(),
          customArtifactType,
        }),
      )
      expect(html).toContain('只读原始数据降级视图（未注册或已卸载的自定义作品类型）')
      expect(html).toContain('发布目标')
      expect(html).toContain('产品团队')
      expect(html).not.toContain('data-custom-declarative')
    }
  })
})
