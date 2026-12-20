export {
  ACCEPTED_INPUT_EXTENSIONS,
  ALLOWED_EXTENSIONS,
  BLOCKED_MACRO_EXTENSIONS,
  MAX_BATCH_BYTES,
  MAX_BATCH_ITEMS,
  MAX_ITEM_BYTES,
  defaultSliceForKind,
  filterContextSelectedProjectAssets,
  formatAssetKindLabel,
  formatAttachmentCitationBadge,
  formatBytes,
  formatSliceSummary,
  inferAssetKindHint,
  queryContainsAttachmentExcerpt,
  selectSendableAttachments,
  validateAttachmentBatch,
  validateSliceRange,
  visionGateMessage,
} from './attachment-helpers'
export type { FileBatchCandidate, FileBatchRejection, FileBatchValidation } from './attachment-helpers'

export {
  AttachmentDropzone,
  AttachmentPickerButton,
  StagedAttachmentStrip,
} from './attachment-picker'
export type {
  AttachmentDropzoneProps,
  AttachmentPickerButtonProps,
  StagedAttachmentStripProps,
} from './attachment-picker'

export { AttachmentPreviewModal } from './attachment-preview-modal'
export type { AttachmentPreviewModalProps } from './attachment-preview-modal'

export { ProjectAssetList } from './project-asset-list'
export type { ProjectAssetListProps } from './project-asset-list'

export { ConversationAssetPicker } from './conversation-asset-picker'
export type { ConversationAssetPickerProps } from './conversation-asset-picker'

export type { ConversationAssetItem } from '@/lib/contract'

export type {
  AssetKind,
  AssetParseStatus,
  AssetPreview,
  AssetRecord,
  AssetReferenceImpact,
  AssetSendPreview,
  AssetSliceSelector,
  AttachmentCitationRef,
  ProjectAssetBinding,
  StagedAttachment,
  TargetModelSummary,
} from './types'
