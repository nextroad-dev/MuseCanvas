/**
 * Pure, testable helpers for extracting supported raster images from clipboard
 * paste events (Windows Ctrl+V and macOS Cmd+V).
 *
 * Plain-text and rich-text-with-thumbnail pastes are NEVER swallowed: if
 * `getData('text/plain')` returns non-empty text, `extractClipboardImages`
 * returns `[]` immediately.
 */

export const MAX_IMAGES_PER_MESSAGE = 6

export const ALLOWED_IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/webp'] as const

const ALLOWED_IMAGE_TYPE_SET: ReadonlySet<string> = new Set(ALLOWED_IMAGE_TYPES)

const ALLOWED_IMAGE_EXTENSIONS = /\.(png|jpe?g|webp)$/i

const GENERIC_FILENAMES = new Set([
  '',
  'image',
  'image.png',
  'image.jpg',
  'image.jpeg',
  'image.webp',
  'blob',
  'clipboard',
  'untitled',
])

export interface ClipboardItemLike {
  readonly kind: string
  readonly type: string
  getAsFile(): File | null
}

export interface ClipboardDataLike {
  getData(format: string): string
  readonly items?: ArrayLike<ClipboardItemLike> | null
  readonly files?: ArrayLike<File> | null
}

/**
 * Returns true if the file is a supported raster image (PNG, JPEG, or WebP)
 * based on MIME type or filename extension. SVG/GIF/BMP and arbitrary files
 * return false.
 */
export function isSupportedImageFile(file: { name?: string; type?: string }): boolean {
  const mime = (file.type ?? '').trim().toLowerCase()
  if (mime.length > 0) {
    return ALLOWED_IMAGE_TYPE_SET.has(mime)
  }
  const name = (file.name ?? '').trim()
  return name.length > 0 && ALLOWED_IMAGE_EXTENSIONS.test(name)
}

function extensionForImage(file: File): string {
  const mime = file.type.trim().toLowerCase()
  if (mime === 'image/jpeg') return 'jpg'
  if (mime === 'image/webp') return 'webp'
  if (mime === 'image/png') return 'png'
  const match = /\.(png|jpe?g|webp)$/i.exec(file.name.trim())
  if (match) {
    const ext = match[1].toLowerCase()
    return ext === 'jpeg' ? 'jpg' : ext
  }
  return 'png'
}

function normalizeImageFilename(file: File, index: number): File {
  const rawName = file.name.trim()
  if (rawName.length > 0 && !GENERIC_FILENAMES.has(rawName.toLowerCase())) {
    return file
  }
  const ext = extensionForImage(file)
  const mime = file.type.trim().toLowerCase()
  const type = ALLOWED_IMAGE_TYPE_SET.has(mime)
    ? mime
    : ext === 'jpg'
      ? 'image/jpeg'
      : ext === 'webp'
        ? 'image/webp'
        : 'image/png'
  return new File([file], `clipboard-image-${index}.${ext}`, {
    type,
    lastModified: file.lastModified,
  })
}

function fileDedupeKey(file: File): string {
  return `${file.name.trim().toLowerCase()}|${file.size}|${file.type.trim().toLowerCase()}|${file.lastModified}`
}

/**
 * Extracts supported raster image files from a clipboard `DataTransfer`-like
 * object while preserving exact order and deduplicating entries that appear in
 * both `items` and `files`.
 *
 * Returns `[]` immediately if `getData('text/plain')` contains non-empty text.
 */
export function extractClipboardImages(dataTransfer: ClipboardDataLike | null | undefined): File[] {
  if (!dataTransfer) return []

  const plainText = dataTransfer.getData('text/plain')
  if (plainText.length > 0) {
    return []
  }

  const collected: File[] = []
  const seenRefs = new Set<File>()
  const seenKeys = new Set<string>()

  const pushCandidate = (file: File | null | undefined) => {
    if (!file || !isSupportedImageFile(file)) return
    if (seenRefs.has(file)) return
    const key = fileDedupeKey(file)
    if (seenKeys.has(key)) return
    seenRefs.add(file)
    seenKeys.add(key)
    collected.push(file)
  }

  const items = dataTransfer.items
  if (items) {
    for (let i = 0; i < items.length; i += 1) {
      const item = items[i]
      if (!item || item.kind !== 'file') continue
      if (!item.type.toLowerCase().startsWith('image/')) continue
      pushCandidate(item.getAsFile())
    }
  }

  const files = dataTransfer.files
  if (files) {
    for (let i = 0; i < files.length; i += 1) {
      pushCandidate(files[i])
    }
  }

  return collected.map((file, idx) => normalizeImageFilename(file, idx + 1))
}
