/**
 * RD04 · 定位原文并核查矛盾与时效（真实前端行为测试）
 * 覆盖：证据面板区分 unverified/conflicting/verified 并展示发布日与原文定位入口，定位作用域互斥且缺失来源标未核实。
 */
import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { buildEvidenceLocateScope, EvidencePanel } from '@/features/sources/evidence'
import {
  resolveCitationMarkers,
  UNVERIFIED_LABEL_TEXT,
  verificationStatusLabel,
} from '@/features/sources/citation-utils'
import type { SourceBindingView } from '@/lib/contract'

describe('RD04 · 证据原文定位、矛盾与时效核查（真实前端行为）', () => {
  test('证据面板展示未核实/冲突/已核实结论、冲突来源与对应定位原文按钮', () => {
    const html = renderToStaticMarkup(
      createElement(EvidencePanel, {
        scope: { conversationId: 'conv-d04' },
        checks: [
          {
            claimId: 'c1',
            claimText: '无依据声明',
            verdict: 'unverified',
            detail: '缺少可绑定来源',
            snapshotId: null,
          },
          {
            claimId: 'c2',
            claimText: '营收 50 亿元',
            verdict: 'conflicting',
            detail: '两份来源数值冲突',
            snapshotId: 'snap-a',
            snapshotRefs: [
              {
                snapshotId: 'snap-a',
                bindingId: 'bind-a',
                range: { start: 0, end: 8, quote: '营收 50 亿元' },
                publishedAt: '2026-01-02',
                supportsClaim: true,
              },
              {
                snapshotId: 'snap-b',
                bindingId: 'bind-b',
                range: { start: 2, end: 10, quote: '营收 32 亿元' },
                supportsClaim: false,
              },
            ],
          },
          {
            claimId: 'c3',
            claimText: '发布于春季',
            verdict: 'verified',
            detail: '单一来源核实',
            snapshotId: 'snap-c',
            publishedAt: '2026-03-01',
          },
        ],
      }),
    )

    expect(html).toContain('>unverified<')
    expect(html).toContain('>conflicting<')
    expect(html).toContain('>verified<')
    expect(html).toContain('两份来源数值冲突')
    expect(html).toContain('发布于 2026-01-02')
    expect(html).toContain('发布：2026-03-01')
    expect(html).toContain('支持主张')
    expect(html).toContain('未命中原文')
    expect((html.match(/定位原文/g) ?? []).length).toBe(3)
  })

  test('定位作用域只保留会话/项目/绑定，绑定 ID 权威且绝不混入消息或作品选择器', () => {
    const scope = buildEvidenceLocateScope(
      {
        conversationId: 'conv-1',
        projectId: 'proj-1',
        messageId: 'msg-latest',
        artifactId: 'art-1',
        versionId: 'ver-1',
      },
      'binding-1',
    )
    expect(scope).toEqual({
      conversationId: 'conv-1',
      projectId: 'proj-1',
      bindingId: 'binding-1',
      messageId: null,
      artifactId: null,
      versionId: null,
    })
    expect(buildEvidenceLocateScope(null)).toEqual({
      conversationId: null,
      projectId: null,
      bindingId: null,
      messageId: null,
      artifactId: null,
      versionId: null,
    })
  })

  test('缺失引文绑定标记为待核实，未核实状态有明确中文标签', () => {
    const binding = { localLabel: 'A1' } as unknown as SourceBindingView
    const resolved = resolveCitationMarkers('结论 [A1] 与 [B2]', [binding])
    expect(resolved.map((m) => m.label)).toEqual(['A1', 'B2'])
    expect(resolved[0]).toMatchObject({ bound: true, fallbackText: null, binding })
    expect(resolved[1]).toMatchObject({ bound: false, fallbackText: UNVERIFIED_LABEL_TEXT, binding: null })
    expect(verificationStatusLabel('unverified')).toBe(UNVERIFIED_LABEL_TEXT)
    expect(verificationStatusLabel('verified')).toBe('已绑定快照')
  })
})
