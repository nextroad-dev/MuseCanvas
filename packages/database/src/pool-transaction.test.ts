import assert from 'node:assert/strict'
import test from 'node:test'
import type pg from 'pg'
import { withPoolTransaction } from './pool-transaction'

function fixture(failureAt?: string, failRollback = false) {
  const failure = new Error('original failure')
  const rollbackFailure = new Error('rollback failure')
  const commands: string[] = []
  const releases: Array<boolean | Error | undefined> = []
  const client = {
    async query(sql: string) {
      commands.push(sql)
      if (sql === failureAt) throw failure
      if (sql === 'ROLLBACK' && failRollback) throw rollbackFailure
    },
    release(discard?: boolean | Error) { releases.push(discard) },
  } as unknown as pg.PoolClient
  const pool = { connect: async () => client } as unknown as pg.Pool
  return { pool, failure, commands, releases }
}

test('pool transaction owns one client and commits before releasing', async () => {
  const f = fixture()
  assert.equal(await withPoolTransaction(f.pool, async c => { await c.query('WRITE'); return 'saved' }), 'saved')
  assert.deepEqual(f.commands, ['BEGIN', 'WRITE', 'COMMIT'])
  assert.deepEqual(f.releases, [undefined])
})

test('pool transaction retains original error and releases healthy rollback', async () => {
  const f = fixture('WRITE')
  await assert.rejects(withPoolTransaction(f.pool, c => c.query('WRITE')), e => e === f.failure)
  assert.deepEqual(f.commands, ['BEGIN', 'WRITE', 'ROLLBACK'])
  assert.deepEqual(f.releases, [undefined])
})

test('pool transaction retains original error even if rollback fails, and evicts unknown connection', async () => {
  for (const failed of ['BEGIN', 'WRITE', 'COMMIT']) {
    const f = fixture(failed, true)
    await assert.rejects(withPoolTransaction(f.pool, c => c.query('WRITE')), e => e === f.failure)
    assert.equal(f.commands.at(-1), 'ROLLBACK')
    assert.deepEqual(f.releases, [true])
  }
})
