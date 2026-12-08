import assert from 'node:assert/strict'
import test from 'node:test'
import { createAgentToolRegistry } from './registry'
import { createAgentSandboxPort, sandboxToolDefinition, SANDBOX_TOOL_KEY } from './sandbox'

const env = { AGENT_SANDBOX_URL: 'http://executor.internal:8797', AGENT_SANDBOX_TOKEN: 'sample-test-token'.repeat(3) }
const input = { runId: '99132122-74b1-4817-90a2-ee5d6efa4aed', args: { filename: 'release-notes.md', content: '# 更新\r\n一件事\r二件事' }, signal: new AbortController().signal, timeoutMs: 1_000 }
const file = { filename: input.args.filename, content: '# 更新\n一件事\n二件事\n' }

test('Sandbox default off, incomplete config and credentials in URL are rejected generically', () => {
  assert.equal(createAgentSandboxPort({}), undefined)
  assert.throws(() => createAgentSandboxPort({ AGENT_SANDBOX_URL: env.AGENT_SANDBOX_URL }), /^Error: AGENT_SANDBOX_CONFIG_INVALID$/)
  assert.throws(() => createAgentSandboxPort({ ...env, AGENT_SANDBOX_URL: 'https://secret:sensitive@executor.internal' }), /^Error: AGENT_SANDBOX_CONFIG_INVALID$/)
  assert.throws(() => createAgentSandboxPort({ ...env, AGENT_SANDBOX_TOKEN: 'short' }), /^Error: AGENT_SANDBOX_CONFIG_INVALID$/)
  assert.throws(() => createAgentSandboxPort({ ...env, AGENT_SANDBOX_TOKEN: '!'.repeat(32) }), /^Error: AGENT_SANDBOX_CONFIG_INVALID$/)
  assert.throws(() => createAgentSandboxPort({ ...env, AGENT_SANDBOX_URL: 'https://executor.internal/unexpected?q=ignored' }), /^Error: AGENT_SANDBOX_CONFIG_INVALID$/)
  assert.throws(() => createAgentSandboxPort({ ...env, AGENT_SANDBOX_URL: 'file:///etc/passwd' }), /^Error: AGENT_SANDBOX_CONFIG_INVALID$/)
  assert.ok(createAgentSandboxPort({ ...env, AGENT_SANDBOX_URL:'https://executor.internal' }))
})
test('Sandbox tool can be limited by the existing immutable definition allowlist', () => {
  const tool = sandboxToolDefinition()
  assert.deepEqual(createAgentToolRegistry({tools:[tool],allowlist:[]}).list(),[])
  const allowed = createAgentToolRegistry({tools:[tool],allowlist:[SANDBOX_TOOL_KEY]})
  assert.equal(allowed.get('sandbox_run',1)?.execution,'sandbox_remote')
  assert.equal(allowed.listModelTools()[0]?.name,'sandbox_run__v1')
  assert.throws(() => allowed.validate('sandbox_run',1,{...input.args,command:'unexpected'}), /INVALID_ARGUMENTS/)
})
test('Sandbox submits only the fixed payload to operator endpoint and compares canonical content', async () => {
  let calls = 0
  const sandbox = createAgentSandboxPort(env, async (url, init) => {
    calls++
    assert.equal(String(url),'http://executor.internal:8797/v1/runs')
    assert.equal(init?.method,'POST')
    assert.equal(init?.redirect,'error')
    assert.equal(new Headers(init?.headers).get('authorization'),`Bearer ${env.AGENT_SANDBOX_TOKEN}`)
    assert.deepEqual(JSON.parse(String(init?.body)),{runId:input.runId,...input.args})
    return Response.json(file)
  })!
  assert.deepEqual(await sandbox.run(input), {kind:'completed',result:file})
  assert.equal(calls,1)
  for (const args of [{...input.args, filename:'../other.md'}, {...input.args, content:'　\n  '}, {...input.args, content:'💡'.repeat(4_000)}, {...input.args, command:'touch'}]) {
    assert.equal((await sandbox.run({...input,args})).kind,'failed')
  }
  assert.equal(calls,1)
})
test('Sandbox rejects modified files, unbounded response bodies and server details', async () => {
  for (const response of [
    Response.json({...file,content:'unverified'}),
    Response.json({...file,content:'x'.repeat(50_000)}),
    Response.json({token:env.AGENT_SANDBOX_TOKEN},{status:503}),
  ]) {
    const sandbox = createAgentSandboxPort(env, async () => response)!
    const result = await sandbox.run(input)
    assert.equal(result.kind,'failed')
    assert.ok(!JSON.stringify(result).includes(env.AGENT_SANDBOX_TOKEN))
  }
})
test('Sandbox HTTP observes caller cancellation', async () => {
  const caller = new AbortController()
  const sandbox = createAgentSandboxPort(env, async (_url, init) => {
    const signal = init?.signal
    assert.ok(signal)
    await new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), {once:true}))
    assert.equal(signal.aborted,true)
    return Response.json(file)
  })!
  const result = sandbox.run({...input,signal:caller.signal})
  caller.abort()
  assert.equal((await result).kind,'failed')
})

test('Sandbox only replays an explicitly active identical run, not a conflicting run', async () => {
  const bodies: unknown[] = []
  const sandbox = createAgentSandboxPort(env, async (_url, init) => {
    bodies.push(JSON.parse(String(init?.body)))
    return bodies.length === 1 ? Response.json({error:'RUN_ACTIVE'},{status:409}) : Response.json(file)
  })!
  assert.deepEqual(await sandbox.run(input),{kind:'completed',result:file})
  assert.equal(bodies.length,2)
  assert.deepEqual(bodies[0],bodies[1])
  let calls = 0
  const conflicting = createAgentSandboxPort(env, async () => {
    calls++
    return Response.json({error:'RUN_CONFLICT'},{status:409})
  })!
  assert.equal((await conflicting.run(input)).kind,'failed')
  assert.equal(calls,1)
})
