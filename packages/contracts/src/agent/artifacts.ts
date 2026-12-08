interface AgentArtifactBaseDTO {
  sessionId: string
  turnId: string
  sourceItemId: string
  version: 1
  createdAt: string
}

export const AGENT_SANDBOX_FILE_MAX_BYTES = 12 * 1024
export const AGENT_SANDBOX_MARKDOWN_FILENAME_PATTERN = '^[A-Za-z0-9][A-Za-z0-9_-]{0,79}[.]md$'
const sandboxFilename = new RegExp(AGENT_SANDBOX_MARKDOWN_FILENAME_PATTERN)

/** The initial sandbox emits a bounded Markdown file, not arbitrary paths or executable HTML. */
export function isAgentSandboxMarkdownFilename(value: unknown): value is string {
  return typeof value === 'string' && !value.includes('\n') && !value.includes('\r') && sandboxFilename.test(value)
}
export function isAgentSandboxFileContent(value: unknown): value is string {
  if (typeof value !== 'string' || value.length > AGENT_SANDBOX_FILE_MAX_BYTES || !value.trim()) return false
  for (const char of value) {
    const cp = char.codePointAt(0)!
    if ((cp < 32 && cp !== 9 && cp !== 10 && cp !== 13) || cp === 127 || (cp >= 0xd800 && cp <= 0xdfff)) return false
  }
  return new TextEncoder().encode(value).byteLength <= AGENT_SANDBOX_FILE_MAX_BYTES
}

/** Immutable v1 artifacts; ID suffixes are UUIDs identifying their source item or media. */
export type AgentArtifactDTO = AgentArtifactBaseDTO & (
  | { id: `text:${string}`; kind: 'text'; content: string }
  | { id: `file:${string}`; kind: 'file'; filename: string; mimeType: 'text/markdown'; content: string }
  | {
    id: `media:${string}`
    kind: 'image' | 'video'
    assetId: string
    available: boolean
    width: number | null
    height: number | null
    durationMs: number | null
  }
)

/** Artifact and thread pages use independent opaque cursors. */
export interface AgentArtifactPageDTO { items: AgentArtifactDTO[]; nextCursor: string | null }
export interface AgentArtifactThreadsPageDTO { items: AgentArtifactThreadDTO[]; nextCursor: string | null }

export type AgentArtifactAnchor =
  | { kind: 'whole' }
  /** UTF-16 offsets: start inclusive, end exclusive; quote is the selected text. */
  | { kind: 'text'; start: number; end: number; quote: string }
  /** Image coordinates and dimensions are normalized to [0, 1]. */
  | { kind: 'image_point'; x: number; y: number }
  | { kind: 'image_rect'; x: number; y: number; width: number; height: number }
  | { kind: 'video'; timeMs: number }

/** Private annotations are separate from model context. */
export interface AgentArtifactThreadDTO {
  id: string
  artifactId: AgentArtifactDTO['id']
  version: 1
  anchor: AgentArtifactAnchor
  resolved: boolean
  resolvedAt: string | null
  messages: { id: string; body: string; createdAt: string }[]
  createdAt: string
}

export interface CreateAgentArtifactThreadRequest {
  clientRequestId: string
  version: 1
  anchor: AgentArtifactAnchor
  body: string
}
export interface CreateAgentArtifactReplyRequest { clientRequestId: string; body: string }
export interface ResolveAgentArtifactThreadRequest { resolved: boolean }
