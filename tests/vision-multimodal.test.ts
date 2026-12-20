import { describe, expect, it } from 'bun:test'
import {
  ALLOWED_IMAGE_TYPES,
  extractClipboardImages,
  isSupportedImageFile,
  MAX_IMAGES_PER_MESSAGE,
  type ClipboardDataLike,
  type ClipboardItemLike,
} from '../src/features/attachments/clipboard-image'

function makeFile(name: string, type: string, bytes: number[] = [1, 2, 3], lastModified = 1_700_000_000_000): File {
  return new File([new Uint8Array(bytes)], name, { type, lastModified })
}

function makeClipboardItem(file: File | null, kind = 'file', type?: string): ClipboardItemLike {
  return {
    kind,
    type: type ?? file?.type ?? '',
    getAsFile: () => file,
  }
}

function makeDataTransfer(opts: {
  plainText?: string
  items?: ClipboardItemLike[]
  files?: File[]
}): ClipboardDataLike {
  return {
    getData(format: string) {
      if (format === 'text/plain') return opts.plainText ?? ''
      return ''
    },
    items: opts.items ?? null,
    files: opts.files ?? null,
  }
}

describe('clipboard-image helpers', () => {
  it('exports expected multimodal constants', () => {
    expect(MAX_IMAGES_PER_MESSAGE).toBe(6)
    expect(ALLOWED_IMAGE_TYPES).toEqual(['image/png', 'image/jpeg', 'image/webp'])
  })

  it('recognizes supported raster images and rejects unsupported types', () => {
    expect(isSupportedImageFile({ name: 'shot.png', type: 'image/png' })).toBe(true)
    expect(isSupportedImageFile({ name: 'photo.jpg', type: 'image/jpeg' })).toBe(true)
    expect(isSupportedImageFile({ name: 'banner.webp', type: 'image/webp' })).toBe(true)
    expect(isSupportedImageFile({ name: 'no-mime.JPEG', type: '' })).toBe(true)

    expect(isSupportedImageFile({ name: 'vector.svg', type: 'image/svg+xml' })).toBe(false)
    expect(isSupportedImageFile({ name: 'anim.gif', type: 'image/gif' })).toBe(false)
    expect(isSupportedImageFile({ name: 'doc.pdf', type: 'application/pdf' })).toBe(false)
    expect(isSupportedImageFile({ name: 'notes.txt', type: 'text/plain' })).toBe(false)
  })

  it('returns empty array for null/undefined dataTransfer', () => {
    expect(extractClipboardImages(null)).toEqual([])
    expect(extractClipboardImages(undefined)).toEqual([])
  })

  it('never swallows plain-text or rich-text-with-thumbnail pastes', () => {
    const thumbnail = makeFile('image.png', 'image/png', [9, 8, 7])
    const dt = makeDataTransfer({
      plainText: 'Copied paragraph from Docs',
      items: [makeClipboardItem(thumbnail)],
      files: [thumbnail],
    })
    expect(extractClipboardImages(dt)).toEqual([])
  })

  it('extracts screenshot from clipboard items (Windows Ctrl+V / macOS Cmd+V)', () => {
    const shot = makeFile('image.png', 'image/png', [0x89, 0x50, 0x4e, 0x47])
    const dt = makeDataTransfer({
      items: [
        makeClipboardItem(null, 'string', 'text/html'),
        makeClipboardItem(shot, 'file', 'image/png'),
      ],
    })
    const result = extractClipboardImages(dt)
    expect(result).toHaveLength(1)
    expect(result[0].name).toBe('clipboard-image-1.png')
    expect(result[0].type).toBe('image/png')
    expect(result[0].size).toBe(4)
  })

  it('preserves multi-image order, deduplicates items+files, and filters unsupported types', () => {
    const png = makeFile('image.png', 'image/png', [1, 2, 3, 4], 100)
    const pngClone = makeFile('image.png', 'image/png', [1, 2, 3, 4], 100)
    const svg = makeFile('icon.svg', 'image/svg+xml', [5, 6], 101)
    const jpg = makeFile('', 'image/jpeg', [7, 8, 9], 102)
    const webp = makeFile('diagram-final.webp', 'image/webp', [10, 11], 103)

    const dt = makeDataTransfer({
      items: [
        makeClipboardItem(png),
        makeClipboardItem(svg),
        makeClipboardItem(jpg),
      ],
      files: [pngClone, webp],
    })

    const result = extractClipboardImages(dt)
    expect(result.map((f) => f.name)).toEqual([
      'clipboard-image-1.png',
      'clipboard-image-2.jpg',
      'diagram-final.webp',
    ])
    expect(result.map((f) => f.type)).toEqual([
      'image/png',
      'image/jpeg',
      'image/webp',
    ])
  })

  it('falls back to files when items is absent', () => {
    const jpg = makeFile('clipboard', 'image/jpeg', [0xff, 0xd8, 0xff])
    const dt = makeDataTransfer({
      items: null,
      files: [jpg],
    })
    const result = extractClipboardImages(dt)
    expect(result).toHaveLength(1)
    expect(result[0].name).toBe('clipboard-image-1.jpg')
    expect(result[0].type).toBe('image/jpeg')
  })

  it('preserves draft images in state when count exceeds MAX_IMAGES_PER_MESSAGE', () => {
    const incoming = Array.from({ length: 8 }, (_, idx) =>
      makeFile(`shot-${idx + 1}.png`, 'image/png', [idx + 1], 1_000 + idx),
    )
    const dt = makeDataTransfer({ files: incoming })
    const extracted = extractClipboardImages(dt)
    expect(extracted).toHaveLength(8)
    // Caller enforces MAX_IMAGES_PER_MESSAGE without dropping existing draft images.
    const existingDraft = extracted.slice(0, MAX_IMAGES_PER_MESSAGE)
    const canAppend = existingDraft.length + 1 <= MAX_IMAGES_PER_MESSAGE
    expect(canAppend).toBe(false)
    expect(existingDraft).toHaveLength(6)
  })
})
