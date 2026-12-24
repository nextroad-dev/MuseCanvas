export type ArtifactType = 'markdown' | 'code' | 'html' | 'svg' | 'chart' | 'webapp'

/** UI shape of an artifact (backend model lands in M2). */
export interface Artifact {
  id: string
  type: ArtifactType
  title: string
  language?: string
  content: string
}
