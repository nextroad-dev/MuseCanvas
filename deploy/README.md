# Deploy

仓库的所有部署产物都集中在此目录。所有命令都从仓库根目录运行，并通过 `--project-directory .` 固定仓库根目录为 Compose 路径基准；环境文件显式使用根目录 `.env`。

- `compose.yaml`：默认本地全栈环境，从源码构建 `api`、`worker`、`web`、`nginx`，并启动 PostgreSQL、Redis、MinIO、Mailpit。`db-migrate` 在 SQL 迁移后以 `BUNDLED_SERVICES=true` 运行 `scripts/seed-bundled-services.ts`，把 Mailpit / 内嵌 MinIO 的开发默认值写入数据库（已配置、未验证），引导页直接预填。
- `compose.dev.yaml`：开发环境兼容入口，保留给显式 `docker compose --project-directory . --env-file .env -f deploy/compose.dev.yaml` 使用，同样面向本地开发。
- `compose.prod.yaml`：从源码构建的部署模板，不包含 MinIO / Mailpit，不预置任何 SMTP / S3 默认值；应用配置全部走 `/setup` 引导页写入数据库。
- `compose.images.yaml`：使用 GHCR 已构建镜像部署，不包含 MinIO / Mailpit，默认通过 `18080:80` 暴露 Nginx，同样不预置应用配置。
- `docker/`：`api`、`worker`、`web`、`nginx` 四个镜像定义（Compose 构建上下文均为仓库根目录 `.`，Nginx 配置从 `deploy/nginx` 复制；`api` 镜像包含 `scripts/`，供 `db-migrate` 调用迁移与种子脚本）。
- `nginx/`：Web 静态资源及 `/api` 反向代理配置。

本地和生产 Compose 的 Nginx 健康检查会实际通过网关访问 Web 首页和 API 的 `/api/health/ready`。用 `up -d --wait --wait-timeout 300` 可等待依赖和网关健康；如失败，用 `docker compose ps --all` 和 `docker compose logs nginx api web` 定位。Worker 仍由自己的健康检查验证。健康状态用于就绪和诊断，不会单独触发 Compose 的进程重启策略。

内嵌 MinIO 的 `minio-init` 会反复确认连接并创建 bucket，最多尝试 30 次；设置错误时会以非零退出，不再永远等待。修好内嵌 MinIO 的配置后重新运行 `up`，不需要执行 `down -v`、也不要删除已有数据卷。

可选服务端遥测：设置 `OTEL_EXPORTER_OTLP_ENDPOINT` 为 OTLP/HTTP Collector 地址（如 `http://otel-collector:4318`），API 与 Worker 会分别以 `musecanvas-api` / `musecanvas-worker` 导出 traces；留空时不启动遥测 SDK，不影响服务启动。遥测不记录请求/响应正文、提示词、凭据或原始异常消息。请限制 Collector 网络访问并按组织的数据保留策略处理 traces。

图库缩略图（派生预览对象）：`apps/worker` 在产物上传成功后生成一张 512px 长边的预览图（图像用 sharp 转 WebP，视频用 ffmpeg 抽一帧转 JPEG），对象键由源键纯函数派生（`<source>.thumb-512.webp|.jpg`，同目录同前缀），视频那一帧同时写入 `assets.poster_object_key` 与 `thumbnail_object_key`。ffmpeg 由 `deploy/docker/worker.Dockerfile` 的 `apk add --no-cache ffmpeg` 提供（Alpine musl 原生包；`ffmpeg-static` 的 glibc 二进制在本镜像内无法执行）。任何预览生成失败都只把 `thumbnail_state` 记为 `failed`，绝不影响任务结果，图库格子自动回退到原图。

升级到带此功能的版本后请跑一次回填，否则新资产有预览、历史资产仍下载原图，网格表现不一致（`api` 镜像不含 ffmpeg，视频行会记为 `failed`，因此完整回填在 `worker` 容器内执行）：

```bash
docker compose --project-directory . --env-file .env -f deploy/compose.yaml \
  exec worker sh -c "pnpm --filter @musecanvas/database exec tsx ../../scripts/backfill-asset-thumbnails.ts"
```

脚本幂等可重跑，支持 `--dry-run`、`--limit=<n>`、`--kind=image|video|all`；`deploy/compose.prod.yaml` / `compose.images.yaml` 把 `compose.yaml` 换掉即可。

`.env` 只承载 bootstrap 与部署开关：`POSTGRES_PASSWORD`、`APP_MASTER_KEY`、`MINIO_ROOT_*`（内嵌栈）、`MUSECANVAS_IMAGE_TAG` / `MUSECANVAS_HTTP_PORT`，`COOKIE_SECURE`，以及默认全为 `false` 的 `ALLOW_INSECURE_*` / `ALLOW_PLUGIN_UPLOAD` 开关。`compose.images.yaml` 额外透传 `S3_*` / `SMTP_*`，供尚无数据库配置行的全新安装作环境兜底（DB 行优先）；一旦在 `/setup` 向导或管理页写入配置，DB 行即接管。SMTP、应用 S3 配置、公开访问地址、OAuth 客户端凭据、上传限制和提示词模板是数据库配置，不再经环境变量传递。旧 `prepare-prompt-templates` 脚本仍在 `scripts/` 供手动兼容使用，不再被任何 Compose 文件挂载或执行。

Cookie 策略：本地 `compose.yaml` / `compose.dev.yaml` 直接通过 HTTP 提供服务，因此 `COOKIE_SECURE` 默认 `false`；在 TLS 反向代理后使用这两个入口时应设为 `true`。`compose.prod.yaml` / `compose.images.yaml` 按生产 TLS 部署默认 `true`；若明确要把它们的 Nginx 端口直接暴露为纯 HTTP，必须在 `.env` 设置 `COOKIE_SECURE=false`，否则浏览器不会回传 setup/session cookie。

插件代码包上传（默认关闭，需 `ALLOW_PLUGIN_UPLOAD=true`）：管理员上传的 provider 插件包（`plugin_id@version` + 自包含 `.mjs`）经对象存储中转——`api` 校验后写入 `provider_plugins` 表并把制品放进 bucket，`worker` 拉取后动态 `import()`。`api` 与 `worker` 是彼此独立镜像、不共享任何卷，所以 `worker` 只能把本地缓存写在 `PLUGIN_CACHE_DIR`（`backend-env` 默认 `/tmp/musecanvas-plugin-cache`，不得放在镜像层 `/app` 下）。`nginx/default.conf` 为两个大体积上传入口各单独立了一个 location：`/api/admin/plugins/upload` 把 `client_max_body_size` 放宽到 `8m`，`/api/images/edit`（局部修改：浏览器在一次 multipart 请求里同时提交完整源图与不超过 4MB 的 alpha 遮罩）放宽到 `24m`；两处都刻意完整重复 `/api/` 的 `proxy_pass` + `proxy_set_header`：上游是经 `resolver` 解析的变量，只覆盖体积限制的“半截” location 会静默错误代理。`object_key` 为私有 bucket 对象键，任何接口响应都不得返回给客户端。

升级兼容（仅保留一个版本，可选）：升级前用旧密钥加密的会话/OTP（`SESSION_SECRET`）、OAuth 客户端凭据（`OAUTH_CREDENTIALS_ENCRYPTION_KEY`）、供应商凭据（`PROVIDER_CREDENTIALS_ENCRYPTION_KEY`）仍可通过只读回退继续读取，所有新写入只使用 `APP_MASTER_KEY` 派生的密钥。四个 Compose 文件的 API/worker 共享 `backend-env` 已透传这三个变量（均可选，缺省为空），新安装留空即可，下个版本移除。`scripts/generate-env.mjs` 只生成/补齐 bootstrap 密钥（`POSTGRES_PASSWORD`、`APP_MASTER_KEY`、`MINIO_ROOT_*`），从不生成旧密钥，已存在的值绝不改动。

数据库迁移：`db-migrate` 执行的 `packages/database/src/migrate.ts` 只驱动顺序迁移器，按 `packages/database/migrations/NNNN_*.sql` 逐个文件在独立事务中执行并记入 `schema_migrations`（会话级 advisory lock 保证多实例只有一个执行者）。由旧版整块脚本建出的数据库没有历史记录，首次运行会被识别为 legacy 并完整重放一次（所有语句幂等），之后只执行新增文件。`tsx src/migrate.ts --dry-run` 只列出待执行的迁移。已执行的迁移文件不得修改或删除，变更一律新增文件。

供应商凭据重新加密（升级到包含 `0027_credentials_converge` 的版本后执行一次）：把仍由旧 `PROVIDER_CREDENTIALS_ENCRYPTION_KEY` 加密的凭据改用 `APP_MASTER_KEY` 派生密钥重新加密，完成后该旧密钥即可从读路径移除。脚本逐行事务 + 比较并交换，可中断、可重跑，只输出凭据 id 与稳定错误码；任何一行失败都以非零退出码结束。

```bash
docker compose --project-directory . --env-file .env -f deploy/compose.yaml \
  exec worker sh -c "pnpm --filter @musecanvas/database exec tsx ../../scripts/reencrypt-provider-credentials.ts --dry-run"
```

确认输出无 `failed` 后去掉 `--dry-run` 再执行一次。

供应商凭据连通测试由 `worker` 执行（只有它会加载插件代码，上传插件同样可测）：`api` 在凭据行上登记测试请求并最多等待约 20 秒，`worker` 每 2 秒领取一次待测请求。`worker` 未运行时测试会停留在“测试中”，启动后自动完成。

示例（仓库根目录）：

```bash
docker compose --project-directory . --env-file .env -f deploy/compose.yaml up --build -d
docker compose --project-directory . --env-file .env -f deploy/compose.images.yaml up -d
docker compose --project-directory . --env-file .env -f deploy/compose.prod.yaml up --build -d
```

真实密钥只能通过本地环境或部署平台注入，不要提交 `.env`。
