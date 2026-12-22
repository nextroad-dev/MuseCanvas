/**
 * Deterministic chat task-kind classification for task-routed model fallback (D01).
 * Keeps frontend classification aligned with the backend cues while ensuring an active
 * artifact/edit target never masks explicit coding or analysis cues in the request.
 */

export type ChatTaskKind = 'writing' | 'coding' | 'analysis'

export interface ClassifyChatTaskKindOptions {
  hasArtifactOrEdit?: boolean
}

const CODING_WORD_PATTERN = /\b(?:fn|function|const|class|import|sql|regex|bug)\b/i
const CODING_SUBSTRINGS = ['```', '代码', '编程', '函数', '调试'] as const

const ANALYSIS_WORD_PATTERN = /\b(?:evaluate|analyze|research|compare|analysis)\b/i
const ANALYSIS_SUBSTRINGS = ['分析', '研究', '对比', '总结', '数据', '趋势', '论证'] as const

export function classifyChatTaskKind(
  content: string,
  _opts: ClassifyChatTaskKindOptions = {},
): ChatTaskKind {
  const text = content ?? ''
  // Explicit coding cues always win, even when an artifact or edit target is active.
  if (
    CODING_SUBSTRINGS.some((cue) => text.includes(cue)) ||
    CODING_WORD_PATTERN.test(text)
  ) {
    return 'coding'
  }
  // Explicit analysis cues also take precedence over the artifact/edit writing default.
  if (
    ANALYSIS_SUBSTRINGS.some((cue) => text.includes(cue)) ||
    ANALYSIS_WORD_PATTERN.test(text)
  ) {
    return 'analysis'
  }
  // Artifact/edit requests and cue-less prompts both default to writing; the flag is
  // accepted for callers but never overrides the explicit cues checked above.
  return 'writing'
}
