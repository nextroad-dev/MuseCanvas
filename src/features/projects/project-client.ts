import { api } from '@/lib/backend'
import type {
  AssetSliceSelector,
  Conversation,
  Project,
  ProjectAssetBinding,
  ProjectDeleteImpact,
  ProjectDeleteResult,
  ProjectDetail,
  ProjectInstructionRevision,
  ProjectStyleOverride,
  ProjectSummary,
} from '@/lib/contract'

/** Typed client interface for project-space operations (matches `commands/project.rs`). */
export interface ProjectClient {
  list: (includeArchived?: boolean) => Promise<ProjectSummary[]>
  get: (projectId: string) => Promise<ProjectDetail>
  create: (
    name: string,
    description?: string | null,
    initialInstructions?: string | null,
    icon?: string | null,
  ) => Promise<Project>
  updateIcon: (projectId: string, icon: string) => Promise<Project>
  rename: (projectId: string, name: string) => Promise<Project>
  updateDescription: (projectId: string, description: string) => Promise<Project>
  setArchived: (projectId: string, archived: boolean) => Promise<Project>
  updateStyleOverride: (
    projectId: string,
    styleOverride: ProjectStyleOverride | null,
  ) => Promise<Project>
  deleteImpact: (projectId: string) => Promise<ProjectDeleteImpact>
  remove: (projectId: string) => Promise<ProjectDeleteResult>
  updateInstructions: (projectId: string, content: string) => Promise<ProjectInstructionRevision>
  listInstructionRevisions: (projectId: string) => Promise<ProjectInstructionRevision[]>
  moveConversation: (conversationId: string, projectId: string | null) => Promise<Conversation>
  listAssets: (projectId: string) => Promise<ProjectAssetBinding[]>
  attachAsset: (
    projectId: string,
    assetId: string,
    displayName?: string | null,
    selectedSlice?: AssetSliceSelector | null,
    selectedForContext?: boolean,
  ) => Promise<ProjectAssetBinding>
  detachAsset: (projectId: string, assetId: string) => Promise<number>
  setAssetSelected: (
    projectId: string,
    assetId: string,
    selectedForContext: boolean,
    selectedSlice?: AssetSliceSelector | null,
  ) => Promise<ProjectAssetBinding>
}

export const defaultProjectClient: ProjectClient = {
  list: (includeArchived = false) => api.projectList(includeArchived),
  get: (projectId) => api.projectGet(projectId),
  create: (name, description = null, initialInstructions = null, icon = null) =>
    api.projectCreate(name, description, initialInstructions, icon),
  updateIcon: (projectId, icon) => api.projectUpdateIcon(projectId, icon),
  rename: (projectId, name) => api.projectRename(projectId, name),
  updateDescription: (projectId, description) =>
    api.projectUpdateDescription(projectId, description),
  setArchived: (projectId, archived) =>
    api.projectSetArchived(projectId, archived),
  updateStyleOverride: (projectId, styleOverride) =>
    api.projectUpdateStyleOverride(projectId, styleOverride),
  deleteImpact: (projectId) => api.projectDeleteImpact(projectId),
  remove: (projectId) => api.projectDelete(projectId),
  updateInstructions: (projectId, content) =>
    api.projectUpdateInstructions(projectId, content),
  listInstructionRevisions: (projectId) =>
    api.projectListInstructionRevisions(projectId),
  moveConversation: (conversationId, projectId) =>
    api.projectMoveConversation(conversationId, projectId),
  listAssets: (projectId) => api.projectListAssets(projectId),
  attachAsset: (
    projectId,
    assetId,
    displayName = null,
    selectedSlice = null,
    selectedForContext = false,
  ) =>
    api.projectAttachAsset(
      projectId,
      assetId,
      displayName,
      selectedSlice,
      selectedForContext,
    ),
  detachAsset: (projectId, assetId) =>
    api.projectDetachAsset(projectId, assetId),
  setAssetSelected: (projectId, assetId, selectedForContext, selectedSlice = null) =>
    api.projectSetAssetSelected(
      projectId,
      assetId,
      selectedForContext,
      selectedSlice,
    ),
}

/** Short deterministic identifier to distinguish duplicate-name projects cleanly. */
export function shortProjectId(id: string): string {
  const clean = id.replace(/-/g, '')
  return clean.slice(-6) || id.slice(0, 6)
}
