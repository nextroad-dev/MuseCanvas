/**
 * HTML Artifact preview channel.
 *
 * Preview documents are served from the app's own `musecanvas-artifact` protocol, so the
 * iframe gets a dedicated origin and its own Content-Security-Policy (scripts and external
 * https resources are allowed on purpose) instead of inheriting the main window policy.
 * The backend returns the preview URL because that origin is platform specific
 * (`http://musecanvas-artifact.localhost/<id>` on Windows, `<scheme>://localhost/<id>` elsewhere).
 *
 * The iframe must use `sandbox="allow-scripts"` **without** `allow-same-origin`, so preview
 * scripts can never read the app DOM, storage or IPC.
 */
import { sanitizeArtifact } from './sanitize'
import { useEffect, useState } from 'react'
import { api } from '@/lib/backend'
import { useStore } from '@/state/store'
import { isTauriDesktop } from '@/lib/desktop'

/** Sandbox attribute for HTML previews: scripts run, same-origin access never. */
export const HTML_PREVIEW_SANDBOX = 'allow-scripts'

export interface HtmlPreviewState {
  /** Preview URL served by the custom protocol (desktop only). */
  src: string | null
  /** Inline document used only when the custom protocol is unavailable (plain browser). */
  srcDoc: string | null
  error: string | null
  ready: boolean
}

function previewErrorMessage(error: unknown): string {
  if (error && typeof error === 'object' && 'message' in error) {
    const message = (error as { message?: unknown }).message
    if (typeof message === 'string' && message.trim().length > 0) return message
  }
  return 'HTML 预览不可用。'
}

export const HTML_OFFLINE_CSP = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"

/** The first policy is active before any untrusted HTML token is parsed. */
export function restrictPreviewNetwork(html: string): string {
  return '<meta http-equiv="Content-Security-Policy" content="' + HTML_OFFLINE_CSP + '">' + sanitizeArtifact(html, 'html').srcDoc
}

/**
 * Registers `html` with the in-memory preview registry and returns the URL to embed.
 * The document is released when the html changes or the component unmounts.
 */
export function useHtmlPreview(html: string, allowNetwork = false): HtmlPreviewState {
  const blocked = useStore((state) => state.strictOffline || state.webappPreviewOfflineBlocked)
  const document = allowNetwork ? html : restrictPreviewNetwork(html)
  const desktop = isTauriDesktop()
  const requestKey = String(allowNetwork) + html
  const [state, setState] = useState<HtmlPreviewState & { requestKey: string }>({
    requestKey,
    src: null,
    srcDoc: desktop || blocked ? null : document,
    error: null,
    ready: !desktop,
  })

  useEffect(() => {
    if (blocked) {
      setState({ requestKey, src: null, srcDoc: null, error: null, ready: true })
      return
    }
    if (!desktop) {
      setState({ requestKey, src: null, srcDoc: document, error: null, ready: true })
      return
    }
    let cancelled = false
    let registeredId: string | null = null
    setState({ requestKey, src: null, srcDoc: null, error: null, ready: false })
    void api
      .artifactPreviewRegister(html, allowNetwork)
      .then((registration) => {
        registeredId = registration.id
        if (cancelled) {
          void api.artifactPreviewRelease(registration.id).catch(() => {})
          return
        }
        setState({ requestKey, src: registration.url, srcDoc: null, error: null, ready: true })
      })
      .catch((error: unknown) => {
        if (cancelled) return
        setState({ requestKey, src: null, srcDoc: null, error: previewErrorMessage(error), ready: true })
      })
    return () => {
      cancelled = true
      if (registeredId) void api.artifactPreviewRelease(registeredId).catch(() => {})
    }
  }, [desktop, html, document, allowNetwork, blocked])

  return blocked || state.requestKey !== requestKey ? { src: null, srcDoc: null, error: null, ready: blocked } : state
}

/** Inserts preview-only CSS (theme variables) without rewriting anything else. */
export function injectPreviewStyle(html: string, css: string): string {
  const closingHead = /<\/head\s*>/i.exec(html)
  if (closingHead) {
    return `${html.slice(0, closingHead.index)}${css}${html.slice(closingHead.index)}`
  }
  return `${css}${html}`
}

export interface PreviewViewportSize {
  id?: string
  label?: string
  width: number
  height: number
  rotated?: boolean
}

export const DEVICE_VIEWPORT_PRESETS: Record<'mobile' | 'tablet' | 'desktop', PreviewViewportSize> = {
  mobile: { id: 'mobile', label: '手机 390×844', width: 390, height: 844, rotated: false },
  tablet: { id: 'tablet', label: '平板 768×1024', width: 768, height: 1024, rotated: false },
  desktop: { id: 'desktop', label: '桌面 1280×800', width: 1280, height: 800, rotated: false },
}

export type PreviewPaneTheme = 'light' | 'dark' | 'system'

export interface PreviewPaneState {
  paneId: string
  width: number
  height: number
  rotated: boolean
  theme: PreviewPaneTheme
}

/** Swaps viewport width and height and toggles rotation flag without mutating input. */
export function rotateViewport(v: { width: number; height: number; rotated?: boolean }): {
  width: number
  height: number
  rotated: boolean
} {
  return {
    width: v.height,
    height: v.width,
    rotated: !v.rotated,
  }
}

/** Creates an isolated per-pane viewport & theme state that never mutates app theme. */
export function createPreviewPaneState(
  paneId: string,
  preset: 'mobile' | 'tablet' | 'desktop' = 'desktop',
  theme: PreviewPaneTheme = 'light',
): PreviewPaneState {
  const base = DEVICE_VIEWPORT_PRESETS[preset]
  return {
    paneId,
    width: base.width,
    height: base.height,
    rotated: false,
    theme,
  }
}

/** Generates preview-scoped CSS variables targeting only the preview iframe document. */
export function buildScopedThemeStyle(theme: PreviewPaneTheme, paneId?: string): string {
  if (theme === 'system') return ''
  const scheme = theme === 'dark' ? 'dark' : 'light'
  const marker = paneId ? `/* pane:${paneId} */` : ''
  return `<style data-muse-preview-theme="${scheme}">${marker}:root{color-scheme:${scheme};--preview-bg:Canvas;--preview-fg:CanvasText;}html,body{background-color:Canvas;color:CanvasText;}</style>`
}

/**
 * Resolves the iframe source for a managed preview under an independent pane theme.
 * Desktop previews register a themed copy through the preview protocol (separate origin/CSP);
 * browser previews inject scoped theme CSS into `srcDoc`. Switching the theme therefore always
 * rebuilds/reloads the iframe rather than only painting the outer wrapper.
 */
export function resolveManagedPreviewSources(input: {
  desktop: boolean
  theme: PreviewPaneTheme
  paneId: string
  rawHtml: string | null
  previewSrc: string | null
  previewSrcDoc: string | null
  themedSrc: string | null
}): { src: string | null; srcDoc: string | null } {
  const css = buildScopedThemeStyle(input.theme, input.paneId)
  if (!css) {
    return { src: input.previewSrc, srcDoc: input.previewSrcDoc }
  }
  const raw = input.rawHtml ?? input.previewSrcDoc
  if (input.desktop) {
    if (!raw) return { src: input.previewSrc, srcDoc: null }
    return { src: input.themedSrc, srcDoc: null }
  }
  if (!raw) return { src: input.previewSrc, srcDoc: input.previewSrcDoc }
  return { src: null, srcDoc: injectPreviewStyle(raw, css) }
}
