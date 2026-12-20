/**
 * Shared state and geometry classes for MuseCanvas desktop controls.
 * All visual values reference semantic tokens defined in `src/styles/globals.css`.
 */

/** Text-only group heading in Settings / sidebars. Never pair with an icon. */
export const SECTION_LABEL_CLASS = 'text-overline text-muted-foreground select-none'

/** Unified tonal row base for navigation items, conversations, agents, MCP servers, and providers. */
export const NAV_ITEM_BASE =
  'group relative flex w-full min-w-0 items-center gap-2 rounded-control px-2.5 text-left text-sm motion-press'

export const NAV_ITEM_SELECTED =
  'bg-selected-surface font-semibold text-foreground shadow-soft ring-1 ring-border/60'

export const NAV_ITEM_IDLE = 'text-muted-foreground hover:bg-tonal-hover/70 hover:text-foreground active:bg-tonal-active'

/** Trigger variants for the unified Select / dropdown primitive. */
export const SELECT_TRIGGER_FIELD =
  'flex h-(--control-sm) w-full min-w-0 items-center justify-between gap-2 rounded-control border border-border/90 bg-tonal/65 px-3 text-left text-sm text-foreground motion-press hover:bg-tonal hover:border-border-control/50 active:bg-tonal-active aria-expanded:bg-tonal aria-expanded:border-border-control/60'

export const SELECT_TRIGGER_COMPACT =
  'inline-flex h-(--control-xs) max-w-full min-w-0 items-center justify-between gap-1.5 rounded-control border border-border/90 bg-tonal/65 px-2.5 text-left text-xs font-medium text-foreground motion-press hover:bg-tonal hover:border-border-control/50 active:bg-tonal-active aria-expanded:bg-tonal aria-expanded:border-border-control/60'

export const SELECT_TRIGGER_GHOST =
  'inline-flex h-(--control-xs) max-w-full min-w-0 items-center justify-between gap-1.5 overflow-hidden rounded-control border border-transparent bg-transparent px-2 text-left text-xs font-medium text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground active:bg-tonal-active aria-expanded:bg-tonal-selected aria-expanded:text-foreground'

/** Dropdown / menu option row. Virtual keyboard focus is intentionally distinct from selected fill/check. */
export const MENU_OPTION_BASE =
  'flex w-full min-w-0 items-center gap-2 rounded-control px-2.5 py-1.5 text-left text-sm motion-press outline-none focus-visible:outline-none'

export const MENU_OPTION_SELECTED = 'bg-tonal-selected font-medium text-foreground'

export const MENU_OPTION_IDLE = 'text-foreground'

export const MENU_OPTION_FOCUSED = 'bg-tonal-hover'

/** Standard floating menu surface. */
export const FLOATING_MENU_PANEL =
  'rounded-panel border border-border bg-surface p-1 shadow-popover outline-none'

/** Flat preference row divider layout for Settings pages. */
export const PREFERENCE_ROW_CLASS =
  'flex flex-wrap items-center justify-between gap-3 border-b border-border py-2.5 min-h-(--control-lg) last:border-b-0'
