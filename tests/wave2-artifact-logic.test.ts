import { describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import {
  ARTIFACT_CSP,
  createArtifactSrcDoc,
  escapeArtifactText,
  sanitizeArtifact,
} from '@/features/artifact/sanitize'
import {
  artifactTypeLabel,
  classifyCodeBlock,
  extractFencedBlocks,
  suggestBlockTitle,
} from '@/features/artifact/extract-blocks'
import { HTML_PREVIEW_SANDBOX, injectPreviewStyle } from '@/features/artifact/html-preview'
import { TOKEN_CLASS_MAP, tokenizeCodeLine } from '@/features/artifact/code-highlight'
import {
  ARTIFACT_ICON_MAP,
  ArtifactTypeGlyph,
  resolveArtifactIcon,
} from '@/features/artifact/icon-map'
import {
  canonicalJson,
  compositionNodeLabel,
  extractCodeLineRange,
  extractFootnoteDefinitions,
  findCompositionNodeById,
  sha256Hex,
  splitMarkdownBlocks,
} from '@/features/artifact/target-locator'
import {
  SVG_MISSING_DIMENSIONS_MESSAGE,
  inspectSvgDimensions,
  resolveSvgViewportState,
  stepSvgZoom,
} from '@/features/artifact/svg-preview-state'
import type { CompositionNode, CompositionSpec } from '@/features/artifact/spec'

describe('extract-blocks', () => {
  test('classifies fenced code languages and unlabeled content heuristics', () => {
    expect(classifyCodeBlock('HTML', '<p>x</p>')).toMatchObject({ type: 'html', language: 'html', title: '网页作品' })
    expect(classifyCodeBlock('htm', '<title>标题</title><h1>备用</h1>')).toMatchObject({
      type: 'html',
      title: '标题',
    })
    expect(classifyCodeBlock('html', '<h1>  <span>主标题</span>  </h1>')).toMatchObject({
      title: '主标题',
    })
    expect(classifyCodeBlock('svg', '<svg><title>图标 标题</title></svg>')).toMatchObject({
      type: 'svg',
      language: 'svg',
      title: '图标 标题',
    })
    expect(classifyCodeBlock('xml', '<svg viewBox="0 0 10 10"></svg>')).toMatchObject({ type: 'svg' })
    expect(classifyCodeBlock('xml', '<root />')).toMatchObject({ type: 'code', language: 'xml' })
    expect(classifyCodeBlock('md', '# 标题\n正文')).toMatchObject({
      type: 'markdown',
      language: 'markdown',
      title: '标题',
    })
    expect(classifyCodeBlock('markdown', '\n\n')).toMatchObject({ title: 'Markdown 文档' })
    expect(classifyCodeBlock(undefined, '  <!DOCTYPE html><html></html>')).toMatchObject({
      type: 'html',
      language: 'html',
    })
    expect(classifyCodeBlock('', '  <html lang="zh">')).toMatchObject({ type: 'html' })
    expect(classifyCodeBlock(undefined, '<SVG width="10">')).toMatchObject({ type: 'svg' })
    expect(classifyCodeBlock('', 'const x = 1')).toMatchObject({
      type: 'code',
      language: null,
      title: '代码片段',
    })
    expect(classifyCodeBlock('rust', 'fn main() {}')).toMatchObject({
      type: 'code',
      language: 'rust',
      title: 'RUST 代码',
    })
    expect(classifyCodeBlock('  TypeScript ', 'const x = 1')).toMatchObject({
      language: 'typescript',
      title: 'TYPESCRIPT 代码',
    })
  })

  test('suggestBlockTitle handles long titles, svg without title, and whitespace', () => {
    const longHtml = `<title>${'a'.repeat(100)}</title>`
    expect(classifyCodeBlock('html', longHtml).title.length).toBe(80)
    expect(suggestBlockTitle('svg', null, '<svg></svg>')).toBe('SVG 图形')
    const longSvg = `<svg><title>${'b'.repeat(100)}</title></svg>`
    expect(classifyCodeBlock('svg', longSvg).title.length).toBe(80)
    expect(suggestBlockTitle('markdown', null, '   \n\n## 前言  ')).toBe('前言')
  })

  test('extracts fenced code blocks skipping blank bodies', () => {
    const md = [
      '```ts',
      'const a = 1',
      '```',
      '',
      '```',
      '   ',
      '```',
      '',
      '~~~html',
      '<h1>Hi</h1>',
      '~~~',
      '',
      '```svg',
      '<svg><title>图</title></svg>',
      '```',
    ].join('\n')
    const blocks = extractFencedBlocks(md)
    expect(blocks.length).toBe(2)
    expect(blocks[0]).toMatchObject({ type: 'code', language: 'ts', title: 'TS 代码' })
    expect(blocks[1]).toMatchObject({ type: 'svg', title: '图' })
    expect(extractFencedBlocks('no fences here')).toEqual([])
  })

  test('maps artifact type labels', () => {
    const labels = (['html', 'svg', 'markdown', 'code', 'chart', 'composition'] as const).map(
      artifactTypeLabel,
    )
    expect(labels).toEqual(['HTML 网页', 'SVG 图形', 'Markdown', '代码', '图表', '组合页面'])
  })
})

describe('html-preview pure helpers', () => {
  test('sandbox allows scripts only and style injection inserts before closing head', () => {
    expect(HTML_PREVIEW_SANDBOX).toBe('allow-scripts')
    expect(HTML_PREVIEW_SANDBOX).not.toContain('allow-same-origin')
    expect(injectPreviewStyle('<html><head><title>x</title></head><body></body></html>', '<style>a{}</style>')).toBe(
      '<html><head><title>x</title><style>a{}</style></head><body></body></html>',
    )
    expect(injectPreviewStyle('<html><HEAD CLASS="x">A</HEAD></html>', '<style>b{}</style>')).toBe(
      '<html><HEAD CLASS="x">A<style>b{}</style></HEAD></html>',
    )
    expect(injectPreviewStyle('<div>fragment</div>', '<style>c{}</style>')).toBe(
      '<style>c{}</style><div>fragment</div>',
    )
  })
})

describe('code-highlight tokenizer branches', () => {
  test('tokenizes markup comments, tags, attributes and strings', () => {
    const tokens = tokenizeCodeLine(
      '<!-- note --><div class="x" data-id=\'y\'>Hi</div>',
      'html',
    )
    expect(tokens.some((t) => t.kind === 'comment' && t.text === '<!-- note -->')).toBe(true)
    expect(tokens.some((t) => t.kind === 'keyword' && t.text === '<div')).toBe(true)
    expect(tokens.some((t) => t.kind === 'keyword' && t.text === '</div')).toBe(true)
    expect(tokens.some((t) => t.kind === 'string' && t.text === '"x"')).toBe(true)
    expect(tokens.some((t) => t.kind === 'string' && t.text === "'y'")).toBe(true)
    expect(tokens.some((t) => t.kind === 'plain' && t.text.includes('Hi'))).toBe(true)

    const unclosed = tokenizeCodeLine('<!-- no end', 'xml')
    expect(unclosed).toEqual([{ kind: 'comment', text: '<!-- no end' }])
  })

  test('tokenizes block comments, escapes, unclosed strings, numbers and punctuation', () => {
    const block = tokenizeCodeLine('const x = /* inline */ 1e-3 + .5', 'ts')
    expect(block.some((t) => t.kind === 'comment' && t.text === '/* inline */')).toBe(true)
    expect(block.some((t) => t.kind === 'number' && t.text === '1e-3')).toBe(true)
    expect(block.some((t) => t.kind === 'punct' && t.text === '.')).toBe(true)
    expect(block.some((t) => t.kind === 'number' && t.text === '5')).toBe(true)

    expect(tokenizeCodeLine('const s = "a\\"b" + `x`', 'js')).toEqual(
      expect.arrayContaining([
        { kind: 'string', text: '"a\\"b"' },
        { kind: 'string', text: '`x`' },
      ]),
    )
    expect(tokenizeCodeLine('const s = "unterminated', 'js')).toContainEqual({
      kind: 'string',
      text: '"unterminated',
    })
    const unclosedBlock = tokenizeCodeLine('/* never closes', 'ts')
    expect(unclosedBlock).toEqual([{ kind: 'comment', text: '/* never closes' }])
    const identNumber = tokenizeCodeLine('foo1 2 _x $', 'ts')
    expect(identNumber.map((t) => t.text).join('')).toBe('foo1 2 _x $')
    expect(identNumber.some((t) => t.kind === 'plain' && t.text.includes('foo1'))).toBe(true)
    expect(identNumber.some((t) => t.kind === 'number' && t.text === '2')).toBe(true)
    expect(identNumber.some((t) => t.kind === 'plain' && t.text.includes('$'))).toBe(true)
    const punct = tokenizeCodeLine('a => { b[0]: c; }', 'ts')
    expect(punct.filter((t) => t.kind === 'punct').length).toBeGreaterThan(3)
    expect(TOKEN_CLASS_MAP.type).toContain('text-accent')
  })

  test('handles hash comments, SQL comments, JSON literals, Python, types and unclosed string at line end', () => {
    expect(tokenizeCodeLine('# note', 'python')).toEqual([{ kind: 'comment', text: '# note' }])
    expect(tokenizeCodeLine('# note', 'yaml')).toEqual([{ kind: 'comment', text: '# note' }])
    expect(tokenizeCodeLine('select * from t -- comment', 'sql')).toEqual(
      expect.arrayContaining([
        { kind: 'keyword', text: 'select' },
        { kind: 'keyword', text: 'from' },
        { kind: 'comment', text: '-- comment' },
      ]),
    )
    expect(tokenizeCodeLine('SELECT True', 'sql')).toEqual([
      { kind: 'keyword', text: 'SELECT' },
      { kind: 'plain', text: ' ' },
      { kind: 'type', text: 'True' },
    ])
    const jsonTokens = tokenizeCodeLine('{"a": true, "b": false, "c": null, d: 1}', 'json')
    expect(jsonTokens).toContainEqual({ kind: 'keyword', text: 'true' })
    expect(jsonTokens).toContainEqual({ kind: 'keyword', text: 'false' })
    expect(jsonTokens).toContainEqual({ kind: 'keyword', text: 'null' })
    expect(jsonTokens.some((t) => t.kind === 'plain' && t.text.includes('d'))).toBe(true)
    // JSON does not treat // as a comment.
    expect(tokenizeCodeLine('// x', 'json').some((t) => t.kind === 'comment')).toBe(false)
    expect(tokenizeCodeLine('def fn(): pass', 'py')).toEqual(
      expect.arrayContaining([
        { kind: 'keyword', text: 'def' },
        { kind: 'keyword', text: 'pass' },
      ]),
    )
    expect(tokenizeCodeLine('class Widget {}', 'ts')).toContainEqual({ kind: 'keyword', text: 'class' })
    expect(tokenizeCodeLine('Widget value', 'ts')).toContainEqual({ kind: 'type', text: 'Widget' })
    expect(tokenizeCodeLine('<div>Text</div>', 'html')).toContainEqual({ kind: 'plain', text: 'Text' })
    expect(tokenizeCodeLine('hello', 'text')).toEqual([{ kind: 'plain', text: 'hello' }])
    expect(tokenizeCodeLine('hello', 'plain')).toEqual([{ kind: 'plain', text: 'hello' }])
    expect(tokenizeCodeLine('hello', '   ')).toEqual([{ kind: 'plain', text: 'hello' }])
    // Escaped trailing backslash before closing quote.
    expect(tokenizeCodeLine('"a\\\\"', 'js')).toEqual([{ kind: 'string', text: '"a\\\\"' }])
  })
})

describe('icon-map', () => {
  test('resolves every artifact type glyph and fallback icon', () => {
    const types = [null, undefined, 'markdown', 'code', 'html', 'svg', 'chart', 'composition', 'unknown'] as const
    for (const type of types) {
      const element = ArtifactTypeGlyph({ type: type as never, className: 'x' })
      expect(element).toBeTruthy()
      expect((element.props as { className?: string }).className).toBe('x')
      expect((element.props as { 'aria-hidden'?: boolean })['aria-hidden']).toBe(true)
    }
    expect(resolveArtifactIcon(undefined)).toBeTruthy()
    expect(resolveArtifactIcon('wallet')).toBe(ARTIFACT_ICON_MAP.wallet)
    expect(resolveArtifactIcon('nope')).not.toBe(ARTIFACT_ICON_MAP.wallet)
    // Render a glyph to confirm createElement works.
    const el = ArtifactTypeGlyph({ type: 'chart' })
    expect(createElement(el.type as never, el.props)).toBeTruthy()
  })
})

describe('sanitizeArtifact HTML mode', () => {
  test('strips dangerous elements, event handlers and external references', () => {
    const input = [
      '<script>alert(1)</script>',
      '<iframe src="https://evil.test"></iframe>',
      '<object data="x"></object><embed src="x">',
      '<form action="https://evil.test"><input name="x" /><select><option>a</option></select><textarea>x</textarea></form>',
      '<input type="text" value="standalone"><select><option>s</option></select><textarea>t</textarea><option>orphan</option>',
      '<link rel="stylesheet" href="x"><meta charset="utf-8">',
      '<foreignObject><div>hi</div></foreignObject>',
      '<template><p>tpl</p></template>',
      '<noscript>ns</noscript>',
      '<div onclick="alert(1)" style="color:red" data-unknown="1">ok</div>',
      '<a href="https://evil.test" title="link">bad</a>',
      '<a href="javascript:alert(1)">js</a>',
      '<a href="#known">anchor</a>',
      '<a href="#missing">missing-anchor</a>',
      '<a href="vbscript:msgbox(1)">vb</a>',
      '<div id="known">target</div>',
      '<img src="data:image/png;base64,iVBORw0KGgo=" alt="ok" />',
      '<img src="https://evil.test/a.png" alt="bad" />',
      '<img src="data:text/html;base64,PHNjcmlwdD4=" alt="evil" />',
      '<custom-shell><p>unwrapped</p></custom-shell>',
      '<button type="button" onclick="x()">点击</button>',
      '<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="url(#g)" /><foo>bar</foo><defs><linearGradient id="g"><stop offset="0" stop-color="#fff"/></linearGradient></defs></svg>',
    ].join('')
    const result = sanitizeArtifact(input, 'html')
    expect(result.safe).toBe(true)
    expect(result.srcDoc).toContain(ARTIFACT_CSP)
    expect(result.srcDoc).not.toMatch(/<script/i)
    expect(result.srcDoc).not.toContain('onclick')
    expect(result.srcDoc).not.toContain('https://evil.test')
    expect(result.srcDoc).not.toContain('javascript:')
    expect(result.srcDoc).not.toContain('vbscript:')
    expect(result.srcDoc).not.toContain('data:text/html')
    expect(result.srcDoc).toContain('href="#known"')
    expect(result.srcDoc).not.toContain('href="#missing"')
    expect(result.srcDoc).toContain('data:image/png;base64,iVBORw0KGgo=')
    expect(result.srcDoc).toContain('unwrapped')
    expect(result.srcDoc).not.toContain('custom-shell')
    expect(result.srcDoc).toContain('mc-static-btn')
    expect(result.srcDoc).not.toContain('data-mc-btn')
    expect(result.srcDoc).toContain('点击')
    expect(result.srcDoc).not.toContain('data-unknown')
    expect(result.srcDoc).toContain('fill="url(#g)"')
    expect(result.srcDoc).not.toContain('<foo')
    expect(result.srcDoc).toContain('bar')
    for (const tag of ['script', 'iframe', 'object', 'embed', 'form', 'input', 'select', 'textarea', 'link', 'meta', 'foreignobject', 'template', 'noscript']) {
      expect(result.removedTags).toContain(tag)
    }
    expect(result.removedExternalRefs).toBeGreaterThan(3)
  })

  test('sanitizes CSS text and style attributes, removing unsafe constructs and unknown url references', () => {
    const html = [
      '<style>',
      '@import url(https://evil.test/a.css);',
      '.a { behavior: url(x); -moz-binding: url(x); width: expression(alert(1)); }',
      '.b { background: url(https://evil.test/bg.png); }',
      '.c { fill: url(#grad); }',
      '.d { fill: url(#missing); }',
      '.e { fill: url("#grad"); }',
      '</style>',
      '<div id="grad"></div>',
      '<div style="background:url(https://evil.test/x.png);color:blue">styled</div>',
      '<div style="@import url(x);">empty-style</div>',
      '<div style="fill: url(#grad)">url-style</div>',
    ].join('')
    const result = sanitizeArtifact(html)
    expect(result.safe).toBe(true)
    expect(result.srcDoc).not.toContain('@import')
    expect(result.srcDoc).not.toContain('evil.test')
    expect(result.srcDoc).not.toContain('expression')
    expect(result.srcDoc).not.toContain('-moz-binding')
    expect(result.srcDoc).not.toContain('behavior')
    expect(result.srcDoc).toContain('url(#grad)')
    expect(result.srcDoc).toContain('color:blue')
    // style emptied entirely should drop the attribute
    expect(result.srcDoc).not.toContain('@import')
    expect(result.removedExternalRefs).toBeGreaterThanOrEqual(5)
  })

  test('preserves full document head styles and filters invalid ids', () => {
    const html = [
      '<!doctype html><html><head><style>.from-head{color:red}</style><style>@import url(x);</style></head>',
      '<body><p id="9bad" class="ok">text</p><a href="#9bad">x</a></body></html>',
    ].join('')
    const result = sanitizeArtifact(html)
    expect(result.safe).toBe(true)
    expect(result.srcDoc).toContain('.from-head{color:red}')
    expect(result.srcDoc).not.toContain('@import')
    expect(result.srcDoc).toContain('text')
    expect(result.srcDoc).not.toContain('href="#9bad"')
  })

  test('handles long data images, xlink href and srcset/poster safely', () => {
    const huge = `data:image/png;base64,${'A'.repeat(120_100)}`
    const input = [
      `<img src="${huge}" alt="huge">`,
      '<svg><use xlink:href="#sym"></use><use xlink:href="https://evil.test/a.svg#x"></use><symbol id="sym"></symbol></svg>',
      '<img srcset="https://evil.test/a.png 2x" alt="responsive">',
      '<video poster="https://evil.test/p.jpg"></video>',
      '<a href="  #valid  ">spaced</a><div id="valid"></div>',
      '<a href="relative/path">rel</a>',
      '<svg><rect fill="url( #g )"></rect><linearGradient id="g"></linearGradient></svg>',
      '<svg><rect fill="url(https://evil.test/x)"></rect><rect stroke="red" fill="url(#g)"></rect></svg>',
    ].join('')
    const result = sanitizeArtifact(input)
    expect(result.safe).toBe(true)
    expect(result.srcDoc).not.toContain(huge.slice(0, 60))
    expect(result.srcDoc).not.toContain('evil.test')
    expect(result.srcDoc).toContain('href="#valid"')
    expect(result.srcDoc).not.toContain('relative/path')
    expect(result.srcDoc).toContain('fill="url(#g)"')
    expect(result.srcDoc).toContain('stroke="red"')
    expect(result.removedExternalRefs).toBeGreaterThanOrEqual(4)
  })

  test('downgrades paired buttons and leaves inert standalone closing tags', () => {
    const result = sanitizeArtifact('<button class="primary" data-x="1">保存</button><span>after</span>')
    expect(result.safe).toBe(true)
    expect(result.srcDoc).toContain('<span class="mc-static-btn" role="presentation">保存</span>')
    expect(result.srcDoc).not.toContain('data-x')
  })

  test('removes dangerous elements and invalid attributes introduced after parsing', () => {
    const OriginalParser = globalThis.DOMParser
    class InjectingParser extends OriginalParser {
      override parseFromString(text: string, type: DOMParserSupportedType): Document {
        const doc = super.parseFromString(text, type)
        const script = doc.createElement('script')
        script.textContent = 'alert(1)'
        doc.body.appendChild(script)
        const img = doc.createElement('img')
        img.setAttribute('src', 'https://injected.test/x.png')
        doc.body.appendChild(img)
        const div = doc.createElement('div')
        div.setAttribute('title', 'javascript:alert(1)')
        doc.body.appendChild(div)
        return doc
      }
    }
    globalThis.DOMParser = InjectingParser
    try {
      const result = sanitizeArtifact('<p>safe</p>')
      expect(result.safe).toBe(true)
      expect(result.srcDoc).not.toContain('<script')
      expect(result.removedTags).toContain('script')
      expect(result.srcDoc).not.toContain('injected.test')
      expect(result.srcDoc).not.toContain('javascript:')
      expect(result.removedExternalRefs).toBeGreaterThanOrEqual(2)
    } finally {
      globalThis.DOMParser = OriginalParser
    }
  })

  test('removes detached custom elements when parentNode is missing', () => {
    const OriginalParser = globalThis.DOMParser
    let removed = 0
    const fakeElement = {
      isConnected: true,
      localName: 'custom-detached',
      namespaceURI: 'http://www.w3.org/1999/xhtml',
      attributes: [],
      parentNode: null,
      remove() {
        removed += 1
      },
    }
    class FakeParser {
      parseFromString() {
        return {
          documentElement: { querySelectorAll: () => [fakeElement] },
          querySelectorAll: () => [],
          head: { querySelectorAll: () => [] },
          body: { innerHTML: '<p>fake body</p>' },
        }
      }
    }
    // @ts-expect-error minimal parser stub for detached-element branch
    globalThis.DOMParser = FakeParser
    try {
      const result = sanitizeArtifact('<p>ignored</p>')
      expect(result.safe).toBe(true)
      expect(removed).toBe(1)
      expect(result.srcDoc).toContain('<p>fake body</p>')
    } finally {
      globalThis.DOMParser = OriginalParser
    }
  })

  test('returns safe=false when DOMParser throws', () => {
    const original = globalThis.DOMParser
    class ThrowingParser {
      parseFromString(): never {
        throw new Error('boom')
      }
    }
    // @ts-expect-error temporary stub for the catch branch
    globalThis.DOMParser = ThrowingParser
    try {
      expect(sanitizeArtifact('<p>x</p>')).toEqual({
        srcDoc: '',
        removedTags: [],
        removedExternalRefs: 0,
        safe: false,
      })
      expect(sanitizeArtifact('<svg></svg>', 'svg').safe).toBe(false)
    } finally {
      globalThis.DOMParser = original
    }
  })
})

describe('sanitizeArtifact SVG mode', () => {
  test('wraps sanitized SVG in static base64 data URL and fills missing dimensions', () => {
    const svg = '<svg viewBox="-10 -20 320 180"><script>alert(1)</script><rect width="320" height="180" fill="url(#g)"/><defs><linearGradient id="g"></linearGradient></defs></svg>'
    const result = sanitizeArtifact(svg, 'svg')
    expect(result.safe).toBe(true)
    expect(result.srcDoc).toContain('mc-svg-root')
    expect(result.srcDoc).toContain('mc-svg-preview')
    expect(result.srcDoc).toContain(ARTIFACT_CSP)
    expect(result.srcDoc).toContain('data:image/svg+xml;base64,')
    const match = /base64,([^"]+)"/.exec(result.srcDoc)
    expect(match).not.toBeNull()
    const decoded = new TextDecoder().decode(
      Uint8Array.from(atob(match![1]), (c) => c.charCodeAt(0)),
    )
    expect(decoded).toContain('xmlns="http://www.w3.org/2000/svg"')
    expect(decoded).toContain('preserveAspectRatio="xMidYMid meet"')
    expect(decoded).toContain('width="320"')
    expect(decoded).toContain('height="180"')
    expect(decoded).not.toContain('<script')
    expect(result.removedTags).toContain('script')
  })

  test('keeps existing svg attributes and ignores invalid or incomplete viewBox', () => {
    const existing = sanitizeArtifact(
      '<svg xmlns="http://www.w3.org/2000/svg" preserveAspectRatio="none" width="200" height="100" viewBox="0 0 200 100"><rect /></svg>',
      'svg',
    )
    expect(existing.safe).toBe(true)
    const markup = decodeSvg(existing.srcDoc)
    expect(markup).toContain('width="200"')
    expect(markup).toContain('height="100"')
    expect(markup).toContain('preserveAspectRatio="none"')

    const invalidVb = decodeSvg(
      sanitizeArtifact('<svg viewBox="0 0 0 0"><rect /></svg>', 'svg').srcDoc,
    )
    expect(invalidVb).not.toContain('width=')
    expect(invalidVb).not.toContain('height=')

    const partialVb = decodeSvg(
      sanitizeArtifact('<svg viewBox="0 0 120 80" width="50"><rect /></svg>', 'svg').srcDoc,
    )
    expect(partialVb).toContain('width="50"')
    expect(partialVb).toContain('height="80"')

    const nonNumericVb = decodeSvg(
      sanitizeArtifact('<svg viewBox="0 0 12 34 56"><rect /></svg>', 'svg').srcDoc,
    )
    expect(nonNumericVb).not.toContain('width=')
  })

  test('returns safe=false for non-SVG content in svg mode', () => {
    const result = sanitizeArtifact('<div>not svg</div>', 'svg')
    expect(result).toMatchObject({ safe: false, srcDoc: '' })
    const onlyScript = sanitizeArtifact('<svg><script>x</script></svg>', 'svg')
    expect(onlyScript.safe).toBe(true)
  })

  test('encodes large SVG payloads across 32KB chunks', () => {
    const bigText = 'x'.repeat(40_000)
    const result = sanitizeArtifact(`<svg viewBox="0 0 10 10"><desc>${bigText}</desc></svg>`, 'svg')
    expect(result.safe).toBe(true)
    const decoded = decodeSvg(result.srcDoc)
    expect(decoded.length).toBeGreaterThan(40_000)
  })
})

function decodeSvg(srcDoc: string): string {
  const match = /base64,([^"]+)"/.exec(srcDoc)
  if (!match) return ''
  return new TextDecoder().decode(Uint8Array.from(atob(match[1]), (c) => c.charCodeAt(0)))
}

describe('sanitize helpers', () => {
  test('createArtifactSrcDoc and escapeArtifactText', () => {
    expect(createArtifactSrcDoc('<p>hi & "bye"</p>')).toContain('hi &amp; "bye"')
    expect(escapeArtifactText(`<&>"'`)).toBe('&lt;&amp;&gt;&quot;&#39;')
  })
})

describe('svg-preview-state branch coverage', () => {
  const validSvg = '<svg width="200" height="100"><rect /></svg>'

  test('validates prolog, comments, doctype, BOM and malformed attributes', () => {
    expect(inspectSvgDimensions('junk before <svg width="10" height="20"></svg>').valid).toBe(true)
    expect(inspectSvgDimensions('<svg viewBox="0 0 1e999 10"></svg>').valid).toBe(false)
    expect(inspectSvgDimensions('\uFEFF  <!-- c --> <?xml version="1.0"?><!DOCTYPE svg><svg viewBox="0 0 50 60"></svg>').valid).toBe(true)
    expect(inspectSvgDimensions('<!-- c --><svg width="10" height="20"></svg>').valid).toBe(true)
    expect(inspectSvgDimensions('<!-- unterminated <svg width="10" height="20"></svg>').valid).toBe(false)
    expect(inspectSvgDimensions('<?xml unterminated').valid).toBe(false)
    expect(inspectSvgDimensions('<!DOCTYPE svg').valid).toBe(false)
    expect(inspectSvgDimensions('   <div></div>').valid).toBe(false)
    expect(inspectSvgDimensions('').valid).toBe(false)

    // boolean attribute, duplicate attribute, single/unquoted values, self-closing tag
    const attrs = inspectSvgDimensions("<svg hidden width='100' width='999' height=200 />")
    expect(attrs).toEqual({ valid: true, width: 100, height: 200, source: 'attributes' })
    // EOF inside attribute parsing returns invalid
    expect(inspectSvgDimensions('<svg width=').valid).toBe(false)
    expect(inspectSvgDimensions('<svg width="10').valid).toBe(false)
    expect(inspectSvgDimensions('<svg width="10" height="20"').valid).toBe(false)
    // stray character skips name parsing
    expect(inspectSvgDimensions('<svg = width="10" height="20">').valid).toBe(true)
    expect(inspectSvgDimensions('<svg = >').valid).toBe(false)
    // no-attribute root
    expect(inspectSvgDimensions('<svg>').valid).toBe(false)
    expect(inspectSvgDimensions('<svg/>' as string).valid).toBe(false)
  })

  test('covers all invalid dimension reasons and units', () => {
    const cases: Array<[string, string]> = [
      ['<svg viewBox="0 0 nope 1"></svg>', 'viewBox'],
      ['<svg viewBox="0 0 100"></svg>', 'viewBox'],
      ['<svg viewBox="0 0 10 -5"></svg>', 'viewBox'],
      ['<svg viewBox="0 0 Infinity 5"></svg>', 'viewBox'],
      ['<svg width="100"></svg>', '成对'],
      ['<svg height="100"></svg>', '成对'],
      ['<svg width="100%" height="100%"></svg>', '百分比'],
      ['<svg width="NaN" height="100"></svg>', '非有限'],
      ['<svg width="Infinity" height="100"></svg>', '非有限'],
      ['<svg width="0" height="100"></svg>', '大于 0'],
      ['<svg width="-5" height="100"></svg>', '大于 0'],
      ['<svg width="abc" height="100"></svg>', '大于 0'],
      ['<svg width="1e999" height="100"></svg>', '大于 0'],
      ['<svg width="10px" height="10em"></svg>', '大于 0'],
    ]
    for (const [svg, fragment] of cases) {
      const res = inspectSvgDimensions(svg)
      expect(res.valid).toBe(false)
      if (!res.valid) {
        expect(res.reason).toContain(fragment)
        expect(res.message).toBe(SVG_MISSING_DIMENSIONS_MESSAGE)
      }
    }

    const pc = inspectSvgDimensions('<svg width="10pc" height="2.54cm"></svg>')
    expect(pc.valid).toBe(true)
    if (pc.valid) {
      expect(pc.width).toBeCloseTo(160, 6)
      expect(pc.height).toBeCloseTo(96, 6)
    }
    const mm = inspectSvgDimensions('<svg width="25.4mm" height="72pt"></svg>')
    expect(mm.valid).toBe(true)
    if (mm.valid) {
      expect(mm.width).toBeCloseTo(96, 6)
      expect(mm.height).toBeCloseTo(96, 6)
    }
    const inch = inspectSvgDimensions('<svg width="2in" height="1in"></svg>')
    expect(inch.valid).toBe(true)
    if (inch.valid) {
      expect(inch.width).toBeCloseTo(192, 6)
      expect(inch.height).toBeCloseTo(96, 6)
    }
    // viewBox ignored when invalid but valid attributes exist
    const fallback = inspectSvgDimensions('<svg viewBox="bad" width="30" height="40"></svg>')
    expect(fallback).toEqual({ valid: true, width: 30, height: 40, source: 'attributes' })
  })

  test('stepSvgZoom handles fit, fractional values, clamping and out-of-range values', () => {
    expect(stepSvgZoom('fit', -1)).toBe(0.75)
    expect(stepSvgZoom('fit', 1)).toBe(1.25)
    expect(stepSvgZoom(1.1, 1)).toBe(1.5)
    expect(stepSvgZoom(1, 1)).toBe(1.25)
    expect(stepSvgZoom(0.1, -1)).toBe(0.5)
    expect(stepSvgZoom(9, 1)).toBe(3)
    expect(stepSvgZoom(0.75, -1)).toBe(0.5)
    expect(stepSvgZoom(3, 1)).toBe(3)
  })

  test('resolveSvgViewportState covers invalid dims numeric label, awaiting layout edge cases and clamping', () => {
    const bad = resolveSvgViewportState('<svg></svg>', 1.25, { width: 500, height: 400 })
    expect(bad.showDimensionError).toBe(true)
    expect(bad.label).toBe('125%')
    expect(bad.fitPressed).toBe(false)
    expect(bad.zoom).toBe(1.25)

    for (const box of [
      { width: Number.NaN, height: 400 },
      { width: 400, height: Number.POSITIVE_INFINITY },
      { width: 10, height: 400 },
      { width: 400, height: 10 },
    ]) {
      const awaiting = resolveSvgViewportState(validSvg, 'fit', box)
      expect(awaiting.awaitingLayout).toBe(true)
      expect(awaiting.scale).toBeNull()
      expect(awaiting.showDimensionError).toBe(false)
    }

    const fitted = resolveSvgViewportState(validSvg, 'fit', { width: 432, height: 332 })
    expect(fitted.scale).toBe(2)
    expect(fitted.awaitingLayout).toBe(false)
    expect(fitted.iframeWidthPx).toBeNull()
    expect(fitted.label).toBe('适应')

    const numeric = resolveSvgViewportState(validSvg, 9, { width: 500, height: 400 })
    expect(numeric.label).toBe('300%')
    expect(numeric.scale).toBe(3)
    expect(numeric.scrollable).toBe(true)
    expect(numeric.iframeWidthPx).toBe(632)
    expect(numeric.iframeHeightPx).toBe(332)

    const clampedLow = resolveSvgViewportState(validSvg, 0.1, { width: 500, height: 400 })
    expect(clampedLow.label).toBe('50%')
    expect(clampedLow.zoom).toBe(0.5)
  })
})

describe('target-locator branch coverage', () => {
  test('splitMarkdownBlocks handles empty content, rules, quotes, lists, tables and tilde fences', () => {
    expect(splitMarkdownBlocks('')).toEqual([])
    expect(splitMarkdownBlocks('\n\n')).toEqual([])
    const md = [
      '# 标题',
      '',
      '> 引用一',
      '',
      '- 列表项',
      '续行',
      '',
      '1. 有序项',
      '',
      '---',
      '',
      '| a | b |',
      '| --- | :-: |',
      '| 1 | 2 |',
      '',
      '~~~js',
      'const x = 1',
      '~~~',
      '',
      '```',
      'unclosed fence',
    ].join('\n')
    const blocks = splitMarkdownBlocks(md)
    const kinds = blocks.map((b) => b.kind)
    expect(kinds).toContain('heading')
    expect(kinds).toContain('blockquote')
    expect(kinds).toContain('list')
    expect(kinds).toContain('rule')
    expect(kinds).toContain('table')
    expect(kinds).toContain('code')
    const table = blocks.find((b) => b.kind === 'table')
    expect(table?.rawText).toContain('| a | b |')
    const quote = blocks.find((b) => b.kind === 'blockquote')
    expect(quote?.headingPath).toBe('标题')
    // second block group starting with list merges continuation lines
    expect(blocks[blocks.length - 1].kind).toBe('code')
  })

  test('single block without trailing newline, CRLF final line, and heading breaks', () => {
    expect(splitMarkdownBlocks('just text').map((b) => b.rawText)).toEqual(['just text'])
    expect(splitMarkdownBlocks('line1\r\nline2\r').map((b) => b.rawText)).toEqual(['line1\r\nline2'])
    expect(splitMarkdownBlocks('# H1\npara\n## H2\npara2').map((b) => [b.kind, b.headingPath])).toEqual([
      ['heading', undefined],
      ['paragraph', 'H1'],
      ['heading', undefined],
      ['paragraph', 'H2'],
    ])
    // line with \r only at end of content
    expect(splitMarkdownBlocks('abc\r').map((b) => b.rawText)).toEqual(['abc'])
  })

  test('extractCodeLineRange clamps out-of-range and reversed inputs', () => {
    const content = 'a\nb\nc'
    expect(extractCodeLineRange(content, 0, 99)).toMatchObject({
      startLine: 1,
      endLine: 3,
      rawText: 'a\nb\nc',
      label: '第 1–3 行',
    })
    expect(extractCodeLineRange(content, -5, 0)).toMatchObject({
      startLine: 1,
      endLine: 1,
      rawText: 'a',
      label: '第 1 行',
    })
    expect(extractCodeLineRange('', 1, 1)?.rawText).toBe('')
  })

  test('compositionNodeLabel takes title, label, text, chart title, table caption and bare forms', () => {
    const nodes: Array<[CompositionNode, string]> = [
      [{ id: 'p', type: 'Page' }, '页面 (p)'],
      [{ id: 's', type: 'Section', title: '  概览  ' }, '章节 · 概览 (s)'],
      [{ id: 'b', type: 'Badge', text: 'x', label: '标签' } as CompositionNode, '徽章 · 标签 (b)'],
      [
        { id: 't', type: 'Text', text: '这是一段非常非常长的文本内容用于验证截断摘要行为是否正确' },
        `文本 · ${Array.from('这是一段非常非常长的文本内容用于验证截断摘要行为是否正确').slice(0, 20).join('')}… (t)`,
      ],
      [
        {
          id: 'c',
          type: 'Chart',
          spec: { schemaVersion: 1, kind: 'bar', title: '销售图', categories: ['a'], series: [{ name: 's', values: [1] }] },
        },
        '图表 · 销售图 (c)',
      ],
      [
        {
          id: 'tb',
          type: 'Table',
          caption: '数据表',
          columns: [{ key: 'a', label: 'A' }],
          rows: [],
        },
        '表格 · 数据表 (tb)',
      ],
      [{ id: 'd', type: 'Divider' }, '分隔线 (d)'],
    ]
    for (const [node, expected] of nodes) {
      expect(compositionNodeLabel(node)).toBe(expected)
    }
  })

  test('canonicalJson covers null, primitives, arrays, nested undefined and sha256', async () => {
    expect(canonicalJson(null)).toBe('null')
    expect(canonicalJson(42)).toBe('42')
    expect(canonicalJson('x')).toBe('"x"')
    expect(canonicalJson([1, { b: 2, a: undefined, c: [3] }])).toBe('[1,{"b":2,"c":[3]}]')
    expect(await sha256Hex('')).toBe('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855')
  })

  test('findCompositionNodeById and extractFootnoteDefinitions handle empty/missing', () => {
    const spec: CompositionSpec = {
      schemaVersion: 1,
      root: {
        id: 'root',
        type: 'Page',
        children: [
          {
            id: 'section',
            type: 'Section',
            children: [{ id: 'nested', type: 'Heading', text: 'x' }],
          },
        ],
      },
    }
    expect(findCompositionNodeById(spec, 'none')).toBeNull()
    expect(findCompositionNodeById(spec, 'root')).toBe(spec.root)
    expect(findCompositionNodeById(spec, 'nested')?.id).toBe('nested')
    expect(extractFootnoteDefinitions('无脚注')).toBe('')
    expect(extractFootnoteDefinitions('a\n  [^x]: 定义  \n[^y]: 二')).toBe('  [^x]: 定义  \n[^y]: 二')
  })
})
