import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import { db } from '@musecanvas/database'
import { encryptApiKey } from '@musecanvas/providers'
import { invalidateRuntimeSettings } from '../shared/runtime'
import { preprocessPrompt, type PreprocessPromptJob } from './index'

const preprocessingJob: PreprocessPromptJob = {
  id: 'job', prompt: '海边咖啡馆', prompt_optimization_id: 'optimization', optimization_mode: 'enabled',
  model_name: 'Image model', adapter: 'mock', size: null, quality: null, count: 1,
}

function preprocessingFixture(t: TestContext, replies: string[], options: { snapshot?: string; finalPrompt?: string; protocol?: string; credential?: 'missing' | 'invalid' } = {}) {
  const key = process.env.APP_MASTER_KEY
  process.env.APP_MASTER_KEY = 'd1'.repeat(32)
  invalidateRuntimeSettings()
  t.after(() => {
    if (key === undefined) delete process.env.APP_MASTER_KEY
    else process.env.APP_MASTER_KEY = key
    invalidateRuntimeSettings()
  })
  const credential = options.credential === 'invalid' ? 'invalid-envelope' : encryptApiKey('fixture-only')
  const statements: { sql: string; values: unknown[] }[] = []
  const query = async (sql: string, values: unknown[] = []) => {
    statements.push({ sql, values })
    const result = (rows: Record<string, unknown>[] = []) => ({ rows, rowCount: rows.length })
    if (sql.startsWith('SELECT po.*')) return result([{
      id: 'optimization', timeout_ms: 10_000, input_prompt: preprocessingJob.prompt, input_language: 'zh',
      provider_credential_id: 'credential', language_model_protocol_snapshot: options.protocol ?? 'openai_chat',
      language_model_vendor_id_snapshot: 'test-model', language_model_base_url_snapshot: 'https://api.openai.com/v1',
      language_model_max_output_tokens_snapshot: 1000, language_model_temperature_snapshot: null,
      template_instruction_snapshot: options.snapshot ?? null, final_prompt: options.finalPrompt ?? null,
    }])
    if (sql.includes('FROM provider_credentials')) return result(options.credential === 'missing' ? [] : [{ enabled: true, api_key_encrypted: credential }])
    if (sql.includes('FROM prompt_template_sets')) return result([{ id: 'templates', version: 1, is_active: true }])
    if (sql.includes('FROM prompt_template_entries')) return result([{ name: '旅途', description: '风景', path: 'travel', instruction: '主题：{{input_prompt}}', content_sha256: 'sha256' }])
    if (sql.includes('FROM onboarding_state') || sql.includes('FROM storage_settings') || sql.includes('FROM runtime_settings')) return result()
    if (/^(BEGIN|COMMIT|ROLLBACK|UPDATE )/.test(sql)) return result()
    assert.fail('Unexpected preprocessing SQL: ' + sql)
  }
  t.mock.method(db(), 'query', query)
  t.mock.method(db(), 'connect', async () => ({ query, release() { /* no external connection */ } }))
  const requests: Array<{ url: string; body: Record<string, unknown> }> = []
  t.mock.method(globalThis, 'fetch', async (url: string, init?: RequestInit) => {
    const text = replies.shift()
    assert.notEqual(text, undefined, 'unexpected model request')
    requests.push({ url: String(url), body: JSON.parse(String(init?.body)) })
    return Response.json({ id: 'request-' + requests.length, choices: [{ message: { content: text } }] })
  })
  return { requests, statements }
}

test('preprocessing selects a stored template, repairs generated controls, and persists the final title and prompt', async t => {
  const fixture = preprocessingFixture(t, [
    '{"templateName":"旅途"}',
    '{"title":"海边咖啡馆","prompt":"海浪，尺寸=1024x1024。"}',
    '{"title":"午后","prompt":"海边咖啡馆，阳光照进玻璃窗。"}',
  ])
  assert.equal(await preprocessPrompt(preprocessingJob), '海边咖啡馆，阳光照进玻璃窗。')
  assert.equal(fixture.requests.length, 3)
  assert.ok(fixture.requests.every(request => new URL(request.url).pathname === '/v1/chat/completions'))
  assert.match(JSON.stringify(fixture.requests[0].body.messages), /旅途/)
  assert.match(JSON.stringify(fixture.requests[1].body.messages), /主题：海边咖啡馆/)
  assert.match(JSON.stringify(fixture.requests[2].body.messages), /1024x1024/)
  const snapshot = fixture.statements.find(statement => statement.sql.includes('template_instruction_snapshot=$4'))
  assert.deepEqual(snapshot?.values, ['旅途', '风景', 'travel', '主题：{{input_prompt}}', 'sha256', 'optimization'])
  const final = fixture.statements.findIndex(statement => statement.sql.includes("status='succeeded'"))
  assert.deepEqual(fixture.statements[final]?.values, ['海边咖啡馆，阳光照进玻璃窗。', 'optimization'])
  assert.deepEqual(fixture.statements[final + 1]?.values, ['午后', 'job'])
  assert.equal(fixture.statements[final + 2]?.sql, 'COMMIT')
})

test('an already saved final prompt does not invoke the model again', async t => {
  const fixture = preprocessingFixture(t, [], { finalPrompt: '保存好的提示词' })
  assert.equal(await preprocessPrompt(preprocessingJob), '保存好的提示词')
  assert.equal(fixture.requests.length, 0)
  assert.deepEqual(fixture.statements.at(-1)?.values, ['job'])
  assert.match(fixture.statements.at(-1)?.sql ?? '', /prompt_ready/)
})

test('when model repair still outputs console dimensions, the optimization cannot become succeeded', async t => {
  const fixture = preprocessingFixture(t, [
    '{"title":"下午","prompt":"海岸，尺寸=1024x1024。"}',
    '{"title":"下午","prompt":"海岸，尺寸=2048x2048。"}',
  ], { snapshot: '角色：室外摄影师' })
  await assert.rejects(preprocessPrompt(preprocessingJob), /PROMPT_OUTPUT_INVALID/)
  assert.equal(fixture.requests.length, 2)
  assert.equal(fixture.statements.some(statement => statement.sql.includes("status='succeeded'")), false)
  assert.match(JSON.stringify(fixture.requests[0].body.messages), /室外摄影师/)
})

for (const credential of ['missing', 'invalid'] as const) {
  test('preprocessing refuses stored credentials marked ' + credential + ' before contacting the model', async t => {
    const fixture = preprocessingFixture(t, [], { credential })
    await assert.rejects(preprocessPrompt(preprocessingJob), /PROMPT_MODEL_NOT_CONFIGURED/)
    assert.equal(fixture.requests.length, 0)
  })
}

test('preprocessing refuses a snapshot of an unsupported language protocol', async t => {
  const fixture = preprocessingFixture(t, [], { protocol: 'unsupported' })
  await assert.rejects(preprocessPrompt(preprocessingJob), /LANGUAGE_MODEL_PROTOCOL_UNSUPPORTED/)
  assert.equal(fixture.requests.length, 0)
})
