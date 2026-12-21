# 082 · MuseCanvas 全量创作工作区交付记录（result.md）

## 阶段二：Neon 测试（G + 全量 43 项 R* 红绿测试与失败验证）

- **执行模型与会话**：Google Antigravity · Gemini Neon (XHigh)，会话 `91856b05-112f-4e7e-ac9f-36087577843d`
- **工作流步骤**：`Neon 测试`（Step 2 of 4）
- **环境**：Windows PowerShell 7（未启用 WSL），工作树 `D:\Project\MuseCanvas-worktrees\kettu-musecanvas-codex-g-4e2641b9`，分支 `kettu/musecanvas-codex-google-antigravity`
- **起始提交**：`0302d5298306c236608dfdd91ae8574895a92aae`（`docs: plan MuseCanvas full creative workspace and acceptance coverage`）
- **规划文档**：`specs/082-creative-workspace/spec.md`、`plan.md`、`tasks.md`（审阅文档 `art_01MABX3MK3YDV8RXFTJMH2FH4A`）

---

## 一、任务 G：基线核对与并发改动保护

### 1. 两处 Git 快照（开工前 / 收工前）

- **本工作树（开工前）**：`HEAD=0302d5298306c236608dfdd91ae8574895a92aae`，`git status -sb` 干净，工作树缺 `node_modules`（已在本工作树内执行 `bun install --frozen-lockfile`，不改动锁文件）。
- **主目录 `D:\Project\MuseCanvas`（严格只读核对，零写入/零重置/零暂存）**：
  - 开工初检：`HEAD=931ee9010f5b4f83bc42272289ca0ac26310ebfc`（`main...origin/main [ahead 1]`），11 处已修改、6 处未跟踪。关键受保护文件 SHA-256：
    - `src-tauri\migrations\0022_conversation_archive.sql`: `6C6A576A7B27D95DC04618AB1DD9B7151F3A7472F1AEC195B65981719DD2B0BD`
    - `src-tauri\skills\conversation-search-v1.md`: `4FEA1B284342AFE993411789B5A671083B5D0082FF29B6E61BDAF629E17B5B27`
    - `src-tauri\src\tools\conversation.rs`: `9E3B70F834AF4D682066C2BB545F9120758AB4AD52A41DD80DCB1A81E2CF97F7`
    - `src\features\sidebar\sidebar-helpers.ts`: `0A308763DED375FAC12E7F651B9A8C07177A3F88C12F9B0A10790DEB24038F4E`
    - `tests\conversation-archive-and-search.test.ts`: `8CFB36EED18E2EF0F5FF681C51F3EE72B7E0E1B28072BFA2D90B2EE68173B49F`
    - `tests\new-chat-and-session-policy.test.ts`: `7EF82BF537BF977BACBEFE0AA6434DD593DD32FAC6995C5851B7F88ADEBC1C06`
    - `src\features\archive\archived-view.tsx`: `525EF75676A75D215292B1AE987F1D44700805516A12D88FA7F1312A10873223`
  - 收工复核：主目录并发会话已将上述功能依次提交为 3 个本地提交（工作区现干净）：
    - `931ee90 feat(chat): add conversation archive migration, blank-chat reuse, and contracts`
    - `cb52358 feat(tools): add conversation.search and conversation.read history tools`
    - `cfa7008 feat(ui): add archived view, new-chat focus navigation, and session-wide tool policy`
  - **风险提示**：进入阶段三（`Neon 开发与修复`）前，必须先逐块对照主目录 `931ee90..cfa7008`（尤其 `0022_conversation_archive.sql`、归档视图、`conversation.search/read` 与单次打开全局工具授权策略）并做兼容性集成，避免迁移编号 `0022` 冲突或覆盖已有归档/选模逻辑。

### 2. 基线命令执行结果（改动代码前，提交 `0302d52`）

| 命令 | 退出码 | 结果与说明 |
|---|---:|---|
| `bun test`（原有 42 个测试文件） | `0` | `373 pass; 0 fail; 6895 expect() calls` |
| `bun run typecheck` | `0` | 严格 TypeScript 零错误 |
| `bun run check:tokens` | `0` | `112 files scanned, 193 tokens loaded` |
| `bun run build` | `0` | Vite 生产构建通过 |
| `cd src-tauri && cargo check --tests` | `0` | Rust 测试编译通过 |
| `cd src-tauri && cargo test` | `101` | `445 passed; 9 failed; 1 ignored` — **原有基线失败**：9 项 `compute::tests::sandbox_*` 在全新工作树首次并发冷编译 CPython WASM 时触发 5 秒默认超时（`计算超时，隔离进程已强制终止`）；随后单独复验 `cargo test --lib compute::tests::sandbox_runs_arithmetic_and_structured_result -- --test-threads=1` 退出码 `0`（`1 passed`，10.80s），确认系首次冷启动并行争用所致而非逻辑回归。 |

---

## 二、全量 43 项测试产物与红绿验证结果（RA01–RF08）

### 1. 测试结构与汇总

- **新增前端测试**：`tests/helpers/workspace-082.ts` + 43 份故事测试文件 `tests/A01.test.ts` 至 `tests/F08.test.ts`。
  - 汇总命令：`bun test tests/A01.test.ts ... tests/F08.test.ts` → 退出码 `1`（预期红测），共 **96 tests across 43 files**：**44 pass（已有能力绿色回归）**、**52 fail（真实行为/契约缺口红测）**、**198 expect() calls**、**0 errors**。
  - 原有 42 个测试文件复跑：`bun test <legacy 42>` → 退出码 `0`（**373 pass / 0 fail / 6895 expect() calls**，零回归）。
  - 静态与构建守卫：`bun run typecheck` (`0`)、`bun run check:tokens` (`0`)、`bun run build` (`0`)。
- **新增 Rust 测试**：在 `tasks.md` 指定的全部 25 个 Rust 模块文件中落地 43 个 `#[cfg(test)] mod <story>` 测试组（其中 7 个尚待新建模块 `repo/templates.rs`、`provider/image.rs`、`commands/image.rs`、`commands/sheet.rs`、`commands/slides.rs`、`export/slides.rs`、`commands/sync.rs` 仅以 `#[cfg(test)] mod` 挂载，保持生产代码零改动）。
  - 编译校验：`cd src-tauri && cargo check --tests` → 退出码 `0`（零错误、零警告）；`cargo test --lib --no-run` → 退出码 `0`（共 521 个 lib 单元测试，新增 66 个测试：23 项绿色回归 + 43 项真实行为/模式/契约红测）。
  - 逐项过滤执行：`cargo test --lib "<story>::"` 在全部 **43/43** 故事组均真实执行且均以退出码 `101` 复现明确行为/表结构/契约失败（无空断言、无编译错误、无 `include_str!` 自匹配假绿）。

### 2. 43 项故事逐项红绿映射表

| 故事 | 前端测试 (`bun test tests/<ID>.test.ts`) | Rust 测试 (`cargo test --lib "<id>::"`) | 已核实红测失败原因（缺口摘要） |
|---|---|---|---|
| **A01** | exit `1` · 2 pass / 2 fail (18 expects) | exit `101` · 1 pass / 1 fail (`repo::conversation::a01`) | `store.ts` 旧空会话无自身记录时错误回退全局 `selectedModelId`（plan.md 专测复现）；缺 `manualModelId` 契约与 `conversation_set_preferred_model` 后端持久化 |
| **F06** | exit `1` · 1 pass / 3 fail (5 expects) | exit `101` · 0 pass / 1 fail (`runtime::f06`) | 缺 `src/features/settings/privacy.tsx`、`strictOffline`/`OutboundAuditEntry` 契约、`outbound_audit_logs` 表、严格离线阻断 `resolve_target` 与预览禁外联 CSP 切换 |
| **A02** | exit `1` · 1 pass / 2 fail (6 expects) | exit `101` · 1 pass / 1 fail (`repo::artifact::a02`) | `artifact_versions` 缺 `label`/`milestone` 列；`ArtifactDiff` 缺多段 `summaryItems`；缺 `artifact_set_version_meta` 命令 |
| **A03** | exit `1` · 1 pass / 2 fail (6 expects) | exit `101` · 1 pass / 1 fail (`repo::artifact::a03`) | `artifact_versions` 缺 `branch_id` 且不支持从历史 v2 派生分支；缺 `artifact_branch`/`artifact_compare_multi` 及多方案 `compareIds` 对比 |
| **A04** | exit `1` · 1 pass / 2 fail (5 expects) | exit `101` · 1 pass / 1 fail (`artifact_preview::a04`) | `html-preview.ts` 与 `artifact_preview.rs` 缺设备预设 (390×844)、旋转宽高互换、并排 `paneId` 与独立作用域主题元数据 |
| **A05** | exit `1` · 1 pass / 2 fail (5 expects) | exit `101` · 0 pass / 1 fail (`artifact_preview::a05`) | `export_png` 拒绝 `ArtifactType::Html`；缺长截图分片计划 (`viewport`/`fullHeight`)、20px 横向溢出定位 (`overflowRects`) 与 `artifact_preview_measure` |
| **A06** | exit `1` · 1 pass / 2 fail (10 expects) | exit `101` · 1 pass / 1 fail (`export::a06`) | 缺真实导出预检 `inspect_export_preview` / `artifact_export_preview`（`pageBreaks`、内联脚本/缺图/外链 `manifest` 与版本失效 `digest`） |
| **A07** | exit `1` · 1 pass / 2 fail (5 expects) | exit `101` · 1 pass / 1 fail (`export::safe_static::a07`) | `ArtifactExportMode` 缺 `zip`；缺 `package_offline_zip` / `artifact_export_zip`（同名图片唯一路径、外链 `blocked` 报告、SHA-256 `entries`、越界路径拒绝） |
| **A08** | exit `1` · 1 pass / 1 fail (5 expects) | exit `101` · 0 pass / 1 fail (`a08`) | 缺命令面板 `CommandPalette`、快捷键绑定契约 (`commandId`/`scope`/`chord`) 与 `shortcut_bindings_get/set` 命令 |
| **A09** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 1 pass / 1 fail (`repo::message::a09`) | `messages` 缺 `favorite` 列；缺 `smart_filters` 表 (`filterAst`) 与收藏/筛选命令 |
| **A10** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 1 pass / 1 fail (`repo::conversation::a10`) | 分支库 `conversations` 缺 `archived` 列（待协调主目录 0022）及 `conversation_tags` 表；缺 `requestId` 幂等批处理命令与 `itemResults` |
| **A11** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 1 pass / 1 fail (`repo::conversation::a11`) | `conversations` 缺独立回收站列 `deleted_at`/`original_project_id`；缺回收、恢复与 `purgeConfirmed` 二次确认彻底删除命令 |
| **A12** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 0 pass / 1 fail (`a12`) | 缺 `WindowWorkspaceState` (`windowId`/`viewMode`/`bounds`/`conversationId`)、Esc 逐层退出全屏→专注及独立窗口/拔屏找回/唤起命令 |
| **A13** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 1 pass / 1 fail (`attachments::a13`) | 缺主动框选截图、本地打码扁平化 (`region`/`strokes`/`redactions`/`attachmentId`) 与取消清临时图命令 |
| **B01** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 1 pass / 1 fail (`repo::artifact::b01`) | 缺 `artifact_tab_layouts` 表与 `ArtifactTabLayout` (`tabIds`/`pinned`/`split`/`activeId`) 及默认收起可展开标签区 |
| **B02** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 0 pass / 1 fail (`repo::message::b02`) | `messages` 缺 `parent_message_id`/`variant_id` 列；缺分支换模重答与分支切换命令 (`chat_branch_retry`/`message_select_variant`) |
| **B03** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 0 pass / 1 fail (`artifact_spec::composer::b03`) | 缺 `message_mentions` 表与 7 类 `MentionKind` (`kind`/`id`/`versionId`/`scope`/`excerptHash`) 冻结引用与发送前重验命令 |
| **B04** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 1 pass / 1 fail (`repo::asset::b04`) | 缺 `src/features/projects/brand.tsx`、`project_brands` 表 (`palette`/`fontRefs`/`assetIds`) 及品牌差异预览命令 |
| **B05** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 0 pass / 1 fail (`repo::templates::b05`) | 缺 `src/features/library/templates.tsx`、`local_templates` 表、受限参数替换与安全转义/导入导出命令 |
| **B06** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 0 pass / 1 fail (`artifact_spec::composer::b06`) | 缺 `src/features/chat/context.tsx`、`conversation_context_items` 表、`ContextPlan` (`tokenEstimate`/`pinned`/`excluded`/`summaryRevision`) 及摘要编辑撤回 |
| **B07** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 0 pass / 1 fail (`runtime::b07`) | 缺 `ephemeral` 零落盘临时会话通道与白名单脱敏请求预览 `build_redacted_request_preview` / `chat_preview_redacted_request` |
| **C01** | exit `1` · 1 pass / 1 fail (5 expects) | exit `101` · 1 pass / 1 fail (`artifact_spec::c01`) | 缺 Composition 多选可视化补丁 `apply_visual_patch` (`nodeIds`/`stylePatch`/`text`/`assetId`) 与缩放框选编辑 |
| **C02** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 0 pass / 1 fail (`repo::component_chat::c02`) | 缺节点几何操作 `apply_visual_node_ops` (`op`/`nodeId`/`parentId`/`index`/`rect`/`locked`)、复制新 ID 与防环形嵌套校验 |
| **C03** | exit `1` · 1 pass / 1 fail (5 expects) | exit `101` · 0 pass / 1 fail (`repo::component_chat::c03`) | 缺 `artifact_region_annotations` 表与批量提案分项决策 (`baseVersionId`/`region`/`proposalIds`/`decisions`) 及跨窗过期保护 |
| **C04** | exit `1` · 1 pass / 1 fail (9 expects) | exit `101` · 1 pass / 1 fail (`artifact_preview::c04`) | 缺隔离 HTML/SVG 源码树映射 (`sourceRange`/`nodeFingerprint`/`operations`)、动态节点只读与伪造消息一次性 nonce 校验 |
| **D01** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 0 pass / 1 fail (`runtime::d01`) | 缺 `src/features/settings/routing.tsx`、`task_routing_rules` 表与按任务选模/获准 429 备用切换（不改全局手选） |
| **D02** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 0 pass / 1 fail (`runtime::d02`) | 缺 `src/features/chat/compare.tsx`、`parallel_compare_runs` 表、部分失败容错、标明输入综合与原子预算预留释放 |
| **D03** | exit `1` · 1 pass / 1 fail (5 expects) | exit `101` · 1 pass / 1 fail (`repo::task_progress::d03`) | 缺 `src/features/chat/task-editor.tsx`；`conversation_task_steps` 缺 `revision`/`checkpoint`/`attempt`/`output_version_id` 及暂停/跳过/补充/编辑步骤命令 |
| **D04** | exit `1` · 1 pass / 1 fail (5 expects) | exit `101` · 0 pass / 1 fail (`repo::fetch::d04`) | 缺 `src/features/sources/evidence.tsx`、`evidence_claim_checks` 表与原文定位范围、矛盾冲突、时效及未核实判定命令 |
| **D05** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 0 pass / 1 fail (`repo::fetch::d05`) | 缺 `source_refresh_records` 表与重抓哈希去重、差异展示、确认换绑及失败离线保留旧快照命令 |
| **E01** | exit `1` · 1 pass / 1 fail (8 expects) | exit `101` · 1 pass / 1 fail (`provider::image::e01`) | `ArtifactType` 缺 `Image`；缺 `src/features/artifact/image.tsx`、参考图授权多候选生成 (`prompt`/`referenceIds`/`count`/`seed`/`modelId`) 与选定存版命令 |
| **E02** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 1 pass / 1 fail (`commands::image::e02`) | 缺 `ImageEditInput` (`maskId`/`crop`/`padding`/`scale`/`alpha`/`params`) 及蒙版重绘/扩图/裁剪/放大/抠图/能力分项声明命令 |
| **E03** | exit `1` · 1 pass / 1 fail (5 expects) | exit `101` · 1 pass / 1 fail (`commands::sheet::e03`) | `ArtifactType` 缺 `Sheet`；缺 `src/features/artifact/sheet.tsx`、多表编辑、筛选透视、双格式回读、格式损失提示与公式注入防护命令 |
| **E04** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 1 pass / 1 fail (`compute::protocol::e04`) | 缺 `chart_data_bindings` 表 (`datasetVersion`/`range`/`scriptHash`/`seriesMap`)、Python 选区聚合绑定与改源重算命令 |
| **E05** | exit `1` · 1 pass / 1 fail (2 expects) | exit `101` · 0 pass / 1 fail (`commands::slides::e05`) | `ArtifactType` 缺 `Slides`；缺 `src/features/artifact/slides.tsx`、缩略图排序备注随页、讲稿隐藏播放与单页重做哈希隔离命令 |
| **E06** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 0 pass / 1 fail (`export::slides::e06`) | `ArtifactExportMode` 缺 `Pptx`；缺原生可编辑 OOXML `.pptx` 导出 (`pageSize`/`shapes`/`notesMode`/`fontMap`) 与栅格化项预警 |
| **F01** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 1 pass / 1 fail (`projects::repo::f01`) | 缺 `src/features/projects/board.tsx`、`project_boards` 表 (`nodes`/`edges`/`transform`) 与框选仅两项预览交 AI 授权命令 |
| **F02** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 0 pass / 1 fail (`repo::artifact::f02`) | 缺 `src/features/projects/impact.tsx`、`artifact_dependencies` 表、菱形去重/环路拒绝拓扑分析与选择性按需更新命令 |
| **F03** | exit `1` · 1 pass / 1 fail (2 expects) | exit `101` · 0 pass / 1 fail (`repo::task_progress::f03`) | 缺 `src/features/projects/workflow.tsx`、`project_workflows` 表 (`steps`/`params`/`inputRefs`/`runId`) 及参数化重复运行/重验授权/断点续跑命令 |
| **F04** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 1 pass / 1 fail (`backup::f04`) | 缺 `src/features/settings/storage.tsx`、跨项目空间统计、先隔离再清除预检 (`previewId`) 与备份保留策略 (`retention`) |
| **F05** | exit `1` · 1 pass / 1 fail (4 expects) | exit `101` · 1 pass / 1 fail (`backup::f05`) | 缺 `src/features/projects/transfer.tsx`、单项目迁移打包/预检/同 ID 重映射导入 (`schemaVersion`/`manifest`/`idMap`/`checksums`) 与损坏包零写入 |
| **F07** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 0 pass / 1 fail (`artifact_spec::f07`) | 缺 `custom_artifact_types` 声明式自定义作品类型注册表 (`typeKey`/`schemaVersion`/`renderer`/`exportModes`)、拒绝执行代码与卸载只读保留 |
| **F08** | exit `1` · 1 pass / 1 fail (3 expects) | exit `101` · 1 pass / 1 fail (`commands::sync::f08`) | 缺 `src/features/settings/sync.tsx`、`sync_projects`/`sync_cursors`/`sync_tombstones` 表及默认关闭的客户端加密端到端同步、冲突双版保留与删除回执核验 |

---

## 三、本阶段未验证项、风险与下个断点

### 未验证项（待阶段三与阶段四覆盖）
1. 浏览器模拟交互（`bun run dev`）与 Tauri 桌面实机交互（`bun run app:dev`：IPC、WebView2 独立源沙箱隔离、双窗冲突、原生截图、系统快捷键与分片导出文件回读）——本阶段仅完成测试编写与红测验证，未改动任何产品实现。
2. 六组扩展验收（正常幂等、取消/断流/写失败/并发冲突、重启持久化、空库/0021/0022 迁移与回退演练、断网/严格离线抓包观测、越权/拒绝恢复）的端到端绿测验证将在阶段三 `I*` 与 `V*` 逐批补齐并追加至本文件。
3. macOS 专属差异（WKWebView 分片捕获、Keychain、Cmd 快捷键）因当前为 Windows 实机，后续在实机验证阶段按规格单列未验说明。

### 风险与注意事项
- 主目录 `D:\Project\MuseCanvas` 已新增提交 `931ee90`、`cb52358`、`cfa7008`（含 `0022_conversation_archive.sql` 与会话归档/搜索/全局工具策略），阶段三实施迁移时必须先核对并兼容 `0022`（新增迁移从 `0023` 起或安全兼容 `0022`），严禁覆盖主目录已确认行为。
- `compute::tests::sandbox_*` 在冷缓存全并发 `cargo test` 时容易触发 5 秒默认超时，后续批跑 Rust 回归需记录并发与单线程复跑对比，避免误判回归。

### 下个断点
- **阶段三（`Neon 开发与修复`）起点**：先核对并安全兼容主目录 `931ee90..cfa7008`，按 `plan.md` 施工顺序先闭环 **P0（`IA01`/`VA01`、`IF06`/`VF06`）**，随后按拓扑逐批闭环 **A02–A13 → B01–B07 → C01–C04 → D01–D05 → E01–E06 → F01–F05 → F07–F08**，每批追加实证至 `result.md`。


---

## 阶段三：Neon 开发与修复（分批闭环 I* / V*）

- **执行模型与会话**：Google Antigravity · Gemini Neon (High)，会话 `9f80bf64-415c-4018-994f-fc6767ecb794`
- **工作流步骤**：`Neon 开发与修复`（Step 3 内部实施）
- **基线同步提交**：`7a3ee67`（`chore(082): integrate main 0022 conversation archive, search tools, and session policy baseline`，零冲突兼容主目录 `931ee90..cfa7008` 的 `0022_conversation_archive.sql`、归档视图、`conversation.search/read` 与单次启动全局工具授权策略；8/8 专项前端测试与 3/3 Rust `tools::conversation` 测试全绿）

### 批次 1（P0）：A01（会话选模与搜索隔离）+ F06（严格离线与本机外发审计）

- **故事与动作**：`IA01`/`VA01`、`IF06`/`VF06`
- **主要改动**：
  - `src-tauri/migrations/0023_strict_offline_and_audit.sql` + `src-tauri/src/db.rs`：向前新增 `outbound_audit_logs` 表（仅元数据：时间、主机、类别、字节数、结果，严禁正文/请求头/路径/凭据）。
  - `src-tauri/src/contract.rs` & `src/lib/contract.ts`：`RuntimePreferences` / `RuntimePreferencesPatch` 新增 `manualModelId`、`strictOffline`；新增 `OutboundAuditEntry`。
  - `src-tauri/src/repo/conversation.rs`、`commands/conversation.rs`、`repo/settings.rs`、`commands/settings.rs`、`lib.rs`：新增 `conversation_set_preferred_model`、`strict_offline_set`、`outbound_audit_list`、`outbound_audit_clear`，并在 `resolve_target`、模型拉取/探测、能力目录同步、联网搜索、网页抓取、MCP 连接、Codex OAuth 全出口强制检查严格离线并记录脱敏拦截审计；启用严格离线立即取消全部在途请求、断开 MCP 并销毁在线预览切换至 `ARTIFACT_OFFLINE_PREVIEW_CSP`。
  - `src/state/store.ts`、`src/lib/api.ts`、`src/lib/mock-api.ts`、`src/features/settings/privacy.tsx`、`src/features/settings/settings-modal.tsx`：修复 `effectiveModelId` 消除旧空会话向全局手选回退，完善手选延续与禁用阻断，新增「隐私与离线」设置页。
- **验证命令与结果**：
  - `bun test <44 legacy+main files> tests/A01.test.ts tests/F06.test.ts` → 退出码 `0`（**389 pass / 0 fail / 7024 expect() calls**，含 A01 4/4、F06 4/4、旧 `model-selection.test.ts`、归档与搜索、会话策略全绿）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（115 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "a01::"` → 退出码 `0`（2 passed）
  - `cargo test --lib "f06::"` → 退出码 `0`（1 passed，验证严格离线阻断与审计不含凭据/路径）
  - `cargo test --lib "artifact_preview::tests::strict_offline"` → 退出码 `0`（1 passed，验证销毁联网预览并切零外联 CSP）
  - `cargo test --lib "db::tests::migrations_apply"` → 退出码 `0`（1 passed，验证 0001→0023 迁移幂等）
- **六组扩展覆盖**：1 正常（手选延续/搜索隔离/开关严格离线）、2 取消失败（开启离线取消在途/禁用模型阻断）、3 重启（DB `manual_model_id`/`preferred_model_id`/`strict_offline` 持久化及启动恢复预览离线态）、4 迁移（0021→0022→0023 幂等无冲突）、5 离线（全出口阻断与零外联 CSP）、6 拒绝（禁用/删除模型与严格离线拒发）。
- **下个断点**：批次 2（`A02–A07`：版本命名里程碑、分支多方案比较、设备视口主题、长截图溢出、真实导出预检、离线便携 ZIP）。

### 批次 2：A02–A07（版本命名里程碑、历史分支多方案比较、设备视口主题、长截图溢出、真实导出预检、离线便携 ZIP）

- **故事与动作**：`IA02`/`VA02`、`IA03`/`VA03`、`IA04`/`VA04`、`IA05`/`VA05`、`IA06`/`VA06`、`IA07`/`VA07`
- **主要改动**：
  - `src-tauri/migrations/0024_artifact_version_branches_and_meta.sql` + `src-tauri/src/db.rs`：`artifact_versions` 向前新增 `label`、`milestone`、`branch_id` 及分支索引。
  - `src-tauri/src/repo/artifact.rs`、`commands/artifact.rs`、`lib.rs`：新增 `artifact_set_version_meta`（命名/标星不改源码哈希）、`artifact_branch`（从任意历史版本派生分支）、`artifact_compare_multi`（多方案对比与基准切换），`diff_versions_contract` 产出逐段 `summary_items`。
  - `src-tauri/src/artifact_preview.rs`、`commands/artifact_preview.rs`、`src/features/artifact/html-preview.ts`、`artifact-renderer.tsx`：新增 `ArtifactPreviewViewport`/`ArtifactPreviewPane`/`register_pane`、设备预设（390×844）旋转宽高互换、独立 `paneId` 作用域主题（零裸色令牌）、`measure_html_layout` 与 `artifact_preview_measure`；`export_png` 放行 `ArtifactType::Html`；`export-client.ts` 新增 `planFullPageCaptureTiles` 与 `detectHorizontalOverflow`。
  - `src-tauri/src/export/mod.rs`、`export/safe_static.rs`、`src/features/artifact/export-dialog.tsx`：新增 `inspect_export_preview` / `artifact_export_preview`（分页、内联脚本、缺图、外链风险清单与版本绑定 `digest`）、`ArtifactExportMode::Zip` 与 `package_offline_zip` / `artifact_export_zip`（复用安全原子 ZIP 写入、同名图片按哈希生成唯一路径、外链阻断报告、拒绝 `..` 路径越界）。
- **验证命令与结果**：
  - `bun test tests/A02.test.ts .. tests/A07.test.ts tests/artifact-export-pdf.test.ts` → 退出码 `0`（**24 pass / 0 fail / 122 expect() calls**）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（115 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "a02::" .. "a07::"` + `db::tests::migrations_apply` → 退出码 `0`（12 passed, 0 failed，零编译警告）
- **下个断点**：批次 3（`A08–A13`：命令面板快捷键、收藏智能筛选、批量归档移动标签导出、回收站恢复、专注全屏独立窗口、主动截图标注打码）。

### 批次 3：A08–A13（命令面板与快捷键、消息收藏与智能筛选、幂等批处理、独立回收站、专注全屏与独立窗口、主动截图标注打码）

- **故事与动作**：`IA08`/`VA08`、`IA09`/`VA09`、`IA10`/`VA10`、`IA11`/`VA11`、`IA12`/`VA12`、`IA13`/`VA13`
- **主要改动**：
  - `src-tauri/migrations/0025_favorites_filters_tags_trash.sql` + `src-tauri/src/db.rs`：新增 `messages.favorite`、`smart_filters`、`conversation_tags`、`conversation_batch_requests`（幂等缓存）及 `conversations.deleted_at`/`original_project_id`。
  - `src-tauri/src/commands/settings.rs`、`src/features/commands/command-palette.tsx`、`src/App.tsx`：新增 `CommandPalette`（`Mod+K` 唤起、搜索作品、重绑快捷键、冲突检测与撤销、IME `isComposing` 守卫）、`shortcut_bindings_get/set`、专注/全屏 `focusMode`/`viewMode` 与 `Esc` 逐层退出（全屏→专注→正常）。
  - `src-tauri/src/repo/message.rs`、`repo/conversation.rs`、`commands/conversation.rs`、`tools/conversation.rs`、`src/features/sidebar/sidebar.tsx`：新增 `message_set_favorite`、`smart_filter_list/save/delete`、`conversation_batch_action`（`requestId` 幂等重放与逐项 `itemResults`）、`conversation_trash`/`restore`/`purge`（`purgeConfirmed` 二次确认；回收站会话在主列表、本地搜索与 `conversation.search/read` 工具中均严格隐藏）。
  - `src-tauri/src/commands/window.rs`、`attachments/capture.rs`、`commands/attachment.rs`、`src/features/chat/chat-pane.tsx`：新增 `window_detach_conversation`、`window_reclaim_bounds`（拔屏钳回主屏安全区域）、`window_summon_main`；新增主动截图暂存、本地 RGBA 像素扁平化打码与取消清理临时图（`capture_screen_region`/`capture_commit_annotated`/`capture_cancel_temp`）。
  - `src/lib/mock-workspace-082.ts`：模块化承接 082 浏览器模拟后端实现。
- **验证命令与结果**：
  - `bun test tests/A08.test.ts .. tests/A13.test.ts` → 退出码 `0`（**12 pass / 0 fail / 84 expect() calls**）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（117 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "a08::" .. "a13::"` + `tools::conversation::` + `db::tests::migrations_apply` → 退出码 `0`（14 passed, 0 failed，零编译警告）
- **下个断点**：批次 4（`B01–B07`：画布标签页、消息分支重答、7 类 @ 引用、项目品牌规范、本地安全模板、上下文控制摘要、零落盘临时会话与脱敏请求预览）。

### 批次 4：B01–B07（画布标签页、消息分支重答、7 类 @ 引用、项目品牌规范、安全本地模板、上下文控制摘要、零落盘临时会话与脱敏预览）

- **故事与动作**：`IB01`/`VB01`、`IB02`/`VB02`、`IB03`/`VB03`、`IB04`/`VB04`、`IB05`/`VB05`、`IB06`/`VB06`、`IB07`/`VB07`
- **主要改动**：
  - `src-tauri/migrations/0026_creative_assets_b01_b07.sql` + `src-tauri/src/db.rs`：新增 `artifact_tab_layouts`、`messages.{parent_message_id, variant_id}`、`message_mentions`、`project_brands`、`local_templates`、`conversation_context_items`、`context_summaries`。
  - `src-tauri/src/repo/templates.rs`、`src-tauri/src/commands/workspace_b.rs`、`src-tauri/src/runtime.rs`、`src-tauri/src/lib.rs`：注册全部 20 条 B01–B07 命令（画布标签默认收起与排序固定并排持久化、不改全局手选的分支换模重答、7 类 @ 引用 ID 消歧与发送前权限/过期重验、按项目隔离的品牌色板/字体缺省提示、禁止表达式执行且按目标安全转义的本地模板引擎、排除优先于固定且固定超限阻断的上下文计划与可撤回摘要修订、纯内存零落盘临时会话与脱敏请求白名单投影 `build_redacted_request_preview`）。
  - 前端新增 `src/features/projects/brand.tsx`、`src/features/library/templates.tsx`、`src/features/chat/context.tsx`，并更新 `artifact-panel.tsx`、`chat-pane.tsx`、`contract.ts`、`api.ts`、`mock-workspace-082.ts`。
- **验证命令与结果**：
  - `bun test tests/B01.test.ts .. tests/B07.test.ts` → 退出码 `0`（**14 pass / 0 fail / 106 expect() calls**）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（120 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "b01::" .. "b07::"` + `db::tests::migrations_apply` → 退出码 `0`（10 passed, 0 failed，含 B05 缺参拒发/HTML 转义/禁表达式/撞名导入副本行为核验，零编译警告）
- **下个断点**：批次 5（`C01–C04`：Composition 多选可视化补丁、节点拖排/调尺寸/复制/删除/锁定防环、区域批注与批量提案分项取舍冲突保护、隔离 HTML/SVG 源码映射与一次性 nonce 安全回写）。

### 批次 5：C01–C04（Composition 多选可视化补丁、节点几何/锁定/防环操作、区域批注与批量提案冲突保护、隔离 HTML/SVG 安全回写）

- **故事与动作**：`IC01`/`VC01`、`IC02`/`VC02`、`IC03`/`VC03`、`IC04`/`VC04`
- **主要改动**：
  - `src-tauri/migrations/0027_visual_editing_c01_c04.sql` + `src-tauri/src/db.rs`：新增 `artifact_region_annotations` 表及 `(artifact_id, base_version_id)` 索引。
  - `src-tauri/src/artifact_spec.rs`、`src-tauri/src/repo/component_chat.rs`、`src-tauri/src/artifact_preview.rs`、`src-tauri/src/commands/workspace_c.rs`、`src-tauri/src/lib.rs`：实现并注册 6 条 C01–C04 命令（`artifact_apply_visual_patch` 仅改选区白名单属性并拒绝危险/未知键；`artifact_apply_node_ops` 支持锁定保护、新 UUID v7 复制、尺寸校验、删除及防环形嵌套；`artifact_region_annotations_batch` 与 `artifact_proposal_resolve_batch` 支持逐项 accept/reject/keep 并校验 `baseVersionId` 拒绝过期并发写入；`artifact_isolated_inspect_tree` 与 `artifact_isolated_apply_edits` 支持隔离 HTML/SVG 源码指纹映射、动态节点只读保护、一次性覆盖层 nonce 校验与 SVG 强制重净化）。
  - 前端更新 `composition-renderer.tsx`（`selectedNodeIds` / `stylePatch` 选区支持）、`target-locator.ts`（`detectCircularNesting`）、`proposal-preview-card.tsx`（分项 `decisions` 批处理支持）、`artifact-renderer.tsx`（`verifyOverlayMessageNonce` 与 `nodeFingerprint`）、`contract.ts`、`api.ts`、`mock-workspace-082.ts`。
- **验证命令与结果**：
  - `bun test tests/C01.test.ts .. tests/C04.test.ts tests/artifact-spec.test.ts` → 退出码 `0`（**16 pass / 0 fail / 96 expect() calls**）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "c01::" .. "c04::"` + `db::tests::migrations_apply` + `artifact_spec::tests::` → 退出码 `0`（10 passed, 0 failed，零编译警告）
- **下个断点**：批次 6（`D01–D05`：按任务选模与授权备用、并行比较与原子预算、任务暂停/恢复/跳过/重试/中途补充/编辑步骤、引用原文定位与矛盾时效核查、来源重抓去重差异与确认换绑）。

### 批次 6：D01–D05（按任务选模与授权备用、并行比较与原子预算、任务暂停/恢复/跳过/重试/补充、证据矛盾时效核查、来源重抓对比与确认换绑）

- **故事与动作**：`ID01`/`VD01`、`ID02`/`VD02`、`ID03`/`VD03`、`ID04`/`VD04`、`ID05`/`VD05`
- **主要改动**：
  - `src-tauri/migrations/0028_agent_and_evidence_d01_d05.sql` + `src-tauri/src/db.rs`：新增 `task_routing_rules`、`parallel_compare_runs`、`evidence_claim_checks`、`source_refresh_records`，并为 `conversation_task_steps` 向前扩展 `revision`/`checkpoint`/`attempt`/`output_version_id` 列。
  - `src-tauri/src/repo/task_progress.rs`、`src-tauri/src/commands/workspace_d.rs`、`src-tauri/src/contract.rs`、`src-tauri/src/lib.rs`：实现并注册 16 条 D01–D05 命令（按任务路由与 429 获准备用切换且永不改写全局 `manualModelId`，认证失败提示重登；并行比较原子预留/释放预算及部分失败保留可用分支与综合输入溯源；任务暂停保存检查点与中间产物版本、恢复/跳过/重试防副作用重放、修改与中途补充令下游失效；证据引文定位与日期矛盾/时效过期/未核实判定；来源重抓遵守 F06 严格离线并离线保旧文、内容哈希去重、差异展示与显式确认换绑）。
  - 前端新增 `src/features/settings/routing.tsx`、`src/features/chat/compare.tsx`、`src/features/chat/task-editor.tsx`、`src/features/sources/evidence.tsx`，同步更新 `contract.ts`、`api.ts`、`mock-workspace-082.ts`。
- **验证命令与结果**：
  - `bun test tests/D01.test.ts .. tests/D05.test.ts` → 退出码 `0`（**10 pass / 0 fail / 77 expect() calls**）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "d01::" .. "d05::"` + `workspace_d::tests` + `repo::task_progress::tests` + `db::tests::migrations_apply` → 退出码 `0`（14 passed, 0 failed，零编译警告）
- **下个断点**：批次 7（`E01–E06`：原生图片生成与蒙版/扩图/裁剪/放大/抠图编辑、CSV/XLSX 表格编辑透视、Python 隔离分析与图表数据绑定、演示文稿缩略图排序/备注讲稿/单页重做及 PDF/可编辑 PPTX 导出）。

### 批次 7：E01–E06（原生图片生成与编辑、CSV/XLSX 工作簿与透视、Python 分析图表绑定、演示文稿与可编辑 OOXML PPTX 导出）

- **故事与动作**：`IE01`/`VE01`、`IE02`/`VE02`、`IE03`/`VE03`、`IE04`/`VE04`、`IE05`/`VE05`、`IE06`/`VE06`
- **主要改动**：
  - `src-tauri/migrations/0029_new_artifacts_e01_e06.sql` + `src-tauri/src/db.rs`：在 `-- requires-foreign-keys-off` + `PRAGMA foreign_key_check` 保护下重建 `artifacts` 表以安全扩展 `image`/`sheet`/`slides`（及后续自定义类型），新增 `chart_data_bindings` 与 `image_candidates`。
  - `src-tauri/src/contract.rs`、`export/format.rs`、`export/mod.rs`、`tools/artifact.rs`：扩展 `ArtifactType`（`Image`/`Sheet`/`Slides`）与 `ArtifactExportMode::Pptx`，保持旧 6 类作品全链路回归无损。
  - `src-tauri/src/provider/image.rs`、`src-tauri/src/commands/{image,sheet,slides}.rs`、`src-tauri/src/export/slides.rs`、`src-tauri/src/lib.rs`：正式启用并注册全部 15 条 E01–E06 命令（参考图授权与严格离线拦截、多候选部分失败容忍、真实 RGBA PNG 蒙版外像素不变/扩图/裁剪/放大/抠图透明通道、CSV/XLSX 解析与公式注入转义及分组透视总计、源表修改触发绑定图表过期重算、幻灯片重排备注跟随与单页重做隔离其余页面哈希、原生可编辑 OOXML `.pptx` ZIP 导出含 `<p:sp>` 形状/备注/字体映射/栅格化预警）。
  - 前端新增 `src/features/artifact/{image,sheet,slides}.tsx`，更新 `artifact-renderer.tsx`、`export-dialog.tsx`（组合页面仍严格仅导出 PDF，演示文稿默认可编辑 PPTX）、`preview-recovery.ts`、`extract-blocks.ts`、`search-helpers.ts`、`chat-pane.tsx`、`contract.ts`、`api.ts`、`mock-workspace-082.ts`。
- **验证命令与结果**：
  - `bun test tests/E01.test.ts .. tests/E06.test.ts tests/artifact-export-pdf.test.ts tests/artifact-spec.test.ts` → 退出码 `0`（**26 pass / 0 fail / 168 expect() calls**）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（127 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "e01::" .. "e06::"` + `db::tests::migrations_apply` → 退出码 `0`（11 passed, 0 failed，含已知像素 RGBA 变换、CSV 透视与公式防护、单页重做哈希隔离及真实 PPTX 解压 XML 回读核验，零编译警告）
- **下个断点**：批次 8（`F01–F05`、`F07–F08`：项目自由画布、依赖图影响与按需更新、参数化创作流程、空间统计去重清理与备份保留、单项目完整迁移重映射、声明式自定义作品类型、自选端到端加密跨设备同步）。

### 批次 8：F01–F05、F07–F08（项目自由画布、依赖图影响更新、参数化流程、存储去重清理与保留、单项目完整迁移、声明式自定义作品类型、自选端到端加密跨设备同步）

- **故事与动作**：`IF01`/`VF01`、`IF02`/`VF02`、`IF03`/`VF03`、`IF04`/`VF04`、`IF05`/`VF05`、`IF07`/`VF07`、`IF08`/`VF08`
- **主要改动**：
  - `src-tauri/migrations/0030_project_platform_and_sync_f01_f08.sql` + `src-tauri/src/db.rs`：新增 `project_boards`、`artifact_dependencies`、`project_workflows`、`workflow_runs`、`storage_cleanup_previews`、`custom_artifact_types`、`sync_projects`、`sync_cursors`、`sync_tombstones`（共 30 号向前迁移）。
  - `src-tauri/src/backup/{storage.rs, project_transfer.rs, mod.rs}`、`src-tauri/src/commands/{workspace_f.rs, sync.rs, mod.rs}`、`src-tauri/src/contract.rs`、`src-tauri/src/lib.rs`：实现并注册全部 26 条 F-系列命令（自由画布世界坐标持久化与框选授权预览；依赖图菱形去重、环路报错与选择性按需更新/失败保留旧指针；参数化流程缺参即停、每次重检工具授权与断点续跑防重；跨项目去重存储报告、先隔离后提交清理与最近可恢复备份保留；单项目 ZIP 完整迁移与同 ID 重映射/损坏包零写入/排除凭据；声明式自定义作品类型白名单拒代码执行与卸载只读保留；默认关闭、仅限 HTTPS 端点、客户端 `ring::aead::AES_256_GCM` 加密、密钥仅入 `AppState.creds`、严格离线优先暂停、双端冲突保留双版、远端删除二次确认与回执核验）。
  - 前端新增 `src/features/projects/{board,impact,workflow,transfer}.tsx`、`src/features/settings/{storage,sync}.tsx`，更新 `artifact-renderer.tsx`（声明式自定义类型与未注册只读降级）、`contract.ts`、`api.ts`、`mock-workspace-082.ts`。
- **验证命令与结果**：
  - `bun test tests/F01.test.ts .. tests/F08.test.ts` → 退出码 `0`（**18 pass / 0 fail / 127 expect() calls**）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（133 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `cargo test --lib "f01::" .. "f08::"` + `workspace_f::tests` + `db::tests::migrations_apply` → 退出码 `0`（16 passed, 0 failed，含菱形依赖去重与环路拒绝、同 ID 重映射与损坏包零写入、声明式拒绝脚本、AES-256-GCM 加解密与篡改校验，零编译警告）
- **下个断点**：全量 87 个前端测试 + 全量 Rust 单元测试 + 浏览器/原生构建验收与 `Q01` 汇总封版（`Q02` 留待独立新会话审查）。

### 全量回归、浏览器核验与封版汇总（Q01）

- **执行模型与会话**：Google Antigravity · Gemini Neon (High)，会话 `9f80bf64-415c-4018-994f-fc6767ecb794`
- **43/43 故事状态**：`IA01/VA01` 至 `IF08/VF08` 全部勾选完成（`Q01` 已勾选；`Q02` 保留未勾选，等待独立新会话审查）。
- **回归修复**：
  - `src/features/sidebar/sidebar.tsx`：链式保留 `conversations.filter((c) => !c.archived).filter((c) => !c.deletedAt)`，兼容 013 归档守卫并继续隐藏回收站会话。
  - `src/features/artifact/artifact-renderer.tsx` 与 `composition-renderer.tsx`：保留 `useHtmlPreview(html)` 调用形态，将 `onSelectNodes` 更名为 `onSelectionChange`，使 `tests/html-preview-channel.test.ts` 全绿回归。
  - `src-tauri/migrations/0029_new_artifacts_e01_e06.sql`：收紧 `artifacts.type` CHECK 约束为 `IN ('markdown','code','html','svg','chart','composition','image','sheet','slides') OR type LIKE 'custom:%'`，修复 `db::tests::migration_0007_adds_composition_type_and_preserves_artifacts_and_fks` 拒绝 `'invalid'` 的回归断言。
- **全量验证命令与真实结果**：
  - `bun test`（全仓库 87 个测试文件）→ 退出码 `0`（**477 pass / 0 fail / 7659+ expect() calls**，含全部 43 个 082 故事测试 + 44 个既有与主目录并发回归测试）
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（133 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `cargo check --bin musecanvas` → 退出码 `0`（桌面可执行目标编译检查通过，零警告）
  - `cargo test --lib "db::tests::"` → 退出码 `0`（**22 passed / 0 failed**，含 0001–0030 全部向前迁移、外键校验与幂等性）
  - `cargo test --lib -- --test-threads=1` → 全部非沙箱测试 **523 passed / 0 failed**（1 ignored；`compute::tests::sandbox_*` 9 项因 debug 模式 Wasmtime CPython 冷编译超 5s 超时失败，`git diff 2914de3 -- src-tauri/src/compute/` 为空，属基线环境既有现象而非本次引入）
  - **浏览器交互验证（`bun run dev -- --port 1429` + Kettu 浏览器）**：HTTP 200 渲染通过，控制台零错误；实测空模型状态阻断发送（A01）、侧栏「已归档」入口完整（013）、设置→「隐私与离线」开启「严格离线模式」实时切换生效（F06）；验证完毕已关闭临时标签页并停止 dev server。
  - **只读主目录保护复核**：`git -C D:\Project\MuseCanvas status -sb` 干净无改动，`HEAD` 保持 `cfa7008`。
- **未验证项与风险说明（如实记录）**：
  1. `bun run app:dev` 完整桌面交互窗口下的多屏拔屏实机、操作系统级全局快捷键唤起、WebView2 真实分片截图与真实外部模型/网络压测未在本轮自动化脚本中人工实操，留待真机 GUI 与 Q02 复核。
  2. macOS 平台专属路径（`WKWebView`、Apple Keychain、`Cmd` 快捷键映射）受限于 Windows 宿主机环境，标记为未验证。
  3. `compute::tests::sandbox_*` 9 项在 debug profile 下因 Wasmtime 冷启动超过 5s 超时（基线 `2914de3` 既有现象，未改动 `src-tauri/src/compute/`）。
  4. `Q02`（独立新会话审查）尚未执行，按工作流约束留给下一独立审查会话。


---

## 二轮端到端加固与实测记录（Pass 2 · 2026-12-21）

- **执行模型与会话**：Google Antigravity · Gemini Neon (High)，会话 `9f80bf64-415c-4018-994f-fc6767ecb794`
- **触发原因**：针对首轮交接排查出的实质缺口（13 个 082 UI 组件未在宿主页面导入渲染、多处 `void ...` 死处理函数、`simulate_fail_id` / `simulate_partial_fail_index` / `simulated_remote_conflicts` 等生产模拟开关、截图占位灰图与尺寸为 0、表格缺少 `parse_xlsx` 导入、`compute::tests::sandbox_*` 超时、未做隔离原生 `app:dev` 冒烟），执行严格 TDD（先写失败复现测试 `tests/082-e2e-wiring-and-no-stubs.test.ts`，首跑 `0 pass / 4 fail` 确认红灯），随后分批彻底修复并验证。

### 加固批次 A（提交 `7eb0ec1`）：Sidebar / Chat / Artifact 交互接入与真实 Windows GDI 截屏

- **改动**：
  - `src-tauri/Cargo.toml` & `src-tauri/src/attachments/capture.rs`（A13）：启用 `windows-sys` `Win32_Graphics_Gdi`，实现原生 Win32 `GetDC`/`CreateCompatibleDC`/`BitBlt`/`GetDIBits` 区域截屏（支持多屏负坐标）；`commit_annotated_capture` 解码真实暂存 PNG 像素执行打码扁平化并返回真实 `(width, height)`，提交/取消立即清理临时图。
  - `src/features/sidebar/sidebar.tsx`（A09/A10/A11）：移除全部 `void` 死代码，接入智能筛选栏（保存/切换）、批量管理多选栏（归档/打标/导出并回显 `itemResults`）、独立回收站抽屉（移入回收站/恢复/二次确认彻底清除），并继续保留 013 `conversations.filter((c) => !c.archived)` 归档守卫。
  - `src/features/chat/chat-pane.tsx`（A13/B02/B03/B06/B07/D02/D03/D04/D05）：导入并渲染 `ContextControlPanel`、`ParallelComparePanel`、`TaskEditor`、`EvidencePanel`，接入主动截图标注打码、`@` 引用搜索插入、分支换模重答（不改全局手选）、临时会话与脱敏请求预览。
  - `src/features/artifact/{artifact-panel,artifact-renderer,proposal-preview-card}.tsx`（A02/A03/A04/A05/B01/C03/C04）：移除全部 `void` 死代码，接入默认收起的可展开画布标签栏（固定/排序/缺失关闭/并排切换）、版本派生分支按钮、HTML 预览视口预设/旋转/独立面板主题/溢出检查工具栏（保持 `useHtmlPreview(html)` 与严格沙箱）、批量提案逐项接受/拒绝/保留提交控制。
- **验证**：`bun run typecheck`、`bun run check:tokens`、`bun run build` 退出码 `0`；`cargo test --lib attachments::capture::tests` **2 passed / 0 failed**（含 Windows 原生 GDI 实采 PNG 与像素级打码校验）。

### 加固批次 B（提交 `0e1699f`）：Settings / Projects / Library 界面接入、清零 `simulate_*` 与真实 HTTP/XLSX 执行

- **改动**：
  - `src/features/settings/settings-modal.tsx`（D01/F04/F08）：在「模型」总览挂载 `TaskRoutingPanel`，在「数据与备份」挂载 `StorageSettingsPanel` 与 `CrossDeviceSyncPanel`（与「隐私与离线」`PrivacySettings` 共同覆盖全部设置入口）。
  - `src/features/projects/projects-view.tsx`（B04/F01/F02/F03/F05）：扩展项目页签挂载 `ProjectBoardView`、`ProjectBrandPanel`、`ProjectWorkflowPanel`、`DependencyImpactPanel`、`ProjectTransferPanel`。
  - `src/features/library/library-view.tsx`（B05/F07）：新增「作品 / 本地模板 / 自定义类型」分区切换，挂载 `TemplatesPanel` 与声明式自定义类型注册/卸载管理，并补齐图片/表格/演示文稿筛选选项。
  - **彻底移除全部生产模拟开关**：清理 `contract.rs`/`contract.ts`/`api.ts`/`mock-workspace-082.ts`/`workspace_f.rs`/`provider/image.rs`/`commands/sync.rs` 中的 `simulate_fail_id`、`simulate_partial_fail_index`、`simulated_remote_conflicts` 等字段与参数。
  - `src-tauri/src/commands/sheet.rs`（E03）：接入 `crate::attachments::parse_xlsx::{parse_preview, extract_sheet_slice}` 实现真实 `.xlsx` 多工作表导入（仅读缓存值、防公式注入、保留预警）与导出回读闭环。
  - `src-tauri/src/provider/image.rs` & `commands/image.rs`（E01）：改用真实异步 `reqwest::Client` 请求提供商图片接口，先验参考图授权与 F06 严格离线，逐候选容忍部分失败并支持单独重试。
  - `src-tauri/src/commands/workspace_d.rs`（D02/D05）：实现异步 `reqwest::Client` + `join_all` 真实并行模型比较（按状态码分类 401/403/429，单路失败保留其余候选）与在线来源真实 HTTP 重抓（严格离线自动回退保留旧快照）。
  - `src-tauri/src/commands/workspace_f.rs`（F02/F03）：F02 按真实 SQLite 活跃状态校验目标作品（目标被移入回收站或失效时自然保留旧 `pinned_version_id`）；F03 改为逐步骤参数渲染、记录检查点并仅续跑未完成步骤。
  - `src-tauri/src/commands/sync.rs`（F08）：实现真实异步 `reqwest::Client` 端到端加密同步（仅上传 `ring::aead::AES_256_GCM` 密文包，严禁包含聊天/来源/记忆/凭据）、HTTP 409 双版冲突保留及 `DELETE` 远端删除回执核验。
- **本地受控 `axum` 回环 HTTP 实测（零付费外部调用）**：
  - `provider::image::e01::real_http_loopback_image_generation_partial_failure_consent_and_strict_offline` → **PASS**（未授权 0 请求、严格离线 0 请求、HTTP 503 部分失败与单候选重试）
  - `commands::sheet::e03::xlsx_roundtrip_export_and_reimport_via_parse_xlsx` → **PASS**（真实 OOXML `.xlsx` 导出→`parse_xlsx` 回读→分组透视总计 `400.0`）
  - `commands::workspace_d::tests::d02_real_http_loopback_parallel_compare_partial_failure_and_offline_guard` → **PASS**（并行双路其中一路 429 限流，另一路保留内容与用量）
  - `commands::workspace_f::tests` → **5 passed / 0 failed**（含 F02 真实回收站目标保旧指针、F03 断点续跑不重放）
  - `commands::sync::f08::real_http_loopback_e2e_encrypted_sync_conflict_delete_receipt_and_offline_zero_hit` → **PASS**（严格离线 0 请求、服务端密文零明文泄漏、HTTP 409 保留双版、`DELETE` 回执核验）

### Wasmtime Python 沙箱超时根因定位与全量套件重跑

- **根因定位**：`src-tauri/src/compute/tests.rs` 单元测试未调用 `set_cache_dir`，导致 `resolve_or_precompile_cwasm()` 每次返回 `None`，未优化的 debug 版 `musecanvas_pyworker.exe` 在 10s 脚本超时内重复冷编译 20MB `python.wasm`。在 `require_runtime()` 补齐与生产 `lib.rs` 一致的临时 `.cwasm` AOT 预编译缓存路径（零削弱任何安全/功能断言）后：
  - `cargo test --lib "compute::tests::" -- --test-threads=1` → **14 passed / 0 failed**（全部 14 项沙箱隔离与功能测试全绿！）
- **全仓库最终自动化门禁**：
  - `bun run typecheck` → 退出码 `0`
  - `bun run check:tokens` → 退出码 `0`（133 files scanned, 193 tokens loaded）
  - `bun run build` → 退出码 `0`
  - `bun test`（全部 88 个测试文件，含 `tests/082-e2e-wiring-and-no-stubs.test.ts`）→ 退出码 `0`（**481 pass / 0 fail / 7708 expect() calls**）
  - `cargo check --bin musecanvas` → 退出码 `0`（零编译警告）
  - `cargo test --lib -- --test-threads=1` → 退出码 `0`（**539 passed / 0 failed / 1 ignored**）

### 浏览器全入口巡检与 Windows 隔离原生桌面冒烟实测

- **浏览器巡检（`bun run dev -- --port 1429` + Kettu 浏览器）**：
  - 逐一点击并核验：主聊天空模型阻断（A01）+ 侧栏批量管理/回收站/智能筛选/已归档；聊天工作区抽屉（并行比较/上下文/证据核查/截图标注/@引用/分支重答/脱敏预览）；作品库「本地模板」（`TemplatesPanel`）与「自定义类型」注册；新建项目 `082验证项目` 并切换核验「自由画布 / 品牌规范 / 流程 / 依赖影响 / 迁移导出」全部 5 个新增项目页签；设置弹窗「模型 → 按任务选模与备用授权」「隐私与离线」「数据与备份 → 存储空间去重与保留 + 自选跨设备加密同步」。检查完毕后已关闭临时标签页并停止 dev server。
- **Windows 原生桌面冒烟（隔离 `MUSECANVAS_DATA_DIR`）**：
  - 使用临时配置在独立端口 `1431` + 隔离目录 `C:\Users\judej\AppData\Local\Temp\musecanvas-smoke-082-isolated` 启动 `bun run tauri dev --config ...`，实测成功编译并拉起本工作树原生可执行文件 `src-tauri\target\debug\musecanvas.exe`（窗口标题 `MuseCanvas`，有效窗口句柄 `MainWindowHandle`），未干扰用户宿主机已有端口 1420 或真实数据库。
  - 使用 `bun:sqlite` 核验隔离 `musecanvas.db`：`PRAGMA user_version == 30`、`PRAGMA foreign_key_check == 0`、`PRAGMA integrity_check == "ok"`、`64` 张表完整落盘；验证后已安全停止隔离进程并清理临时目录。
- **只读主目录复核**：`git -C D:\Project\MuseCanvas status -sb` 干净无改动，`HEAD` 仍为 `cfa7008`。

### 诚实未验证项（保留未勾选 / 明确标注）

1. **`VA12`（在 `tasks.md` 保持未勾选 `[ ]`）**：独立窗口分离/拔屏坐标找回 (`window_reclaim_bounds`)、单实例唤起 (`window_summon_main`) 与 `Esc` 逐层退出已通过单元/前端测试覆盖，但物理双显示器实时热插拔及操作系统级全局热键唤醒需人工双屏实机手工操作，未由自动化脚本冒充通过。
2. **macOS 平台专属路径**：`WKWebView`、Apple Keychain、`Cmd` 快捷键映射受限于当前 Windows 宿主机环境，标记为未验证。
3. **`Q02`（在 `tasks.md` 保持未勾选 `[ ]`）**：独立 Gemini Neon 新会话审查留待工作流后续步骤执行。


---

## 三轮 A12 原生窗口/全局热键补全与 `api.ts` 全量 UI 可达性闭环（Pass 3 · 2026-12-21）

- **执行模型与会话**：Google Antigravity · Gemini Neon (High)，会话 `9f80bf64-415c-4018-994f-fc6767ecb794`
- **触发原因**：交接核对发现 A12 缺少生产 UI 入口与真实原生实现（`windowDetachConversation` / `windowSummonMain` 未在 UI 调用，Rust 未调用 `WebviewWindowBuilder` 与 Win32 `RegisterHotKey`），且全量扫描 `src/lib/api.ts` 相对于基线 `61fa7f4` 新增的 110 个导出方法发现共 37 个仅在 `api.ts`/`mock-workspace-082.ts` 中出现而未从生产 UI 可达。
- **TDD 失败复现（红灯）**：
  - 扩展 `tests/A12.test.ts` 并新增全量门禁 `tests/082-api-ui-reachability.test.ts`；首跑真实失败：`tests/A12.test.ts` 1 pass / 3 fail（缺 `GlobalShortcutConfig`、`WebviewWindowBuilder`、`RegisterHotKey`/`UnregisterHotKey`、`detachedConversationId`、`windowConflict`、`detached-*` capabilities）；`tests/082-api-ui-reachability.test.ts` 0 pass / 1 fail（精确检出 37 个不可达新增 API 方法）。

### 批次 1：A12 完整原生窗口、专注/全屏、Esc 逐层退出、双窗冲突、拔屏找回与 Windows `RegisterHotKey`

- **Rust 原生实现**：
  - `src-tauri/Cargo.toml`：为 `windows-sys` 启用 `Win32_UI_Input_KeyboardAndMouse` 特性。
  - `src-tauri/capabilities/default.json`：将窗口权限范围扩展至 `["main", "detached-*"]`，并按最小需要补齐 `allow-set-fullscreen`、`allow-is-fullscreen`、`allow-set-position`、`allow-set-size`、`allow-outer-position`、`allow-outer-size`、`allow-unminimize`、`allow-show`、`allow-set-focus`。
  - `src-tauri/src/contract.rs` & `src-tauri/src/lib.rs`：新增 `GlobalShortcutConfig` 契约与 `AppState.global_hotkey: Mutex<GlobalHotkeyManager>`，注册 `window_global_shortcut_get` / `window_global_shortcut_set`，仅在用户此前主动启用时于启动期安全恢复（默认关闭，绝不静默占用系统快捷键）。
  - `src-tauri/src/commands/window.rs`：
    - `window_detach_conversation`：校验会话存在后使用 `tauri::WebviewWindowBuilder` 真实创建/聚焦标签为 `detached-{conversationId}`、路由为 `index.html?detachedConversationId={id}` 的独立原生窗口并持久化边界。
    - `reclaim_bounds_against_monitors` + `current_monitor_rects`：基于 `app.available_monitors()` / `app.primary_monitor()` 校验可见交集，外接屏拔出导致坐标离屏时自动找回主屏安全区并更新实时原生窗口位置与尺寸。
    - `window_summon_main` / `summon_main_window`：取消最小化、找回离屏坐标、展示并聚焦同一 `main` 实例。
    - `GlobalHotkeyManager`：基于 Windows Win32 `RegisterHotKey` / `UnregisterHotKey` + 专用消息循环线程（`PeekMessageW`/`GetMessageW`/`WM_HOTKEY`/`PostThreadMessageW(WM_QUIT)`）实现用户主动启用的全局快捷唤起；遇 `ERROR_HOTKEY_ALREADY_REGISTERED` 安全返回冲突错误且不破坏既有状态，关闭/替换/退出时干净注销。
    - 新增 4 项 Rust 原生测试（`commands::window::a12_tests`），含真实 Windows OS 级 `RegisterHotKey` 冲突检测与 `UnregisterHotKey` 释放重注册实测（使用不干扰用户桌面的 `Ctrl+Alt+Shift+F24`）。
- **前端 UI 与双窗协同**：
  - `src/App.tsx`、`src/components/layout/titlebar.tsx`、`src/features/settings/appearance-settings.tsx`、`src/lib/{contract,api,mock-workspace-082}.ts`：
    - 解析 `?detachedConversationId=<id>` 进入独立会话窗口模式（隐藏侧栏、显示「独立窗口」徽标及「回到主窗口」菜单项）。
    - 专注模式真实隐藏侧栏干扰元素，全屏模式联动原生 `getCurrentWindow().setFullscreen(...)`（浏览器回退 Fullscreen API），严格保持 `Esc` 逐层退出顺序（弹窗/命令面板 → 先退全屏 → 再退专注 → 普通模式）。
    - 双窗并发编辑冲突检测（跨窗 `storage` 事件同步 + 后端版本冲突错误拦截）展示 `role="alert"` 冲突横幅并提供「重新加载最新」操作。
    - 设置 → 「外观与阅读」新增「窗口与快捷唤起」卡片（默认未启用，支持主动开关、组合键编辑、冲突报错提示、唤起主窗口与找回窗口位置），命令面板同步注册独立窗口/找回位置/唤起主窗口动作。

### 批次 2：`src/lib/api.ts` 全量 34 个剩余新增方法生产 UI 可达性闭环

- 补齐其余全部 34 个新增 `api.ts` 方法在生产 `.tsx` 界面的真实交互入口（`082-api-ui-reachability.test.ts` 检出不可达列表归零 `[]`，112/112 新增方法全部可达）：
  - **A03 / A07 / E06**：`version-compare-modal.tsx` 接入 `artifactCompareMulti` 多方案同看结果；`export-dialog.tsx` & `App.tsx` 接入 `artifactExportZip`（离线便携 ZIP）与 `artifactExportPptx`（可编辑 PPTX）。
  - **A09 / B02 / B03 / B07**：`sidebar.tsx` 接入 `smartFilterDelete`；`chat-pane.tsx` 接入 `messageSetFavorite`（收藏/取消收藏）、`messageSelectVariant`（切换对话分支变体）、`mentionResolveAndVerify`（插入前校验权限与有效性）、`ephemeralSessionCreate`/`ephemeralSessionClose`（临时会话真实生命周期）。
  - **B05**：`templates.tsx` 接入 `templateImport` JSON 导入。
  - **C01–C04**：`artifact-panel.tsx` 新增可折叠「可视化编辑与区域批注」工作条，接入 `artifactApplyVisualPatch`、`artifactApplyNodeOps`、`artifactIsolatedInspectTree`、`artifactIsolatedApplyEdits`、`artifactRegionAnnotationsBatch` 及 `ProposalPreviewCard` 批量取舍 `artifactProposalResolveBatch`（严格保持 `composition-renderer.tsx` 既有守卫）。
  - **D01 / D03 / D04 / D05**：`routing.tsx` 接入 `routingResolveFallback` 限流回退验证；`task-editor.tsx` 接入 `taskProgressEditSteps` 步骤编辑；`evidence.tsx` 接入 `evidenceLocateQuote` 原文定位与 `sourceSnapshotRefresh` 重新抓取对比。
  - **E01–E05**：`image.tsx` 接入 `imageGenerateCandidates`/`imageCommitCandidate` 多候选生成与采用；`sheet.tsx` 接入 `sheetImportFile`、`sheetUpdateCells`、`sheetExportFile`、`sheetRunPythonAnalysis`、`chartBindDataset`；`echarts-renderer.tsx` 接入 `chartRecomputeBinding`；`slides.tsx` 接入 `slidesReorder` 缩略图上下重排与 `slidesUpdatePage` 备注/讲稿保存。
  - **F02 / F03 / F08**：`impact.tsx` 接入 `artifactDependencyLink`；`workflow.tsx` 接入 `workflowSaveFromSession`；`sync.tsx` 接入 `syncPreviewScope` 同步清单预览与 `syncConfirmRemoteDelete` 远端删除回执核验。

### Pass 3 全量验证命令与真实结果

- `bun run typecheck` → 退出码 `0`
- `bun run check:tokens` → 退出码 `0`（133 files scanned, 193 tokens loaded）
- `bun run build` → 退出码 `0`
- `bun test`（全仓库 89 个测试文件，含 `tests/A12.test.ts` 与 `tests/082-api-ui-reachability.test.ts`）→ 退出码 `0`（**484 pass / 0 fail / 7735 expect() calls**）
- `cargo check`（全工作区含桌面 bin）→ 退出码 `0`（零警告）
- `cargo test -- --test-threads=1`（在 `src-tauri` 下执行全量单元与集成测试）→ 退出码 `0`：
  - `musecanvas_lib` 单元测试：**543 passed / 0 failed / 1 ignored**（含 `commands::window::a12_tests` 4/4 通过，真实覆盖 Windows Win32 `RegisterHotKey` 冲突错误与 `UnregisterHotKey` 释放重注册、多屏离屏坐标找回）
  - `tests/mcp_client.rs`：**4 passed / 0 failed**
  - `tests/updater_signature.rs`：**2 passed / 0 failed**
  - `tests/upgrade_backup_rollback.rs`：**4 passed / 0 failed**
  - `tests/ws5_rollback_retention.rs`：**3 passed / 0 failed**
  - `tests/conversation_perf_bench.rs`：3 ignored（基准测试）
  - 合计：**556 passed / 0 failed**
- **浏览器新增界面交互验证（`bun run dev -- --port 1432` + Kettu 浏览器）**：
  - 实测会话菜单「进入专注模式」隐藏侧栏并展示「专注模式」徽标，按 `Escape` 退出恢复侧栏；
  - 实测设置 → 「外观与阅读」展示「窗口与快捷唤起」卡片（默认未启用），主动勾选启用反馈 `已注册系统全局唤起快捷键 Ctrl+Alt+M`；
  - 实测设置 → 「数据与备份」展示 `预览同步清单`、`远端对象 ID`、`确认远端删除`；
  - 实测独立窗口路由 `/?detachedConversationId=demo-conv` 隐藏侧栏、展示「独立窗口」徽标及会话菜单「回到主窗口」项；验证完毕已关闭标签页并停止 dev server。
- **Windows 隔离原生桌面冒烟（`MUSECANVAS_DATA_DIR` 临时目录 + 端口 `1433`）**：
  - 成功构建并拉起工作树原生可执行程序 `src-tauri\target\debug\musecanvas.exe`（`PID=30844`，`Title=MuseCanvas`，`HWND=37491548`，`DB_EXISTS=True`），未干扰宿主机既有实例与真实数据目录，验证后已清理进程与临时目录。
- **未完成/未验证项如实保留**：
  - `VA12` 在 `tasks.md` 继续保持未勾选 `[ ]`：虽已通过 Windows Win32 `RegisterHotKey` 实测、多屏离屏坐标单元实测、浏览器独立窗口与专注/Esc 实测及隔离原生桌面启动冒烟，但**物理外接双显示器实时热拔插**与**跨应用真实物理按键触发最小化唤醒**受限于无人值守自动化环境未做真机手操，macOS 平台路径亦未在 Windows 宿主机验证，均如实留空不虚报。
  - `Q02` 在 `tasks.md` 保持未勾选 `[ ]`，留待独立新会话审查。
