/**
 * Local synthetic HTML/SVG fixtures for specs/001-preview-recovery.
 * Zero credentials, zero live external hosts (uses `.invalid` for blocked-resource samples).
 */

export interface SvgFitSample {
  id: 'landscape' | 'portrait' | 'viewBoxOnly'
  title: string
  expectedWidth: number
  expectedHeight: number
  svg: string
}

export const SVG_SAMPLE_LANDSCAPE: SvgFitSample = {
  id: 'landscape',
  title: '横版 1600×800 四角与圆形样本',
  expectedWidth: 1600,
  expectedHeight: 800,
  svg: [
    '<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="800" viewBox="0 0 1600 800">',
    '  <rect x="0" y="0" width="1600" height="800" fill="#f7f7f5" stroke="#111111" stroke-width="8" />',
    '  <rect data-corner="tl" x="16" y="16" width="48" height="48" fill="#d9480f" />',
    '  <rect data-corner="tr" x="1536" y="16" width="48" height="48" fill="#1864ab" />',
    '  <rect data-corner="bl" x="16" y="736" width="48" height="48" fill="#2b8a3e" />',
    '  <rect data-corner="br" x="1536" y="736" width="48" height="48" fill="#862e9c" />',
    '  <circle data-marker="center" cx="800" cy="400" r="220" fill="none" stroke="#111111" stroke-width="10" />',
    '</svg>',
  ].join('\n'),
}

export const SVG_SAMPLE_PORTRAIT: SvgFitSample = {
  id: 'portrait',
  title: '竖版 800×1600 四角与圆形样本',
  expectedWidth: 800,
  expectedHeight: 1600,
  svg: [
    '<svg xmlns="http://www.w3.org/2000/svg" width="800" height="1600" viewBox="0 0 800 1600">',
    '  <rect x="0" y="0" width="800" height="1600" fill="#f7f7f5" stroke="#111111" stroke-width="8" />',
    '  <rect data-corner="tl" x="16" y="16" width="48" height="48" fill="#d9480f" />',
    '  <rect data-corner="tr" x="736" y="16" width="48" height="48" fill="#1864ab" />',
    '  <rect data-corner="bl" x="16" y="1536" width="48" height="48" fill="#2b8a3e" />',
    '  <rect data-corner="br" x="736" y="1536" width="48" height="48" fill="#862e9c" />',
    '  <circle data-marker="center" cx="400" cy="800" r="220" fill="none" stroke="#111111" stroke-width="10" />',
    '</svg>',
  ].join('\n'),
}

export const SVG_SAMPLE_VIEWBOX_ONLY: SvgFitSample = {
  id: 'viewBoxOnly',
  title: '仅 viewBox="-10 -20 1200 900" 四角与圆形样本',
  expectedWidth: 1200,
  expectedHeight: 900,
  svg: [
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="-10 -20 1200 900">',
    '  <rect x="-10" y="-20" width="1200" height="900" fill="#f7f7f5" stroke="#111111" stroke-width="8" />',
    '  <rect data-corner="tl" x="6" y="-4" width="48" height="48" fill="#d9480f" />',
    '  <rect data-corner="tr" x="1126" y="-4" width="48" height="48" fill="#1864ab" />',
    '  <rect data-corner="bl" x="6" y="816" width="48" height="48" fill="#2b8a3e" />',
    '  <rect data-corner="br" x="1126" y="816" width="48" height="48" fill="#862e9c" />',
    '  <circle data-marker="center" cx="590" cy="430" r="220" fill="none" stroke="#111111" stroke-width="10" />',
    '</svg>',
  ].join('\n'),
}

export const SVG_PANEL_SIZES = {
  narrow: { width: 360, height: 560 },
  wide: { width: 900, height: 560 },
} as const

export interface BCaseDefinition {
  id: 'B01' | 'B02' | 'B03' | 'B04' | 'B05' | 'B06'
  sample: SvgFitSample
  panel: 'narrow' | 'wide'
  containerWidth: number
  containerHeight: number
}

export const B01_TO_B06_CASES: readonly BCaseDefinition[] = [
  { id: 'B01', sample: SVG_SAMPLE_LANDSCAPE, panel: 'narrow', containerWidth: SVG_PANEL_SIZES.narrow.width, containerHeight: SVG_PANEL_SIZES.narrow.height },
  { id: 'B02', sample: SVG_SAMPLE_LANDSCAPE, panel: 'wide', containerWidth: SVG_PANEL_SIZES.wide.width, containerHeight: SVG_PANEL_SIZES.wide.height },
  { id: 'B03', sample: SVG_SAMPLE_PORTRAIT, panel: 'narrow', containerWidth: SVG_PANEL_SIZES.narrow.width, containerHeight: SVG_PANEL_SIZES.narrow.height },
  { id: 'B04', sample: SVG_SAMPLE_PORTRAIT, panel: 'wide', containerWidth: SVG_PANEL_SIZES.wide.width, containerHeight: SVG_PANEL_SIZES.wide.height },
  { id: 'B05', sample: SVG_SAMPLE_VIEWBOX_ONLY, panel: 'narrow', containerWidth: SVG_PANEL_SIZES.narrow.width, containerHeight: SVG_PANEL_SIZES.narrow.height },
  { id: 'B06', sample: SVG_SAMPLE_VIEWBOX_ONLY, panel: 'wide', containerWidth: SVG_PANEL_SIZES.wide.width, containerHeight: SVG_PANEL_SIZES.wide.height },
]

/** A15: Legal pure-white HTML and SVG documents that must never be flagged as blank failures. */
export const PURE_WHITE_HTML_SAMPLE =
  '<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0;width:100%;height:100%;background:#ffffff;}</style></head><body></body></html>'

export const PURE_WHITE_SVG_SAMPLE =
  '<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300" viewBox="0 0 400 300"><rect width="400" height="300" fill="#ffffff" /></svg>'

/**
 * A21: Read-only HTML isolation probe for desktop verification (`bun run app:dev`).
 * Confirms the iframe runs on the dedicated preview origin without parent DOM, storage, or IPC access.
 */
export const A21_ISOLATION_PROBE_HTML = [
  '<!doctype html><html><head><meta charset="utf-8"><title>A21 Probe</title></head>',
  '<body><pre id="out">running...</pre><script>',
  'const report = {};',
  'report.origin = location.origin;',
  'try { void window.parent.document.title; report.parentDom = "LEAK"; } catch (e) { report.parentDom = "blocked"; }',
  'try { void window.localStorage.length; report.localStorage = "LEAK"; } catch (e) { report.localStorage = "blocked"; }',
  'try { report.tauriIpc = typeof window.__TAURI_INTERNALS__ === "undefined" ? "blocked" : "LEAK"; } catch (e) { report.tauriIpc = "blocked"; }',
  'try { report.parentTauriIpc = typeof window.parent.__TAURI_INTERNALS__ === "undefined" ? "blocked" : "LEAK"; } catch (e) { report.parentTauriIpc = "blocked"; }',
  'document.getElementById("out").textContent = JSON.stringify(report, null, 2);',
  '</script></body></html>',
].join('\n')

/**
 * A22: Synthetic SVG containing scripts, event handlers, and an external `.invalid` resource.
 * Sanitization must strip active content and block external requests inside `sandbox=""`.
 */
export const A22_DANGEROUS_SVG_SAMPLE = [
  '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180" viewBox="0 0 320 180" onload="window.__svgPwned=true">',
  '  <script>window.__svgPwned = true;</script>',
  '  <rect x="0" y="0" width="320" height="180" fill="#eef2ff" />',
  '  <image href="https://blocked.invalid/pixel.png" x="10" y="10" width="20" height="20" />',
  '  <text x="160" y="96" text-anchor="middle" fill="#1e293b">safe-label</text>',
  '</svg>',
].join('\n')

/**
 * A23: Alternating v2 / v3 desktop verification plan (10 iterations per OS platform).
 */
export const A23_RAPID_SWITCH_SCRIPT = {
  iterations: 10,
  v2Html: '<!doctype html><html><body><h1 data-version="v2">Version 2</h1></body></html>',
  v3Html: '<!doctype html><html><body><h1 data-version="v3">Version 3</h1></body></html>',
  expectedStaleOverwrites: 0,
  expectedNewVersionsCreated: 0,
} as const
