<div align="center">
  <img src="public/favicon.png" alt="MuseCanvas Logo" width="84" />
  <h1>MuseCanvas</h1>
  <p><strong>本地优先的跨平台桌面 AI 创作工作区</strong></p>
  <p>面向创作型 Agent 与可版本化 Artifact 的原生桌面应用，基于 Tauri 2、React 19 与 Rust 构建。</p>
  <p>
    <a href="./README.md">简体中文</a> ·
    <a href="./README.en.md">English</a>
  </p>
  <p>
    <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8D8?style=flat-square" />
    <img alt="React 19" src="https://img.shields.io/badge/React-19-61DAFB?style=flat-square" />
    <img alt="Rust 1.85+" src="https://img.shields.io/badge/Rust-1.85%2B-DEA584?style=flat-square" />
    <img alt="License: Apache-2.0" src="https://img.shields.io/badge/License-Apache--2.0-blue?style=flat-square" />
  </p>
</div>

---

## 简介

**MuseCanvas** 是一款本地优先（Local-First）的跨平台桌面工作区，支持 Windows、macOS 与 Linux。与仅输出线性聊天文本的对话客户端不同，MuseCanvas 的核心产出是 **Artifact（作品）**——可实时预览、可直接源码编辑、可完整版本化并安全导出的独立创作对象。

所有对话、作品、知识索引与配置均保存在本机；无需云端账号服务，也无强制遥测或云同步。

## 核心特性

### 1. 左右分栏画布与 6 类可版本化 Artifact

- **聚焦的桌面工作台**：单窗口左右分栏（左侧对话区 + 右侧作品画布）。无作品时对话区占满可用宽度；首件作品创建时自动展开右侧画布，并按会话记住分栏宽度与显隐状态。
- **6 种原生作品形态**：
  - `markdown`：结构化文档预览与编辑。
  - `code`：多语言轻量语法高亮与行号展示。
  - `html`：通过应用自定义协议在独立来源中运行，配合作品专用 CSP 与 `sandbox="allow-scripts"`（禁止 `allow-same-origin`、`allow-top-navigation`、`allow-popups`、`allow-forms`、`allow-downloads`），允许执行脚本与 `https` 外链，同时严格隔绝应用 DOM、存储与 IPC。
  - `svg`：净化后的静态隔离预览（`sandbox=""`，禁止脚本执行），支持适应窗口与缩放。
  - `chart`：本地按需加载 Apache ECharts，支持折线、面积、柱状、堆叠柱状、饼/环、散点、雷达、热力图以及数据表切换。
  - `composition`：受限 JSON 组合页面，内置 21 种布局/内容组件与静态 MuseCanvas 图标白名单，禁止任意脚本或 JSX 执行。
- **完整版本链与无缝编辑**：
  - Agent 创建或更新作品时自动生成新版本；用户编辑源码或标题支持停顿 1.5 秒自动保存与 `Ctrl/Cmd+S` 立即保存，具备无变化去重与版本冲突保护。
  - 历史版本只读可追溯，恢复历史版本时生成新版本并保留完整演进链路（含 `agent`/`user` 来源与 SHA-256 校验）。
- **多形态安全导出**：支持 6 类作品原文件导出、HTML/SVG **安全静态副本**导出（自动剔除脚本与外部引用）、离屏 PDF 导出（Windows WebView2 / macOS WKWebView 原生渲染）、PNG 导出，以及可选来源引用清单（`.sources.md` / `.sources.json`）。

#### 网页产物导入（Artifact 2.0 · 阶段性实现）

- 在作品画布中选择「导入网页产物」，通过原生目录选择器预检并确认已构建的 `dist`。文件及二进制资源冻结到应用管理的只读版本，后续更新需重新导入，不依赖原目录继续存在。
- 支持产物文件浏览、历史引用、备份与项目迁移；「可运行站点 ZIP」保留脚本，与净化后的安全静态副本不同，导出前须确认风险。导入上限为 2,000 个文件、单文件 20 MiB、总量 100 MiB。
- **运行预览尚未通过三平台原生验收，发行版保持禁用**；严格离线也禁用运行预览，文件浏览与导出仍可用。浏览器开发模式仅演示内置文件，不读取本机目录、不执行示例站点。当前路径基线为相对 base / hash 路由，不承诺根相对资源或 history 回退。
- 尚不支持源码项目编译、依赖安装、工程配置/脚本执行或 HMR；导入产物不等于恢复 React 源码。

### 2. 内置创作型 Agent 与可控工具生态

- **Rust 侧流式 Agent 运行时**：统一处理上下文构建、多轮工具调用、流式响应、实时取消（`request_id -> CancellationToken`）与 Token 用量统计。
- **创作与研究能力**：支持任务进度追踪、分阶段联网专题研究、项目工作区、附件与本地资料库检索、长期记忆与风格包个性化。
- **联网检索与网页访问**：内置 `web.search`（支持 Tavily、Exa、Brave Search 多实例自带密钥）、`web.fetch` 与基于平台无头 WebView 的 `web.browse`。
- **隔离本地 Python 计算沙箱**：内置独立一次性 Worker（`musecanvas_pyworker`）与打包的 CPython 3.15.3 WASM（基于 Wasmtime），执行时清空环境变量、受 Windows Job Object / Unix 进程组约束，具备线性内存、fuel、超时与 stdout/stderr 上限，且零 WASI 网络与宿主机可写文件权限，绝不调用宿主机 Python 或系统 Shell。
- **MCP 客户端**：基于 `rmcp` 支持本机 `stdio` 与远程 `Streamable HTTP` MCP 服务器，默认不自动连接，按需启用。
- **显式工具授权策略**：按会话独立配置并持久化工具权限——**每次询问**（默认）、**自动允许**（含内置工具与已连接 MCP）、**拒绝工具**（仅禁模型自主调用），并配备独立的联网搜索开关。

### 3. 多协议模型接入与系统级凭据隔离

- **4 种标准协议适配器**：
  - OpenAI Chat Completions (`/v1/chat/completions`)
  - OpenAI Responses (`/v1/responses`)
  - Anthropic Messages (`/v1/messages`)
  - Google Gemini (`generateContent` / `streamGenerateContent`)
- **13 个预置厂商 + 自定义端点**：内置 OpenAI、Anthropic、Google Gemini、DeepSeek、Moonshot (Kimi)、智谱 AI (GLM)、通义千问 (DashScope)、火山方舟 (Doubao)、OpenRouter、SiliconFlow、Ollama、LM Studio，以及作为可选插件化入口的 **ChatGPT / Codex OAuth (PKCE)**，并支持任意兼容自定义端点与批量模型拉取。
- **系统凭据存储**：所有 API Key 与 OAuth 令牌均通过 Rust `keyring` 保存在操作系统安全存储中——**Windows Credential Manager**、**macOS Keychain** 或 **Linux Secret Service**（GNOME Keyring / KWallet）。应用不主动将这些凭据写入业务数据库或日志；外部服务错误、导入内容和用户粘贴的信息仍可能含敏感数据，诊断信息会执行脱敏。

### 4. 本地优先存储与备份恢复

- **SQLite + 落盘混合存储**：使用内置 SQLite（`rusqlite` 向前兼容迁移、开启外键约束），大体积 Artifact 内容落盘存储并在数据库中记录路径与 SHA-256 哈希。
- **快照备份与隔离校验恢复**：支持导出本地数据快照备份，恢复前先在隔离路径完成完整性校验并具备回滚保护。

## 架构概览

```mermaid
flowchart LR
  UI["React 19 + TypeScript UI<br/>Chat / Artifact Canvas / Settings"] -- "Tauri IPC & Events" --> Cmd["Tauri Commands<br/>Validation & Orchestration"]
  Cmd --> Runtime["Rust Agent Runtime<br/>Streaming / Cancellation / Context"]
  Runtime --> Providers["Provider Adapters<br/>OpenAI Chat / Responses / Anthropic / Gemini"]
  Runtime --> Tools["Tool Registry & Approval Gate<br/>Artifacts / Web / Python WASM / MCP"]
  Cmd --> Repo["SQLite Repositories & Artifact Disk Store"]
  Cmd --> Keyring["OS Secure Storage<br/>Credential Manager / Keychain / Secret Service"]
  Tools --> PyWorker["musecanvas_pyworker<br/>Wasmtime + CPython WASM"]
```

### 目录结构

```text
MuseCanvas/
├── src/                    # React 19 + TypeScript + Tailwind v4 前端
│   ├── components/         # 共享 UI 原语、布局标题栏与品牌/模型图标
│   ├── features/           # chat / artifact / sidebar / settings / projects / library / sources / attachments
│   ├── lib/                # Tauri 命令封装 (api.ts)、前后端契约 (contract.ts)、预置厂商 (presets.ts)
│   ├── state/              # 前端状态管理
│   └── styles/             # 设计令牌与全局样式 (globals.css)
├── src-tauri/              # Tauri 2 + Rust 后端
│   ├── migrations/         # 仅向前执行的 SQLite 迁移脚本
│   ├── resources/          # 打包资源（内置 CPython 3.15.3 WASM 运行时）
│   └── src/
│       ├── commands/       # Tauri 命令入口
│       ├── provider/       # 四大协议适配器与模型能力目录
│       ├── runtime/        # Agent 执行循环与流式生命周期
│       ├── tools/          # 内置工具注册表、授权与 MCP 客户端
│       ├── compute/        # 隔离本地 Python WASM 计算监管器
│       ├── repo/           # SQLite 仓储层
│       ├── export/         # 作品导出、安全静态净化与离屏 PDF
│       ├── backup/         # 快照备份与隔离恢复
│       └── bin/            # musecanvas_pyworker 独立沙箱进程
├── tests/                  # 前端单元测试与 UI 约束测试
└── scripts/                # 设计令牌检查等开发脚本
```

## 快速开始

### 环境要求

- **Bun**：`1.4.5` 及以上（仓库固定使用 `bun` 管理前端依赖与脚本）
- **Rust**：`1.85` 及以上（`edition = "2021"`）
- **平台构建依赖**：
  - **Windows**：Visual Studio C++ Build Tools + WebView2 Runtime
  - **macOS**：Xcode Command Line Tools
  - **Linux (Ubuntu 22.04+)**：
    ```bash
    sudo apt-get update && sudo apt-get install -y \
      libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libayatana-appindicator3-dev \
      librsvg2-dev patchelf xdg-utils
    ```

### 本地开发

```bash
# 1. 安装前端依赖
bun install

# 2. 编译本地 Python WASM 沙箱 Worker（如需启用内置 Python 计算工具）
cargo build --manifest-path src-tauri/Cargo.toml --bin musecanvas_pyworker

# 3. 启动桌面端开发模式（Vite 绑定 127.0.0.1:1420 + Tauri 窗口）
bun run app:dev
```

### 常用检查与构建命令

```bash
# 前端检查与构建
bun run check:tokens      # 校验设计令牌约束
bun run typecheck         # TypeScript 严格类型检查
bun test                  # 前端单元测试与交互不变量测试
bun run build             # 生产前端产物构建

# Rust 后端检查与测试
cd src-tauri
cargo check --tests
cargo test --no-fail-fast

# 本地桌面安装包构建
bun run app:build
# 自动构建并暂存同target/profile的Python侧车；Linux默认deb/AppImage
# 如只需准备侧车：bun run app:stage-worker --target x86_64-unknown-linux-gnu
```

### 多端安装包与平台说明

仓库配置了覆盖 **Windows x64**（NSIS `.exe`）、**macOS Apple Silicon / Intel**（`.dmg`）与 **Linux x64**（`.deb` / `.AppImage`）的 GitHub Actions CI 与自动发版流水线，发布安装包默认内嵌隔离 Python WASM 沙箱与 `SHA256SUMS.txt` 校验和。

- 未签名预览构建在 macOS 上可能需要在「系统设置 → 隐私与安全性」中手动放行；在 Windows SmartScreen 提示时可点击「更多信息 → 仍要运行」。
- 离屏 Composition PDF 导出当前依赖原生 WebView2（Windows）与 WKWebView（macOS），Linux 端可导出可移植的画布 JSON 文件。

## 安全与隐私边界

- **本地优先**：会话、作品与配置全部保存在本机；不依赖中心化账号系统。
- **凭据隔离**：API Key 与 OAuth 凭据通过系统安全存储管理；错误创建和持久化边界执行脱敏，分享日志、备份或导出内容前仍应检查其中的用户内容。
- **不可信内容隔离**：HTML/SVG Artifact 与外部模型响应均按不可信输入处理，预览 iframe 严格隔离来源与能力，导出的「安全静态副本」过滤脚本和外部引用。
- **显式授权**：工具调用受显式权限策略与用户审批控制，MCP 服务默认不自动连接。
- **关于 ChatGPT / Codex 登录**：该通道使用 Codex CLI 的 OAuth PKCE 授权流程，并非面向第三方应用的公开接口，在架构中作为可插拔的可选 Provider 提供，用户可随时切换为标准 API Key 或本地模型（Ollama / LM Studio）。

## 图标署名与开源协议

- 功能图标采用[本地微圆角 SVG 组件](src/components/icons/muse.tsx)，24 × 24 画布、1.55 线宽、圆端点，支持静态与交互反馈。详见[绘制与动效规范](src/components/icons/README.md)。不依赖外部图标包。
- 模型与厂商静态 SVG 图标未经修改地引用自 [`@lobehub/icons-static-svg`](https://github.com/lobehub/lobe-icons)（MIT License），相关商标归各权利方所有，详见 [src/assets/models/ATTRIBUTION.md](src/assets/models/ATTRIBUTION.md)。
- 本项目基于 [Apache License 2.0](LICENSE) 开源。
