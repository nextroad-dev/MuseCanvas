# 082 · 任务与验收矩阵

- [x] G 按 plan.md 核对工作树、模型身份、旧库副本、并发差异与基线命令。记录原有失败。

每行关联 spec.md 同号独立场景，前置列均传递依赖 G。文件为主要修改或新建路径，另按计划同步公共契约、注册、存储和测试。L/M/V/T 对应计划的迁移与回退。每行三项按以下编号分别勾选。

- R 加故事号为 Neon 测试任务。在 tests/故事号.test.ts（如 tests/A01.test.ts）及所列 Rust 模块的 cfg(test) 同号小写测试组编写可重跑断言。纯前端项在原生边界验证关联行为。缺口先复现真实行为失败，保留命令、夹具、期望与实得，不能用空断言、缺依赖或语法错误冒充。已有能力先留绿色回归。
- I 加故事号为 Neon 实施任务。对应 R 完成且前置实现通过后，按契约补缺并回跑。已有行为验证通过可保留原实现，记录依据。
- V 加故事号为 Neon 验收任务。逐动作复核规格，执行下方六组用例及批次检查。每项均写入 result.md，证据不足不勾选。

| 故事与任务 | 前置 | 前端入口 | Rust 入口 | 策略 | 契约增量 |
|---|---|---|---|---|---|
| A01 保持会话选模与搜索隔离 | G | src/state/store.ts | src-tauri/src/repo/conversation.rs | L | manualModelId,conversationId,searchEnabled |
| A02 为版本命名、标里程碑并读差异摘要 | G | src/features/artifact/artifact-panel.tsx | src-tauri/src/repo/artifact.rs | M | versionId,label,milestone,baseId |
| A03 从历史分支并比较多个方案 | A02 | src/features/artifact/version-compare-modal.tsx | src-tauri/src/repo/artifact.rs | V | parentId,branchId,compareIds |
| A04 按设备旋转、并排试主题 | G | src/features/artifact/html-preview.ts | src-tauri/src/artifact_preview.rs | L | width,height,theme,paneId |
| A05 截长图并定位溢出 | A04 | src/features/artifact/export-client.ts | src-tauri/src/artifact_preview.rs | T | viewport,fullHeight,overflowRects |
| A06 查看真实导出、分页及脚本资源风险 | A04 | src/features/artifact/export-dialog.tsx | src-tauri/src/export/mod.rs | T | versionId,mode,pageBreaks,manifest,digest |
| A07 离线携带 ZIP | A06 | src/features/artifact/export-client.ts | src-tauri/src/export/safe_static.rs | T | entries,relativePath,sha256,blocked |
| A08 搜索命令并改快捷键 | G | src/App.tsx | src-tauri/src/lib.rs | L | commandId,scope,chord |
| A09 收藏消息和保存智能筛选 | A01 | src/features/sidebar/sidebar.tsx | src-tauri/src/repo/message.rs | M | messageId,favorite,filterAst |
| A10 批量归档、移动、打标签及导出 | A09 A06 | src/features/sidebar/sidebar.tsx | src-tauri/src/repo/conversation.rs | M | ids,action,target,requestId,itemResults |
| A11 回收和恢复会话 | A10 | src/features/sidebar/sidebar.tsx | src-tauri/src/repo/conversation.rs | M | deletedAt,originalProjectId,purgeConfirmed |
| A12 专注、全屏、独立窗口与快捷唤起 | A08 | src/App.tsx | src-tauri/src/lib.rs | L | windowId,viewMode,bounds,conversationId |
| A13 主动截图标注并提问 | A12 | src/features/chat/chat-pane.tsx | src-tauri/src/attachments/mod.rs | T | region,strokes,redactions,attachmentId |
| B01 固定、排序、恢复及并排画布标签 | A03 | src/features/artifact/artifact-panel.tsx | src-tauri/src/repo/artifact.rs | L | tabIds,pinned,split,activeId |
| B02 分支对话并换模型重答 | A01 | src/features/chat/chat-pane.tsx | src-tauri/src/repo/message.rs | V | parentMessageId,variantId,modelId |
| B03 用 @ 精确引用创作资料 | B02 A03 | src/features/chat/chat-pane.tsx | src-tauri/src/composer.rs | M | kind,id,versionId,scope,excerptHash |
| B04 按项目管理品牌规范与资源库 | B03 | src/features/projects/brand.tsx | src-tauri/src/repo/asset.rs | M | projectId,palette,fontRefs,assetIds |
| B05 编辑本地模板、替参及导入导出 | B04 | src/features/library/templates.tsx | src-tauri/src/repo/templates.rs | V | schemaVersion,params,defaults,assetHashes |
| B06 控制上下文用量、固定排除和压缩摘要 | B03 | src/features/chat/context.tsx | src-tauri/src/composer.rs | M | tokenEstimate,pinned,excluded,summaryRevision |
| B07 临时会话并检查脱敏请求 | B06 | src/features/chat/chat-pane.tsx | src-tauri/src/runtime.rs | T | ephemeral,redactedPreview,requestId |
| C01 点选框选 Composition 并改文字样式图片 | B04 | src/features/artifact/composition-renderer.tsx | src-tauri/src/artifact_spec.rs | V | nodeIds,stylePatch,text,assetId |
| C02 拖排、调整尺寸、复制删除与锁定 | C01 | src/features/artifact/target-locator.ts | src-tauri/src/repo/component_chat.rs | V | op,nodeId,parentId,index,rect,locked |
| C03 区域批注、批量提案、逐项取舍与恢复 | C02 | src/features/artifact/proposal-preview-card.tsx | src-tauri/src/repo/component_chat.rs | V | baseVersionId,region,proposalIds,decisions |
| C04 在隔离 HTML 和静态 SVG 中编辑 | C03 A05 | src/features/artifact/artifact-renderer.tsx | src-tauri/src/artifact_preview.rs | V | sourceRange,nodeFingerprint,operations |
| D01 按任务选模并授权备用 | A01 B06 | src/features/settings/routing.tsx | src-tauri/src/runtime.rs | M | taskKind,primaryId,allowedFallbacks,consent |
| D02 并行比较综合并限制预算 | D01 A03 | src/features/chat/compare.tsx | src-tauri/src/runtime.rs | M | runIds,budget,reserved,usage,synthesisId |
| D03 暂停恢复、跳过重试、补充、编辑步骤与保存中间产物 | D01 | src/features/chat/task-editor.tsx | src-tauri/src/repo/task_progress.rs | M | stepId,revision,checkpoint,attempt,outputVersionId |
| D04 定位原文并核查矛盾与时效 | B03 | src/features/sources/evidence.tsx | src-tauri/src/repo/fetch.rs | M | claimId,snapshotId,range,fetchedAt,verdict |
| D05 重新抓取并比较来源更新 | D04 D03 | src/features/sources/evidence.tsx | src-tauri/src/repo/fetch.rs | V | oldSnapshotId,newHash,diff,bindingId |
| E01 原生生成图片、参考图和多候选 | D02 B04 | src/features/artifact/image.tsx | src-tauri/src/provider/image.rs | V | prompt,referenceIds,count,seed,modelId |
| E02 蒙版重绘、扩图、裁剪、放大、抠图、比较及复用参数 | E01 | src/features/artifact/image.tsx | src-tauri/src/commands/image.rs | V | maskId,crop,padding,scale,alpha,params |
| E03 编辑 CSV/XLSX、筛选统计与透视 | B05 | src/features/artifact/sheet.tsx | src-tauri/src/commands/sheet.rs | V | sheets,columnTypes,cells,filters,pivot |
| E04 用 Python 分析并绑定图表 | E03 D03 | src/features/artifact/echarts-renderer.tsx | src-tauri/src/compute/protocol.rs | V | datasetVersion,range,scriptHash,seriesMap |
| E05 排序演示缩略图、套主题、写备注讲稿、播放及单页重做 | B05 C03 D01 | src/features/artifact/slides.tsx | src-tauri/src/commands/slides.rs | V | slideIds,theme,notes,script,slideRevision |
| E06 交付 PDF 和可编辑 PPTX | E05 A06 | src/features/artifact/export-dialog.tsx | src-tauri/src/export/slides.rs | T | pageSize,shapes,notesMode,fontMap |
| F01 在项目自由画布组织素材便签连线并框选交给 AI | B03 C02 | src/features/projects/board.tsx | src-tauri/src/projects/repo.rs | M | nodes,edges,transform,selection |
| F02 查看依赖影响并按需更新 | F01 D05 E04 | src/features/projects/impact.tsx | src-tauri/src/repo/artifact.rs | V | fromVersion,toVersion,affectedIds,updateSet |
| F03 将创作过程保存为参数化流程并重复运行 | F02 D03 B05 | src/features/projects/workflow.tsx | src-tauri/src/repo/task_progress.rs | V | steps,params,inputRefs,runId |
| F04 查看空间、去重并管理备份保留 | E06 E02 F02 | src/features/settings/storage.tsx | src-tauri/src/backup/mod.rs | M | hash,refCount,bytes,retention,previewId |
| F05 完整迁移项目 | F04 F03 | src/features/projects/transfer.tsx | src-tauri/src/backup/mod.rs | M | schemaVersion,manifest,idMap,checksums |
| F06 检查外发记录并开启严格离线 | G | src/features/settings/privacy.tsx | src-tauri/src/runtime.rs | M | offline,destination,category,bytes,outcome |
| F07 注册自定义作品类型 | F05 | src/features/artifact/artifact-renderer.tsx | src-tauri/src/artifact_spec.rs | V | typeKey,schemaVersion,renderer,exportModes |
| F08 自选跨设备同步 | F07 F06 | src/features/settings/sync.tsx | src-tauri/src/commands/sync.rs | M | endpoint,projectIds,cursor,tombstones,conflicts |

## 执行清单

- [x] RA01 保持会话选模与搜索隔离 · 编写场景测试
- [x] IA01 补齐行为并复跑 RA01
- [x] VA01 核验 A01 场景及边界并记录证据
- [x] RF06 检查外发记录并开启严格离线 · 编写场景测试
- [x] IF06 补齐行为并复跑 RF06
- [x] VF06 核验 F06 场景及边界并记录证据
- [x] RA02 为版本命名、标里程碑并读差异摘要 · 编写场景测试
- [x] IA02 补齐行为并复跑 RA02
- [x] VA02 核验 A02 场景及边界并记录证据
- [x] RA03 从历史分支并比较多个方案 · 编写场景测试
- [x] IA03 补齐行为并复跑 RA03
- [x] VA03 核验 A03 场景及边界并记录证据
- [x] RA04 按设备旋转、并排试主题 · 编写场景测试
- [x] IA04 补齐行为并复跑 RA04
- [x] VA04 核验 A04 场景及边界并记录证据
- [x] RA05 截长图并定位溢出 · 编写场景测试
- [x] IA05 补齐行为并复跑 RA05
- [x] VA05 核验 A05 场景及边界并记录证据
- [x] RA06 查看真实导出、分页及脚本资源风险 · 编写场景测试
- [x] IA06 补齐行为并复跑 RA06
- [x] VA06 核验 A06 场景及边界并记录证据
- [x] RA07 离线携带 ZIP · 编写场景测试
- [x] IA07 补齐行为并复跑 RA07
- [x] VA07 核验 A07 场景及边界并记录证据
- [x] RA08 搜索命令并改快捷键 · 编写场景测试
- [x] IA08 补齐行为并复跑 RA08
- [x] VA08 核验 A08 场景及边界并记录证据
- [x] RA09 收藏消息和保存智能筛选 · 编写场景测试
- [x] IA09 补齐行为并复跑 RA09
- [x] VA09 核验 A09 场景及边界并记录证据
- [x] RA10 批量归档、移动、打标签及导出 · 编写场景测试
- [x] IA10 补齐行为并复跑 RA10
- [x] VA10 核验 A10 场景及边界并记录证据
- [x] RA11 回收和恢复会话 · 编写场景测试
- [x] IA11 补齐行为并复跑 RA11
- [x] VA11 核验 A11 场景及边界并记录证据
- [x] RA12 专注、全屏、独立窗口与快捷唤起 · 编写场景测试
- [x] IA12 补齐行为并复跑 RA12
- [x] ~~VA12 核验 A12 场景及边界并记录证据（物理双屏热插拔与跨应用物理热键唤醒未在实机手工验证，暂不勾选）~~ **【已取消 2026-12-24：用户决定不再推进】**
- [x] RA13 主动截图标注并提问 · 编写场景测试
- [x] IA13 补齐行为并复跑 RA13
- [x] VA13 核验 A13 场景及边界并记录证据
- [x] RB01 固定、排序、恢复及并排画布标签 · 编写场景测试
- [x] IB01 补齐行为并复跑 RB01
- [x] VB01 核验 B01 场景及边界并记录证据
- [x] RB02 分支对话并换模型重答 · 编写场景测试
- [x] IB02 补齐行为并复跑 RB02
- [x] VB02 核验 B02 场景及边界并记录证据
- [x] RB03 用 @ 精确引用创作资料 · 编写场景测试
- [x] IB03 补齐行为并复跑 RB03
- [x] VB03 核验 B03 场景及边界并记录证据
- [x] RB04 按项目管理品牌规范与资源库 · 编写场景测试
- [x] IB04 补齐行为并复跑 RB04
- [x] VB04 核验 B04 场景及边界并记录证据
- [x] RB05 编辑本地模板、替参及导入导出 · 编写场景测试
- [x] IB05 补齐行为并复跑 RB05
- [x] VB05 核验 B05 场景及边界并记录证据
- [x] RB06 控制上下文用量、固定排除和压缩摘要 · 编写场景测试
- [x] IB06 补齐行为并复跑 RB06
- [x] VB06 核验 B06 场景及边界并记录证据
- [x] RB07 临时会话并检查脱敏请求 · 编写场景测试
- [x] IB07 补齐行为并复跑 RB07
- [x] VB07 核验 B07 场景及边界并记录证据
- [x] RC01 点选框选 Composition 并改文字样式图片 · 编写场景测试
- [x] IC01 补齐行为并复跑 RC01
- [x] VC01 核验 C01 场景及边界并记录证据
- [x] RC02 拖排、调整尺寸、复制删除与锁定 · 编写场景测试
- [x] IC02 补齐行为并复跑 RC02
- [x] VC02 核验 C02 场景及边界并记录证据
- [x] RC03 区域批注、批量提案、逐项取舍与恢复 · 编写场景测试
- [x] IC03 补齐行为并复跑 RC03
- [x] VC03 核验 C03 场景及边界并记录证据
- [x] RC04 在隔离 HTML 和静态 SVG 中编辑 · 编写场景测试
- [x] IC04 补齐行为并复跑 RC04
- [x] VC04 核验 C04 场景及边界并记录证据
- [x] RD01 按任务选模并授权备用 · 编写场景测试
- [x] ID01 补齐行为并复跑 RD01
- [x] VD01 核验 D01 场景及边界并记录证据
- [x] RD02 并行比较综合并限制预算 · 编写场景测试
- [x] ID02 补齐行为并复跑 RD02
- [x] VD02 核验 D02 场景及边界并记录证据
- [x] RD03 暂停恢复、跳过重试、补充、编辑步骤与保存中间产物 · 编写场景测试
- [x] ID03 补齐行为并复跑 RD03
- [x] VD03 核验 D03 场景及边界并记录证据
- [x] RD04 定位原文并核查矛盾与时效 · 编写场景测试
- [x] ID04 补齐行为并复跑 RD04
- [x] VD04 核验 D04 场景及边界并记录证据
- [x] RD05 重新抓取并比较来源更新 · 编写场景测试
- [x] ID05 补齐行为并复跑 RD05
- [x] VD05 核验 D05 场景及边界并记录证据
- [x] RE01 原生生成图片、参考图和多候选 · 编写场景测试
- [x] IE01 补齐行为并复跑 RE01
- [x] VE01 核验 E01 场景及边界并记录证据
- [x] RE02 蒙版重绘、扩图、裁剪、放大、抠图、比较及复用参数 · 编写场景测试
- [x] IE02 补齐行为并复跑 RE02
- [x] VE02 核验 E02 场景及边界并记录证据
- [x] RE03 编辑 CSV/XLSX、筛选统计与透视 · 编写场景测试
- [x] IE03 补齐行为并复跑 RE03
- [x] VE03 核验 E03 场景及边界并记录证据
- [x] RE04 用 Python 分析并绑定图表 · 编写场景测试
- [x] IE04 补齐行为并复跑 RE04
- [x] VE04 核验 E04 场景及边界并记录证据
- [x] RE05 排序演示缩略图、套主题、写备注讲稿、播放及单页重做 · 编写场景测试
- [x] IE05 补齐行为并复跑 RE05
- [x] VE05 核验 E05 场景及边界并记录证据
- [x] RE06 交付 PDF 和可编辑 PPTX · 编写场景测试
- [x] IE06 补齐行为并复跑 RE06
- [x] VE06 核验 E06 场景及边界并记录证据
- [x] RF01 在项目自由画布组织素材便签连线并框选交给 AI · 编写场景测试
- [x] IF01 补齐行为并复跑 RF01
- [x] VF01 核验 F01 场景及边界并记录证据
- [x] RF02 查看依赖影响并按需更新 · 编写场景测试
- [x] IF02 补齐行为并复跑 RF02
- [x] VF02 核验 F02 场景及边界并记录证据
- [x] RF03 将创作过程保存为参数化流程并重复运行 · 编写场景测试
- [x] IF03 补齐行为并复跑 RF03
- [x] VF03 核验 F03 场景及边界并记录证据
- [x] RF04 查看空间、去重并管理备份保留 · 编写场景测试
- [x] IF04 补齐行为并复跑 RF04
- [x] VF04 核验 F04 场景及边界并记录证据
- [x] RF05 完整迁移项目 · 编写场景测试
- [x] IF05 补齐行为并复跑 RF05
- [x] VF05 核验 F05 场景及边界并记录证据
- [x] RF07 注册自定义作品类型 · 编写场景测试
- [x] IF07 补齐行为并复跑 RF07
- [x] VF07 核验 F07 场景及边界并记录证据
- [x] RF08 自选跨设备同步 · 编写场景测试
- [x] IF08 补齐行为并复跑 RF08
- [x] VF08 核验 F08 场景及边界并记录证据

## 每行验收扩展

| 组 | 输入或故障 | 必查结果 |
|---|---|---|
| 1 正常 | 同号场景与重复操作 | 每个动作可观察，重放不重复提交 |
| 2 取消及失败 | 中途退出、断流、写失败或并发变更 | 原数据可读，无迟到覆盖，重试可控 |
| 3 重启 | 操作后强退再开 | 持久状态一致，临时状态清空，在途标中断 |
| 4 迁移 | 空库、0021、含主目录 0022 的副本，重复打开并演练回退 | 外键、旧搜索、版本与哈希保持，旧偏好无意外默认 |
| 5 离线 | 断网及严格离线分别运行，观测网络 | 本地路径可用，远端明确受阻，无静默回补 |
| 6 拒绝 | 拒工具、文件、网络、系统权限或越项目 | 无未授权读写、外发或隐式备用，错误可恢复 |

纯展示项以关联操作覆盖持久化和拒绝，不能用无关成功替代。A 测设备、双窗和真实导出，B 检查最终请求与持久化残留，C 用恶意脚本和静态 SVG 做原生隔离回归，D 用确定性限流、乱序和冲突快照，E 用已知像素、手算表和可编辑文件回读，F 用双库、双设备模拟、损坏包和出口观测。每批复跑会话选模、归档、搜索、授权及六类旧作品。

- [x] Q01 每批在同目录 result.md 追加模型与会话、提交、故事/动作/用例组、命令与退出码、实际断言数、红绿差异、截图或脱敏证据路径、未验原因、风险、下个断点。重启按最后证据复核再续。
- [x] ~~Q02 独立 Gemini Neon 新会话逐行对照原需求、三文档、实际 diff、主目录保护清单和 result.md，重跑关键失败与成功路径，检查安全、回退、交互和回归。列出缺项编号、复现、影响及修复条件，退回修复后再验。禁止仅首批通过即签收。~~ **【已取消 2026-12-24：用户决定不再推进】**
