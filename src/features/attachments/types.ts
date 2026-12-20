import type {
  AssetKind,
  AssetParseStatus,
  AssetPreview,
  AssetRecord,
  AssetReferenceImpact,
  AssetSendPreview,
  AssetSliceSelector,
  CapabilityState,
  ProjectAssetBinding,
} from '@/lib/contract'

export type {
  AssetKind,
  AssetParseStatus,
  AssetPreview,
  AssetRecord,
  AssetReferenceImpact,
  AssetSendPreview,
  AssetSliceSelector,
  ProjectAssetBinding,
}

/** UI-side staged attachment attached to a composer draft (visibility != sendability). */
export interface StagedAttachment {
  /** Local staging ID (matches `jobId` while parsing). */
  localId: string
  asset: AssetRecord | null
  fileName: string
  sizeBytes: number
  kindHint: AssetKind
  status: 'parsing' | 'ready' | 'unsupported' | 'error' | 'cancelled'
  error: string | null
  preview: AssetPreview | null
  warnings: string[]
  /** Explicitly selected slice; ONLY this slice enters the model send payload. */
  selectedSlice: AssetSliceSelector | null
  /** Whether user explicitly toggled this attachment to be included when sending. */
  selectedForSend: boolean
}

/** Immutable citation snapshot exported for messages & artifact versions. */
export interface AttachmentCitationRef {
  sourceId: string
  assetId: string
  sha256: string
  originalName: string
  sourceKind: 'attachmentPage' | 'tableRow'
  snippetBasis: 'attachmentExcerpt' | 'tableRow'
  locator: AssetSliceSelector & {
    sheetIndex?: number | null
    width?: number | null
    height?: number | null
  }
  snippet: string
  localLabel: string
  warnings: string[]
}

export interface TargetModelSummary {
  modelId: string
  displayName: string
  visionState: CapabilityState
  authMode: 'api-key' | 'codex-oauth'
}
