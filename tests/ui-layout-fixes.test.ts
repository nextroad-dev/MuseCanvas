import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

function src(...parts: string[]): string {
  return readFileSync(join(process.cwd(), ...parts), 'utf8')
}

const exportDialog = src('src', 'features', 'artifact', 'export-dialog.tsx')
const versionCompare = src('src', 'features', 'artifact', 'version-compare-modal.tsx')
const attachmentModal = src('src', 'features', 'attachments', 'attachment-preview-modal.tsx')
const sidebar = src('src', 'features', 'sidebar', 'sidebar.tsx')
const settingsModal = src('src', 'features', 'settings', 'settings-modal.tsx')

describe('dialog dropdown layering', () => {
  it('scopes the export dialog dropdowns to the dialog panel', () => {
    expect(exportDialog).toContain("import { OverlayPortalProvider } from '@/components/ui/overlay-portal'")
    expect(exportDialog).toContain('<OverlayPortalProvider container={portalEl}>')
    expect(exportDialog).toContain('<div ref={setPortalEl} />')
  })

  it('scopes dropdowns in the other dialogs that embed a Select', () => {
    expect(versionCompare).toContain('<OverlayPortalProvider container={portalEl}>')
    expect(versionCompare).toContain('<div ref={setPortalEl} />')
    expect(attachmentModal).toContain('<OverlayPortalProvider container={portalEl}>')
    expect(attachmentModal).toContain('<div ref={setPortalEl} />')
  })
})

describe('sidebar new conversation button', () => {
  it('uses the design-system primary button when expanded', () => {
    expect(sidebar).toContain("buttonClass('primary', 'sm'),")
    expect(sidebar).toContain("'w-full justify-between px-3 shadow-soft'")
    expect(sidebar).not.toContain('border border-border bg-surface px-3 text-sm font-medium text-foreground')
  })

  it('uses the primary square button for the collapsed icon button', () => {
    expect(sidebar).toContain("cn(buttonClass('primary', 'sm'), 'px-0', controlSquare.sm)")
  })

  it('keeps the shortcut hint styled with the shared kbd-hint token', () => {
    expect(sidebar).toContain('<kbd className="kbd-hint">Ctrl+N</kbd>')
    expect(sidebar).not.toContain('<span className="font-mono text-xs text-muted-foreground">Ctrl+N</span>')
  })
})

describe('settings modal layout', () => {
  it('gives the dialog balanced size and outer margin', () => {
    expect(settingsModal).toContain('h-[min(560px,82vh)] w-[min(820px,90vw)]')
    expect(settingsModal).not.toContain('h-[min(700px,calc(100vh-64px))]')
  })

  it('aligns the nav title with the page header and uses roomier nav rows', () => {
    expect(settingsModal).toContain('className="flex h-(--layout-header) shrink-0 items-center border-b border-border px-5"')
    expect(settingsModal).toContain('className="flex flex-1 flex-col gap-1 p-3"')
    expect(settingsModal).toContain('size="md"')
  })

  it('aligns header and content padding and opens up section spacing', () => {
    expect(settingsModal).toContain('border-b border-border/70 bg-surface/60 px-6')
    expect(settingsModal).toContain('overflow-x-hidden overflow-y-auto px-6 py-6')
    expect(settingsModal).toContain("cn('flex grow shrink-0 flex-col gap-6', isCenteredEmpty ? 'pb-0' : 'pb-8')")
  })
})
