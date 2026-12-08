import test from 'node:test'
import assert from 'node:assert/strict'
import {
  asImageSizeDescriptor, buildMediaParameters, canonicalNameOf, customSizeViolations,
  describeConstraints, descriptorDefault, descriptorLabel, descriptorOptions, effectiveValue,
  findDescriptor, mediaControlDescriptors, optionValueList, parameterIssues,
  reconcileModelParameters, resolveDescriptor, sizeValues, wireType,
} from './media-parameters.ts'

const duration = { type: 'integer', name: 'duration_s', min: 2, max: 8, step: 2, defaultValue: 4 }
const audio = { type: 'boolean', name: 'generate_audio', defaultValue: false, dependsOn: { parameter: 'quality', values: ['high'] } }
const quality = { type: 'enum', name: 'quality', defaultValue: 'low', options: ['low', { value: 'high', label: 'High', description: 'Better quality', experimental: true }], ui: { order: 1 } }
const size = {
  type: 'image-size', name: 'size', presets: [
    { value: '1024x1024', width: 1024, height: 1024 },
    { value: '768x1024', width: 768, height: 1024, experimental: true, description: 'Portrait' },
  ],
}
const model = {
  parameters: [duration, audio, quality, size, { type: 'integer', name: 'count' }, { type: 'string', name: 'private' }],
  defaults: { private: 'provider-default', trial: 3 },
  crossFieldConstraints: [{
    type: 'forbidden', parameter: 'quality', whenValueEquals: 'high',
    targetParameter: 'generate_audio', targetValues: [true], message: 'High cannot be combined with audio',
  }],
}

test('descriptor-driven controls use canonical names in state and wire names for API requests', () => {
  assert.equal(findDescriptor(model, 'durationSeconds'), undefined)
  assert.equal(findDescriptor(model, 'duration_s'), duration)
  assert.equal(resolveDescriptor(model, 'durationSeconds'), duration)
  assert.equal(resolveDescriptor(model, 'missing'), undefined)
  assert.equal(canonicalNameOf(duration), 'durationSeconds')
  assert.equal(wireType(duration), 'duration_s')
  assert.equal(descriptorLabel(duration), '时长（秒）')
  assert.equal(descriptorLabel({ ...duration, label: 'Duration' }), 'Duration')
  assert.equal(descriptorLabel(duration, { parameters: [{ name: 'duration', label: 'Legacy duration' }] }), 'Legacy duration')
  assert.equal(descriptorLabel({ name: 'custom' }), 'custom')
  assert.deepEqual(mediaControlDescriptors(model, { quality: 'low' }), [quality, duration, size])
  assert.deepEqual(mediaControlDescriptors(model, { quality: 'high' }), [quality, duration, audio, size])
  assert.deepEqual(mediaControlDescriptors(null, {}), [])
})

test('control options reflect descriptor types, declared ranges, and provider labels', () => {
  assert.deepEqual(descriptorOptions(duration).map(({ value, isDefault }) => [value, isDefault]), [[2, false], [4, true], [6, false], [8, false]])
  const wide = { type: 'integer', name: 'count', min: 4, max: 25, step: 2, defaultValue: 14 }
  assert.deepEqual(descriptorOptions(wide).map(({ value }) => value), [4, 6, 8, 10, 12, 14, 20])
  assert.ok(descriptorOptions({ type: 'integer', name: 'count' }).length > 5)
  assert.deepEqual(descriptorOptions({ type: 'number', name: 'guidance', min: 0.5, defaultValue: 0.8 }), [
    { value: 0.5, label: '0.5', isDefault: false }, { value: 0.8, label: '0.8', isDefault: true },
  ])
  assert.deepEqual(descriptorOptions(audio), [{ value: true, label: '开', isDefault: false }, { value: false, label: '关', isDefault: true }])
  assert.deepEqual(descriptorOptions(quality)[1], { value: 'high', label: 'High', description: 'Better quality', experimental: true, isDefault: false })
  assert.deepEqual(optionValueList(quality), ['low', 'high'])
  assert.deepEqual(optionValueList(audio), [])
  assert.deepEqual(optionValueList(undefined), [])
  assert.deepEqual(descriptorOptions(undefined), [])
  assert.deepEqual(descriptorOptions({ type: 'string', name: 'unused' }), [])
  assert.deepEqual(sizeValues(size), ['1024x1024', '768x1024'])
  assert.equal(descriptorOptions(size)[0].isDefault, true)
  assert.equal(descriptorOptions(size)[1].description, 'Portrait')
  assert.equal(asImageSizeDescriptor(size), size)
  assert.equal(asImageSizeDescriptor(audio), undefined)
})

test('changed model drops unsupported values and checks visible fields and cross-field rules', () => {
  assert.equal(descriptorDefault(model, 'durationSeconds', 99), 4)
  assert.equal(descriptorDefault(model, 'trial', 99), 3)
  assert.equal(descriptorDefault(model, 'nonexistent', 99), 99)
  assert.equal(descriptorDefault({ parameters: [{ type: 'integer', name: 'duration_s' }], defaults: { duration_s: '6' } }, 'durationSeconds', 99), 6)
  assert.equal(effectiveValue(model, duration, { durationSeconds: 6 }), 6)
  assert.equal(effectiveValue(model, duration, { duration_s: 97 }), 4)
  assert.equal(effectiveValue(model, size, {}), undefined)
  assert.deepEqual(buildMediaParameters(model, { durationSeconds: 97, audio: true, oldField: 'discard me' }), {
    duration_s: 4, quality: 'low', private: 'provider-default',
  })
  assert.equal(buildMediaParameters(model, { quality: 'high', audio: true }).generate_audio, true)
  const issues = parameterIssues(model, { quality: 'high', audio: true, durationSeconds: 97 })
  assert.deepEqual(issues.map((issue) => issue.parameter), ['duration_s', 'generate_audio'])
  assert.match(issues[1].message, /High cannot/)
  assert.deepEqual(parameterIssues(model, { audio: true }), [])
  const reconciled = reconcileModelParameters(model, { durationSeconds: 97, quality: 'low', oldField: 'discard me' })
  assert.equal(Object.hasOwn(reconciled, 'durationSeconds'), false)
  assert.equal(reconcileModelParameters(model, { duration_s: 6 }).durationSeconds, 6)
  assert.equal(Object.hasOwn(reconciled, 'oldField'), false)
  assert.deepEqual(reconcileModelParameters(model, reconciled), reconciled)
})

test('custom image size reports only unmet constraints and exposes human-readable limits', () => {
  const constraints = { minWidth: 128, maxWidth: 1024, minHeight: 128, maxHeight: 1024, widthMultipleOf: 32, heightMultipleOf: 32, minPixels: 16_384, maxPixels: 1_048_576, maxAspectRatio: 4 }
  assert.deepEqual(customSizeViolations(undefined, -1, -1, 'size'), [])
  assert.match(customSizeViolations(constraints, NaN, 100, 'size')[0], /有效/)
  assert.deepEqual(customSizeViolations(constraints, 512, 512, 'size'), [])
  assert.ok(customSizeViolations(constraints, 17, 600, 'size').length > 1)
  assert.deepEqual(describeConstraints(undefined), [])
  assert.deepEqual(describeConstraints(constraints), ['宽度 128–1024', '高度 128–1024', '宽为 32 的倍数', '高为 32 的倍数', '总像素 16,384–1,048,576', '宽高比 ≤ 4:1'])
  assert.deepEqual(describeConstraints({ minWidth: 32, maxHeight: 40, minPixels: 100 }), ['宽度 ≥ 32', '高度 ≤ 40', '总像素 ≥ 100'])
  assert.deepEqual(describeConstraints({ maxPixels: 200 }), ['总像素 ≤ 200'])
})
