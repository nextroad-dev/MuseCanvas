import test from 'node:test'
import assert from 'node:assert/strict'

import {
  defaultPreviewValues, extractTemplateVariables, hasFormErrors, hasStrayTemplateBraces,
  parsePromptImportPayload, readPromptImportFile, sortPromptEntries,
  templateInstructionSummary, templateVariableSummary, unknownTemplateVariables,
  validatePromptEntryForm,
} from './admin-prompt-templates.ts'

test('prompt placeholders are normalized in encounter order and previewed using known values only', () => {
  const prompt = '{{ size }} / {{ count }} / {{size}} / {{ unknown }} / {{   }}'
  assert.deepEqual(extractTemplateVariables(prompt), ['size', 'count', 'unknown'])
  assert.deepEqual(unknownTemplateVariables(prompt), ['unknown'])
  assert.equal(hasStrayTemplateBraces(prompt), false)
  assert.equal(hasStrayTemplateBraces('hello {{size'), true)
  assert.deepEqual(defaultPreviewValues(['size', 'unknown', 'count']), { size: '1024x1024', count: '1' })
  assert.equal(templateVariableSummary(prompt), '{{size}} {{count}} {{unknown}}')
  assert.equal(templateVariableSummary('plain text'), '无变量')
})

test('prompt form rejects invalid byte lengths, unresolved variables, and malformed placeholders', () => {
  const valid = { name: ' Summer ', description: '', instruction: 'Render {{input_prompt}}', sortOrder: '7' }
  assert.deepEqual(validatePromptEntryForm(valid), {})
  assert.deepEqual(validatePromptEntryForm({ ...valid, sortOrder: ' ' }), {})
  for (const [field, value, pattern] of [
    ['name', ' ', /不能为空/], ['name', 'a'.repeat(121), /120/], ['name', 'a\0b', /非法/],
    ['description', 'a'.repeat(1001), /1000/], ['instruction', ' ', /不能为空/],
    ['instruction', 'a\0b', /非法/], ['instruction', '兽'.repeat(43_691), /128KB/],
    ['instruction', 'Render {{nope}}', /nope/], ['instruction', 'Render {{size', /花括号/],
    ['sortOrder', '2.5', /整数/], ['sortOrder', '-1', /整数/], ['sortOrder', '1000001', /整数/],
  ]) {
    const errors = validatePromptEntryForm({ ...valid, [field]: value })
    assert.match(errors[field], pattern)
    assert.equal(hasFormErrors(errors), true)
  }
  assert.equal(hasFormErrors({ name: undefined }), false)
})

test('JSON imports accept array and legacy entries, preserving validated fields', () => {
  assert.deepEqual(parsePromptImportPayload('[{"name":" A ","content":"hello"}]', 'fallback'), {
    parsed: { name: 'fallback', templates: [{ name: 'A', instruction: 'hello' }] },
  })
  assert.deepEqual(parsePromptImportPayload(JSON.stringify({
    name: ' Draft ',
    entries: [{ name: 'B', description: 'desc', instruction: 'world', path: 'examples/B.json', sortOrder: 5 }],
  })), {
    parsed: { name: 'Draft', templates: [{ name: 'B', description: 'desc', instruction: 'world', path: 'examples/B.json', sortOrder: 5 }] },
  })
  for (const [raw, reason] of [
    [' ', /粘贴/], ['{', /解析失败/], ['null', /对象或数组/], ['{}', /缺少 templates/],
    ['[]', /数量/], [JSON.stringify(Array(101).fill({})), /数量/], ['[[]]', /第 1 条模板不是对象/],
    ['[{"content":"text"}]', /缺少 name/], ['[{"name":"obj"}]', /缺少 instruction/],
    ['[{"name":"X","content":"text"},{"name":" X ","instruction":"text"}]', /名称重复/],
  ]) assert.match(parsePromptImportPayload(raw).error, reason)
})

test('prompt file reads enforce workspace upload size and normalize errors', async () => {
  assert.equal(await readPromptImportFile(new File(['[]'], 'draft.json')), '[]')
  await assert.rejects(readPromptImportFile(new File([new Uint8Array(2 * 1024 * 1024 + 1)], 'draft.json')), /超过 2MB/)
  await assert.rejects(readPromptImportFile({ size: 100, text: () => Promise.reject(new Error('unreadable')) }), /无法读取/)
})

test('prompt summaries preserve original entry order and truncate normalized whitespace', () => {
  const entries = [{ name: 'beta', sortOrder: 4 }, { name: 'alpha', sortOrder: 4 }, { name: 'gamma', sortOrder: 1 }]
  assert.deepEqual(sortPromptEntries(entries).map((entry) => entry.name), ['gamma', 'alpha', 'beta'])
  assert.deepEqual(entries.map((entry) => entry.name), ['beta', 'alpha', 'gamma'])
  assert.equal(templateInstructionSummary('  Hello\n\n  world   '), 'Hello world')
  assert.equal(templateInstructionSummary('Hello world', 5), 'Hello…')
})
