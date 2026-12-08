import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import { db, type PromptTemplateEntryRow, type PromptTemplateSetRow } from '@musecanvas/database'
import type { Actor } from '../../auth/security'
import {
  activatePromptTemplateSet,
  createPromptTemplateEntry,
  deletePromptTemplateEntry,
  deletePromptTemplateSet,
  exportPromptTemplates,
  getAdminPromptTemplates,
  getPromptTemplateSetDetail,
  importPromptTemplates,
  listPromptTemplateSets,
  previewPromptTemplate,
  updatePromptTemplateEntry,
} from './prompt-templates'

const now = new Date('2026-01-01T00:00:00Z')
const uid = (i: number) => `00000000-0000-4000-8000-${String(i).padStart(12, '0')}`
const actor: Actor = { id: uid(9), email: 'admin@example.invalid', role: 'admin', status: 'active', createdAt: now.toISOString() }

function fixture(t: TestContext) {
  const sets = new Map<string, PromptTemplateSetRow>()
  const entries = new Map<string, PromptTemplateEntryRow>()
  const logs: unknown[][] = []
  let nextId = 1000
  let revision = 0
  let fail: unknown
  async function query(raw: string, args: unknown[] = []) {
    const sql = raw.replace(/\s+/g, ' ').trim()
    if (sql === 'BEGIN' || sql === 'ROLLBACK' || sql === 'COMMIT' || sql.includes('pg_advisory_xact_lock')) return { rows: [] }
    if (fail && (sql.startsWith('INSERT INTO prompt_template_sets') || sql.startsWith('SELECT * FROM prompt_template_sets WHERE id'))) throw fail
    if (sql.startsWith('SELECT COALESCE(MAX(version)')) return { rows: [{ v: Math.max(0, ...[...sets.values()].filter(s => s.name === args[0]).map(s => s.version)) }] }
    if (sql.startsWith('SELECT * FROM prompt_template_sets')) {
      let rows = [...sets.values()]
      if (sql.includes('WHERE id = $1')) rows = rows.filter(s => s.id === args[0])
      if (sql.includes('WHERE is_active = true')) rows = rows.filter(s => s.is_active)
      return { rows: rows.sort((a, b) => b.version - a.version).map(s => ({ ...s })) }
    }
    if (sql.startsWith('INSERT INTO prompt_template_sets')) {
      const [name, version, entry_count, content_digest, created_by] = args as [string, number, number, string, string]
      const row: PromptTemplateSetRow = { name, version, entry_count, content_digest, created_by, id: uid(nextId++), is_active: false, index_path: 'db', created_at: now, updated_at: now }
      sets.set(row.id, row)
      return { rows: [{ ...row }] }
    }
    if (sql.startsWith('UPDATE prompt_template_sets SET is_active = false')) {
      for (const s of sets.values()) s.is_active = false
      return { rows: [] }
    }
    if (sql.startsWith('UPDATE prompt_template_sets SET is_active = true')) {
      const s = sets.get(String(args[0]))
      assert.ok(s)
      s.is_active = true
      return { rows: [{ ...s }] }
    }
    if (sql.startsWith('DELETE FROM prompt_template_sets')) {
      sets.delete(String(args[0]))
      for (const [id, row] of entries) if (row.set_id === args[0]) entries.delete(id)
      return { rows: [] }
    }
    if (sql.startsWith('SELECT * FROM prompt_template_entries WHERE')) {
      const matching = [...entries.values()].filter(e => sql.includes('WHERE set_id = $1') ? e.set_id === args[0] : e.id === args[0])
      return { rows: matching.sort((a, b) => a.sort_order - b.sort_order || a.name.localeCompare(b.name)).map(e => ({ ...e })) }
    }
    if (sql.startsWith('INSERT INTO prompt_template_entries')) {
      const [set_id, name, description, path, content_sha256, instruction, sort_order] = args as [string, string, string, string, string, string, number]
      const entry: PromptTemplateEntryRow = { set_id, name, description, path, content_sha256, instruction, sort_order, id: uid(nextId++), created_at: now }
      entries.set(entry.id, entry)
      return { rows: [{ ...entry }] }
    }
    if (sql.startsWith('UPDATE onboarding_state SET config_revision')) return { rows: [{ config_revision: ++revision }] }
    if (sql.startsWith('INSERT INTO audit_logs')) { logs.push(args); return { rows: [] } }
    return assert.fail(`Unexpected query: ${sql}`)
  }
  t.mock.method(db(), 'query', query)
  t.mock.method(db(), 'connect', async () => ({ query, release() {} }))
  return { sets, entries, logs, failWith: (error: unknown) => { fail = error } }
}

async function response(awaitable: Promise<Response>, status: number, code?: string) {
  const res = await awaitable
  const value = await res.json()
  assert.equal(res.status, status, JSON.stringify(value))
  if (code) assert.equal(value.error.code, code)
  else assert.equal(value.success, true)
  return value.data
}

test('imports, previews, reads, and round-trips a named immutable set through the admin API', async t => {
  const { logs } = fixture(t)
  assert.equal(await response(getAdminPromptTemplates(), 200), null)
  await response(exportPromptTemplates(), 404, 'NO_ACTIVE_TEMPLATE_SET')
  await response(getPromptTemplateSetDetail('bad-id'), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(getPromptTemplateSetDetail(uid(11)), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(exportPromptTemplates('bad-id'), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(exportPromptTemplates(uid(11)), 404, 'TEMPLATE_SET_NOT_FOUND')

  const instruction = 'Draw {{ input_prompt }} × {{ count }}.'
  const imported = await response(importPromptTemplates(actor, {
    name: ' My Studio ', entries: [{ name: ' test ', content: instruction, path: 'studio/test.md', sortOrder: '2' }],
  }), 200)
  assert.deepEqual([imported.name, imported.version, imported.entryCount, imported.isActive], ['My Studio', 1, 1, true])
  const preview = await response(previewPromptTemplate({ instruction, values: { count: 2 } }), 200)
  assert.deepEqual(preview, { rendered: 'Draw  × 2.', usedVariables: ['input_prompt', 'count'], hasUnresolvedVariables: true })
  const active = await response(getAdminPromptTemplates(), 200)
  assert.equal(active.entries[0].instruction, instruction)
  assert.equal(active.entries[0].path, 'studio/test.md')
  assert.equal(active.entries[0].sortOrder, 2)
  assert.equal(active.entries[0].contentSha256.length, 64)
  const sets = await response(listPromptTemplateSets(), 200)
  assert.ok(!('entries' in sets[0]))
  const attachment = await exportPromptTemplates(active.id)
  assert.equal(attachment.headers.get('content-disposition'), 'attachment; filename="prompt-templates-my-studio-v1.json"')
  const exported = await attachment.json()
  assert.equal(exported.templates[0].instruction, instruction)
  assert.ok(!('id' in exported.templates[0]))
  const roundTrip = await response(importPromptTemplates(actor, { ...exported, activate: false }), 200)
  assert.equal(roundTrip.version, 2)
  assert.equal(roundTrip.isActive, false)
  assert.equal((await response(getAdminPromptTemplates(), 200)).id, imported.setId)
  assert.deepEqual(logs.map(log => log[1]), ['prompt_templates.import', 'prompt_templates.import'])
})

test('editing an active set forks versions and keeps history until explicitly deleted', async t => {
  const { logs } = fixture(t)
  const original = await response(importPromptTemplates(actor, { templates: [{ name: 'a', instruction: 'Original' }] }), 200)
  const first = (await response(getPromptTemplateSetDetail(original.setId), 200)).entries[0]
  await response(deletePromptTemplateSet(actor, original.setId), 409, 'CANNOT_DELETE_ACTIVE_SET')
  await response(deletePromptTemplateEntry(actor, first.id), 400, 'INVALID_INPUT')
  await response(createPromptTemplateEntry(actor, original.setId, { name: 'a', instruction: 'Duplicate' }), 409, 'DUPLICATE_TEMPLATE_NAME')
  const created = await response(createPromptTemplateEntry(actor, original.setId, { name: 'b', instruction: 'Second' }), 200)
  assert.equal(created.version, 2)
  assert.equal(created.entries.length, 2)
  await response(updatePromptTemplateEntry(actor, first.id, { name: 'renamed' }), 409, 'TEMPLATE_SET_NOT_ACTIVE')
  const b = created.entries.find((e: { name: string }) => e.name === 'b')
  const updated = await response(updatePromptTemplateEntry(actor, b.id, { name: 'beta', instruction: 'Refined', description: ' note ', sortOrder: 3 }), 200)
  assert.equal(updated.version, 3)
  assert.equal(updated.entries.find((e: { name: string }) => e.name === 'beta').description, 'note')
  assert.equal((await response(getPromptTemplateSetDetail(created.id), 200)).entries.find((e: { name: string }) => e.name === 'b').instruction, 'Second')
  const removed = await response(deletePromptTemplateEntry(actor, updated.entries.find((e: { name: string }) => e.name === 'beta').id), 200)
  assert.equal(removed.deleted, true)
  assert.deepEqual((await response(getPromptTemplateSetDetail(removed.setId), 200)).entries.map((e: { name: string }) => e.name), ['a'])
  await response(activatePromptTemplateSet(actor, original.setId), 200)
  assert.equal((await response(getAdminPromptTemplates(), 200)).entries[0].instruction, 'Original')
  await response(deletePromptTemplateSet(actor, removed.setId), 200)
  await response(getPromptTemplateSetDetail(removed.setId), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(activatePromptTemplateSet(actor, removed.setId), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(deletePromptTemplateSet(actor, removed.setId), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(deletePromptTemplateEntry(actor, uid(30)), 404, 'TEMPLATE_ENTRY_NOT_FOUND')
  await response(updatePromptTemplateEntry(actor, uid(30), { name: 'missing' }), 404, 'TEMPLATE_ENTRY_NOT_FOUND')
  assert.deepEqual(logs.map(log => log[1]), [
    'prompt_templates.import', 'prompt_templates.entry_create', 'prompt_templates.entry_update',
    'prompt_templates.entry_delete', 'prompt_templates.activate', 'prompt_templates.delete',
  ])
})

test('template validation rejects bad data at the boundary and hides driver exception messages', async t => {
  const { logs, failWith } = fixture(t)
  const entry = { name: 'usable', instruction: 'Useful' }
  for (const invalid of [
    null, [], { templates: [] }, { templates: [{}] }, { templates: [false] }, { name: 123, entries: [entry] },
    { activate: 'yes', entries: [entry] }, { entries: [{ ...entry, path: '\0' }] },
    { entries: [{ ...entry, description: {} }] }, { entries: [{ ...entry, sortOrder: -2 }] },
  ]) {
    const res = await importPromptTemplates(actor, invalid)
    assert.equal(res.status, 400, JSON.stringify(invalid))
  }
  await response(importPromptTemplates(actor, { entries: [entry, entry] }), 409, 'DUPLICATE_TEMPLATE_NAME')
  await response(activatePromptTemplateSet(actor, 'invalid'), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(createPromptTemplateEntry(actor, 'invalid', entry), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(createPromptTemplateEntry(actor, uid(1), null), 400, 'INVALID_INPUT')
  await response(updatePromptTemplateEntry(actor, 'invalid', entry), 404, 'TEMPLATE_ENTRY_NOT_FOUND')
  for (const patch of [null, {}, { name: '' }, { description: false }, { instruction: ' ' }, { sortOrder: -1 }]) {
    assert.equal((await updatePromptTemplateEntry(actor, uid(2), patch)).status, 400)
  }
  await response(deletePromptTemplateSet(actor, 'invalid'), 404, 'TEMPLATE_SET_NOT_FOUND')
  await response(deletePromptTemplateEntry(actor, 'invalid'), 404, 'TEMPLATE_ENTRY_NOT_FOUND')
  await response(previewPromptTemplate(null), 400, 'INVALID_INPUT')
  await response(previewPromptTemplate({ instruction: entry.instruction, values: [] }), 400, 'INVALID_INPUT')
  await response(previewPromptTemplate({ instruction: entry.instruction, values: { count: false } }), 400, 'INVALID_INPUT')
  await response(previewPromptTemplate({ instruction: entry.instruction, values: { unknown: 'x' } }), 400, 'INVALID_TEMPLATE_VARIABLE')
  await response(previewPromptTemplate({ instruction: '{{ unknown }}' }), 400, 'INVALID_TEMPLATE_VARIABLE')
  failWith({ code: '23505', detail: 'driver detail' })
  await response(importPromptTemplates(actor, { entries: [entry] }), 409, 'DUPLICATE_TEMPLATE_NAME')
  failWith(new Error('sensitive driver text'))
  const failed = await importPromptTemplates(actor, { entries: [entry] })
  assert.equal(failed.status, 500)
  assert.doesNotMatch(await failed.text(), /sensitive driver text/)
  assert.deepEqual(logs, [])
})
