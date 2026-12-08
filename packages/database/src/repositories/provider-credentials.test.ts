import assert from 'node:assert/strict'
import test from 'node:test'
import type pg from 'pg'
import {
  claimProviderCredentialTests,
  findProviderCredential,
  recordProviderCredentialTest,
  requestProviderCredentialTest,
} from './provider-credentials'

const requestedAt = new Date('2026-12-08T01:30:00.000Z')
const claimToken = '[1,2,3]'
type Result = { rows?: object[]; rowCount?: number }
function fixture(responses: Result[], auditError?: Error) {
  let cursor = 0
  const calls: { sql: string; parameters: unknown[] }[] = []
  const releases: unknown[] = []
  const client = {
    query: async (raw: string, parameters: unknown[] = []) => {
      const sql = raw.replace(/\s+/g, ' ').trim()
      calls.push({ sql, parameters })
      if (sql.startsWith('INSERT INTO audit_logs') && auditError) throw auditError
      if (['BEGIN', 'COMMIT', 'ROLLBACK'].includes(sql)) return { rows: [] }
      const result = responses[cursor++]
      assert.ok(result, 'unexpected query: ' + sql)
      return { rows: result.rows ?? [], rowCount: result.rowCount ?? 0 }
    },
    release: (error: unknown) => { releases.push(error) },
  } as unknown as pg.PoolClient
  const pool = { connect: async () => client } as unknown as pg.Pool
  return { client, pool, calls, releases, done: () => assert.equal(cursor, responses.length) }
}

test('credential probe repository returns opaque data and maps the queued claim receipt', async () => {
  const f = fixture([
    { rows: [{ id: 'credential', enabled: false, payload_encrypted: 'opaque' }] },
    { rows: [] }, { rows: [{ test_requested_at: requestedAt }] }, { rows: [] }, { rows: [
      { id: 'credential', test_requested_at: requestedAt, test_requested_by: 'actor', claim_token: claimToken },
    ] },
  ])
  assert.equal((await findProviderCredential(f.client, 'credential'))?.enabled, false)
  assert.equal(await findProviderCredential(f.client, 'missing'), null)
  assert.equal(await requestProviderCredentialTest(f.client, 'credential', 'actor'), requestedAt)
  assert.equal(await requestProviderCredentialTest(f.client, 'missing', null), null)
  assert.deepEqual(await claimProviderCredentialTests(f.client, 3, 5000), [
    { id: 'credential', requestedAt, requestedBy: 'actor', claimToken },
  ])
  assert.match(f.calls[0].sql, /id=\$1 AND deleted_at IS NULL/)
  assert.match(f.calls[2].sql, /SET last_test_status='pending'.*test_claimed_at=NULL/)
  assert.deepEqual(f.calls[2].parameters, ['credential', 'actor'])
  assert.match(f.calls[4].sql, /FOR UPDATE SKIP LOCKED/)
  assert.deepEqual(f.calls[4].parameters, [3, 5000])
  f.done()
})

test('probe settlement audits only committed outcomes, with the worker receipt as a guard', async () => {
  const options = { requestedAt, claimToken, actorId: 'actor' }
  const settled = fixture([{ rowCount: 1 }, {}])
  assert.equal(await recordProviderCredentialTest(settled.pool, 'credential', { status: 'success' }, options), true)
  assert.equal(settled.calls[0].sql, 'BEGIN')
  assert.equal(settled.calls.at(-1)?.sql, 'COMMIT')
  assert.deepEqual(settled.calls[1].parameters, ['credential', 'success', null, requestedAt, claimToken])
  assert.deepEqual(settled.calls[2].parameters, ['actor', 'provider_credential.test', 'provider_credential', 'credential', { status: 'success' }])
  assert.equal(settled.releases.length, 1)
  settled.done()
  const changed = fixture([{ rowCount: 0 }])
  assert.equal(await recordProviderCredentialTest(changed.pool, 'credential', { status: 'failed', errorCode: 'TIMEOUT' }, options), false)
  assert.equal(changed.calls.some(({ sql }) => sql.includes('audit_logs')), false)
  changed.done()
  const denied = new Error('audit write failed')
  const failed = fixture([{ rowCount: 1 }], denied)
  await assert.rejects(recordProviderCredentialTest(failed.pool, 'credential', { status: 'failed', errorCode: 'TIMEOUT' }, { requestedAt, claimToken }), error => error === denied)
  assert.deepEqual(failed.calls[2].parameters, [null, 'provider_credential.test', 'provider_credential', 'credential', { status: 'failed', errorCode: 'TIMEOUT' }])
  assert.equal(failed.calls.at(-1)?.sql, 'ROLLBACK')
  assert.equal(failed.releases.length, 1)
  failed.done()
})
