import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { test } from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import * as hooks from './useAdmin.ts'
import { queryKeys } from './query-keys.ts'
import { clientApi } from '../services/client-api.ts'

// Use the same module export condition as the production hook's TS imports.
const { QueryClient, QueryClientProvider } = createRequire(import.meta.url)('@tanstack/react-query')
const { admin, setup } = queryKeys

function bind(t, useHook, { seed = [] } = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })
  t.after(() => client.clear())
  for (const key of seed) client.setQueryData(key, { cached: true })
  let returned
  function Probe() { returned = useHook(); return null }
  renderToStaticMarkup(createElement(QueryClientProvider, { client }, createElement(Probe)))
  return { client, returned }
}

const users = { search: 'Muse', offset: 20 }
const jobs = { status: 'running', limit: 20 }
const queries = [
  ['useAdminDashboard', 'getDashboard', admin.dashboard, undefined, 30_000],
  ['useAdminRegistration', 'getRegistration', admin.registration, undefined, 30_000],
  ['useAdminUsers', 'listUsers', admin.users(users), users],
  ['useAdminInvitations', 'listInvitations', admin.invitations],
  ['useAdminJobs', 'listJobs', admin.jobs(jobs), jobs],
  ['useAdminModels', 'listModels', admin.models],
  ['useAdminModelPresets', 'listModelPresets', admin.modelPresets, undefined, 60_000],
  ['useAdminMediaModelDefaults', 'getMediaModelDefaults', admin.mediaModelDefaults],
  ['useAdminProviderCredentials', 'listProviderCredentials', admin.providerCredentials],
  ['useAdminProviderTemplates', 'listProviderTemplates', admin.providerTemplates, undefined, 60_000],
  ['useAdminPlugins', 'listPlugins', admin.plugins],
  ['useAdminPluginDocs', 'getPluginDocs', admin.pluginDocs('p1'), 'p1', 60_000],
  ['useAdminOAuthProviders', 'listOAuthProviders', admin.oauthProviders],
  ['useAdminPromptTemplates', 'getActivePromptTemplates', admin.promptTemplates],
  ['useAdminPromptTemplateSets', 'listPromptTemplateSets', admin.promptTemplateSets],
  ['useAdminPromptTemplateSet', 'getPromptTemplateSet', admin.promptTemplateSet('t1'), 't1'],
  ['useAdminPromptOptimizationSettings', 'getPromptOptimizationSettings', admin.promptOptimizationSettings],
  ['useAdminSetupConfig', 'getConfig', setup.config],
  ['useAdminSetupDatabase', 'getDatabase', setup.database],
]
for (const [hook, method, key, argument, staleTime] of queries) {
  test(`${hook} scopes and fetches its own query`, async (t) => {
    const service = key[0] === 'setup' ? clientApi.setup : clientApi.admin
    const result = { from: method }
    const api = t.mock.method(service, method, async () => result)
    const { client, returned } = bind(t, () => argument === undefined ? hooks[hook]() : hooks[hook](argument))
    const query = client.getQueryCache().find({ queryKey: key })
    assert.ok(query)
    assert.equal(returned.status, 'pending')
    if (staleTime !== undefined) assert.equal(query.options.staleTime, staleTime)
    assert.deepEqual(await query.fetch(), result)
    assert.deepEqual(api.mock.calls.map((call) => call.arguments), [argument === undefined ? [] : [argument]])
  })
}

test('admin detail queries stay idle until a record is selected', (t) => {
  const { client } = bind(t, () => ({ plugin: hooks.useAdminPluginDocs(null), prompt: hooks.useAdminPromptTemplateSet(undefined) }))
  for (const key of [admin.pluginDocs(''), admin.promptTemplateSet('')]) {
    assert.equal(client.getQueryCache().find({ queryKey: key }).options.enabled, false)
  }
})

const modelScopes = [admin.models, admin.mediaModelDefaults, admin.promptOptimizationSettings, queryKeys.models]
const pluginScopes = [admin.plugins, admin.providerTemplates, admin.modelPresets]
const promptScopes = [admin.promptTemplates, admin.promptTemplateSets]
const userScopes = [admin.users(users), admin.users(), admin.dashboard]
const file = new File(['demo'], 'test.zip')
const signal = new AbortController().signal
const sample = { name: 'demo' }
const mutations = [
  ['useSetAdminRegistration', 'setRegistration', true, [true], [admin.registration], admin.registration],
  ['useSetAdminUserStatus', 'setUserStatus', { id: 'u1', status: 'disabled' }, ['u1', 'disabled'], userScopes],
  ['useDeleteAdminUser', 'deleteUser', 'u1', ['u1'], userScopes],
  ['useCreateAdminInvitation', 'createInvitation', undefined, [], [admin.invitations]],
  ['useRevokeAdminInvitation', 'revokeInvitation', 'i1', ['i1'], [admin.invitations]],
  ['useCreateAdminModel', 'createModel', sample, [sample], modelScopes],
  ['useUpdateAdminModel', 'updateModel', { id: 'm1', input: sample }, ['m1', sample], modelScopes],
  ['useDeleteAdminModel', 'deleteModel', 'm1', ['m1'], modelScopes],
  ['useUpdateAdminMediaModelDefaults', 'updateMediaModelDefaults', sample, [sample], [admin.mediaModelDefaults, admin.models, queryKeys.models], admin.mediaModelDefaults],
  ['useCreateProviderCredential', 'createProviderCredential', sample, [sample], [admin.providerCredentials]],
  ['useUpdateProviderCredential', 'updateProviderCredential', { id: 'c1', input: sample }, ['c1', sample], [admin.providerCredentials, admin.models]],
  ['useDeleteProviderCredential', 'deleteProviderCredential', 'c1', ['c1'], [admin.providerCredentials, admin.models]],
  ['useTestProviderCredential', 'testProviderCredential', 'c1', ['c1'], [admin.providerCredentials]],
  ['useValidateAdminPlugin', 'validatePluginPackage', { file, signal }, [file, signal], []],
  ['useUploadAdminPlugin', 'uploadPluginPackage', { file, signal }, [file, signal], pluginScopes],
  ['useSetAdminPluginStatus', 'setPluginStatus', { id: 'p1', status: 'disabled' }, ['p1', 'disabled'], [...pluginScopes, admin.models, queryKeys.models]],
  ['useDeleteAdminPlugin', 'deletePlugin', 'p1', ['p1'], [...pluginScopes, admin.models, queryKeys.models], null, admin.pluginDocs('p1')],
  ['useUpdateAdminOAuthProvider', 'updateOAuthProvider', { provider: 'github', input: sample }, ['github', sample], [admin.oauthProviders]],
  ['useActivatePromptTemplateSet', 'activatePromptTemplateSet', 't1', ['t1'], [...promptScopes, admin.promptTemplateSet('t1')]],
  ['useCreatePromptTemplateEntry', 'createPromptTemplateEntry', { setId: 't1', input: sample }, ['t1', sample], [...promptScopes, admin.promptTemplateSet('t1')], admin.promptTemplateSet('t1')],
  ['useUpdatePromptTemplateEntry', 'updatePromptTemplateEntry', { entryId: 'e1', input: sample }, ['e1', sample], [...promptScopes, admin.promptTemplateSet('t1'), admin.promptTemplateSet('t2')], admin.promptTemplateSet('t1')],
  ['useDeletePromptTemplateEntry', 'deletePromptTemplateEntry', 'e1', ['e1'], [...promptScopes, admin.promptTemplateSet('t1')]],
  ['useDeletePromptTemplateSet', 'deletePromptTemplateSet', 't1', ['t1'], promptScopes, null, admin.promptTemplateSet('t1')],
  ['useImportPromptTemplates', 'importPromptTemplates', sample, [sample], [...promptScopes, admin.promptTemplateSet('t1')]],
  ['usePreviewPromptTemplate', 'previewPromptTemplate', sample, [sample], []],
  ['useUpdateAdminPromptOptimizationSettings', 'updatePromptOptimizationSettings', sample, [sample], [admin.promptOptimizationSettings], admin.promptOptimizationSettings],
  ['useUpdateAdminSiteSettings', 'updateSite', sample, [sample], [setup.config]],
  ['useUpdateAdminSmtpSettings', 'updateSmtp', sample, [sample], [setup.config]],
  ['useTestAdminSmtpSettings', 'testSmtp', sample, [sample], [setup.config]],
  ['useTestAdminDatabase', 'testDatabase', undefined, [], [setup.database, setup.config]],
  ['useUpdateAdminRuntimeSettings', 'updateRuntime', sample, [sample], [setup.config]],
]
for (const [hook, method, argument, forwarded, invalidated, updated, removed] of mutations) {
  test(`${hook} forwards its payload and refreshes only affected caches`, async (t) => {
    const service = invalidated[0]?.[0] === 'setup' ? clientApi.setup : clientApi.admin
    const result = { id: 't1', setId: 't1', stamp: method }
    const api = t.mock.method(service, method, async () => result)
    const unrelated = queryKeys.library.detail('other')
    const seed = [unrelated, ...invalidated, ...(removed ? [removed] : [])]
    const { client, returned } = bind(t, hooks[hook], { seed })
    assert.deepEqual(await returned.mutateAsync(argument), result)
    assert.deepEqual(api.mock.calls.map((call) => call.arguments), [forwarded])
    for (const key of invalidated) assert.equal(client.getQueryState(key).isInvalidated, true)
    assert.deepEqual(client.getQueryData(unrelated), { cached: true })
    assert.equal(client.getQueryState(unrelated).isInvalidated, false)
    if (updated) assert.deepEqual(client.getQueryData(updated), result)
    if (removed) assert.equal(client.getQueryState(removed), undefined)
  })
}
