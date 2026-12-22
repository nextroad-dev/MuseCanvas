export const FAVORITES_CHANGED_EVENT = 'muse:favorites-changed'
export const FAVORITES_STORAGE_KEY = 'muse-favorites-rev'

export interface FavoritesChangedDetail {
  conversationId?: string | null
  messageId?: string
  favorite?: boolean
}

type FavoriteMessageLike = { conversationId: string }

/** Builds the deduplicated conversation-id set used by favorite-only smart filters. */
export function collectFavoriteConversationIds(
  favorites: readonly FavoriteMessageLike[],
): Set<string> {
  const ids = new Set<string>()
  for (const message of favorites) {
    if (typeof message.conversationId === 'string' && message.conversationId.length > 0) {
      ids.add(message.conversationId)
    }
  }
  return ids
}

/**
 * Keeps only the latest favorites lookup in flight so rapid favorite toggles
 * cannot let an older response overwrite a newer one.
 */
export function createFavoritesRefreshGate() {
  let generation = 0
  return {
    begin(): number {
      generation += 1
      return generation
    },
    isCurrent(ticket: number): boolean {
      return ticket === generation
    },
  }
}

/**
 * Runs one favorites lookup and applies its result only if no newer refresh has
 * started since; stale/failed responses leave the current set untouched.
 */
export async function runFavoritesRefresh(options: {
  gate: ReturnType<typeof createFavoritesRefreshGate>
  listFavorites: () => Promise<readonly FavoriteMessageLike[]>
  apply: (ids: Set<string>) => void
}): Promise<boolean> {
  const ticket = options.gate.begin()
  try {
    const favorites = await options.listFavorites()
    if (!options.gate.isCurrent(ticket)) return false
    options.apply(collectFavoriteConversationIds(favorites))
    return true
  } catch {
    return false
  }
}

/** Dispatches an in-window refresh signal and mirrors it to other windows. */
export function notifyFavoritesChanged(detail?: FavoritesChangedDetail): void {
  if (typeof window === 'undefined') return
  window.dispatchEvent(new CustomEvent<FavoritesChangedDetail | undefined>(FAVORITES_CHANGED_EVENT, { detail }))
  try {
    window.localStorage?.setItem(FAVORITES_STORAGE_KEY, String(Date.now()))
  } catch {
    // Storage can be unavailable (private mode / tests); the in-window event still fired.
  }
}

/** Subscribes to favorite mutations from any pane, including other windows. */
export function subscribeFavoritesChanged(
  listener: (detail?: FavoritesChangedDetail) => void,
): () => void {
  if (typeof window === 'undefined') return () => {}
  const onCustom = (event: Event) => {
    listener((event as CustomEvent<FavoritesChangedDetail | undefined>).detail)
  }
  const onStorage = (event: StorageEvent) => {
    if (event.key === FAVORITES_STORAGE_KEY) listener(undefined)
  }
  window.addEventListener(FAVORITES_CHANGED_EVENT, onCustom)
  window.addEventListener('storage', onStorage)
  return () => {
    window.removeEventListener(FAVORITES_CHANGED_EVENT, onCustom)
    window.removeEventListener('storage', onStorage)
  }
}
