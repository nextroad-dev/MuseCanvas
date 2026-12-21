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
