import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'
import { createRequire } from 'node:module'
import test from 'node:test'
import { setTimeout as sleep } from 'node:timers/promises'
import { claimProviderCredentialTests, db, recordProviderCredentialTest, requestProviderCredentialTest } from '../../packages/database/src/index'
import { runMigrations, type MigrateOptions } from '../../packages/database/src/migrations/runner'
import { createProviderCredential, updateProviderCredential } from '../../apps/api/src/modules/admin/credentials/service'

const url = process.env.MUSECANVAS_API_CREDENTIAL_PG_URL

test('isolated PostgreSQL: credential edits fence stale snapshots and keep connectivity honest', { skip: !url, timeout: 60_000 }, async t => {
  const target = new URL(url!)
  assert.equal(target.hostname, '127.0.0.1')
  assert.equal(target.username, 'fixture')
  assert.equal(target.pathname, '/postgres')
  const require = createRequire(new URL('../../packages/database/package.json', import.meta.url))
  type Pool = MigrateOptions['pool']
  const { Pool } = require('pg') as { Pool: new (config: { connectionString: string; max?: number }) => Pool }
  const admin = new Pool({ connectionString: target.toString(), max: 1 })
  const name = `api_credential_${randomUUID().replaceAll('-', '')}`
  assert.match(name, /^api_credential_[a-f0-9]{32}$/)
  let created = false
  let app: Pool | undefined
  const previousUrl = process.env.DATABASE_URL
  const previousKey = process.env.APP_MASTER_KEY
  try {
    await admin.query(`CREATE DATABASE "${name}"`)
    created = true
    target.pathname = `/${name}`
    process.env.DATABASE_URL = target.toString()
    process.env.APP_MASTER_KEY = '1'.repeat(64)
    const pool = app = db()
    await runMigrations({ pool })
    const actor = { id: (await pool.query<{ id: string }>("INSERT INTO users(email) VALUES('credential-fixture@example.invalid') RETURNING id")).rows[0]!.id }
    const made = await createProviderCredential(actor, { displayName: 'Fixture', providerId: 'openai', secret: 'synthetic-credential' })
    assert.equal(made.status, 200)
    const id = (await made.json()).data.id as string
    const state = async () => (await pool.query(
      'SELECT last_test_status,last_test_error_code,last_tested_at,test_claimed_at,test_requested_at,display_name,schema_version FROM provider_credentials WHERE id=$1',
      [id],
    )).rows[0]!

    await t.test('metadata keeps settled probe; material edit clears it', async () => {
      await pool.query("UPDATE provider_credentials SET last_test_status='success',last_tested_at=clock_timestamp() WHERE id=$1", [id])
      const before = await state()
      assert.equal((await updateProviderCredential(actor, id, { displayName: 'Renamed' })).status, 200)
      assert.equal((await state()).last_test_status, 'success')
      assert.deepEqual((await state()).last_tested_at, before.last_tested_at)

      const response = await updateProviderCredential(actor, id, { secret: 'new-synthetic-credential' })
      assert.equal(response.status, 200)
      assert.equal((await response.json()).data.lastTestStatus, 'not_tested')
      const reset = await state()
      assert.equal(reset.last_tested_at, null)
      assert.equal(reset.last_test_error_code, null)
    })

    await t.test('a material edit preserves the pending request but fences its old claim', async () => {
      const opened = await requestProviderCredentialTest(pool, id, actor.id)
      const [old] = await claimProviderCredentialTests(pool, 1, 60000)
      assert.ok(old)
      assert.equal((await updateProviderCredential(actor, id, { schemaVersion: 2 })).status, 200)
      const pending = await state()
      assert.equal(pending.last_test_status, 'pending')
      assert.deepEqual(pending.test_requested_at, opened)
      assert.equal(pending.test_claimed_at, null)
      assert.equal(await recordProviderCredentialTest(pool, id, { status: 'success' }, old), false)
      const [fresh] = await claimProviderCredentialTests(pool, 1, 60000)
      assert.ok(fresh)
      assert.deepEqual(fresh.requestedAt, old.requestedAt)
      assert.equal(await recordProviderCredentialTest(pool, id, { status: 'success' }, fresh), true)
      assert.equal((await state()).last_test_status, 'success')
    })

    await t.test('competing update inside the same millisecond is not overwritten or audited twice', async () => {
      await pool.query("UPDATE provider_credentials SET updated_at='2026-01-01T00:00:00.000001Z' WHERE id=$1", [id])
      const writer = await pool.connect()
      let pending: ReturnType<typeof updateProviderCredential> | undefined
      let released = false
      try {
        await writer.query('BEGIN')
        await writer.query("UPDATE provider_credentials SET display_name='Winner', updated_at=updated_at+interval '1 microsecond' WHERE id=$1", [id])
        pending = updateProviderCredential(actor, id, { displayName: 'Stale' })
        for (let attempt = 0; attempt < 100; attempt++) {
          // PostgreSQL truncates activity query text. Check the statement
          // prefix and lock state rather than matching the trailing predicate.
          const { rows } = await admin.query("SELECT 1 FROM pg_stat_activity WHERE datname=$1 AND wait_event_type='Lock' AND query LIKE 'UPDATE provider_credentials SET%'", [name])
          if (rows.length) { released = true; break }
          await sleep(10)
        }
        assert.equal(released, true, 'the route read the old snapshot before the winner commits')
        await writer.query('COMMIT')
        const response = await pending
        assert.equal(response.status, 409)
        assert.equal((await response.json()).error.code, 'CONFLICT')
        assert.equal((await state()).display_name, 'Winner')
        assert.equal((await pool.query("SELECT count(*)::int AS n FROM audit_logs WHERE target_id=$1 AND action='provider_credential.update'", [id])).rows[0]!.n, 3)
      } finally {
        await writer.query('ROLLBACK').catch(() => undefined)
        writer.release()
        await pending?.catch(() => undefined)
      }
    })
  } finally {
    try {
      await app?.end()
      if (created) {
        for (let attempt = 0; attempt < 200; attempt++) {
          const { rows } = await admin.query('SELECT 1 FROM pg_stat_activity WHERE datname=$1', [name])
          if (rows.length === 0) break
          await sleep(25)
        }
        await admin.query(`DROP DATABASE "${name}"`)
      }
    } finally {
      await admin.end()
      if (previousUrl === undefined) delete process.env.DATABASE_URL
      else process.env.DATABASE_URL = previousUrl
      if (previousKey === undefined) delete process.env.APP_MASTER_KEY
      else process.env.APP_MASTER_KEY = previousKey
    }
  }
})
