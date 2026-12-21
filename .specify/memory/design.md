# MuseCanvas 2 产品与架构设计(草案 v0.1)

## 1. 定位
Tauri 2 跨平台桌面 App:本地优先的创作型 Agent 工作区,首批目标平台为 Windows 和 macOS,类似本地版 LobeHub,核心是 **Artifact**——Agent 的产出不是聊天文本,而是可预览、可编辑、可版本化的独立作品。

- 本地优先:数据全部存本机,无需账号服务。
- 自有 Agent:内置 Agent 循环(规划、工具调用、产出 Artifact),不依赖外部 Agent 产品。
- 模型自由:ChatGPT 登录 + 大量预置第三方厂商 + 自定义端点。

## 1.1 界面布局(已确认)
- 应用名沿用 **MuseCanvas**。
- 单窗口,不做多窗口或浮动窗口。
- 左右布局：**左侧 Agent 对话区**，**右侧 Artifact 展示页**。
- 新会话或无作品会话默认由对话区占满宽度；对话区右上角提供统一的「会话菜单」（`⋯`），菜单中「作品」始终可点——无作品时打开真正空白的画布（无占位提示、卡片或创建按钮），首件作品成功创建时自动展开，之后尊重用户手动关闭状态（关闭时更新用菜单小圆点提示）。
- 会话列表放在左侧边栏（可折叠），每个会话通过「⋯」更多菜单管理会话指令、重命名和删除，不占用右侧面板。
- 左右分隔条可拖动调整宽度，宽度按会话记忆；作品页支持在当前工作区内扩大展示，不创建独立窗口。

## 2. 技术路线(已确认:Tauri 2)
| 层 | 选型 |
|---|---|
| 壳 / 原生能力 | Tauri 2(Rust):窗口、文件系统、凭据、托盘、自动更新 |
| 前端 | React + TypeScript + Vite,沿用现有 `globals.css` 令牌、logo、`brand-icons` |
| 本地存储 | SQLite(rusqlite / sqlx),Artifact 文件落盘 |
| 凭据 | 系统安全存储(Rust `keyring`):Windows Credential Manager / macOS Keychain,不进数据库 |
| Agent 运行时 | 放在 Rust 侧(长任务、流式、可取消),前端通过事件订阅 |
| Artifact 沙箱 | SVG 预览：隔离 iframe（`sandbox=""`、净化、静态）；HTML 预览：应用自定义协议独立来源 + 作品专用 CSP + `sandbox="allow-scripts"`（无 `allow-same-origin`），可执行脚本与 https 外链但不可访问应用 DOM/存储/IPC；图表本地渲染 |

## 3. 模型接入
### 3.1 四种标准协议(适配器层)
1. OpenAI Chat Completions(`/v1/chat/completions`,兼容生态最广)
2. OpenAI Responses(`/v1/responses`)
3. Anthropic Messages(`/v1/messages`)
4. Google Gemini(`generateContent` / `streamGenerateContent`)

所有厂商最终归一到统一的内部接口:`stream(messages, tools, options) -> 事件流(text delta / tool call / usage / error)`。

### 3.2 预置厂商
内置清单(JSON 配置,可随版本更新):厂商名、官方图标、默认 Base URL、所用协议、模型列表拉取方式、鉴权方式。首批:OpenAI、Anthropic、Google、DeepSeek、Moonshot、智谱、通义、火山方舟、OpenRouter、SiliconFlow、Ollama、LM Studio 等,另支持自定义端点。
- 图标采用各厂商**官方品牌资源**(press kit / brand guidelines),统一放在 `src/assets/providers/`,每家记录来源 URL 与使用条款;仅用于标识厂商,不改色变形。

### 3.3 ChatGPT 登录
通过 OAuth(PKCE + 本地回环回调)用 ChatGPT 账号授权,走 ChatGPT 订阅额度。
> [!WARNING]
> 该登录通道是 Codex CLI 使用的授权流程,不是面向第三方应用的公开接口,存在随时被限制、协议变更或违反服务条款的风险。设计上把它做成**可插拔的 Provider**,不作为唯一入口;凭据只存 Credential Manager。

## 4. Artifact 模型
首批 6 类作品：`markdown`、`code`（多语言轻量高亮与行号）、`html`（独立来源沙箱预览，可执行脚本与 https 外链）、`svg`（适应窗口与缩放，保留安全内部 `#id` 引用）、`chart`（本地按需引入 Apache ECharts，支持折线、面积、柱状、堆叠柱状、饼/环、散点、雷达、热力图及数据表切换）、`composition`（受限 JSON 组合页面，内置 21 个组件与静态 MuseCanvas 图标白名单，禁止脚本或任意 JSX 执行）。

- 每个 Artifact：`id`、`type`、`title`、`conversation_id`、当前版本指针；版本链记录 `title`、`source`（`agent`/`user`）、`change_summary`、`reverted_from_version_id`、`sha256`、`file_path` 与幂等元信息。
- 版本化：Agent 成功写入自动生成新版本；用户源码/标题编辑停顿 1.5 秒自动保存，支持 `Ctrl/Cmd+S` 立即保存、串行保存队列、无变化去重与版本冲突保护。历史版本只读，恢复时创建新版本并保留完整历史。
- 右侧展示页使用统一简洁工具栏：标题下拉切换本会话多作品、`vN` 下拉查看历史、源码切换、工作区扩大展示与关闭。聊天中不出现「保存为作品」按钮、代码块保存弹窗或独立作品卡片。
- Agent 工具：`artifact.create`、`artifact.update`、`artifact.read`、`artifact.list`，续改时注入当前选中作品的轻量元数据引用并校验会话归属。

## 5. Agent 架构
```
UI ──命令──▶ Agent Runtime(Rust)
                │  循环:构造上下文 → 调模型 → 解析工具调用 → 执行 → 回填
                ├─ Provider 适配层(4 协议)
                ├─ 工具注册表(Artifact 工具 / 文件读取 / 网页抓取 / MCP)
                ├─ 上下文管理(历史截断、摘要、Artifact 引用)
                └─ 事件流 ──▶ UI(增量文本、工具状态、Artifact 变更)
```
- 单一内置 Agent Runtime：全局自定义指令、默认自动的上下文预算（手动上限收进高级设置）、模型管理和工具权限集中于分层设置（外观与阅读 / 个性化 / 模型 / 工具与连接），新会话沿用本机上次手选的有效模型，已有会话优先恢复自身选择，失效后需重选。设置 → 模型 → 添加模型支持批量获取与手动录入。不再提供用户自定义助手 CRUD 或助手切换。
- 工具权限：内置工具、作品（Artifact）、历史会话检索（`conversation.search` / `conversation.read`，覆盖活跃与已归档会话并严格排除无痕会话）与联网检索默认启用（联网检索支持 Tavily、Exa、Brave Search 多实例自带密钥；MCP 工具默认不自动连接）。聊天输入框底部工具栏直接提供单次运行期间全局保持的**工具授权策略**（每次启动默认 `每次询问`，修改后在本次打开期间对所有会话与新建对话一致生效，重启后恢复 `每次询问`；含 `每次询问` / `自动允许` 含内置与已连接 MCP / `拒绝工具` 仅禁模型自主调用、不影响手动操作）与按会话持久化的独立**联网搜索开关按钮**（模型选择器旁，默认启用、点击灰态关闭）。
- 聊天交互：防空白「新会话」无限堆积（全局最多保留 1 个空白默认新会话并自动跳转复用）；支持会话归档与独立「已归档」导航视图管理（点开已归档会话可直接续聊，发送/重试/编辑重发自动取消归档）；每会话独立保存草稿、结构化来源附件与联网搜索开关，工具授权策略在单次应用运行期间全局一致保持；`+` 菜单收纳专题研究与必要提示；用户气泡仅保留原文，Token 与模型记录收纳至消息详情。
- MCP 客户端：已接入本机 stdio 与远程 Streamable HTTP 工具子集，采用列表 → 详情 → 配置/凭据/工具逐级导航，默认不自动连接。
- 可取消、可重试、token 用量统计。

## 6. 数据模型(SQLite 草图)
`conversations`（含 `system_prompt_mode` / `system_prompt_override` / `context_budget_tokens` / `preferred_model_id` / `tool_approval_policy` / `web_search_enabled` / `archived` / `archived_at`；保留旧 `agents` 表与 `agent_id` 列供历史兼容恢复）/ `messages`（含 `tool_calls`、`usage`、`sources`）/ `artifacts` / `artifact_versions` / `providers`（不含密钥）/ `models` / `model_capability_cache`（按厂商/端点/协议/认证/账户/型号隔离的非敏感元数据）/ `model_capability_catalog`（本地 SQLite 缓存的第三方公开模型能力目录）/ `model_sync_state` / `search_providers`（仅存实例信息与 `credential_ref`，不含密钥）/ `settings`（存储全局指令、旧版默认模型兼容字段、上下文预算、默认搜索服务商等）。Artifact 内容较大时存文件、库内存路径与哈希。

## 7. 里程碑
1. **M0 脚手架**:Tauri 2 + React,主题与品牌接入,SQLite 迁移框架,左右布局空壳。
2. **M1 对话**:Provider 适配层(先 OpenAI Chat + Anthropic),流式对话,会话管理。
3. **M2 Artifact**:markdown / code / html / svg 预览,版本与编辑,Agent 工具。
4. **M3 接入扩展**:Responses、Gemini、预置厂商清单与官方图标、ChatGPT 登录。
5. **M4 完善**:chart、导出、工具授权、MCP、安装包与自动更新。

## 8. 已定事项
- 云同步:首版不做。
