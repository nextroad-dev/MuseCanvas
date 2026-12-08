import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { runDockerSmoke, smokeEnvironment } from './docker-smoke.mjs'

const project = 'musecanvas-smoke-000000000000'
const system = { PATH: '/fixture/bin', DOCKER_HOST: 'unix:///var/run/docker.sock', DATABASE_URL: 'forbidden', APP_MASTER_KEY: 'forbidden' }
function fixture({ fail = '', unsafe = false } = {}) {
  const calls = []
  const print = []
  let overrideWasChecked = false
  const run = (_cmd, args, opts) => {
    calls.push(args)
    assert.equal(opts.env.DATABASE_URL, undefined)
    assert.equal(opts.env.APP_MASTER_KEY, undefined)
    if (args.includes('version')) return { status: 0, stdout: '2.40.3\n' }
    if (args.includes('config') && args.includes('json')) {
      const override = readFileSync(args[args.lastIndexOf('-f') + 1], 'utf8')
      const secrets = readFileSync(args[args.indexOf('--env-file') + 1], 'utf8')
      assert.equal((override.match(/ports: !reset \[\]/g) ?? []).length, 3)
      assert.match(secrets, /^APP_MASTER_KEY=[a-f0-9]{64}$/m)
      assert.doesNotMatch(secrets, /forbidden/)
      overrideWasChecked = true
      return { status: 0, stdout: JSON.stringify({
        services: { nginx: unsafe ? { ports: [80] } : {}, minio: {}, mailpit: {} },
        volumes: { pg: { name: project + '_pg' } }, networks: { default: { name: project + '_default' } },
      }) }
    }
    if (args.includes(fail)) return { status: 1, stderr: 'forbidden' }
    if (args.includes('postgres')) return { status: 0, stdout: '1\n' }
    if (args.includes('ping')) return { status: 0, stdout: 'PONG\n' }
    return { status: 0, stdout: '' }
  }
  return { calls, print, checked: () => overrideWasChecked,
    options: { env: system, random: n => Buffer.alloc(n), run, print: value => print.push(value) } }
}

test('Docker smoke only inherits runtime connection variables', () => {
  assert.deepEqual(smokeEnvironment(system), { PATH: system.PATH, DOCKER_HOST: system.DOCKER_HOST })
})

test('Docker smoke rejects a non-local endpoint before touching Docker', () => {
  assert.throws(() => runDockerSmoke({
    env: { DOCKER_HOST: 'ssh://somewhere.invalid' }, run: () => assert.fail('remote context must not be used'),
  }), /non-local Docker/)
})

test('Docker smoke validates config, exercises local probes, and cleans up its named project', () => {
  const f = fixture()
  runDockerSmoke(f.options)
  assert.equal(f.checked(), true)
  assert.equal(f.calls.filter(args => args.includes('--quiet')).length, 4)
  const up = f.calls.find(args => args.includes('up'))
  const down = f.calls.at(-1)
  assert.equal(up[up.indexOf('--project-name') + 1], project)
  assert.equal(down[down.indexOf('--project-name') + 1], project)
  assert.deepEqual(down.slice(-2), ['down', '--volumes'])
  assert.match(f.print.at(-1), /gVisor were not exercised/)
})

test('Docker smoke refuses published ports before up and cleans partial up failures', () => {
  const unsafe = fixture({ unsafe: true })
  assert.throws(() => runDockerSmoke(unsafe.options), /Unsafe smoke configuration/)
  assert.equal(unsafe.calls.some(args => args.includes('up') || args.includes('down')), false)
  const fail = fixture({ fail: 'up' })
  assert.throws(() => runDockerSmoke(fail.options), /Docker command failed \(compose up\)/)
  assert.deepEqual(fail.calls.at(-1).slice(-2), ['down', '--volumes'])
})
