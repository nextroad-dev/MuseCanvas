import assert from 'node:assert/strict';
import test from 'node:test';
import { hkdfSync } from 'node:crypto';
import * as config from './index.ts';

const fixtureKey = Buffer.from(Array.from({ length: 32 }, (_, index) => 255 - index));

test('bootstrap reports supported modes, URLs and the key id without exposing the key', (t) => {
  const previous = { ...process.env };
  t.after(() => {
    for (const key of ['DATABASE_URL', 'REDIS_URL', 'NODE_ENV', 'APP_MASTER_KEY']) {
      if (previous[key] === undefined) delete process.env[key];
      else process.env[key] = previous[key];
    }
  });
  process.env.DATABASE_URL = ' postgres://db.example/test ';
  process.env.REDIS_URL = ' redis://cache.example ';
  process.env.APP_MASTER_KEY = fixtureKey.toString('hex');
  delete process.env.NODE_ENV;
  assert.deepEqual(config.assertBootstrapConfig(), {
    databaseUrl: 'postgres://db.example/test',
    redisUrl: 'redis://cache.example',
    nodeEnv: 'development',
    keyId: config.CURRENT_KEY_ID,
  });
  for (const mode of ['test', 'production']) {
    process.env.NODE_ENV = ` ${mode} `;
    assert.equal(config.getNodeEnv(), mode);
  }
  process.env.NODE_ENV = 'staging';
  assert.throws(config.getNodeEnv, /BOOTSTRAP_CONFIG_INVALID.*NODE_ENV/);
  delete process.env.DATABASE_URL;
  assert.throws(config.assertBootstrapConfig, /BOOTSTRAP_CONFIG_INVALID.*DATABASE_URL is required/);
  process.env.DATABASE_URL = 'database-config';
  assert.throws(config.getDatabaseUrl, /BOOTSTRAP_CONFIG_INVALID.*DATABASE_URL must be a valid URL/);
});

test('purpose derivation is stable across the accepted key encodings and fails safely', (t) => {
  const previous = process.env.APP_MASTER_KEY;
  t.after(() => {
    if (previous === undefined) delete process.env.APP_MASTER_KEY;
    else process.env.APP_MASTER_KEY = previous;
  });
  const expected = Buffer.from(hkdfSync(
    'sha256', fixtureKey, 'musecanvas/key-derivation/app-v1', 'musecanvas/app-v1/session-hmac', 32,
  ));
  for (const encoding of ['hex', 'base64', 'base64url']) {
    process.env.APP_MASTER_KEY = fixtureKey.toString(encoding);
    assert.deepEqual(config.derivePurposeKey('session-hmac', null), expected);
  }
  const derived = config.ENCRYPTION_PURPOSES.map(purpose => config.derivePurposeKey(purpose).toString('hex'));
  assert.equal(new Set(derived).size, config.ENCRYPTION_PURPOSES.length);
  assert.throws(() => config.derivePurposeKey('session-hmac', 'retired'), /UNSUPPORTED_KEY_ID/);
  assert.throws(() => config.derivePurposeKey('fixture-invalid'), /UNSUPPORTED_CRYPTO_PURPOSE/);

  const invalidKey = 'not-a-real-secret';
  process.env.APP_MASTER_KEY = invalidKey;
  assert.throws(() => config.derivePurposeKey('session-hmac'), error =>
    error instanceof Error && error.message.includes('BOOTSTRAP_CONFIG_INVALID') && !error.message.includes(invalidKey),
  );
  delete process.env.APP_MASTER_KEY;
  assert.throws(() => config.derivePurposeKey('session-hmac'), /APP_MASTER_KEY is required/);
});
