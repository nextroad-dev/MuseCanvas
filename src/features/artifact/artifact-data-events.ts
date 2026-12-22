/**
 * Lightweight in-app pub/sub for artifact data changes shared between panes.
 * Used so mounted chart renderers refetch their sheet data binding when a source
 * sheet is edited/re-bound, and secondary panes can reload updated artifacts.
 */
export interface ArtifactDataChangedDetail {
  kind: 'datasetUpdated' | 'artifactUpdated'
  conversationId?: string
  /** Sheet artifact whose dataset changed. */
  datasetArtifactId?: string
  /** Artifact whose content/version changed (e.g. chart after bind/recompute). */
  artifactId?: string
}

type ArtifactDataChangedListener = (detail: ArtifactDataChangedDetail) => void

const listeners = new Set<ArtifactDataChangedListener>()

export function notifyArtifactDataChanged(detail: ArtifactDataChangedDetail): void {
  for (const listener of [...listeners]) {
    try {
      listener(detail)
    } catch {
      /* listener failures must never break the editing flow */
    }
  }
}

export function subscribeArtifactDataChanged(listener: ArtifactDataChangedListener): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
