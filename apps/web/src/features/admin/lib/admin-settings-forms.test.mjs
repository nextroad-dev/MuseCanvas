import test from 'node:test'
import { RUNTIME_SETTINGS_DEFAULTS } from '@musecanvas/contracts'
import assert from 'node:assert/strict'

import {
  MB, RUNTIME_FIELD_META, bytesToMbText, formatBytesHint, hasFieldErrors,
  mbTextToBytes, msToSecondsText, readInt, readNumber, runtimeDraftDefaults,
  runtimeDraftFromDto, runtimeDraftToInput, runtimeRangeLabel,
  secondsTextToMs, trimOrUndefined, validateRuntimeForm, validateSiteForm,
  validateSmtpForm, validateStorageForm,
} from './admin-settings-forms.ts'

test('admin numeric fields distinguish unset and invalid numbers from zero', () => {
  assert.equal(trimOrUndefined('  '), undefined)
  assert.equal(trimOrUndefined(' example '), 'example')
  assert.equal(readInt(' 0 '), 0)
  for (const value of ['', '1.1', 'Infinity', '9007199254740992']) assert.equal(readInt(value), null)
  assert.equal(readNumber('1.25'), 1.25)
  for (const value of ['', 'NaN', 'Infinity']) assert.equal(readNumber(value), null)
  assert.equal(hasFieldErrors({ name: undefined, port: '' }), false)
  assert.equal(hasFieldErrors({ port: 'invalid' }), true)
})

test('unit conversion preserves decimal MB and seconds and rejects unusable input', () => {
  assert.equal(bytesToMbText(MB), '1')
  assert.equal(bytesToMbText(1.234 * MB), '1.23')
  assert.equal(bytesToMbText(null), '')
  assert.equal(bytesToMbText(Infinity), '')
  assert.equal(mbTextToBytes('1.5'), 1.5 * MB)
  assert.equal(mbTextToBytes('n/a'), null)
  assert.equal(formatBytesHint(MB), '1 MB')
  assert.equal(formatBytesHint(1.5 * MB), '1.5 MB')
  assert.equal(msToSecondsText(1000), '1')
  assert.equal(msToSecondsText(1234), '1.23')
  assert.equal(msToSecondsText(undefined), '')
  assert.equal(msToSecondsText(NaN), '')
  assert.equal(secondsTextToMs('1.2345'), 1235)
  assert.equal(secondsTextToMs('n/a'), null)
})

test('site origin accepts HTTPS and local HTTP but not URL credentials, routes, or query strings', () => {
  for (const siteUrl of ['', ' https://example.test:8443/ ', 'http://localhost:3000', 'http://127.0.0.1:3000']) {
    assert.deepEqual(validateSiteForm({ siteName: ' Muse ', siteUrl }), {})
  }
  assert.match(validateSiteForm({ siteName: '', siteUrl: '' }).siteName, /不能为空/)
  assert.match(validateSiteForm({ siteName: 'a'.repeat(121), siteUrl: '' }).siteName, /120/)
  const invalid = [
    ['not a URL', /合法的 URL/], ['http://example.test', /HTTPS/],
    ['https://user@example.test', /认证/], ['https://example.test/?debug=1', /查询/],
    ['https://example.test/#fragment', /锚点/], ['https://example.test/admin', /路径/],
  ]
  for (const [siteUrl, expected] of invalid) assert.match(validateSiteForm({ siteName: 'Muse', siteUrl }).siteUrl, expected)
})

test('SMTP validates dependent host/port fields and bounds controlled values', () => {
  const blank = { host: '', port: '', tlsMode: 'starttls', username: '', password: '', fromAddress: '', fromName: '' }
  assert.deepEqual(validateSmtpForm(blank), {})
  assert.deepEqual(validateSmtpForm({ ...blank, host: 'mail.example.test', port: '587', fromAddress: 'noreply@example.test' }), {})
  assert.match(validateSmtpForm({ ...blank, host: 'mail.example.test' }).port, /同时/)
  for (const port of ['0', '65536', '3.5']) assert.match(validateSmtpForm({ ...blank, port }).port, /65535/)
  const errors = validateSmtpForm({ ...blank, host: 'x'.repeat(254), username: 'x'.repeat(255), password: 'x'.repeat(2001), fromAddress: 'not-email', fromName: 'x'.repeat(121) })
  assert.deepEqual(Object.keys(errors).sort(), ['fromAddress', 'fromName', 'host', 'password', 'port', 'username'])
})

test('storage settings validate local and S3 drivers against independent constraints', () => {
  const config = { localRoot: '', endpoint: '', publicEndpoint: '', region: '', bucket: '', accessKeyId: '', secretAccessKey: '', signedUrlTtlSeconds: '' }
  const local = { ...config, driver: 'local' }
  assert.deepEqual(validateStorageForm({ ...local, localRoot: '/var/muse' }), {})
  for (const [localRoot, expected] of [['', /必须填写/], ['/a/../b', /\.\./], ['var/muse', /绝对路径/], ['/'.repeat(513), /512/]]) {
    assert.match(validateStorageForm({ ...local, localRoot }).localRoot, expected)
  }
  const s3 = { ...config, driver: 's3' }
  assert.deepEqual(validateStorageForm({ ...s3, endpoint: 'http://s3.example.test:9000', publicEndpoint: 'https://cdn.example.test', region: 'us-east-1', bucket: 'media.test-1', signedUrlTtlSeconds: '3600' }), {})
  const errorCases = [
    ['endpoint', 'https://' + 'a'.repeat(500), /过长/], ['endpoint', 'malformed', /合法的 URL/],
    ['endpoint', 'file:///tmp', /HTTP/], ['publicEndpoint', 'https://user@example.test?x=1', /认证/],
    ['region', 'EU west', /小写/], ['bucket', '-invalid', /存储桶/],
    ['accessKeyId', 'a'.repeat(257), /256/], ['secretAccessKey', 'a'.repeat(2001), /2000/],
    ['signedUrlTtlSeconds', 'n/a', /3600/], ['signedUrlTtlSeconds', '59', /60/], ['signedUrlTtlSeconds', '3601', /3600/],
  ]
  for (const [field, value, expected] of errorCases) assert.match(validateStorageForm({ ...s3, [field]: value })[field], expected)
})

test('runtime defaults are valid and configurable limits round trip in wire units', () => {
  const defaults = runtimeDraftDefaults()
  assert.deepEqual(validateRuntimeForm(defaults), {})
  assert.deepEqual(runtimeDraftToInput(defaults), RUNTIME_SETTINGS_DEFAULTS)
  const dto = {
    uploadTtlSeconds: 900, signedUrlTtlSeconds: 120, maxImageBytes: 1,
    maxTotalBytes: 2.5 * MB + 1, maxInputs: 3, providerTimeoutMs: 2251,
    maxOutputBytes: 100_000_000, jobLeaseMs: 5001,
  }
  assert.deepEqual(runtimeDraftToInput(runtimeDraftFromDto(dto)), dto)
  const invalid = { ...defaults, uploadTtlSeconds: '', signedUrlTtlSeconds: '3.5', maxImageBytes: '5', maxTotalBytes: '4', maxInputs: '99', providerTimeoutMs: '0.1', maxOutputBytes: '1234' }
  const errors = validateRuntimeForm(invalid)
  assert.match(errors.uploadTtlSeconds, /不能为空/)
  assert.match(errors.signedUrlTtlSeconds, /有效数字/)
  assert.match(errors.maxTotalBytes, /总大小/)
  for (const field of ['maxInputs', 'providerTimeoutMs', 'maxOutputBytes']) {
    assert.ok(errors[field].includes(runtimeRangeLabel(RUNTIME_FIELD_META.find((meta) => meta.key === field))))
  }
  assert.match(validateRuntimeForm({ ...defaults, uploadTtlSeconds: '1' }).uploadTtlSeconds, /300 - 604800 秒/)
  assert.equal(Object.hasOwn(runtimeDraftToInput(invalid), 'uploadTtlSeconds'), false)
})
