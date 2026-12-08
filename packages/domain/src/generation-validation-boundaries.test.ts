import assert from 'node:assert/strict'
import test from 'node:test'
import type { CreateGenerationRequest, ModelCapabilities } from '@musecanvas/contracts'
import { GenerationValidationError, normalizeGenerationRequest, validateGenerationRequest } from './index'

const image: ModelCapabilities = { modes: ['text_to_image'], parameters: [], inputSlots: [] }

function errors(capabilities: ModelCapabilities, request: CreateGenerationRequest) {
  const result = validateGenerationRequest(capabilities, request)
  assert.equal(result.valid, false)
  assert.ok(!result.valid)
  return result.errors.map(({ code, field }) => [code, field])
}

test('malformed request metadata returns ordered, actionable errors to the caller', () => {
  const request = { modelId: '  ', prompt: 17, parameters: [] } as unknown as CreateGenerationRequest
  assert.deepEqual(errors(image, request), [
    ['INVALID_MODEL_ID', 'modelId'],
    ['INVALID_PROMPT', 'prompt'],
    ['INVALID_PARAMETERS', 'parameters'],
    ['EMPTY_PROMPT', 'prompt'],
  ])
  assert.throws(
    () => normalizeGenerationRequest(image, request),
    (error: unknown) => {
      assert.ok(error instanceof GenerationValidationError)
      assert.equal(error.code, 'INVALID_MODEL_ID')
      assert.equal(error.field, 'modelId')
      assert.ok(Array.isArray(error.details))
      assert.equal(error.details.length, 4)
      return true
    },
  )
})

test('single-mode edit models fall back to their declared mode, but zero-mode models fail closed', () => {
  const request = { modelId: 'editor', prompt: '  edit this  ', parameters: {} }
  const edited = normalizeGenerationRequest({ ...image, modes: ['image_to_image'] }, request)
  assert.equal(edited.mode, 'image_to_image')
  assert.equal(edited.prompt, 'edit this')
  assert.deepEqual(errors({ ...image, modes: [] }, request), [
    ['UNSUPPORTED_GENERATION_MODE', 'mode'],
  ])
})

test('count cannot exceed the model runtime cap even when its descriptor allows more', () => {
  const capabilities: ModelCapabilities = {
    ...image,
    maxCount: 2,
    parameters: [{ name: 'count', type: 'integer', min: 1, max: 8 }],
  }
  const request = { modelId: 'image', prompt: 'moonlight' }
  assert.equal(normalizeGenerationRequest(capabilities, { ...request, parameters: { count: 2 } }).parameters.count, 2)
  assert.deepEqual(errors(capabilities, { ...request, parameters: { count: 3 } }), [
    ['INVALID_COUNT', 'parameters.count'],
  ])
})

test('a multi-reference slot rejects a partial selection and accepts the declared minimum', () => {
  const capabilities: ModelCapabilities = {
    ...image,
    modes: ['image_to_image'],
    inputSlots: [
      { role: 'reference_image', required: true, minCount: 2, maxCount: 3, allowedMediaKinds: ['image'] },
    ],
  }
  const first = { role: 'reference_image', uploadId: 'upload-a', position: 0 } as const
  const second = { role: 'reference_image', assetId: 'gallery-b', position: 1 } as const
  const request = { modelId: 'editor', prompt: '', parameters: {} }
  assert.deepEqual(errors(capabilities, { ...request, inputs: [first] }), [
    ['INPUT_COUNT_TOO_LOW', 'inputs.reference_image'],
  ])
  const valid = normalizeGenerationRequest(capabilities, { ...request, inputs: [second, first] })
  assert.deepEqual(valid.inputs, [first, second])
})

test('reference order rejects non-integer or negative positions before sorting', () => {
  const capabilities: ModelCapabilities = {
    ...image,
    modes: ['image_to_image'],
    inputSlots: [
      { role: 'reference_image', required: false, minCount: 0, maxCount: 1, allowedMediaKinds: ['image'] },
    ],
  }
  for (const position of [-1, Number.NaN, 1.5]) {
    assert.deepEqual(errors(capabilities, {
      modelId: 'editor', prompt: 'enhance', parameters: {},
      inputs: [{ role: 'reference_image', uploadId: 'upload', position }],
    }), [['INVALID_INPUT_POSITION', 'inputs[0].position']])
  }
})
