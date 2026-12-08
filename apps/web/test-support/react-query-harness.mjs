import { createRequire } from 'node:module'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'

// tsx loads production TS hooks as CommonJS; use that same TanStack Context.
export const { QueryClient, QueryClientProvider } = createRequire(import.meta.url)('@tanstack/react-query')

export function createTestQueryClient(t) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  t.after(() => client.clear())
  return client
}

// Hooks and TanStack stores are real; only network functions are substituted in tests.
export function renderQueryHooks(client, useHooks) {
  let output
  function Probe() {
    output = useHooks()
    return null
  }
  renderToStaticMarkup(createElement(QueryClientProvider, { client }, createElement(Probe)))
  return output
}

export function registeredQuery(client, queryKey) {
  return client.getQueryCache().find({ queryKey })
}
