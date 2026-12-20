/**
 * Static HTML/SVG sanitizer for isolated Artifact preview (`sandbox=""` + strict CSP).
 *
 * Security invariants:
 * - Zero script execution, zero event handlers, zero forms/frames/objects/embeds.
 * - Zero external network URLs (http/https/protocol-relative/javascript/vbscript/data:text/html).
 * - Internal SVG/CSS `url(#id)` references are allowed ONLY when `#id` exists in the parsed document.
 * - Semantic static layout elements (`header`, `nav`, `footer`, `aside`, etc.) are preserved.
 * - `<button>` is downgraded to a static, non-interactive `<span>` so label text stays legible.
 * - Dangerous tags are removed completely with their subtree; harmless unknown containers are unwrapped.
 */

export const ARTIFACT_CSP =
  "default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'none'; connect-src 'none'; font-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; navigate-to 'none'"

const DANGEROUS_ELEMENTS = new Set([
  'script', 'iframe', 'object', 'embed', 'base', 'form', 'input', 'select', 'textarea',
  'link', 'meta', 'foreignobject', 'portal', 'frame', 'frameset', 'applet', 'noscript', 'template',
])

const HTML_ELEMENTS = new Set([
  'html', 'head', 'body', 'a', 'abbr', 'address', 'article', 'aside', 'b', 'bdi', 'bdo',
  'blockquote', 'br', 'caption', 'cite', 'code', 'col', 'colgroup', 'dd', 'del', 'details',
  'dfn', 'div', 'dl', 'dt', 'em', 'figcaption', 'figure', 'footer', 'h1', 'h2', 'h3', 'h4',
  'h5', 'h6', 'header', 'hr', 'i', 'img', 'ins', 'kbd', 'li', 'main', 'mark', 'nav', 'ol',
  'p', 'picture', 'pre', 'q', 'rp', 'rt', 'ruby', 's', 'samp', 'section', 'small', 'span',
  'strong', 'sub', 'summary', 'sup', 'table', 'tbody', 'td', 'tfoot', 'th', 'thead', 'time',
  'tr', 'u', 'ul', 'var', 'wbr', 'style', 'svg', 'g', 'path', 'circle', 'ellipse', 'line',
  'polyline', 'polygon', 'rect', 'defs', 'lineargradient', 'radialgradient', 'stop',
  'clippath', 'mask', 'pattern', 'marker', 'filter', 'fegaussianblur', 'feoffset', 'femerge',
  'femergenode', 'fecolormatrix', 'feflood', 'feblend', 'fecomposite', 'title', 'desc',
  'text', 'tspan', 'use',
])

const SVG_ELEMENTS = new Set([
  'svg', 'g', 'path', 'circle', 'ellipse', 'line', 'polyline', 'polygon', 'rect', 'defs',
  'lineargradient', 'radialgradient', 'stop', 'clippath', 'mask', 'pattern', 'marker',
  'filter', 'fegaussianblur', 'feoffset', 'femerge', 'femergenode', 'fecolormatrix',
  'feflood', 'feblend', 'fecomposite', 'title', 'desc', 'text', 'tspan', 'use', 'style',
])

const SAFE_ATTRIBUTES = new Set([
  'id', 'class', 'title', 'role', 'lang', 'dir', 'width', 'height', 'viewbox', 'xmlns', 'x', 'y',
  'x1', 'x2', 'y1', 'y2', 'cx', 'cy', 'r', 'rx', 'ry', 'd', 'points', 'transform', 'fill',
  'fill-rule', 'fill-opacity', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin',
  'stroke-opacity', 'stroke-dasharray', 'stroke-dashoffset', 'stroke-miterlimit', 'opacity',
  'offset', 'stop-color', 'stop-opacity', 'clip-path', 'clip-rule', 'mask', 'filter',
  'gradientunits', 'gradienttransform', 'spreadmethod', 'patternunits', 'patterntransform',
  'preserveaspectratio', 'dominant-baseline', 'text-anchor', 'font-family', 'font-size',
  'font-weight', 'font-style', 'letter-spacing', 'vector-effect', 'marker-start', 'marker-mid',
  'marker-end', 'refx', 'refy', 'orient', 'markerwidth', 'markerheight', 'dx', 'dy',
  'stddeviation', 'in', 'in2', 'result', 'mode', 'operator', 'flood-color', 'flood-opacity',
  'values', 'src', 'href', 'xlink:href', 'style', 'colspan', 'rowspan', 'headers', 'scope',
  'alt', 'decoding', 'loading', 'start', 'reversed', 'open', 'datetime',
  'aria-label', 'aria-hidden', 'aria-labelledby', 'aria-describedby',
])

const URL_REF_ATTRS = new Set([
  'fill', 'stroke', 'clip-path', 'mask', 'filter', 'marker-start', 'marker-mid', 'marker-end',
])

const LOCAL_URL_RE = /^url\(\s*['"]?#([A-Za-z_][\w.:-]*)['"]?\s*\)$/i
const SAFE_DATA_IMAGE_RE = /^data:image\/(png|jpeg|gif|webp);base64,[a-z0-9+/=]+$/i
const SAFE_HASH_REF_RE = /^#[A-Za-z_][\w.:-]*$/

export interface SanitizeResult {
  srcDoc: string
  removedTags: string[]
  removedExternalRefs: number
  safe: boolean
}

function sanitizeCssText(css: string, validIds: Set<string>, counters: { externalRefs: number }): string {
  let out = css
    .replace(/@import[^;]*(;|$)/gi, () => {
      counters.externalRefs += 1
      return ''
    })
    .replace(/expression\s*\([^)]*\)/gi, () => {
      counters.externalRefs += 1
      return 'none'
    })
    .replace(/-moz-binding\s*:[^;}]*/gi, () => {
      counters.externalRefs += 1
      return ''
    })
    .replace(/behavior\s*:[^;}]*/gi, () => {
      counters.externalRefs += 1
      return ''
    })
  out = out.replace(/url\s*\(([^)]*)\)/gi, (_full, rawInner: string) => {
    const inner = rawInner.trim().replace(/^['"]|['"]$/g, '')
    const hashMatch = /^#([A-Za-z_][\w.:-]*)$/.exec(inner)
    if (hashMatch && validIds.has(hashMatch[1])) {
      return `url(#${hashMatch[1]})`
    }
    counters.externalRefs += 1
    return 'none'
  })
  return out
}

/**
 * First-pass neutralization before handing HTML/SVG to `DOMParser`.
 * Strips dangerous active tags (NOT `<button>`) and neutralizes event handlers / external links
 * without touching SVG internal `url(#id)` references.
 */
function preStrip(content: string): { html: string; removedTags: string[]; externalRefs: number } {
  const removed = new Set<string>()
  let externalRefs = 0

  let html = content
    .replace(
      /<\s*(script|iframe|object|embed|base|form|input|select|textarea|link|meta|foreignobject|portal|frame|frameset|applet|noscript|template)\b[^>]*>[\s\S]*?<\s*\/\s*\1\s*>/gi,
      (_m, tag: string) => {
        removed.add(tag.toLowerCase())
        return ''
      },
    )
    .replace(
      /<\s*(script|iframe|object|embed|base|form|input|select|textarea|link|meta|foreignobject|portal|frame|frameset|applet|noscript|template)\b[^>]*\/?>/gi,
      (_m, tag: string) => {
        removed.add(tag.toLowerCase())
        return ''
      },
    )
    // Downgrade <button ...>text</button> to static inert <span class="mc-static-button">text</span>
    .replace(/<\s*button\b([^>]*)>/gi, '<span data-mc-btn="1">')
    .replace(/<\s*\/\s*button\s*>/gi, '</span>')
    // Strip inline event handlers and dangerous URL-bearing attributes before DOM parsing
    .replace(
      /\s(on[a-z0-9_-]+|srcset|poster|action|formaction|src|href|xlink:href)\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi,
      (_attribute, name: string, rawValue: string) => {
        const value = rawValue.replace(/^['"]|['"]$/g, '').trim()
        const normalizedName = name.toLowerCase()
        if ((normalizedName === 'href' || normalizedName === 'xlink:href') && SAFE_HASH_REF_RE.test(value)) {
          return ` ${normalizedName}="${value}"`
        }
        if (normalizedName === 'src' && SAFE_DATA_IMAGE_RE.test(value) && value.length <= 120_000) {
          return ` src="${value}"`
        }
        if (normalizedName === 'src' || normalizedName === 'href' || normalizedName === 'xlink:href' || normalizedName === 'srcset' || normalizedName === 'poster') {
          if (value && !value.startsWith('#')) externalRefs += 1
        }
        return ''
      },
    )

  return { html, removedTags: Array.from(removed), externalRefs }
}

function unwrapElement(element: Element) {
  const parent = element.parentNode
  if (!parent) {
    element.remove()
    return
  }
  while (element.firstChild) {
    parent.insertBefore(element.firstChild, element)
  }
  parent.removeChild(element)
}

function collectValidIds(doc: Document): Set<string> {
  const ids = new Set<string>()
  for (const el of Array.from(doc.querySelectorAll('[id]'))) {
    const id = el.getAttribute('id')?.trim()
    if (id && /^[A-Za-z_][\w.:-]*$/.test(id)) {
      ids.add(id)
    }
  }
  return ids
}

function sanitizeDocument(doc: Document, counters: { removedTags: Set<string>; externalRefs: number }) {
  const validIds = collectValidIds(doc)

  // Process bottom-up / snapshot so unwrapping preserves children cleanly
  const elements = Array.from(doc.documentElement.querySelectorAll('*'))
  for (let i = elements.length - 1; i >= 0; i--) {
    const element = elements[i]
    if (!element.isConnected) continue

    const tag = element.localName.toLowerCase()
    const isSvg = element.namespaceURI === 'http://www.w3.org/2000/svg'

    if (DANGEROUS_ELEMENTS.has(tag)) {
      counters.removedTags.add(tag)
      element.remove()
      continue
    }

    if (tag === 'style') {
      element.textContent = sanitizeCssText(element.textContent ?? '', validIds, counters)
      continue
    }

    // Downgraded static button marker emitted by preStrip
    if (tag === 'span' && element.hasAttribute('data-mc-btn')) {
      element.removeAttribute('data-mc-btn')
      element.setAttribute('class', 'mc-static-btn')
      element.setAttribute('role', 'presentation')
      continue
    }

    const allowedElements = isSvg ? SVG_ELEMENTS : HTML_ELEMENTS
    if (!allowedElements.has(tag)) {
      // Harmless unknown container: unwrap so inner text/safe elements survive
      unwrapElement(element)
      continue
    }

    for (const attribute of Array.from(element.attributes)) {
      const name = attribute.name.toLowerCase()
      const value = attribute.value.trim()
      if (name.startsWith('on') || !SAFE_ATTRIBUTES.has(name)) {
        element.removeAttribute(attribute.name)
        continue
      }
      if (/javascript:|vbscript:|data:text\/html/i.test(value)) {
        counters.externalRefs += 1
        element.removeAttribute(attribute.name)
        continue
      }
      if (name === 'href' || name === 'xlink:href') {
        if (!SAFE_HASH_REF_RE.test(value) || !validIds.has(value.slice(1))) {
          if (value && !value.startsWith('#')) counters.externalRefs += 1
          element.removeAttribute(attribute.name)
        }
        continue
      }
      if (name === 'src') {
        if (!SAFE_DATA_IMAGE_RE.test(value) || value.length > 120_000) {
          counters.externalRefs += 1
          element.removeAttribute(attribute.name)
        }
        continue
      }
      if (URL_REF_ATTRS.has(name)) {
        if (/url\s*\(/i.test(value)) {
          const match = LOCAL_URL_RE.exec(value)
          if (match && validIds.has(match[1])) {
            element.setAttribute(attribute.name, `url(#${match[1]})`)
          } else {
            counters.externalRefs += 1
            element.removeAttribute(attribute.name)
          }
        }
        continue
      }
      if (name === 'style') {
        const cleaned = sanitizeCssText(value, validIds, counters)
        if (cleaned.trim()) element.setAttribute(attribute.name, cleaned)
        else element.removeAttribute(attribute.name)
      }
    }
  }
}

function toBase64Utf8(input: string): string {
  const bytes = new TextEncoder().encode(input)
  let binary = ''
  const chunk = 0x8000
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk))
  }
  return btoa(binary)
}

const STATIC_BASE_STYLE = `<style>
  *, *::before, *::after { box-sizing: border-box; }
  html, body { margin: 0; padding: 0; }
  body { font-family: system-ui, -apple-system, "Segoe UI", sans-serif; line-height: 1.5; }
  html.mc-svg-root, html.mc-svg-root body.mc-svg-preview { width: 100%; height: 100%; overflow: hidden; }
  body.mc-svg-preview { padding: 16px; display: flex; align-items: center; justify-content: center; }
  .mc-svg-img { display: block; width: 100%; height: 100%; min-width: 0; min-height: 0; max-width: 100%; max-height: 100%; object-fit: contain; object-position: center; }
  .mc-static-btn { display: inline-flex; align-items: center; padding: 0.35em 0.75em; border: 1px solid currentColor; border-radius: 6px; opacity: 0.85; cursor: default; }
</style>`

export function sanitizeArtifact(content: string, mode: 'html' | 'svg' = 'html'): SanitizeResult {
  try {
    const pre = preStrip(content)
    const parser = new DOMParser()
    const doc = parser.parseFromString(
      `<!doctype html><html><head></head><body>${pre.html}</body></html>`,
      'text/html',
    )
    const counters = {
      removedTags: new Set<string>(pre.removedTags),
      externalRefs: pre.externalRefs,
    }
    sanitizeDocument(doc, counters)
    if (mode === 'svg') {
      const svgEl = doc.body.querySelector('svg')
      if (!svgEl) {
        return { srcDoc: '', removedTags: Array.from(counters.removedTags), removedExternalRefs: counters.externalRefs, safe: false }
      }
      if (!svgEl.getAttribute('xmlns')) {
        svgEl.setAttribute('xmlns', 'http://www.w3.org/2000/svg')
      }
      if (!svgEl.getAttribute('preserveAspectRatio')) {
        svgEl.setAttribute('preserveAspectRatio', 'xMidYMid meet')
      }
      const vb = svgEl.getAttribute('viewBox')
      if (vb && (!svgEl.getAttribute('width') || !svgEl.getAttribute('height'))) {
        const parts = vb.trim().split(/[\s,]+/).map(Number)
        if (parts.length === 4 && Number.isFinite(parts[2]) && Number.isFinite(parts[3]) && parts[2] > 0 && parts[3] > 0) {
          if (!svgEl.getAttribute('width')) svgEl.setAttribute('width', String(parts[2]))
          if (!svgEl.getAttribute('height')) svgEl.setAttribute('height', String(parts[3]))
        }
      }
      const markup = new XMLSerializer().serializeToString(svgEl)
      const dataUrl = `data:image/svg+xml;base64,${toBase64Utf8(markup)}`
      const srcDoc = `<!doctype html><html class="mc-svg-root"><head><meta http-equiv="Content-Security-Policy" content="${ARTIFACT_CSP}">${STATIC_BASE_STYLE}</head><body class="mc-svg-preview"><img alt="" class="mc-svg-img" src="${dataUrl}" /></body></html>`
      return {
        srcDoc,
        removedTags: Array.from(counters.removedTags),
        removedExternalRefs: counters.externalRefs,
        safe: true,
      }
    }
    // Preserve `<style>` tags moved into `<head>` by DOMParser when input is a full HTML document
    const headStyles = Array.from(doc.head.querySelectorAll('style'))
      .map((el) => el.outerHTML)
      .join('')
    const srcDoc = `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="${ARTIFACT_CSP}">${STATIC_BASE_STYLE}${headStyles}</head><body>${doc.body.innerHTML}</body></html>`
    return {
      srcDoc,
      removedTags: Array.from(counters.removedTags),
      removedExternalRefs: counters.externalRefs,
      safe: true,
    }
  } catch {
    return {
      srcDoc: '',
      removedTags: [],
      removedExternalRefs: 0,
      safe: false,
    }
  }
}

export function createArtifactSrcDoc(content: string): string {
  return sanitizeArtifact(content).srcDoc
}

export function escapeArtifactText(content: string): string {
  return content.replace(/[&<>"']/g, (character) => {
    switch (character) {
      case '&': return '&amp;'
      case '<': return '&lt;'
      case '>': return '&gt;'
      case '"': return '&quot;'
      default: return '&#39;'
    }
  })
}
