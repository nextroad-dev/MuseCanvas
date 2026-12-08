import test from 'node:test'
import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const minioInit = fileURLToPath(new URL('../deploy/minio-init.sh', import.meta.url))

function exerciseMinioInit(t, { successfulAlias = 3, bucketCode = 0, password = 'synthetic secret' } = {}) {
  const directory = mkdtempSync(join(tmpdir(), 'muse-minio-fixture-'))
  t.after(() => rmSync(directory, { recursive: true, force: true }))
  const ledger = join(directory, 'attempts')
  writeFileSync(ledger, '')
  writeFileSync(join(directory, 'sleep'), '#!/bin/sh\nexit 0\n', { mode: 0o700 })
  writeFileSync(join(directory, 'mc'), `#!/bin/sh
set -eu
if [ "$1" = alias ]; then
  test "$#" -eq 6 && test "$4" = http://minio:9000 && test "$6" = "$MINIO_ROOT_PASSWORD"
  printf 'alias\\n' >> "$LEDGER"
  attempts=$(wc -l < "$LEDGER")
  [ "$attempts" -ge "$SUCCESSFUL_ALIAS" ] && exit 0
  printf 'debug context: %s\\n' "$MINIO_ROOT_PASSWORD" >&2
  exit 1
fi
test "$*" = 'mb --ignore-existing local/musecanvas'
printf 'bucket\\n' >> "$LEDGER"
exit "$BUCKET_CODE"
`, { mode: 0o700 })
  const child = spawnSync('sh', [minioInit], {
    env: {
      PATH: `${directory}${process.platform === 'win32' ? ';' : ':'}${process.env.PATH}`,
      MINIO_ROOT_USER: 'fixture', MINIO_ROOT_PASSWORD: password,
      LEDGER: ledger, SUCCESSFUL_ALIAS: String(successfulAlias), BUCKET_CODE: String(bucketCode),
    },
    timeout: 5000,
    encoding: 'utf8',
  })
  assert.ifError(child.error)
  return { ...child, attempts: readFileSync(ledger, 'utf8').trim().split('\n').filter(Boolean) }
}

const unixShell = { skip: process.platform === 'win32' ? 'POSIX shell fixture' : false }
test('bundled MinIO initialization retries transient failure and creates the bucket once', unixShell, t => {
  const result = exerciseMinioInit(t)
  assert.equal(result.status, 0, result.stderr)
  assert.deepEqual(result.attempts, ['alias', 'alias', 'alias', 'bucket'])
  assert.equal(result.stderr, '')
})

test('permanent MinIO failure exits without logging credentials or pretending the bucket is ready', unixShell, t => {
  const result = exerciseMinioInit(t, { successfulAlias: 100 })
  assert.equal(result.status, 1)
  assert.deepEqual(result.attempts, Array(30).fill('alias'))
  assert.match(result.stderr, /MinIO initialization failed after 30 attempts/)
  assert.doesNotMatch(result.stderr, /synthetic secret|debug context/)
})

test('missing credentials and bucket creation failures stay nonzero', unixShell, t => {
  const missing = exerciseMinioInit(t, { password: '' })
  assert.notEqual(missing.status, 0)
  assert.deepEqual(missing.attempts, [])
  const rejected = exerciseMinioInit(t, { successfulAlias: 1, bucketCode: 19 })
  assert.equal(rejected.status, 19)
  assert.deepEqual(rejected.attempts, ['alias', 'bucket'])
})
