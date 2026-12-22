# 082 · 全量实施计划

## 基线与审批

Codex 只交规划。用户审阅通过后，Google Antigravity 的 Gemini Neon（gemini-4-neon，建议 high）先写测试，再实现，再由独立新会话的同型号审查。各步记录实际模型和会话，无法使用即报告阻塞，禁止替代。仅 Kettu 调度。

Windows PowerShell 7，D:\Project\MuseCanvas 为只读核对源，工作流指定工作树和分支承载提交。两处起点 61fa7f4。工作树缺 AGENTS.md 和 specs，已读主目录本机规则、工作树 .specify/memory 下 constitution.md、design.md、design-system.md 及主目录设计差异。活动目录至 013，archive 至 081，采用 082。按本次明确提交要求仅例外纳入三份文档，保持忽略配置。

G 为所有故事的前置检查。每轮前后在两处记录 git status -sb、git diff --stat、git diff --cached --stat、HEAD、相关未跟踪文件哈希。主目录复查 24 个修改、7 个未跟踪条目，期间新增 titlebar.tsx、message-blocks.ts、projects-view.tsx、src/features/archive/ 和 tests/conversation-archive-and-search.test.ts 等并发变化。全清单含设计、store、App、聊天、侧栏、api/mock、双端契约、命令、repo、db、runtime、tools 和可靠性测试。特别保护 0022_conversation_archive.sql、conversation-search-v1.md、tools/conversation.rs、sidebar-helpers.ts、new-chat-and-session-policy.test.ts。禁止 reset、清理、暂存他人文件或整文件覆盖。按最新差异逐块对照主目录 012/013 和本分支，在隔离副本试合并并跑回归，仅移植已核实且获授权的依赖，遇并发变化重新比对，未能集成明确列阻塞。保留归档可找回、搜索工具按权过滤、工具策略单次启动全局且重启询问、搜索开关逐会话。store.ts 旧空会话回退全局须专测。

## 原则与共同契约

1. 本地优先。React 19 严格 TS 管交互，src/state/store.ts 管状态，src/lib/api.ts 和 mock-api.ts 同步。Tauri 2 命令在 src-tauri/src/lib.rs 注册，经 commands 校验、AppState 和 Mutex 访问 repo。厂商差异仅入 provider 的 ProviderAdapter，流式统一 StreamChunk，requestId 关联 CancellationToken。401/403、429、其他非成功、传输错误分别归认证、限流、厂商、网络。
2. 隔离。凭据只经 credential.rs 到 Credential Manager 或 Keychain。授权先于文件、网络、MCP、原生捕获，最小 capabilities。F06 在 Rust 所有出口和预览协议先行检查，切换离线销毁联网预览、清连接并重建禁外联 CSP，拦截重定向和后台更新，外部工具无法保证断网时禁用。前端按钮仅反映状态。
3. 规格审批。按 spec.md 编号和 tasks.md 矩阵执行，唯一计划为本文件。用户审阅重点为可展开标签、长期同步端点与密钥配对、原生截图及快捷键权限、新格式依赖。拟先验证 WebView2/WKWebView 分片捕获、系统快捷键、本地 OOXML 读写和图像编解码的许可、体积及双平台兼容。新增远端托管、权限扩大、破坏性迁移或重要方案变化须修订后重审。
4. 可验证。src/lib/contract.ts 与 src-tauri/src/contract.rs 成对修改，camelCase、UUID v7、Unix 毫秒、AppResult/AppError。矩阵字段是各操作最小增量。读取按 scope + id + revision，写入携 requestId、目标和 expectedRevision，返回新 revision、结果引用和警告。重复请求返回既有结果，冲突返回当前版本供重载或另存，拒绝、取消和超限有可辨错误。长任务按 requestId、seq、stage、progress 传事件，终态唯一，丢弃迟到事件。共享 JSON 正反例双端往返，拒绝跨项目 ID、未知操作与越界值。

## 存储、迁移和回退

矩阵每行适用以下对应策略，组合功能继承依赖策略。当前分支迁移至 0021，预留并协调主目录 0022，实施时重查最大值，顺序新增 src-tauri/migrations/NNNN_*.sql，在 src-tauri/src/db.rs 同步列表和嵌入。仅向前，保持外键、级联与 SET NULL。先在副本备份并试恢复，再做事务升级，校验 foreign_key_check、数量和哈希。中断重开幂等。回退先冻结写入、另存新增数据，关闭功能读旧字段，若旧程序不兼容则恢复升级前库和配套文件到新目录核验切换，保留原库，禁止向下改表。

- L 本机偏好按用户、会话或窗口分键，兼读 muse-model 及会话键，缺省取安全空值。规范化后写新版键，失败沿用旧值，回退忽略新增布局和快捷键。
- M 新增关系表按父 ID 和修订建索引，旧数据缺行视作无标记、无授权、无同步。归档与删除独立字段。批处理逐项事务并记录结果，回退禁写新表，保留关联。
- V 追加不可变版本和父边，旧线性历史按原序读，根无父。旧类型约束若需扩展，用新关联表或事务复制校验后切换。小内容入库，大对象先写临时文件验哈希再原子改名，事务提交路径、大小、哈希与指针。失败回收无引用文件，恢复追加版本。旧端遇未知类型只读保留，禁止覆盖。
- T 请求或临时态无需历史回填，敏感临时内容仅内存。导出使用用户选定路径旁临时文件，确认后原子替换，取消清理，失败保原文件。启动清理本应用遗留临时项。

## 施工顺序与关键实现

先 G、A01 和 F06，随后 A02–13、B、C、D、E、F01–05、F07–08。每批依矩阵拓扑执行，F06 在每批补测新出口。测试阶段先交全量红测与已有绿测清单，开发阶段按行闭环。

- A 使用版本父边和结构化差异，二进制按缩略图及元数据比较。设备视口固定 CSS 像素，主题仅作用目标。受控静态测量副本报告布局，原生捕获冻结动画、按 DPI 拼片，无法测量明确提示。导出一次生成候选文件，预览和保存复用同一摘要，分页或内容改变重算。静态 ZIP 解析 CSS 与嵌套引用，限深限量，获准资源按哈希改写，剥脚本和外联，输出遗漏清单。命令注册表统一菜单与快捷键，窗口共享版本检查，主动截图先本地扁平化遮盖。
- B 消息按父链装配，引用按版本冻结并在发送时重验权限。模板限定类型和占位符，禁止表达式执行。排除优先于固定，压缩前过滤，标明估算与实际差异。请求查看从最终载荷白名单投影。临时模式绕过持久仓储、自动记忆、恢复队列和诊断正文。
- C 先以 Composition 稳定 ID 和受限补丁完成编辑，再在隔离源解析 HTML/SVG 源码树，可信外层覆盖选择框，按几何与指纹映射。动态歧义只读。批量接受在同一基版事务验证锁和依赖。依 AGENTS、design.md 和 html-preview.ts 处理旧设计系统的冲突，HTML 独立协议只允许 allow-scripts，专用 CSP，禁止同源、导航、弹窗、表单、下载、主 DOM、存储和 IPC，SVG 净化静态空沙箱。消息核验窗口、一次性标识、结构和大小，不授予命令权限。主 CSP 不放宽。
- D 以能力、授权、预算依次过滤，原子预留各路最大用量，未知价格不能承诺金额上限。暂停停止派发并保存检查点，在途不可逆操作先核对结果再重试。修改步骤令下游失效。引用存原文范围与摘要，区分抓取时间、发布日期及证据判断，刷新保留旧绑定。
- E 扩展 ArtifactType、artifact_spec.rs、repo/artifact.rs、artifact-renderer.tsx、库索引、导出与备份全链路，每类都测生成或导入、编辑、存版、恢复、重启、预览、导出回读。图片适配能力分项声明。表格复用 attachments/parse_csv.rs 和 parse_xlsx.rs 的安全解析，保留类型和工作表，不执行宏、外链和公式注入。Python 仅授予选区副本，隔离进程限资源和时间，无法隔离则拒绝。演示用分页对象树，文本框和形状映射原生 OOXML 元素。
- F 画布存世界坐标和边，更新前拓扑排序并预览差异，流程仅保存参数和步骤，运行时再授权。清理按所有历史、回收站、备份引用计数，先隔离再清除。迁移包校验大小、路径、链接和哈希，暂存重映射 ID 后事务导入，凭据重新配置。扩展仅声明式白名单渲染。同步用本地变更队列、版本游标、删除标记和冲突副本，按规格逐项过滤后加密。

界面使用 src/styles/globals.css 语义令牌、共享 ui、@/components/icons/muse 第五版图标与减弱动效。逐层 Esc、焦点恢复、深浅色和最小窗口均纳入浏览器与原生检查。

## 验证与交接

每项先 bun test 对应文件，Rust 在 src-tauri 下 cargo test 对应过滤名并确认实际执行数。每批根目录运行 bun test、bun run typecheck、bun run check:tokens、bun run build，在 src-tauri 下 cargo test 和 cargo check。bun run dev 浏览器以模拟数据逐项交互，bun run app:dev 在隔离测试配置下复核真实 IPC、持久化、权限、窗口、预览隔离及文件回读。Windows 实机必测，macOS 相关差异单列，缺环境标未验。无需发布或打安装包。
