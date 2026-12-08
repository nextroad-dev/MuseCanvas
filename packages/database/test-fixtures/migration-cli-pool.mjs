import assert from 'node:assert/strict'
import pg from 'pg'

// Loaded only in the test's isolated subprocess. A fake pool deliberately has
// no networking path; the CLI still runs the actual runner and in-repo SQL loader.
const scenario = process.env.MUSE_FIXTURE_SCENARIO
assert.ok(['legacy', 'warn', 'apply', 'failure', 'seed-created', 'seed-existing', 'seed-unset'].includes(scenario))

let released = false
let connected = false
pg.Pool.prototype.connect = async function () {
  connected = true
  if (scenario === 'failure') throw new Error('fixture connection failed')
  return {
    async query(sql) {
      if (sql.startsWith('SELECT current_database()')) return { rows: [{ database: 'fixture', user: 'fixture', server: 'fixture' }] }
      if (sql.startsWith('SELECT version, checksum, kind FROM schema_migrations')) {
        return { rows: scenario === 'warn' ? [{ version: '0001', checksum: 'historical', kind: 'baseline' }] : [] }
      }
      if (sql.startsWith('SELECT to_regclass')) return { rows: [{ oid: scenario === 'legacy' ? 123 : null }] }
      if (sql.startsWith('SELECT i.indisvalid')) return { rows: [{ indisvalid: true, indisready: true }] }
      if (scenario === 'legacy' || scenario === 'warn') {
        assert.doesNotMatch(sql, /^BEGIN$|INSERT INTO schema_migrations\(version, name, checksum/)
      }
      return { rows: [] }
    },
    release(discard) {
      assert.equal(discard, true)
      released = true
    },
  }
}
pg.Pool.prototype.query = async function (sql, values) {
  assert.ok(scenario === 'seed-created' || scenario === 'seed-existing')
  assert.match(sql, /ON CONFLICT \(lower\(email\)\) WHERE deleted_at IS NULL DO NOTHING/)
  assert.deepEqual(values, ['fixture@example.test'])
  return { rows: scenario === 'seed-created' ? [{ id: 'new-admin' }] : [] }
}
pg.Pool.prototype.end = async function () {
  if (connected && scenario !== 'failure') assert.equal(released, true)
  console.log('fixture-pool-ended')
}
