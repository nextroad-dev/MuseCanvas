import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createTestQueryClient, registeredQuery, renderQueryHooks } from '../../../test-support/react-query-harness.mjs'
import { ApiError } from '../services/api.ts'
import { clientApi } from '../services/client-api.ts'
import { queryKeys } from './query-keys.ts'
import { useAccount, useLinkedOAuthIdentities } from './useAccount.ts'
import { oauthLinkUrl, oauthLoginUrl, useAuth, useOAuthProviders } from './useAuth.ts'
import { useCurrentActorId, useSession } from './useSession.ts'

const user = { id: 'actor', email: 'actor@example.invalid' }
const oauth = [...queryKeys.account, 'oauth']
const providers = [...queryKeys.session, 'oauth-providers']

test('account and linked identity data are not requested before login', async (t) => {
  const client = createTestQueryClient(t)
  const account = t.mock.method(clientApi.account, 'get', async () => ({ user, locale: 'zh' }))
  const identity = t.mock.method(clientApi.account, 'getOAuthIdentities', async () => [{ provider: 'github' }])
  const render = () => renderQueryHooks(client, () => ({
    account: useAccount(), identities: useLinkedOAuthIdentities(), session: useSession(), actor: useCurrentActorId(),
  }))
  assert.equal(render().actor, '')
  assert.equal(registeredQuery(client, queryKeys.account).options.enabled, false)
  assert.equal(registeredQuery(client, oauth).options.enabled, false)
  assert.equal(account.mock.callCount(), 0)
  assert.equal(identity.mock.callCount(), 0)
  client.setQueryData(queryKeys.session, { user })
  assert.equal(render().actor, user.id)
  assert.equal(registeredQuery(client, queryKeys.account).options.enabled, true)
  assert.equal(registeredQuery(client, oauth).options.enabled, true)
  assert.deepEqual(await registeredQuery(client, queryKeys.account).fetch(), { user, locale: 'zh' })
  assert.deepEqual(await registeredQuery(client, oauth).fetch(), [{ provider: 'github' }])
})

test('session returns null on authorization errors but exposes network and service failures', async (t) => {
  const client = createTestQueryClient(t)
  const failures = [
    new ApiError(401, 'HTTP_401', 'expired'), new ApiError(403, 'UNAUTHORIZED', 'signed out'),
    new ApiError(0, 'NETWORK_ERROR', 'offline'), new ApiError(500, 'INTERNAL_ERROR', 'down'),
  ]
  t.mock.method(clientApi.session, 'get', async () => { throw failures.shift() })
  renderQueryHooks(client, useSession)
  const query = registeredQuery(client, queryKeys.session)
  assert.equal(query.options.retry(0, failures[0]), false)
  assert.equal(query.options.retry(0, failures[2]), true)
  assert.equal(query.options.retry(2, failures[2]), false)
  const fetchOnce = () => query.fetch({ ...query.options, retry: false })
  assert.equal(await fetchOnce(), null)
  assert.equal(await fetchOnce(), null)
  await assert.rejects(fetchOnce(), /offline/)
  await assert.rejects(fetchOnce(), /down/)
})

test('OTP verifies into the real session cache and logout removes actor-scoped data', async (t) => {
  const client = createTestQueryClient(t)
  const otp = t.mock.method(clientApi.auth, 'requestOtp', async () => ({ accepted: true }))
  const verify = t.mock.method(clientApi.auth, 'verifyOtp', async () => ({ user }))
  const logout = t.mock.method(clientApi.auth, 'logout', async () => ({ loggedOut: true }))
  client.setQueryData(queryKeys.models, [{ id: 'm1' }])
  client.setQueryData(queryKeys.agent.sessions(user.id), [{ id: 's1' }])
  const auth = renderQueryHooks(client, useAuth)
  assert.equal(auth.isAuthenticating, false)
  await auth.requestOtp(user.email)
  await auth.requestOtp(user.email, 'invitation')
  assert.deepEqual(otp.mock.calls.map((call) => call.arguments), [[user.email, undefined], [user.email, 'invitation']])
  assert.deepEqual(await auth.verifyOtp(user.email, '123456'), { user })
  assert.deepEqual(verify.mock.calls[0].arguments, [user.email, '123456'])
  assert.deepEqual(client.getQueryData(queryKeys.session), { user })
  assert.equal(client.getQueryState(queryKeys.models).isInvalidated, true)
  assert.deepEqual(await auth.logout(), { loggedOut: true })
  assert.equal(logout.mock.callCount(), 1)
  assert.equal(client.getQueryData(queryKeys.session), undefined)
  assert.equal(client.getQueryData(queryKeys.agent.sessions(user.id)), undefined)
})

test('OAuth provider discovery has its own cache and login differs from account linking', async (t) => {
  const client = createTestQueryClient(t)
  const list = t.mock.method(clientApi.auth, 'getOAuthProviders', async () => [{ id: 'github' }])
  const login = t.mock.method(clientApi.auth, 'oauthStartUrl', (provider) => `/login/${provider}`)
  const link = t.mock.method(clientApi.account, 'oauthLinkUrl', (provider) => `/account/${provider}`)
  renderQueryHooks(client, useOAuthProviders)
  const query = registeredQuery(client, providers)
  assert.equal(query.options.staleTime, 300_000)
  assert.deepEqual(await query.fetch(), [{ id: 'github' }])
  assert.equal(list.mock.callCount(), 1)
  assert.equal(oauthLoginUrl('github'), '/login/github')
  assert.equal(oauthLinkUrl('google'), '/account/google')
  assert.deepEqual(login.mock.calls[0].arguments, ['github'])
  assert.deepEqual(link.mock.calls[0].arguments, ['google'])
})
