import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import test from 'node:test'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'
import { db } from '@musecanvas/database'
import { main } from './index'
import { redis } from './shared/infra'
import { WorkerSchemaRequiredError } from './shared/schema-preflight'

test('the worker CLI exits on incomplete bootstrap configuration before scheduling', async () => {
  const env = { ...process.env, REDIS_URL: 'redis://localhost:6379', APP_MASTER_KEY: 'a4'.repeat(32), NODE_ENV: 'test' }
  delete (env as NodeJS.ProcessEnv).DATABASE_URL
  const entry = fileURLToPath(new URL('./index.ts', import.meta.url))
  const cwd = fileURLToPath(new URL('../', import.meta.url))
  await assert.rejects(promisify(execFile)(process.execPath, ['--import', 'tsx', entry], { cwd, env, timeout: 15_000 }), error => {
    const failure = error as Error & { code?: number; stdout?: string; stderr?: string }
    assert.equal(failure.code, 1)
    assert.match(failure.stderr ?? '', /worker fatal/)
    assert.doesNotMatch(failure.stdout ?? '', /plugin catalog refreshed/)
    return true
  })
})

test('worker startup rejects an incomplete schema before opening Redis', async t => {
  const config = {
    DATABASE_URL: 'postgres://local:local@127.0.0.1:5432/fixture',
    REDIS_URL: 'redis://127.0.0.1:6379',
    APP_MASTER_KEY: 'a4'.repeat(32),
    NODE_ENV: 'test',
  }
  const original = Object.fromEntries(Object.keys(config).map(key => [key, process.env[key]]))
  Object.assign(process.env, config)
  t.after(() => {
    for (const [key, value] of Object.entries(original)) {
      if (value === undefined) delete process.env[key]
      else process.env[key] = value
    }
  })
  const query = t.mock.method(db(), 'query', async () => ({ rows: [] }))
  const redisConnect = t.mock.method(redis, 'connect', async () => { assert.fail('Redis must not open before schema preflight') })
  await assert.rejects(main(), WorkerSchemaRequiredError)
  assert.equal(query.mock.callCount(), 1)
  assert.equal(redisConnect.mock.callCount(), 0)
})
