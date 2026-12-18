export type ArtifactType = 'markdown' | 'code' | 'html' | 'svg' | 'chart'

export interface Artifact {
  id: string
  type: ArtifactType
  title: string
  language?: string
  content: string
}

export interface Message {
  id: string
  role: 'user' | 'assistant'
  content: string
  /** Artifacts this message created or updated. */
  artifactIds?: string[]
}

export interface Conversation {
  id: string
  title: string
  messages: Message[]
  artifacts: Artifact[]
}
