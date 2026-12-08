import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import test from 'node:test'
import { loadMigrations, migrationsDirUrl } from './migrations/loader'

const packageRoot = fileURLToPath(new URL('..', import.meta.url))

function run(command: 'migrate' | 'seed', scenario: string, options: { flags?: string[]; adminEmail?: string } = {}) {
  const result = spawnSync(process.execPath, [
    '--import', 'tsx', '--import', './test-fixtures/migration-cli-pool.mjs', `src/${command}.ts`, ...(options.flags ?? []),
  ], {
    cwd: packageRoot, encoding: 'utf8', timeout: 15_000,
    env: {
      ...(process.env.NODE_V8_COVERAGE ? { NODE_V8_COVERAGE: process.env.NODE_V8_COVERAGE } : {}),
      ...(options.adminEmail ? { ADMIN_EMAIL: options.adminEmail } : {}),
      MUSE_FIXTURE_SCENARIO: scenario,
    },
  })
  assert.ifError(result.error)
  assert.equal(result.signal, null)
  assert.match(result.stdout, /fixture-pool-ended/)
  return result
}

test('migration CLI lists pending files in dry-run and identifies legacy schemas', () => {
  const result = run('migrate', 'legacy', { flags: ['--dry-run'] })
  assert.equal(result.status, 0, result.stderr)
  assert.match(result.stdout, /waiting for migration lock/)
  assert.match(result.stdout, /legacy database detected/)
  assert.match(result.stdout, /fixture as fixture: \d+ pending of \d+/)
  assert.match(result.stdout, /migrate: pending 0001_/)
  assert.match(result.stdout, /database migration complete: 0 applied, latest/)
  assert.doesNotMatch(result.stdout, /migrate: applied/)
})

test('migration CLI reports tolerated historical checksums and does not relist recorded files', () => {
  const result = run('migrate', 'warn', { flags: ['--dry-run'] })
  assert.equal(result.status, 0, result.stderr)
  assert.match(result.stderr, /warning CHECKSUM_DIFFERS_BASELINE/)
  assert.doesNotMatch(result.stdout, /pending 0001_/)
  assert.match(result.stdout, /pending 0002_/)
})

test('migration CLI reports real loaded file names on successful simulated execution', () => {
  const files = loadMigrations(migrationsDirUrl())
  const result = run('migrate', 'apply')
  assert.equal(result.status, 0, result.stderr)
  assert.match(result.stdout, new RegExp(`database migration complete: ${files.length} applied, latest ${files.at(-1)?.version}`))
  assert.equal(result.stdout.split('\n').filter(line => line.startsWith('migrate: applied')).length, files.length)
})

test('migration CLI reports connection failure, closes pool, and exits nonzero', () => {
  const result = run('migrate', 'failure')
  assert.equal(result.status, 1)
  assert.match(result.stderr, /database migration failed: fixture connection failed/)
  assert.doesNotMatch(result.stdout, /migration complete/)
})

test('seed CLI normalizes an explicit admin, preserves preexisting users and defers when not supplied', () => {
  const adminEmail = '  FIXTURE@EXAMPLE.TEST  '
  const created = run('seed', 'seed-created', { adminEmail })
  assert.equal(created.status, 0, created.stderr)
  assert.match(created.stdout, /created admin user fixture@example.test/)
  const existing = run('seed', 'seed-existing', { adminEmail })
  assert.equal(existing.status, 0, existing.stderr)
  assert.match(existing.stdout, /already exists; left unchanged/)
  const unset = run('seed', 'seed-unset')
  assert.equal(unset.status, 0, unset.stderr)
  assert.match(unset.stdout, /first admin will be created via onboarding wizard/)
})
