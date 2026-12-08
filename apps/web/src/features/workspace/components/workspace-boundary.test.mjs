import assert from 'node:assert/strict'
import test from 'node:test'
import * as routes from '../../../shared/lib/app-routes.ts'
import { componentHarness, nodes } from '../../../shared/components/ui/isolated-ui-fixes-test-harness.mjs'

const { APP_ROUTES, isOnGenerate, loginHref } = routes

const layoutUrl = new URL('../../../app/(workspace)/(studio)/layout.tsx', import.meta.url)

const studioRoot = new URL('../../../app/(workspace)/(studio)/', import.meta.url)
const studioSessionUrl = new URL('../../../shared/services/studio-session.ts', import.meta.url)

function studioMocks(mode, getSessionUser) {
  const redirect = (location) => { throw new Error(`REDIRECT:${location}`) }
  const redirectMock = { redirect, notFound: () => { throw new Error('NOT_FOUND') } }
  const session = (name) => componentHarness(studioSessionUrl, name, {
    react: { cache: (fn) => fn },
    'next/navigation': redirectMock,
    '@/shared/lib/app-routes': routes,
    '@/shared/lib/workspace-mode': { WORKSPACE_MODE: mode },
    './server-api': { getSessionUser },
  })
  return {
    '@/shared/lib/workspace-mode': { WORKSPACE_MODE: mode },
    '@/shared/services/studio-session': {
      requireStudioSession: (target) => session('requireStudioSession').render(target),
      getStudioSessionUser: () => session('getStudioSessionUser').render(),
    },
    '@/shared/lib/app-routes': routes,
    '@/features/workspace/components/workspace-shell': { WorkspaceShell: 'WorkspaceShell' },
    '@/features/workspace/components/studio-workspace': { StudioWorkspace: 'StudioWorkspace' },
    '@/features/library/components/library-view': { LibraryView: 'LibraryView' },
    '@/features/agent-console/lib/default-definition': { defaultAgentDefinition: () => null },
    '@musecanvas/contracts': { isUuid: (value) => /^[a-f0-9-]{36}$/.test(value) },
    'next/navigation': redirectMock,
  }
}

function layoutHarness(mode, getSessionUser) {
  return componentHarness(layoutUrl, 'default', studioMocks(mode, getSessionUser))
}

function shellHarness(pathname = APP_ROUTES.library, router = { push() {}, replace() {}, refresh() {} }) {
  return componentHarness(new URL('./workspace-shell.tsx', import.meta.url), 'WorkspaceShell', {
    'next/navigation': {
      usePathname: () => pathname,
      useRouter: () => router,
    },
    '@/shared/components/shells': { AppShell: 'AppShell' },
    '@/shared/hooks/useAuth': {
      useAuth: () => ({ logout: async () => ({ loggedOut: true }) }),
    },
    '@/shared/lib/app-routes': { APP_ROUTES, isOnGenerate },
  })
}

test('explicit mock studio does not read or fabricate an authenticated session', async () => {
  const harness = layoutHarness('mock', () => assert.fail('mock preview must not query authentication'))
  const rendered = await harness.render({ children: 'studio-content' })
  assert.equal(rendered.props.mode, 'mock')
  assert.equal(rendered.props.user, null)
  assert.equal(rendered.props.children, 'studio-content')
})

test('live studio pages send anonymous users to login with the validated return route', async () => {
  const id = '123e4567-e89b-12d3-a456-426614174000'
  const cases = [
    ['generate/page.tsx', { searchParams: Promise.resolve({ panel: 'tools' }) }, '/generate?panel=tools'],
    ['library/page.tsx', { searchParams: Promise.resolve({ asset: id, ignored: 'untrusted' }) }, `/library?asset=${id}`],
    ['library/page.tsx', { searchParams: Promise.resolve({ asset: 'invalid' }) }, '/library'],
    ['agent/sessions/[id]/page.tsx', { params: Promise.resolve({ id: id.toUpperCase() }) }, `/agent/sessions/${id}`],
  ]
  for (const [relative, props, route] of cases) {
    const url = new URL(relative, studioRoot)
    const live = componentHarness(url, 'default', studioMocks('live', async () => null))
    await assert.rejects(() => live.render(props), (error) => error.message === `REDIRECT:${loginHref(route)}`)
    const mock = componentHarness(url, 'default', studioMocks('mock', () => assert.fail('mock must not authenticate')))
    assert.equal((await mock.render(props)).props.mode, 'mock')
  }

  const user = { id: 'real-session-user', email: 'artist@example.invalid', role: 'user', status: 'active' }
  const rendered = await layoutHarness('live', async () => user).render({ children: null })
  assert.equal(rendered.props.mode, 'live')
  assert.equal(rendered.props.user, user)
})

test('live studio propagates upstream failures instead of silently falling back to mock', async () => {
  const unavailable = new Error('UPSTREAM_UNAVAILABLE')
  await assert.rejects(layoutHarness('live', async () => { throw unavailable }).render({ children: null }), (error) => error === unavailable)
})

test('WorkspaceShell wraps /generate in fullBleed AppShell with sidebarSlot support and mounts WorkspaceJobObserver', () => {
  const adminUser = {
    id: 'admin-1',
    email: 'admin@example.invalid',
    role: 'admin',
    status: 'active',
    createdAt: '2026-01-01T00:00:00.000Z',
  }
  const regularUser = { ...adminUser, id: 'user-1', role: 'user' }

  for (const pathname of [APP_ROUTES.generate, '/agent/sessions/session-1']) {
    const harness = shellHarness(pathname)
    for (const scenario of [
      { mode: 'live', user: adminUser },
      { mode: 'live', user: regularUser },
      { mode: 'mock', user: null },
    ]) {
      const rendered = harness.render({ ...scenario, children: 'studio-content' })
      assert.equal(nodes(rendered, (node) => node.type === 'WorkspaceJobObserver').length, 1)

      const providers = nodes(rendered, (node) => node.type === 'WorkspaceShellProvider')
      assert.equal(providers.length, 1)
      assert.equal(providers[0].props.value.mode, scenario.mode)
      assert.equal(providers[0].props.value.user, scenario.user)
      assert.equal(providers[0].props.value.loggingOut, false)
      assert.equal(providers[0].props.value.logoutError, null)
      assert.equal(typeof providers[0].props.value.onLogout, 'function')
      assert.equal(typeof providers[0].props.value.onDismissLogoutError, 'function')
      assert.equal(typeof providers[0].props.value.setSidebarSlot, 'function')
      assert.equal(typeof providers[0].props.value.setHeaderSlot, 'function')

      const shells = nodes(rendered, (node) => node.type === 'AppShell')
      assert.equal(shells.length, 1)
      assert.equal(shells[0].props.mode, scenario.mode)
      assert.equal(shells[0].props.user, scenario.user)
      assert.equal(shells[0].props.fullBleed, true)
      assert.equal(shells[0].props.headerTitle, '创作台')
      assert.equal(shells[0].props.children, 'studio-content')
    }
  }
})

test('WorkspaceShell wraps /library and non-generate routes in boxed AppShell matching /account chrome', () => {
  const user = {
    id: 'user-1',
    email: 'artist@example.invalid',
    role: 'user',
    status: 'active',
    createdAt: '2026-01-01T00:00:00.000Z',
  }

  for (const config of [
    { pathname: APP_ROUTES.library, fullBleed: undefined, expectedTitle: '作品图库' },
    { pathname: APP_ROUTES.account, fullBleed: undefined, expectedTitle: undefined },
    { pathname: APP_ROUTES.generate, fullBleed: false, expectedTitle: '创作台' },
  ]) {
    const harness = shellHarness(config.pathname)
    const rendered = harness.render({ mode: 'live', user, fullBleed: config.fullBleed, children: 'workspace-content' })
    assert.equal(nodes(rendered, (node) => node.type === 'WorkspaceJobObserver').length, 1)

    const providers = nodes(rendered, (node) => node.type === 'WorkspaceShellProvider')
    assert.equal(providers.length, 1)
    assert.equal(providers[0].props.value.mode, 'live')
    assert.equal(providers[0].props.value.user, user)

    const shells = nodes(rendered, (node) => node.type === 'AppShell')
    assert.equal(shells.length, 1)
    assert.equal(shells[0].props.fullBleed, false)
    assert.equal(shells[0].props.headerTitle, config.expectedTitle)
    assert.equal(shells[0].props.children, 'workspace-content')
  }
})
