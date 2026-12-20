import { describe, expect, it } from 'bun:test'
import { shortProjectId } from '../src/features/projects/project-client'
import {
  artifactTypeLabel,
  formatShortTimestamp,
  formatSourceOrigin,
  highlightTextSegments,
  splitSearchTerms,
  timeRangeStartMs,
} from '../src/features/library/search-helpers'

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
