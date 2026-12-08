import assert from 'node:assert/strict'
import test from 'node:test'
import {
  BOOTSTRAP_CONFIG_INVALID, CURRENT_KEY_ID, DECRYPTION_FAILED, ENCRYPTION_FAILED,
  decryptApiKey, decryptForPurpose, encryptApiKey, encryptForPurpose, fingerprintApiKey, hmacForPurpose,
} from './crypto'

const MASTER_KEY = '0123456789abcdef'.repeat(4)
const value = 'synthetic-provider-token'

function withEnvironment(values: Record<string, string | undefined>, fn: () => void): void {
  const old = Object.entries(values).map(([key, next]) => {
    const previous = process.env[key]
    if (next === undefined) delete process.env[key]
    else process.env[key] = next
    return [key, previous] as const
  })
  try { fn() } finally {
    for (const [key, previous] of old) {
      if (previous === undefined) delete process.env[key]
      else process.env[key] = previous
    }
  }
}

test('provider encryption uses a fresh nonce, while purpose-bound fingerprints stay stable', () => {
  withEnvironment({ APP_MASTER_KEY: MASTER_KEY, PROVIDER_CREDENTIALS_ENCRYPTION_KEY: undefined }, () => {
    const one = encryptApiKey(value)
    const two = encryptForPurpose(value, 'provider-credentials', CURRENT_KEY_ID)
    assert.notEqual(one, two.ciphertext)
    assert.equal(decryptApiKey(one), value)
    assert.equal(decryptApiKey(two.ciphertext, CURRENT_KEY_ID), value)
    assert.equal(fingerprintApiKey(value), two.fingerprint)
    assert.match(two.fingerprint, /^[0-9a-f]{8}$/)
    assert.notEqual(hmacForPurpose(value, 'provider-credentials'), hmacForPurpose(value, 'invitation-codes'))
  })
})

test('malformed encrypted envelopes fail with the public code, not their input or cause', () => {
  withEnvironment({ APP_MASTER_KEY: MASTER_KEY, PROVIDER_CREDENTIALS_ENCRYPTION_KEY: undefined }, () => {
    for (const malformed of [undefined, 'missing-parts', 'AA.AA.AA', '?.AA.AA']) {
      assert.throws(() => decryptForPurpose(malformed as string, 'provider-credentials'), { message: DECRYPTION_FAILED })
    }
    assert.throws(() => decryptApiKey('not-an-envelope'), { message: DECRYPTION_FAILED })
    assert.throws(() => encryptForPurpose(0 as unknown as string, 'provider-credentials'), { message: ENCRYPTION_FAILED })
    assert.throws(() => hmacForPurpose(0 as unknown as string, 'provider-credentials'), { message: ENCRYPTION_FAILED })
  })
})

test('a missing or malformed master key fails before considering the legacy credential key', () => {
  for (const APP_MASTER_KEY of [undefined, 'not-a-valid-master-key']) {
    withEnvironment({ APP_MASTER_KEY, PROVIDER_CREDENTIALS_ENCRYPTION_KEY: 'synthetic-legacy-key' }, () => {
      assert.throws(() => decryptApiKey('invalid-envelope', 'legacy'),
        (error: unknown) => error instanceof Error && error.message.startsWith(BOOTSTRAP_CONFIG_INVALID))
    })
  }
})
