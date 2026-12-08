# Local browser smoke tests

Install workspace dependencies with `pnpm install --frozen-lockfile`. Install the
pinned Chromium with `pnpm exec playwright install chromium` (in Linux CI:
`pnpm exec playwright install --with-deps chromium`), then run
`pnpm test:e2e:web` from the repository root.

The Playwright test starts its own Next development server and logging, fail-closed
API sink on loopback. It uses the mock Agent engine and an isolated Chromium
context to verify prompt → user approval → locally generated sample → reload.
Neither the real API nor model/image providers are required or exercised.
A failed run retains a screenshot and trace under `test-results/web/`.

Set `MUSE_E2E_WEB_PORT` and `MUSE_E2E_SINK_PORT` if ports 4310/4311 are occupied.
`MUSE_E2E_CHROMIUM_EXECUTABLE` optionally uses an existing local Chromium binary
(for example on a restricted runner); CI uses Playwright's bundled Chromium.

The HTTP/Mailpit admin smoke remains `pnpm test:e2e:admin` and requires a running
stack. The legacy raw-CDP scripts are not run by this command.
