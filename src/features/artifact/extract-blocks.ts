import type { ArtifactType } from '@/lib/contract'

export interface ExtractedBlock {
  type: ArtifactType
  language: string | null
  title: string
  content: string
}

/** Map a fenced code block language tag + content to an Artifact type, language, and suggested title. */
export function classifyCodeBlock(rawLang: string | undefined, content: string): ExtractedBlock {
  const lang = rawLang?.trim().toLowerCase() || ''
  let type: ArtifactType = 'code'
  let language: string | null = lang || null

  if (lang === 'html' || lang === 'htm') {
    type = 'html'
    language = 'html'
  } else if (lang === 'svg' || (lang === 'xml' && /<svg[\s>]/i.test(content))) {
    type = 'svg'
    language = 'svg'
  } else if (lang === 'md' || lang === 'markdown') {
    type = 'markdown'
    language = 'markdown'
  } else if (!lang) {
    const trimmed = content.trimStart()
    if (/^<!doctype\s+html/i.test(trimmed) || /^<html[\s>]/i.test(trimmed)) {
      type = 'html'
      language = 'html'
    } else if (/^<svg[\s>]/i.test(trimmed)) {
      type = 'svg'
      language = 'svg'
    }
  }

  return {
    type,
    language,
    title: suggestBlockTitle(type, language, content),
    content,
  }
}

export function suggestBlockTitle(type: ArtifactType, language: string | null, content: string): string {
  if (type === 'html') {
    const titleMatch = /<title[^>]*>([\s\S]*?)<\/title>/i.exec(content)
    const h1Match = /<h1[^>]*>([\s\S]*?)<\/h1>/i.exec(content)
    const candidate = (titleMatch?.[1] ?? h1Match?.[1] ?? '')
      .replace(/<[^>]+>/g, '')
      .replace(/\s+/g, ' ')
      .trim()
    if (candidate) return candidate.slice(0, 80)
    return '网页作品'
  }
  if (type === 'svg') {
    const titleMatch = /<title[^>]*>([\s\S]*?)<\/title>/i.exec(content)
    const candidate = (titleMatch?.[1] ?? '').replace(/\s+/g, ' ').trim()
    if (candidate) return candidate.slice(0, 80)
    return 'SVG 图形'
  }
  if (type === 'markdown') {
    const firstHeading = content
      .split(/\r?\n/)
      .map((line) => line.replace(/^#+\s*/, '').trim())
      .find(Boolean)
    if (firstHeading) return firstHeading.slice(0, 80)
    return 'Markdown 文档'
  }
  return language ? `${language.toUpperCase()} 代码` : '代码片段'
}

/** Extract all fenced code blocks from a Markdown document so old Markdown artifacts can be saved out explicitly. */
export function extractFencedBlocks(markdown: string): ExtractedBlock[] {
  const blocks: ExtractedBlock[] = []
  const fenceRe = /```([^\r\n`]*)\r?\n([\s\S]*?)\r?\n?```/g
  let match: RegExpExecArray | null
  while ((match = fenceRe.exec(markdown)) !== null) {
    const lang = match[1]?.trim() || undefined
    const body = match[2] ?? ''
    if (!body.trim()) continue
    blocks.push(classifyCodeBlock(lang, body))
  }
  return blocks
}

export function artifactTypeLabel(type: ArtifactType): string {
  if (type.startsWith('custom:')) return `自定义作品（${type.slice('custom:'.length)}）`
  switch (type) {
    case 'html': return 'HTML 网页'
    case 'svg': return 'SVG 图形'
    case 'markdown': return 'Markdown'
    case 'code': return '代码'
    case 'chart': return '图表'
    case 'composition': return '组合页面'
    case 'image': return '图片'
    case 'sheet': return '表格'
    case 'slides': return '演示文稿'
    case 'webapp': return '网页产物'
    default: return '作品'
  }
}
