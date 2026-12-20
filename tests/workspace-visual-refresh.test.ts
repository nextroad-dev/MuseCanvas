import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const ROOT = process.cwd()

function readSrc(...segments: string[]): string {
  return readFileSync(join(ROOT, ...segments), 'utf8')
}

describe('三栏工作区视觉改版：工作区令牌与主题覆盖', () => {
  const css = readSrc('src', 'styles', 'globals.css')

  it('在默认浅色中定义独立工作区令牌，不改写全局 canvas/surface/tonal/radius-panel', () => {
    expect(css).toContain('--color-workspace-bg: #e9eae5;')
    expect(css).toContain('--color-workspace-sidebar: #f4f5f0;')
    expect(css).toContain('--color-workspace-panel: #fcfcfa;')
    expect(css).toContain('--color-workspace-composer: #ffffff;')
    expect(css).toContain('--color-workspace-session-active: #dfe8dc;')
    expect(css).toContain('--color-workspace-divider: #e2e5dd;')
    expect(css).toContain('--radius-workspace-panel: 16px;')
    expect(css).toContain('--radius-workspace-composer: 16px;')
    expect(css).toContain('--radius-workspace-session: 8px;')
    expect(css).toContain('--workspace-outer-gap: 10px;')
    expect(css).toContain('--workspace-top-gap: 8px;')
    expect(css).toContain('--workspace-pane-gap: 8px;')

    // Preserved global tokens
    expect(css).toContain('--color-canvas: #f7f7f3;')
    expect(css).toContain('--color-surface: #ffffff;')
    expect(css).toContain('--color-tonal: #efefe9;')
    expect(css).toContain('--radius-panel: 12px;')
  })

  it('覆盖默认深色及 slate/warm 浅深模式的工作区色值与窄窗外距收缩', () => {
    // Paper dark
    expect(css).toContain('--color-workspace-bg: #141613;')
    expect(css).toContain('--color-workspace-sidebar: #1b1e1a;')
    expect(css).toContain('--color-workspace-panel: #212420;')
    expect(css).toContain('--color-workspace-composer: #2b2e29;')
    expect(css).toContain('--color-workspace-session-active: #354334;')

    // Slate light & dark
    expect(css).toContain('--color-workspace-bg: #e4e9f0;')
    expect(css).toContain('--color-workspace-bg: #0b0f16;')

    // Warm light & dark
    expect(css).toContain('--color-workspace-bg: #ebe3d6;')
    expect(css).toContain('--color-workspace-bg: #120e0b;')

    // Narrow viewport outer gap tightening
    expect(css).toContain('--workspace-outer-gap: 6px;')
    expect(css).toContain('--workspace-top-gap: 6px;')

    // Root document overscroll lock & matching canvas background (prevents WebView2 top white-bar bounce)
    expect(css).toContain('overscroll-behavior: none;')
    expect(css).toContain('background-color: var(--color-workspace-bg);')
  })
})

describe('三栏工作区视觉改版：面板结构与分隔线精简', () => {
  const app = readSrc('src', 'App.tsx')
  const titlebar = readSrc('src', 'components', 'layout', 'titlebar.tsx')
  const sidebar = readSrc('src', 'features', 'sidebar', 'sidebar.tsx')
  const chat = readSrc('src', 'features', 'chat', 'chat-pane.tsx')
  const artifact = readSrc('src', 'features', 'artifact', 'artifact-panel.tsx')
  const handle = readSrc('src', 'components', 'ui', 'resize-handle.tsx')

  it('标题栏与工作区共享背景且无底部分隔线，左/中区按顶部间距视觉居中', () => {
    expect(app).toContain('bg-workspace-bg')
    expect(titlebar).toContain('bg-workspace-bg')
    expect(titlebar).not.toContain('border-b border-border/60')
    expect(titlebar).toContain('flex h-full shrink-0 items-center gap-2 pt-(--workspace-top-gap)')
    expect(titlebar).toContain('flex h-full min-w-0 flex-1 items-center justify-center gap-2 px-4 pt-(--workspace-top-gap)')
    expect(titlebar).toContain('className="relative flex shrink-0 items-center"')
  })

  it('侧栏去右边框与导航底线，保留底部缩进弱线与独立选中态', () => {
    expect(sidebar).toContain('rounded-workspace-panel bg-workspace-sidebar')
    expect(sidebar).not.toContain('border-r border-border')
    expect(sidebar).not.toContain('aria-label="工作区导航" className="shrink-0 border-b')
    expect(sidebar).toContain('mx-3 shrink-0 border-t border-workspace-divider')
    expect(sidebar).toContain('bg-workspace-session-active')
    expect(sidebar).toContain('rounded-workspace-session')
  })

  it('对话区与作品外壳对齐背景与圆角，且不改作品正文 bg-surface', () => {
    expect(chat).toContain('aria-label="对话" className="flex h-full min-w-0 flex-1 flex-col bg-workspace-panel"')
    expect(chat).toContain('rounded-workspace-composer')
    expect(artifact).not.toContain('border-l border-border')
    expect(artifact).toContain('border-b border-workspace-divider')
    expect(artifact).toContain('min-h-0 flex-1 overflow-hidden bg-surface select-text')
  })

  it('拖拽柄独立于作品圆角容器，具备键盘焦点与无默认竖线语义', () => {
    expect(handle).toContain('role="separator"')
    expect(handle).toContain('tabIndex={0}')
    expect(handle).toContain('w-2')
    expect(handle).toContain('resize-handle-pill')
    expect(handle).toContain("data-dragging={isDragging ? 'true' : undefined}")
    expect(handle).toContain("e.key === 'ArrowLeft'")
    expect(handle).toContain("e.key === 'ArrowRight'")

    // App wraps DraftPreview + ArtifactPanel inside one rounded-workspace-panel sibling to ResizeHandle
    const handleIdx = app.indexOf('<ResizeHandle')
    const draftIdx = app.indexOf('<DraftPreview')
    const clipIdx = app.indexOf('relative flex h-full min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel')
    expect(handleIdx).toBeGreaterThan(-1)
    expect(clipIdx).toBeGreaterThan(handleIdx)
    expect(draftIdx).toBeGreaterThan(clipIdx)
  })
})
