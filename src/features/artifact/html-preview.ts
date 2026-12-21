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
import { useEffect, useState } from 'react'
import { api } from '@/lib/backend'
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

/**
 * Registers `html` with the in-memory preview registry and returns the URL to embed.
 * The document is released when the html changes or the component unmounts.
 */
export function useHtmlPreview(html: string): HtmlPreviewState {
  const desktop = isTauriDesktop()
  const [state, setState] = useState<HtmlPreviewState>({
    src: null,
    srcDoc: desktop ? null : html,
    error: null,
    ready: !desktop,
  })

  useEffect(() => {
    if (!desktop) {
      setState({ src: null, srcDoc: html, error: null, ready: true })
      return
    }
    let cancelled = false
    let registeredId: string | null = null
    setState({ src: null, srcDoc: null, error: null, ready: false })
    void api
      .artifactPreviewRegister(html)
      .then((registration) => {
        registeredId = registration.id
        if (cancelled) {
          void api.artifactPreviewRelease(registration.id).catch(() => {})
          return
        }
        setState({ src: registration.url, srcDoc: null, error: null, ready: true })
      })
      .catch((error: unknown) => {
        if (cancelled) return
        setState({ src: null, srcDoc: null, error: previewErrorMessage(error), ready: true })
      })
    return () => {
      cancelled = true
      if (registeredId) void api.artifactPreviewRelease(registeredId).catch(() => {})
    }
  }, [desktop, html])

  return state
}

/** Inserts preview-only CSS (theme variables) without rewriting anything else. */
export function injectPreviewStyle(html: string, css: string): string {
  const closingHead = /<\/head\s*>/i.exec(html)
  if (closingHead) {
    return `${html.slice(0, closingHead.index)}${css}${html.slice(closingHead.index)}`
  }
  return `${css}${html}`
}
