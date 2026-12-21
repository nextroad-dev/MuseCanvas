# MuseCanvas 设计规范（Design System）

本文档是 MuseCanvas 桌面应用界面与交互的规范基准，所有令牌（Design Tokens）均以 [src/styles/globals.css](../../src/styles/globals.css) 为唯一事实来源，并由 `bun run check:tokens`（[scripts/check-design-tokens.mjs](../../scripts/check-design-tokens.mjs)）进行自动化守卫。

---

## 1. 色彩与表面体系（Color & Surface Hierarchy）

### 表面层级（Surface Ladder）
- `canvas`（`#f7f7f3` / `#1a1a18`）：应用最底层画布背景（侧边栏、主工作区底色）。
- `surface`（`#ffffff` / `#242422`）：卡片、输入框、弹层等承载内容的洁净表面。
- `tonal`（`#efefe9` / `#2e2e2a`）：轻量化次级容器、分段控件底槽、选中态背景（`tonal-selected`）。
- 交互态：`surface-hover`、`tonal-hover`、`tonal-active`。

### 主色与品牌绿边界（Primary Ink vs Brand Green）
- **主操作色（`primary`）**：深墨色 `#1a1a18`（暗色模式反白），用于所有主要按钮、发送按钮与主交互焦点。
- **统一选中态（`tonal-selected` vs `selected-surface`）**：
  - 侧边栏会话、设置导航、MCP 服务列表、厂商列表及下拉菜单中的选中项统一使用 **`bg-tonal-selected font-medium text-foreground`**（**无左侧竖线**，不堆叠外框与阴影）；下拉菜单中选中项额外保留右侧勾选图标。
  - 分段控件（`SegmentedControl`）与色彩预设滑块槽内选中项使用 `bg-selected-surface` + `border-selected-border` + `shadow-soft`，表达“凹槽内实体滑块”语义。
  - **虚拟键盘焦点与选中态分离**：键盘上下键移动时使用 `aria-activedescendant` + `ring-1 ring-inset ring-border-focus` 指示当前焦点项，**不移动**选中底色与勾选图标。
- **品牌绿（`accent`: `#168a49`）**：**严格限定**用于 MuseCanvas Logo 与正向状态图形/文字，**绝不**将品牌绿提升为默认主按钮实色或大面积填充。
- **语义状态色**：`success`、`warning`、`danger`、`info` 各自成套提供前景、`-soft` 背景、`-hover`、`-active` 与 `-border`。
- **文本对比度**：正文与可读标签仅使用 `foreground` 或 `muted-foreground`；`decorative-muted` 对比度较低，仅用于纯装饰性非信息元素。

---

## 2. 外观预设（Appearance Presets）

应用通过 `<html>` 上的 `data-*` 属性驱动外观自定义，由 `index.html` 首屏内联脚本与 `src/lib/appearance.ts` 同步管理，持久化至 `localStorage['muse-appearance']` 与 SQLite `settings` 表：

- **主题模式（`data-theme`）**：`system`（跟随系统） / `light` / `dark`。
- **色彩预设（`data-palette`）**：`paper`（纸墨，默认） / `slate`（冷灰） / `warm`（暖米）。每套预设均具备完整 light/dark 配对与 WCAG 对比度。
- **字号缩放（`data-font-scale`）**：`compact` (14px) / `default` (16px) / `comfortable` (18px)。
- **字体搭配（`data-font-family`）**：`sans`（默认） / `cjk-serif`（仅调整中文阅读衬线搭配，**不覆盖**英文 Google Sans）。
- **界面密度（`data-density`）**：`compact` / `default` / `relaxed`。
- **圆角风格（`data-radius`）**：`sharp` (4/6/8px) / `default` (6/8/10/12px) / `soft` (8/10/14/16px)。
- **阅读宽度（`data-reading-width`）**：`narrow` / `default` / `wide` / `full`。

---

## 3. 排印规范（Typography）

- **全应用唯一统一英文字体**：自托管离线的 **Google Sans**（`@fontsource-variable/google-sans`，SIL OFL 1.1），不引入任何外部字体 CDN，严格保持 `'self'` CSP。
  - `--font-sans`: `"Google Sans Variable", "Google Sans", "Noto Sans SC", system-ui, -apple-system, "Segoe UI", sans-serif`
- **等宽代码字体**：自托管离线的 **Google Sans Code**（`@fontsource-variable/google-sans-code`），回退至 `IBM Plex Mono` 与系统等宽。
  - `--font-mono`: `"Google Sans Code Variable", "Google Sans Code", "IBM Plex Mono", ui-monospace, SFMono-Regular, Menlo, monospace`
- **字重纪律**：展示标题与节标题（`text-display`、`text-title`、`text-section`、`text-subtitle`）统一使用字重 `400`，通过字号与留白建立层级，不使用粗体堆叠。卡片/模块标题（`text-module`）与微标（`text-overline`）使用 `500`。

---

## 4. MuseCanvas 本地图标（第五版 · 几何微圆角与部件动效）

1. **功能图标**统一从 `@/components/icons/muse` 具名导入，路径集中在 `src/components/icons/muse.tsx`。禁止引入外部图标包、图标字体或远程图标。Artifact 只接受 `icon-map.ts` 的静态键，不接受任意路径或脚本。
2. **品牌资源**保留模型、供应商、应用和第三方 Logo 原形与配色。通过 `ProviderIcon`、`ModelIcon` 加载 `src/assets/providers/`、`src/assets/models/` 本地原件，缺失时使用本地通用图形。新增资源记录来源、版本及许可。

### 绘制与交互

- 在 24 × 24 坐标中绘制，常规线宽 1.55，圆端点、圆连接，主要轮廓距边缘约 2 单位。主要轮廓沿整数或半单位网格对齐，方框通常取 1–2 单位圆角，折角优先 45°。镜片、表盘等保留完整圆弧。以项目方块、侧栏和文件夹校准视觉重量。默认线性，停止、星芒和更多等小面积图形可实心。颜色继承 `currentColor`。
- 以 24 × 24 微圆角几何为基础。用户采用圆角方框和折线笑脸，模型用对称六边形折面立方体，图层用叠片，思考用圆角思考气泡与思维圆点，音频用横向五段波频图，专题研究用斜向望远镜与三脚架，文件用45° 折角纸面与内部标记。控件整体和点击区域保持稳定。路径按可独立运动的部件拆分，使用语义名称加 Icon 后缀，前缀 `!` 表示实心。新版路径基准见 `tests/fixtures/muse-icons-v5.json`，第三、四版样稿仅作历史对照。
- `motion="auto"` 在悬停和键盘可见焦点时触发一次 480ms 动画，可按部件错开 36–144ms。思考气泡三点脉动与音频波频循环每次迭代 1.28s，联网搜索经线循环 1.85s，单次切换 560ms。头像眨眼、抬嘴角，时钟指针绕轴，地球旋转经线，复制分层，文件夹前盖展开。禁止用整枚图标位移、摇晃代替语义反馈。允许同一类笔画复用关键帧。
- 在 `muse.tsx` 中用 `[路径, 动作]` 声明部件，固定部件省略动作。在 `muse.css` 的 `prefers-reduced-motion: no-preference` 内绑定动作，不为静态图形设置初始隐藏态。持续动画只用于真实任务状态。用 `motion="static"` 关闭组件动效。
- 装饰图标默认隐藏于辅助技术，纯图标按钮需提供可访问名称。提交前检查 16、20、24 px，浅色和深色背景，键盘、禁用和减少动态效果模式。运行 `bun test tests/icon-library-guard.test.ts`。

### 尺寸与命中区

图标尺寸统一绑定 `--icon-xs` (14px) / `--icon-sm` (16px) / `--icon-md` (20px) / `--icon-lg` (24px) / `--icon-xl` (32px) / `--icon-2xl` (48px) 与 `iconSize` 映射；方形控件命中区统一绑定 `--control-xs` (26px) / `--control-sm` (34px) / `--control-md` (40px) / `--control-lg` (46px) 与 `controlSquare` 映射。

---

## 5. 海拔层级与阴影（Elevation Ladder）

Z-index 层级严格递增，禁止跨层借用：
`sticky (10)` < `dropdown (20)` < `overlay (30)` < `modal (40)` < `toast (50)` < `tooltip (60)` < `command (70)`。

对应阴影令牌：`shadow-soft`（静止卡片）、`shadow-floating`、`shadow-dropdown`、`shadow-toast`、`shadow-modal`、`shadow-drawer`、`shadow-command`。

---

## 6. 动效与减弱动态效果（Motion & Fail-Visible）

- **时长令牌**：`--motion-press` (80ms)、`--motion-fast` (120ms)、`--motion-base` (180ms)、`--motion-overlay` (240ms)、`--motion-exit` (160ms)、`--motion-emphasis` (320ms)、`--motion-page` (400ms)。退场时长约为入场的 2/3。
- **几何令牌（浮层与行操作）**：`--menu-offset` (4px)、`--menu-edge` (8px)、`--menu-max-height` (20rem)、`--menu-model-width` (18rem)、`--item-action-gap` (4px)。
- **动效物理与原语（`motion/react`）**：
  - 应用根节点（`src/main.tsx`）包裹 `<MotionConfig reducedMotion="user">`，全局响应操作系统减弱动效偏好。
  - 统一弹簧与曲线预设集中维护在 `src/lib/motion.ts`（`SPRING_SNAPPY`、`SPRING_PANEL`、`SPRING_DIALOG`、`overlayScrimVariants`、`dialogPanelVariants`、`menuPanelVariants`、`drawerRightVariants`、`viewFadeVariants`、`messageEnterVariants`、`pillChipVariants`、`settingsDrillVariants`），采用高阻尼克制桌面物理，避免过度回弹。
  - 共享动效原语位于 `src/components/ui/motion-primitives.tsx`（`AnimatedDisclosure`、`AnimatedPopoverMenu`、`AnimatedModalShell`），所有弹窗、下拉菜单与抽屉统一通过 `AnimatePresence` 管理入退场。
  - CSS 侧保留 `.motion-press`、`.motion-spin`、`.motion-typing-dot` 等轻量工具类。
- **缓动令牌**：`--ease-standard`、`--ease-out`、`--ease-in`、`--ease-in-out`。
- **禁止裸数字**：业务代码中禁止手写 `duration-150` / `duration-300` 等脱离令牌的时长类。
- **减弱动态效果（Fail-Visible）**：当系统启用 `prefers-reduced-motion: reduce` 时，保留即时状态反馈与语义指示（如边框、高亮、文字状态），消除位移与弹性动画，不以“静默消失”导致状态不可见。

---

## 7. 桌面外壳与组件模式

- **极简无边框顶栏与系统级应用图标**：`--layout-titlebar` (40px) 左侧固定左对齐展示透明艺术丝带 **M** 品牌 Logo（`/favicon.png`，与系统级桌面/任务栏图标保持一致）、应用名称 `MuseCanvas` 及边栏折叠按钮，右侧保留 Windows 原生比例窗口控制按钮；空白区域支持 `data-tauri-drag-region` 拖拽与双击最大化。侧边栏与空白会话区保持简洁，不重复堆砌 Logo。
- **窗格骨架与原生扁平设置**：桌面工作台各窗格之间使用 `1px` `border-border` 分割线划分边界；设置中心采用居中模态弹窗（左 `tonal` 220px 导航 + 右 `surface` 原生平铺偏好行与全宽 `divide-y` 分割线），减少多余卡片嵌套，保持桌面软件原生的轻盈克制。
- **文本选择与桌面交互**：应用壳层全局 `select-none cursor-default`，仅消息正文、Markdown、代码块、Artifact 源码与输入控件启用 `select-text`；非输入区且无选中文本时屏蔽 WebView 默认网页右键菜单。
- **控件轮廓**：输入框与表单控件使用 `border-border-control`（与表面对比度 >= 3:1），聚焦态使用 `border-border-focus`。
- **共享原语（`src/components/ui/`）**：
  - `selection-classes.ts`：集中管理导航项、菜单项、触发器、分组标题与偏好行的状态样式常量。
  - `nav-item.tsx`（`<NavItem />`）：统一侧边栏导航、设置目录、MCP 服务列表与厂商项。
  - `preference-row.tsx`（`<PreferenceRow />`）：统一设置页扁平偏好行与 `border-border` 底分割线。
  - `switch.tsx`（`<Switch />`）：统一二元功能药丸开关（`role="switch"` / `aria-checked`、密度缩放 `--switch-*` 令牌、标签联动与减弱动效）。
  - `overlay-portal.tsx`（`OverlayPortalProvider` / `useOverlayExit`）：为弹窗内浮层提供不越界、不被 `overflow` 裁剪的模态级 Portal 容器与安全退场状态机。
  - `select.tsx`（`<Select<T> />`）：统一全应用下拉选择器与 `ModelPicker`，支持分组、图标、次要说明、禁用态、空态、视口翻转/边缘钳制、键盘导航（Arrow/Home/End/Typeahead/Enter/Space/Esc/Tab）与模态内定位。
  - 基础件：`button.ts`、`size.ts`、`field.tsx`、`badge.tsx`、`segmented-control.tsx`（支持 Arrow/Home/End roving tabindex）、`confirm-dialog.tsx`（支持焦点回归与逐层 `Esc`）、`theme-toggle.tsx`。
- **设置中心信息架构（分层逐级导航）与草稿保护**：
  - 左侧固定 4 个一级入口（不再罗列厂商列表或 `+` 按钮，无常驻第三栏）：`外观与阅读`、`个性化`（自定义指令 / 默认自动的上下文预算与高级设置）、`模型`（默认模型 / 模型厂商列表 → 新增或详情，能力页先展示可用功能与本地配置并折叠证据详情）、`工具与连接`（工具总开关 / 单一 Artifact 药丸开关 / 联网检索分层：使用方式、默认服务商、我的服务列表 → 新增或详情 / MCP 服务列表 → 新增或详情 → 连接配置 / 凭据管理 / 已发现工具）。
  - 右侧子页面通过带右箭头的 `SettingsDrillRow` 进入，标题区提供「返回上一级」并恢复父页滚动位置与焦点；浏览列表页不自动连接外部服务，也不预选首项。
  - **逐层 `Esc` 与焦点管理**：`ConfirmDialog` / `Select` / 菜单 → 返回上一级 → `SettingsModal`（含未保存非敏感草稿确认，绝不将 API Key / 密码框写入草稿状态）。
  - `SettingsModal` 内部启用 `Tab` / `Shift+Tab` 焦点陷阱，关闭时恢复焦点至打开按钮。
- **Artifact 展示页与隔离沙箱**：
  - 唯一常驻入口为对话区右上角「会话菜单」中的「作品」；无作品时默认聊天全宽，主动打开展示真正空白画布。聊天内不放置保存作品按钮、代码块保存弹窗或独立作品卡片。
  - 页头采用统一单行工具栏（标题下拉切换多作品、`vN` 历史下拉、源码/编辑切换、工作区扩大展示、关闭），取消常驻作品标签排与二次视图标签栏。
  - 统一 `ArtifactRenderer` 支持 `markdown`、`code`（零依赖轻量高亮与行号）、`html`、`svg`（缩放/适应/重置）、`chart`（本地按需引入 Apache ECharts + 数据表视图 + 随主题变量自动重绘）、`composition`（21 个内置组件 + 静态 MuseCanvas 图标白名单 + `@container` 窄分栏自适应）。
  - HTML / SVG（含组合页内嵌 SVG）严格运行在空 `sandbox=""` 与严格 CSP 的 `iframe` 中，禁止同源访问、脚本执行与外联请求；组合页禁止执行模型生成的 JS / JSX / 任意 CSS。
