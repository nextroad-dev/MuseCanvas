import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { API_JSON_BODY_MAX_BYTES } from '../shared/http'
import { DELETE_ROUTES, GET_ROUTES, PATCH_ROUTES, POST_ROUTES } from './routes'

type Operation = {
  operationId: string
  requestBody?: { content?: Record<string, unknown>; 'x-maxBodyBytes'?: number }
  parameters?: { name: string; in: string; required: boolean }[]
  responses: Record<string, { $ref?: string; headers?: Record<string, unknown>; content?: Record<string, unknown> }>
}
const spec = JSON.parse(readFileSync(new URL('../../../../openapi.yml', import.meta.url), 'utf8')) as {
  paths: Record<string, Record<string, Operation>>
}
const routed = { get: GET_ROUTES, post: POST_ROUTES, patch: PATCH_ROUTES, delete: DELETE_ROUTES }
const operations = Object.entries(spec.paths).flatMap(([path, methods]) =>
  Object.entries(methods).map(([method, op]) => ({ path, method, op })))

test('REST reference covers implemented methods exactly once and resolves all local references', () => {
  const actual = Object.entries(routed).flatMap(([method, routes]) =>
    routes.map(route => `${method} /api/${route.path.replace(/:([A-Za-z][A-Za-z0-9]*)/g, '{$1}')}`)).sort()
  assert.deepEqual(operations.map(({ method, path }) => `${method} ${path}`).sort(), actual)
  assert.equal(new Set(operations.map(({ op }) => op.operationId)).size, actual.length)
  function visit(node: unknown) {
    if (node === null || typeof node !== 'object') return
    if ('$ref' in node && typeof node.$ref === 'string' && node.$ref.startsWith('#/')) {
      const pointer = node.$ref.slice(2).split('/').map(part => part.replaceAll('~1', '/').replaceAll('~0', '~'))
      let target: unknown = spec
      for (const key of pointer) {
        assert.ok(target !== null && typeof target === 'object' && key in target, node.$ref)
        target = (target as Record<string, unknown>)[key]
      }
    }
    Object.values(node).forEach(visit)
  }
  visit(spec)
})

test('standard JSON advertises the runtime byte limit; Agent and bodyless setup are exempt', () => {
  for (const { path, op } of operations) {
    if (op.requestBody?.content?.['application/json']) {
      assert.equal(op.requestBody['x-maxBodyBytes'], API_JSON_BODY_MAX_BYTES, path)
      assert.equal(op.responses['413']?.$ref, '#/components/responses/JsonPayloadTooLarge', path)
    }
    if (path.startsWith('/api/agent/')) assert.equal(op.responses['413'], undefined, path)
  }
  for (const path of ['/api/setup/database/test', '/api/setup/complete']) {
    assert.equal(spec.paths[path].post.requestBody, undefined, path)
  }
})

test('signed media documents empty 204 uploads, range reads, and actual error statuses', () => {
  const upload = spec.paths['/api/media/upload'].post
  assert.deepEqual(upload.parameters?.map(parameter => parameter.name).sort(), ['ct', 'exp', 'key', 'max', 'sig'])
  for (const status of ['204', '400', '403', '404', '413', '415', '500']) assert.ok(upload.responses[status], status)
  assert.equal(upload.responses['204'].content, undefined)
  assert.equal(upload.responses['200'], undefined)
  const read = spec.paths['/api/media/object'].get
  assert.ok(read.parameters?.some(parameter => parameter.in === 'header' && parameter.name === 'Range'))
  for (const status of ['206', '416']) assert.ok(read.responses[status]?.headers?.['Content-Range'], status)
  assert.equal(read.responses['416'].content, undefined)
})
