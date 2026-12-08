# Self-hosted sandbox execution node (Markdown MVP)

This internal service executes a fixed Markdown normalization/validation program in a fresh isolated gVisor container. It does not execute shell commands, model-generated code, user-supplied images or scripts; it does not produce trusted HTML. Product-owned identity, quotas, run persistence and artefacts remain in MuseCanvas. There is no hosted sandbox dependency and no unsafe runtime fallback.

## Placement and runtime

- Provision a **dedicated Linux execution host or VM** and a dedicated local Docker daemon, isolated from MuseCanvas, its database, storage and production credentials. Follow the [gVisor Docker quick start](https://gvisor.dev/docs/user_guide/quick_start/docker/) to configure the `runsc` runtime on that daemon. Do not expose the Docker API, mount its socket into a web/queue/job container, or share the daemon with sensitive workloads. Docker control access belongs only to the broker's service account and operators.
- Run the broker with Node.js 22+ on the execution host under a service supervisor, not inside the app's shared Compose network. The broker only listens on loopback. For a remote Worker, put an authenticated-network HTTPS reverse proxy on that host, expose only `POST /v1/runs` and optionally health to the Worker network, and disable request buffering if the proxy would otherwise conceal disconnects. Never expose the endpoint to browsers or the public Internet. Keep application traffic and runtime secrets out of proxy logs.
- Review and preload a Node.js image with no declared volumes; give the service the reviewed digest or local image ID (not a mutable tag). Never put credentials in the image. The container has no network, no bind mounts, no published ports, a read-only filesystem, a non-root user, no Linux capabilities, and a process, memory and CPU limit. The only input is bounded JSON on stdin; the program, image and Docker arguments cannot be supplied by callers. Docker cannot pull at execution time.
- Use one broker per execution daemon. It cleans its labelled containers before listening and forces per-run cleanup on success, failure, timeout or disconnect. An unconfirmed Docker create or cleanup makes readiness fail and stops new work until an operator reconciles labelled containers and restarts the broker. Node waits for active cleanup on graceful shutdown, responds with a 503 unavailable result to connected callers, then closes. Set the supervisor's shutdown allowance long enough for Docker cleanup and ensure no second broker uses the same daemon. The fixed process has its own deadline. On unclean broker/daemon failure, reconcile labelled containers before resuming. No tenant can address another run directly.

```sh
# Operator preflight: check this host has the runtime and a reviewed, preloaded image.
docker info --format '{{json .Runtimes}}'
docker image inspect --format '{{.Id}}' <reviewed-local-node-image>
# Supply SANDBOX_RUNTIME_TOKEN via a private service environment or secret manager.
# The Worker must have the same value. Do not paste it into logs or commit it.
SANDBOX_RUNTIME_IMAGE=sha256:<reviewed-image-id> node deploy/sandbox/server.mjs
```

Optional broker configuration: `SANDBOX_RUNTIME_PORT` (default 9030) and `SANDBOX_DOCKER_SOCKET` (default `/var/run/docker.sock`; Unix sockets only). The mandatory token must be 32–256 URL-safe characters. The daemon and its socket are execution infrastructure, not privileges granted to the Agent.

In the MuseCanvas Worker set `AGENT_SANDBOX_URL` to the internal origin (no route suffix), `AGENT_SANDBOX_TOKEN` to the same token as the broker, and explicitly add `sandbox_run@v1` to the chosen Agent definition's tool allowlist. Keep this disabled unless the isolated broker is ready.

## Internal protocol

`POST /v1/runs`, `Authorization: Bearer <token>`, `Content-Type: application/json`. Body has exactly `runId` (UUID), `filename` (up to 80 safe ASCII basename characters plus `.md`, no directory), and `content` (nonblank valid UTF-8 text, maximum 12 KiB before and after normalization). Success returns `{filename,content}` with LF line endings and a final LF. No Markdown is rendered as HTML by this service.

Failures expose stable machine codes, not output or Docker errors: 400 invalid input, 401 unauthorized, 408 incomplete/slow body, 409 active/conflicting run ID, 413 payload limit, 415 non-JSON, 429 concurrency cap, 502 runtime failure, 503 unhealthy, 504 deadline. Health requires the same bearer token. Two active executions per process, a bounded body read (5 s by default), 12 s execution deadline plus bounded cleanup. The 64 most recent completed results can replay for up to 15 minutes on the same process if the request contents match; expired output is periodically evicted from memory. This cache is best-effort and not a substitute for the durable Worker run/outcome state.

## Tests and smoke

```sh
node --test deploy/sandbox/sandbox.test.mjs
```

The built-in tests execute the **fixed** program as an ordinary fixture process to check its data protocol and assert gVisor command arguments; they do not claim Docker isolation. For runtime verification, on the dedicated host with the broker ready and a synthetic token available to the shell, send a real request and confirm that Docker executed and removed its run. Keep credentials out of command tracing.

```sh
curl -fsS http://127.0.0.1:9030/v1/runs \
  -H "Authorization: Bearer ${SANDBOX_RUNTIME_TOKEN:?set an isolated smoke token}" \
  -H 'Content-Type: application/json' \
  --data '{"runId":"3c0b2910-7917-4134-8eba-11ed581ad338","filename":"smoke.md","content":"# Smoke"}'
docker ps -a --filter label=org.musecanvas.sandbox=markdown-v1
```

Expected output is `{"filename":"smoke.md","content":"# Smoke\n"}`; no running or stopped containers should remain after the response. Then repeat through the actual Agent Worker and authenticated app (artifact list, refresh and download). Do not use real customer data or billable models as smoke fixtures.
