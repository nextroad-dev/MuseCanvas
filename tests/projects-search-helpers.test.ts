import { describe, expect, it } from 'bun:test'
import type { LocalSearchHit } from '../src/lib/contract'
import { shortProjectId } from '../src/features/projects/project-client'
import {
  artifactTypeLabel,
  extractReadableSnippet,
  formatShortTimestamp,
  formatSourceOrigin,
  groupSearchHits,
  highlightTextSegments,
  splitSearchTerms,
  timeRangeStartMs,
} from '../src/features/library/search-helpers'

function makeHit(overrides: Partial<LocalSearchHit>): LocalSearchHit {
  return {
    docId: 'doc-1',
    entityKind: 'message',
    entityId: 'msg-1',
    conversationId: 'conv-1',
    conversationTitle: '默认会话',
    projectId: null,
    projectName: null,
    versionId: null,
    versionNumber: null,
    isCurrentVersion: true,
    artifactType: null,
    title: '默认会话',
    snippet: '默认消息内容',
    timestamp: 1_700_000_000_000,
    ...overrides,
  }
}

describe('library search helpers', () => {
  it('splits unique search terms capped at 8', () => {
    expect(splitSearchTerms('  季度   复盘 季度 Q3-2026  ')).toEqual(['季度', '复盘', 'Q3-2026'])
    expect(splitSearchTerms('a b c d e f g h i j').length).toBe(8)
  })

  it('highlights CJK, English, and mixed-symbol literals safely without regex escaping bugs', () => {
    const segments = highlightTextSegments('Q3 EBITDA% 同比增长 12.5% (C++ engine)', 'EBITDA% c++ 增长')
    expect(segments.filter((s) => s.matched).map((s) => s.text)).toEqual([
      'EBITDA%',
      '增长',
      'C++',
    ])
    expect(segments.map((s) => s.text).join('')).toBe('Q3 EBITDA% 同比增长 12.5% (C++ engine)')
  })

  it('merges overlapping highlight matches cleanly', () => {
    const segments = highlightTextSegments('季度经营复盘报告', '季度经营 经营复盘')
    expect(segments).toEqual([
      { text: '季度经营复盘', matched: true },
      { text: '报告', matched: false },
    ])
  })

  it('handles empty queries gracefully', () => {
    expect(highlightTextSegments('原始文本', '   ')).toEqual([
      { text: '原始文本', matched: false },
    ])
  })

  it('computes time range start bounds deterministically', () => {
    const now = 1_700_000_000_000
    expect(timeRangeStartMs('all', now)).toBeNull()
    expect(timeRangeStartMs('24h', now)).toBe(now - 86_400_000)
    expect(timeRangeStartMs('7d', now)).toBe(now - 7 * 86_400_000)
    expect(timeRangeStartMs('30d', now)).toBe(now - 30 * 86_400_000)
    expect(timeRangeStartMs('90d', now)).toBe(now - 90 * 86_400_000)
  })

  it('formats artifact types and source provenance labels', () => {
    expect(artifactTypeLabel('composition')).toBe('组合页面')
    expect(artifactTypeLabel('chart')).toBe('图表')
    expect(formatSourceOrigin('季度经营复盘', '财务分析', 2)).toBe('季度经营复盘 / 财务分析 · v2')
    expect(formatSourceOrigin(null, '临时对话', 1)).toBe('独立会话 / 临时对话 · v1')
    expect(formatShortTimestamp(Number.NaN)).toBe('')
  })

  it('produces distinct short IDs for duplicate-name projects', () => {
    const idA = '01950000-0000-7000-8000-0000000000aa'
    const idB = '01950000-0000-7000-8000-0000000000bb'
    expect(shortProjectId(idA)).toBe('0000aa')
    expect(shortProjectId(idB)).toBe('0000bb')
    expect(shortProjectId(idA)).not.toBe(shortProjectId(idB))
  })
})

describe('extractReadableSnippet (JSON snippet guard)', () => {
  it('extracts readable fields from complete JSON objects and arrays while skipping UUIDs', () => {
    const full = JSON.stringify({
      id: '01a2932a-7b3c-7000-8000-000000000001',
      title: '季度经营复盘',
      subtitle: '2026 Q3 概览',
      components: {
        '01a2932a-7b3c-7000-8000-000000000002': {
          type: 'metric',
          label: '总营收',
          text: '¥1,280 万',
        },
      },
    })
    expect(extractReadableSnippet(full, 'composition')).toBe(
      '季度经营复盘 · 2026 Q3 概览 · 总营收 · ¥1,280 万',
    )

    const arr = JSON.stringify([
      { name: '华东区', content: '同比增长 24%' },
      { name: '01a2932a-7b3c-7000-8000-000000000009' },
    ])
    expect(extractReadableSnippet(arr, null)).toBe('华东区 · 同比增长 24%')
  })

  it('never leaks raw JSON for 160-char truncated composition snippets without readable text', () => {
    const truncated =
      '{"components":{"01a2932a-7b3c-7000-8000-000000000001":{"id":"01a2932a-7b3c-7000-8000-000000000001","type":"section","children":["01a2932a-7b3c-7000-8000-000000000002"]…'
    expect(extractReadableSnippet(truncated, 'composition')).toBe('')
    expect(extractReadableSnippet(truncated, null)).toBe('')
  })

  it('extracts readable fields from truncated and ellipsized JSON fragments', () => {
    const ellipsized =
      '…{"type":"card","props":{"title":"华东区销售趋势","subtitle":"同比增长 24.5%","id":"01a2932a-7b3c-7000-8000-000000000003"…'
    expect(extractReadableSnippet(ellipsized, 'composition')).toBe(
      '华东区销售趋势 · 同比增长 24.5%',
    )
  })

  it('returns empty string for technical-only JSON objects and mid-object fragments', () => {
    expect(
      extractReadableSnippet('{"id":"01a2932a-7b3c-7000-8000-000000000001","type":"grid"}', 'chart'),
    ).toBe('')
    expect(
      extractReadableSnippet('…","children":["01a2932a"],"layout":"grid","gap":16…', 'composition'),
    ).toBe('')
  })

  it('preserves normal prose and non-JSON curly-brace text', () => {
    expect(extractReadableSnippet('Q3 营收同比增长 18%，核心产品线增速领先。', 'markdown')).toBe(
      'Q3 营收同比增长 18%，核心产品线增速领先。',
    )
    expect(extractReadableSnippet('{测试} 普通文本消息', null)).toBe('{测试} 普通文本消息')
  })
})

describe('groupSearchHits (Option A conversation aggregation)', () => {
  it('aggregates multiple message hits from the same conversation while preserving rank order', () => {
    const hits: LocalSearchHit[] = [
      makeHit({
        docId: 'm1',
        entityId: 'msg-1',
        conversationId: 'conv-a',
        conversationTitle: '产品路线图',
        projectName: '研发项目',
        snippet: '第一条命中消息',
        timestamp: 1000,
      }),
      makeHit({
        docId: 'a1',
        entityKind: 'artifact',
        entityId: 'art-1',
        conversationId: 'conv-a',
        conversationTitle: '产品路线图',
        artifactType: 'composition',
        title: '路线图看板',
        snippet: '{"title":"Q4 规划"}',
        timestamp: 2000,
      }),
      makeHit({
        docId: 'm2',
        entityId: 'msg-2',
        conversationId: 'conv-a',
        conversationTitle: '产品路线图',
        projectName: '研发项目',
        snippet: '第二条命中消息',
        timestamp: 3000,
      }),
      makeHit({
        docId: 'm3',
        entityId: 'msg-3',
        conversationId: 'conv-b',
        conversationTitle: '独立讨论',
        snippet: '单条命中消息',
        timestamp: 2500,
      }),
    ]

    const entries = groupSearchHits(hits)
    expect(entries.length).toBe(3)
    expect(entries[0]?.kind).toBe('messageGroup')
    if (entries[0]?.kind === 'messageGroup') {
      expect(entries[0].conversationId).toBe('conv-a')
      expect(entries[0].conversationTitle).toBe('产品路线图')
      expect(entries[0].projectName).toBe('研发项目')
      expect(entries[0].latestTimestamp).toBe(3000)
      expect(entries[0].messages.map((m) => m.docId)).toEqual(['m1', 'm2'])
    }
    expect(entries[1]?.kind).toBe('artifact')
    expect(entries[2]?.kind).toBe('messageGroup')
    if (entries[2]?.kind === 'messageGroup') {
      expect(entries[2].conversationId).toBe('conv-b')
      expect(entries[2].messages.map((m) => m.docId)).toEqual(['m3'])
    }
  })
})
