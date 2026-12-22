export type ViewMode = 'normal' | 'focus' | 'fullscreen'

export type EscapeLayer = 'none' | 'artifact-panel' | 'fullscreen' | 'focus'

export interface EscapeLayerInput {
  /** True when an inner control already consumed the Escape key. */
  defaultPrevented: boolean
  /** A modal/dialog currently owns Escape (role=dialog/alertdialog, command palette, menus). */
  dialogOpen: boolean
  /** The artifact panel is expanded to fill the workspace (innermost app layer). */
  artifactPanelExpanded: boolean
  viewMode: ViewMode
  focusMode: boolean
}

export interface EscapeLayerTransition {
  layer: EscapeLayer
  /** Whether App's shortcut listener should call preventDefault and update mode state. */
  handledByApp: boolean
  nextViewMode: ViewMode
  nextFocusMode: boolean
}

/**
 * Resolves exactly one layer per Escape press, innermost first:
 * dialogs/menus -> expanded artifact panel -> fullscreen -> focus mode.
 */
export function resolveEscapeLayer(input: EscapeLayerInput): EscapeLayer {
  if (input.defaultPrevented || input.dialogOpen) return 'none'
  if (input.artifactPanelExpanded) return 'artifact-panel'
  if (input.viewMode === 'fullscreen') return 'fullscreen'
  if (input.focusMode) return 'focus'
  return 'none'
}

/**
 * Pure transition used by App's Escape handler. The expanded artifact panel
 * collapses through its own handler (`handledByApp: false`), so App must not
 * also leave fullscreen/focus on the same keypress.
 */
export function escapeLayerTransition(input: EscapeLayerInput): EscapeLayerTransition {
  const layer = resolveEscapeLayer(input)
  if (layer === 'fullscreen') {
    return {
      layer,
      handledByApp: true,
      nextViewMode: input.focusMode ? 'focus' : 'normal',
      nextFocusMode: input.focusMode,
    }
  }
  if (layer === 'focus') {
    return {
      layer,
      handledByApp: true,
      nextViewMode: 'normal',
      nextFocusMode: false,
    }
  }
  return {
    layer,
    handledByApp: false,
    nextViewMode: input.viewMode,
    nextFocusMode: input.focusMode,
  }
}
