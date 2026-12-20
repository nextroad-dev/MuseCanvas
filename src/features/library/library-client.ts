import { api } from '@/lib/backend'
import type {
  ArtifactCopyResult,
  LibraryListQuery,
  LibraryListResult,
  LocalSearchCapability,
  LocalSearchQuery,
  LocalSearchRebuildResult,
  LocalSearchResult,
} from '@/lib/contract'

/** Typed client interface for local search & Artifact library operations (`commands/library.rs`). */
export interface LibraryClient {
  searchCapability: () => Promise<LocalSearchCapability>
  search: (query: LocalSearchQuery) => Promise<LocalSearchResult>
  searchCancel: (searchId: string) => Promise<boolean>
  searchRebuild: (searchId?: string | null) => Promise<LocalSearchRebuildResult>
  listArtifacts: (query: LibraryListQuery) => Promise<LibraryListResult>
  copyArtifact: (
    sourceArtifactId: string,
    sourceVersionId: string | null,
    targetConversationId: string,
  ) => Promise<ArtifactCopyResult>
}

export const defaultLibraryClient: LibraryClient = {
  searchCapability: () => api.librarySearchCapability(),
  search: (query) => api.librarySearch(query),
  searchCancel: (searchId) => api.librarySearchCancel(searchId),
  searchRebuild: (searchId = null) => api.librarySearchRebuild(searchId),
  listArtifacts: (query) => api.libraryListArtifacts(query),
  copyArtifact: (sourceArtifactId, sourceVersionId, targetConversationId) =>
    api.libraryCopyArtifact(
      sourceArtifactId,
      sourceVersionId,
      targetConversationId,
    ),
}
