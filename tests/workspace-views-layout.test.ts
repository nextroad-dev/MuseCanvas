import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const ROOT = process.cwd()

function readSrc(...segments: string[]): string {
  return readFileSync(join(ROOT, ...segments), 'utf8')
}

describe('010 · 作品库 / 项目 / 搜索三页布局重构守卫', () => {
  const css = readSrc('src', 'styles', 'globals.css')
  const app = readSrc('src', 'App.tsx')
  const titlebar = readSrc('src', 'components', 'layout', 'titlebar.tsx')
  const library = readSrc('src', 'features', 'library', 'library-view.tsx')
  const projects = readSrc('src', 'features', 'projects', 'projects-view.tsx')
  const search = readSrc('src', 'features', 'library', 'search-view.tsx')

  it('在 globals.css 中定义居中容器宽度、工具栏/搜索高度与按需行操作工具类', () => {
    expect(css).toContain('--container-workspace-wide: 980px;')
    expect(css).toContain('--container-workspace-search: 840px;')
    expect(css).toContain('--control-toolbar: 36px;')
    expect(css).toContain('--control-search: 44px;')
    expect(css).toContain('.row-hover-actions')
  })

  it('统一三页外层浮动圆角画布并消除非对话视图顶部重复标题', () => {
    expect(app).toContain(
      'key="view-projects"',
    )
    expect(app).toContain(
      'className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-workspace-panel bg-workspace-panel"',
    )
    expect(app).not.toContain(": sidebarView === 'library'")
    expect(titlebar).toContain('{title && (')
  })

  it('作品库使用 980px 居中容器、统一 36px 工具栏、整行 Hover 包裹与按需显现复制按钮', () => {
    expect(library).toContain('bg-workspace-panel')
    expect(library).toContain('max-w-workspace-wide')
    expect(library).toContain('px-7 py-8')
    expect(library).toContain('h-(--control-toolbar)')
    expect(library).toContain('size="toolbar"')
    expect(library).toContain('rounded-card px-3.5 py-3')
    expect(library).toContain('artifact-card-badge')
    expect(library).toContain('ArtifactTypeGlyph')
    expect(library).toContain('row-hover-actions')
  })

  it('项目页移除二级侧边栏，提供单栏居中网格、完整空状态与详情返回入口', () => {
    expect(projects).not.toContain('<aside')
    expect(projects).toContain('bg-workspace-panel')
    expect(projects).toContain('max-w-workspace-wide')
    expect(projects).toContain('px-7 py-8')
    expect(projects).toContain('grid-cols-[repeat(auto-fill,minmax(260px,1fr))]')
    expect(projects).toContain('暂无项目')
    expect(projects).toContain('创建项目，将相关的会话、上下文与作品集中管理')
    expect(projects).toContain('新建第一个项目')
    expect(projects).toContain('返回项目列表')
    expect(projects).not.toContain('选择一个项目')
  })

  it('搜索页使用 840px 居中容器、44px 搜索栏与筛选按钮、JSON 净化与会话分组聚合', () => {
    expect(search).toContain('bg-workspace-panel')
    expect(search).toContain('max-w-workspace-search')
    expect(search).toContain('px-7 py-8')
    expect(search).toContain('h-(--control-search)')
    expect(search).toContain('extractReadableSnippet')
    expect(search).toContain('groupSearchHits')
    expect(search).toContain('条命中')
    expect(search).toContain('row-hover-actions')
  })
})
