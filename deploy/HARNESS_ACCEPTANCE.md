# 自托管 Markdown Harness：内测验收

## 范围

第一条真实链路是「Agent 提交 Markdown → 独立执行节点校验并产出文件 → 会话中预览和下载」。不提供通用 Shell、包安装、浏览器、HTML 运行或第三方沙箱 SaaS。不从主服务容器挂载 Docker socket，不开放插件上传。现有图像/视频工具与相关审批不变。

应用层保留现有 PostgreSQL / Outbox / Redis / SSE 和用户权限。首个 Markdown 小文件经已有工具结果持久化，复用会话产物接口；这是小文件 MVP，不是通用 S3 文件协议、版本库或 HTML 托管。

## 部署顺序

1. 在专用 Linux 执行节点准备 Docker 与 gVisor (`runsc`)。按 `deploy/sandbox/` 中的文档启动审核过的固定模板，执行节点仅对 Worker 的私有网络暴露。跨主机必须经可信 TLS 入口，不把 bearer 凭据送到公共明文网络。
2. 只给应用 Worker 配置 `AGENT_SANDBOX_URL` 和 `AGENT_SANDBOX_TOKEN`。所有 Compose 变体默认不配置这两项。不要把 token 写入仓库、浏览器配置或日志。
3. 先应用数据库迁移 `0048_agent_sandbox_file_artifacts`；Compose 的 `db-migrate` 必须成功后才启动新版 API/Worker。建立测试 Agent definition，显式加 `sandbox_run@v1`。可用 `scripts/agent-definition.ts` 先 dry-run 再在测试数据库 apply；默认工具列表不包含该工具。按 Agent M5 runbook 配置测试定义、Agent 功能开关和新任务准入。若有旧版本定义，新建版本，不原地改历史。
4. 关闭控制台、重连、取消并访问产物，确认状态与落盘一致。回滚先让新 definition 不再暴露工具，等待或取消在途任务，再移除执行节点配置。

## Docker 验收（一次性测试环境）

使用独立 Compose 项目名、合成账号、合成凭据；不要对已有数据卷运行清理命令。下列只是清单，不是当前已通过的结论。

有可用的本机 Docker 和 Compose 2.24.4+ 时，可以先从仓库根目录运行 `node scripts/docker-smoke.mjs`。脚本不读仓库的 `.env`，不给测试栈发布宿主机端口，只启动随机命名的临时项目，并在结束时清理该项目和其卷。它检查四份 Compose 配置及应用基本启动，不代替业务流、付费供应商或真实 gVisor 验收。不要改脚本去指向生产 Docker context。

| 检查 | 通过标准 |
|---|---|
| 4 个 Compose 变体 | `docker compose … config --quiet` 均通过；仅 Worker 收到 sandbox 凭据。此项不算启动验证。 |
| 基础容器 | 从源码构建 API / Web / Worker / Nginx；PostgreSQL、Redis、MinIO、Mailpit 与迁移服务就绪；健康检查、首页和 API 探针验证成功。 |
| 登录与权限 | 本地 邮件 OTP、Setup、同源 Cookie、管理员和普通账号隔离；不需要第三方 OAuth 凭据就可验收这条主路。 |
| 现有功能 | 会话创建、SSE 重连、图库/资产、设置与后台、图像/视频任务和审批。无真实 provider 秘钥时使用受控 fixture 并标记「集成模拟」；真实付费生成单列、不自动触发。 |
| 新功能 | Windows/Linux 均通过浏览器验证会话、工具调用、Markdown 文件、下载和刷新。文件名和内容验证通过；第二账号拿不到；重复投递不增加产物；取消/超时后旧结果不能发布。 |
| 运行隔离 | 独立执行节点配置必需 `runsc` runtime；检查受限模板不联网、无主服务凭据和挂载；就绪、终止和回收通过。普通 Docker 或假 runtime 不能替代这项。 |

便捷命令（项目根目录）：

```bash
node scripts/check-docker-workspace-manifests.mjs
node --test 'scripts/*.test.mjs'
pnpm -r --if-present test
pnpm -r --if-present typecheck
pnpm test:e2e:web
docker compose -p musecanvas-harness-check --project-directory . --env-file .env -f deploy/compose.yaml up --build -d --wait
docker compose -p musecanvas-harness-check --project-directory . --env-file .env -f deploy/compose.yaml ps -a
```

编排结束后用同一个项目名 `down` 停止；只在确认这些是本次专用测试卷后才清理卷。真实验收要保留可重跑的命令、各服务结果，以及任何未测项目清单。
