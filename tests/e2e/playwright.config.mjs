import { defineConfig } from '@playwright/test'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../../', import.meta.url))
const httpPort = (env, fallback) => {
  const port = process.env[env] ?? String(fallback)
  if (!/^[0-9]{1,5}$/.test(port) || Number(port) < 1 || Number(port) > 65535) {
    throw new Error(`${env} must be a TCP port number`)
  }
  return Number(port)
}
const webPort = httpPort('MUSE_E2E_WEB_PORT', 4310)
const sinkPort = httpPort('MUSE_E2E_SINK_PORT', 4311)
if (webPort === sinkPort) throw new Error('Web and API sink ports must differ')
const webOrigin = `http://127.0.0.1:${webPort}`
const sinkOrigin = `http://127.0.0.1:${sinkPort}`
const executablePath = process.env.MUSE_E2E_CHROMIUM_EXECUTABLE

export default defineConfig({
  testDir: '.',
  testMatch: '**/workspace-mock.spec.mjs',
  outputDir: fileURLToPath(new URL('../../test-results/web', import.meta.url)),
  workers: 1,
  forbidOnly: !!process.env.CI,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: 'list',
  use: {
    baseURL: webOrigin,
    browserName: 'chromium',
    serviceWorkers: 'block',
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
    launchOptions: executablePath ? { executablePath } : {},
  },
  webServer: [
    {
      command: 'node tests/e2e/mock-api-sink.mjs',
      cwd: root,
      url: `${sinkOrigin}/__muse_e2e_health`,
      env: { MUSE_E2E_SINK_PORT: String(sinkPort) },
      reuseExistingServer: false,
    },
    {
      command: `node node_modules/next/dist/bin/next dev --hostname 127.0.0.1 --port ${webPort}`,
      cwd: fileURLToPath(new URL('../../apps/web/', import.meta.url)),
      url: `${webOrigin}/generate`,
      timeout: 150_000,
      reuseExistingServer: false,
      env: {
        NODE_ENV: 'development',
        NEXT_PUBLIC_WORKSPACE_MOCK: 'true',
        NEXT_TELEMETRY_DISABLED: '1',
        API_ORIGIN: sinkOrigin,
        INTERNAL_API_BASE_URL: sinkOrigin,
      },
    },
  ],
  metadata: { sinkOrigin },
})
