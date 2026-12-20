import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

// R1（requests/ws4.md）：侧边栏折叠状态、侧边栏视图、选中项目需要在应用重启后保持。
// App.tsx 依赖 Tauri/React 运行时，这里用源码守卫锁住持久化关键点，防止后续重构无意移除。
const appSource = readFileSync(join(import.meta.dir, '..', 'src', 'App.tsx'), 'utf8')

describe('侧边栏界面状态持久化（App.tsx 源码守卫）', () => {
  test('定义并读写独立的 localStorage 键，且只在合法枚举内恢复视图', () => {
    expect(appSource).toContain("const SIDEBAR_UI_KEY = 'muse-sidebar-ui'")
    expect(appSource).toContain('localStorage.getItem(SIDEBAR_UI_KEY)')
    expect(appSource).toContain('localStorage.setItem(SIDEBAR_UI_KEY')
    expect(appSource).toContain('function isSidebarView(')
    expect(appSource).toContain("value === 'chat' || value === 'search' || value === 'library' || value === 'projects'")
  })

  test('折叠状态、视图与选中项目从持久化状态初始化并在变化时写回', () => {
    expect(appSource).toContain('useState<SidebarUiState>(loadSidebarUi)')
    expect(appSource).toContain('useState<SidebarView>(initialSidebarUi.view)')
    expect(appSource).toContain('useState<string | null>(initialSidebarUi.selectedProjectId)')
    expect(appSource).toContain('useState(initialSidebarUi.collapsed)')
    expect(appSource).toContain('JSON.stringify({ collapsed, view: sidebarView, selectedProjectId })')
    expect(appSource).toContain('}, [collapsed, sidebarView, selectedProjectId])')
  })

  test('损坏或缺失的存储内容回退到默认值', () => {
    expect(appSource).toContain('catch {')
    expect(appSource).toContain("return { collapsed: false, view: 'chat', selectedProjectId: null }")
  })
})

// R3（requests/ws4.md）：归档项目下的会话在侧边栏仍需显示归属项目名（移入项目菜单已支持「已归档」标注）。
const storeSource = readFileSync(join(import.meta.dir, '..', 'src', 'state', 'store.ts'), 'utf8')

describe('项目摘要包含归档项目（store.ts 源码守卫）', () => {
  test('refreshProjects 请求全部项目，侧边栏才能解析归档项目名称', () => {
    expect(storeSource).toContain('const projects = await api.projectList(true)')
    expect(storeSource).not.toContain('api.projectList(false)')
  })
})