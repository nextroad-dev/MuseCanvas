import assert from 'node:assert/strict'
import test from 'node:test'
import type pg from 'pg'
import {
  activatePromptTemplateSet,
  computePromptTemplateDigest,
  createPromptTemplateEntry,
  createPromptTemplateSetWithEntries,
  deletePromptTemplateEntry,
  deletePromptTemplateSet,
  getActivePromptTemplateSetWithEntries,
  getPromptTemplateSetWithEntries,
  listPromptTemplateSets,
  promptTemplateEntrySha256,
  updatePromptTemplateEntry,
} from './prompt-templates'
import type { PromptTemplateSetRow, PromptTemplateEntryRow } from './onboarding'

const timestamp = new Date('2026-12-08T02:00:00.000Z')

/**
 * Simulates only persisted rows/returned IDs. Repository code still chooses
 * every query, lock order, version, digest, normalized field and active swap.
 */
function fixture() {
  const sets: PromptTemplateSetRow[] = []
  const entries: PromptTemplateEntryRow[] = []
  const calls: string[] = []
  let revision = 0
  const client = {
    query: async (raw: string, p: unknown[] = []) => {
      const sql = raw.replace(/\s+/g, ' ').trim()
      if (sql.startsWith('SELECT pg_advisory_xact_lock')) {
        calls.push(p.length ? 'name-lock' : 'active-lock')
        return { rows: [] }
      }
      if (sql.startsWith('SELECT COALESCE(MAX(version)')) {
        return { rows: [{ v: Math.max(0, ...sets.filter(s => s.name === p[0]).map(s => s.version)) }] }
      }
      if (sql.startsWith('INSERT INTO prompt_template_sets')) {
        const [name, version, count, digest, creator] = p as [string, number, number, string, string | null]
        const row: PromptTemplateSetRow = {
          id: `set-${sets.length + 1}`, name, version, is_active: false, index_path: 'db',
          entry_count: count, content_digest: digest, created_by: creator, created_at: timestamp, updated_at: timestamp,
        }
        sets.push(row)
        calls.push('insert-set')
        return { rows: [{ ...row }] }
      }
      if (sql.startsWith('INSERT INTO prompt_template_entries')) {
        const [id, name, description, path, sha, instruction, order] = p as [string, string, string, string, string, string, number]
        const row: PromptTemplateEntryRow = {
          id: `entry-${entries.length + 1}`, set_id: id, name, description, path, content_sha256: sha,
          instruction, sort_order: order, created_at: timestamp,
        }
        entries.push(row)
        calls.push('insert-entry')
        return { rows: [{ ...row }] }
      }
      if (sql.startsWith('UPDATE prompt_template_sets SET is_active = false')) {
        for (const set of sets) set.is_active = false
        calls.push('deactivate')
        return { rows: [] }
      }
      if (sql.startsWith('UPDATE prompt_template_sets SET is_active = true')) {
        const set = sets.find(row => row.id === p[0])
        assert.ok(set)
        set.is_active = true
        calls.push('activate')
        return { rows: [{ ...set }] }
      }
      if (sql.startsWith('UPDATE onboarding_state SET config_revision')) {
        calls.push('revision')
        return { rows: [{ config_revision: ++revision }] }
      }
      if (sql.startsWith('SELECT * FROM prompt_template_sets WHERE id =')) {
        if (sql.endsWith('FOR UPDATE')) calls.push('row-lock')
        return { rows: sets.filter(row => row.id === p[0]).map(row => ({ ...row })) }
      }
      if (sql.startsWith('SELECT * FROM prompt_template_sets WHERE is_active = true')) {
        return { rows: sets.filter(row => row.is_active).sort((a, b) => b.version - a.version).slice(0, 1) }
      }
      if (sql.startsWith('SELECT * FROM prompt_template_sets ORDER BY version DESC')) {
        return { rows: [...sets].sort((a, b) => b.version - a.version) }
      }
      if (sql.startsWith('SELECT * FROM prompt_template_entries WHERE set_id =')) {
        return { rows: entries.filter(row => row.set_id === p[0]).sort((a, b) => a.sort_order - b.sort_order || a.name.localeCompare(b.name)) }
      }
      if (sql.startsWith('SELECT * FROM prompt_template_entries WHERE id =')) {
        return { rows: entries.filter(row => row.id === p[0]) }
      }
      if (sql.startsWith('DELETE FROM prompt_template_sets WHERE id =')) {
        const index = sets.findIndex(row => row.id === p[0])
        assert.notEqual(index, -1)
        sets.splice(index, 1)
        return { rows: [] }
      }
      assert.fail('unexpected query: ' + sql)
    },
  } as unknown as pg.PoolClient
  return { client, sets, entries, calls, revision: () => revision }
}

test('draft imports retain content digests and activate atomically only when explicitly promoted', async () => {
  const db = fixture()
  assert.equal(await getActivePromptTemplateSetWithEntries(db.client), null)
  assert.equal(await getPromptTemplateSetWithEntries(db.client, 'missing'), null)
  assert.equal(await activatePromptTemplateSet(db.client, 'missing'), null)
  assert.deepEqual(await deletePromptTemplateSet(db.client, 'missing'), { deleted: false, error: 'TEMPLATE_SET_NOT_FOUND' })
  const input = { name: ' Evening ', entries: [{ name: ' Portrait ', description: '  Warm ', instruction: 'Use lamplight' }] }
  const initial = await createPromptTemplateSetWithEntries(db.client, input)
  assert.equal(initial.version, 1)
  assert.equal(initial.name, 'Evening')
  assert.equal(initial.isActive, true)
  assert.equal(initial.entries[0].path, 'Portrait.md')
  assert.equal(initial.entries[0].description, 'Warm')
  assert.equal(initial.entries[0].contentSha256, promptTemplateEntrySha256('Use lamplight'))
  assert.equal(initial.contentDigest, computePromptTemplateDigest([{ name: 'Portrait', description: 'Warm', instruction: 'Use lamplight' }]))
  assert.equal(db.revision(), 1)
  const draft = await createPromptTemplateSetWithEntries(db.client, { ...input, activate: false })
  assert.equal(draft.version, 2)
  assert.equal(draft.isActive, false)
  assert.equal(db.revision(), 1)
  assert.equal((await getActivePromptTemplateSetWithEntries(db.client))?.id, initial.id)
  assert.deepEqual((await getPromptTemplateSetWithEntries(db.client, draft.id))?.entries, draft.entries)
  assert.deepEqual((await listPromptTemplateSets(db.client)).map(set => set.version), [2, 1])
  assert.deepEqual(await deletePromptTemplateSet(db.client, initial.id), { deleted: false, error: 'CANNOT_DELETE_ACTIVE_SET' })
  db.calls.length = 0
  assert.equal((await activatePromptTemplateSet(db.client, draft.id))?.isActive, true)
  assert.deepEqual(db.calls, ['active-lock', 'row-lock', 'deactivate', 'activate', 'revision'])
  assert.equal(db.revision(), 2)
  assert.equal((await getActivePromptTemplateSetWithEntries(db.client))?.id, draft.id)
  assert.deepEqual(await deletePromptTemplateSet(db.client, initial.id), { deleted: true })
})

test('entry edits are copy-on-write, and stale versions cannot overwrite the active set', async () => {
  const db = fixture()
  const first = await createPromptTemplateSetWithEntries(db.client, {
    entries: [{ name: 'Scene', instruction: 'Original', sortOrder: 10 }],
  })
  assert.equal(first.name, 'default')
  assert.equal(await updatePromptTemplateEntry(db.client, 'missing', {}), null)
  assert.deepEqual(await deletePromptTemplateEntry(db.client, 'missing'), { deleted: false })
  await assert.rejects(createPromptTemplateEntry(db.client, 'missing', { name: 'Outside', instruction: 'No' }), /TEMPLATE_SET_NOT_FOUND/)
  await assert.rejects(deletePromptTemplateEntry(db.client, first.entries[0].id), /INVALID_INPUT/)
  await assert.rejects(createPromptTemplateEntry(db.client, first.id, { name: ' Scene ', instruction: 'Duplicate' }), /DUPLICATE_TEMPLATE_NAME/)

  db.calls.length = 0
  const second = await createPromptTemplateEntry(db.client, first.id, {
    name: ' Setup ', description: 'A variation', instruction: 'Fresh', path: ' setup.txt ',
  }, { createdBy: 'editor' })
  assert.deepEqual(db.calls.slice(0, 3), ['active-lock', 'row-lock', 'name-lock'])
  assert.equal(second.version, 2)
  assert.equal(second.createdBy, 'editor')
  assert.deepEqual(second.entries.map(({ name, path, sortOrder }) => [name, path, sortOrder]), [
    ['Scene', 'Scene.md', 10], ['Setup', 'setup.txt', 11],
  ])
  assert.equal(db.revision(), 2)
  assert.equal(db.entries.find(row => row.id === first.entries[0].id)?.instruction, 'Original')
  await assert.rejects(updatePromptTemplateEntry(db.client, first.entries[0].id, { instruction: 'Stale' }), /TEMPLATE_SET_NOT_ACTIVE/)
  await assert.rejects(updatePromptTemplateEntry(db.client, second.entries[0].id, { name: 'Setup' }), /DUPLICATE_TEMPLATE_NAME/)
  const third = await updatePromptTemplateEntry(db.client, second.entries[1].id, {
    name: ' Revised ', description: ' New version ', instruction: 'Rewritten', sortOrder: 1, path: ' revised.txt ',
  })
  assert.ok(third)
  assert.equal(third.version, 3)
  assert.equal(third.entries[1].description, 'New version')
  assert.equal(third.entries[1].path, 'revised.txt')
  assert.equal(third.entries[1].contentSha256, promptTemplateEntrySha256('Rewritten'))
  assert.equal(db.entries.find(row => row.id === second.entries[1].id)?.instruction, 'Fresh')

  const removed = await deletePromptTemplateEntry(db.client, third.entries[0].id)
  assert.equal(removed.deleted, true)
  assert.equal(removed.newSetId, removed.setId)
  const active = await getActivePromptTemplateSetWithEntries(db.client)
  assert.equal(active?.id, removed.newSetId)
  assert.equal(active?.version, 4)
  assert.deepEqual(active?.entries.map(entry => entry.name), ['Revised'])
  assert.equal(db.revision(), 4)
  assert.deepEqual((await getPromptTemplateSetWithEntries(db.client, third.id))?.entries.map(entry => entry.name), ['Revised', 'Scene'])
})

test('invalid imports do not insert any settings or bump the configuration revision', async () => {
  const db = fixture()
  for (const [entries, expected] of [
    [[], /INVALID_INPUT/],
    [[{ name: '  ', instruction: 'ignored' }], /TEMPLATE_NAME_EMPTY/],
    [[{ name: 'Blank', instruction: ' ' }], /TEMPLATE_INSTRUCTION_EMPTY/],
    [[{ name: 'A', instruction: 'One' }, { name: ' A ', instruction: 'Two' }], /DUPLICATE_TEMPLATE_NAME/],
    [[{ name: 'A', instruction: 'One', sortOrder: 1.9 }], /INVALID_INPUT/],
  ] as const) {
    await assert.rejects(createPromptTemplateSetWithEntries(db.client, { entries: [...entries] }), expected)
  }
  assert.deepEqual(db.sets, [])
  assert.deepEqual(db.entries, [])
  assert.equal(db.revision(), 0)
})

test('full active sets refuse adding another entry without forking historical versions', async () => {
  const db = fixture()
  const original = await createPromptTemplateSetWithEntries(db.client, {
    entries: Array.from({ length: 100 }, (_, index) => ({ name: `Template ${index}`, instruction: 'Fixture' })),
  })
  await assert.rejects(createPromptTemplateEntry(db.client, original.id, { name: 'Extra', instruction: 'No room' }), /INVALID_INPUT/)
  assert.equal(db.sets.length, 1)
  assert.equal(db.revision(), 1)
})
