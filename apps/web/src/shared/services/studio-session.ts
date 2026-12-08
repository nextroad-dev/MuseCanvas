import { cache } from 'react'
import { redirect } from 'next/navigation'

import { loginHref } from '@/shared/lib/app-routes'
import { WORKSPACE_MODE } from '@/shared/lib/workspace-mode'
import { getSessionUser } from './server-api'

// Request-scoped: layout and page share the same actor lookup, never across requests.
export const getStudioSessionUser = cache(async () =>
  WORKSPACE_MODE === 'live' ? getSessionUser() : null,
)

/** Check each leaf, where its validated return path is available and on every navigation. */
export async function requireStudioSession(returnPath: string): Promise<void> {
  if (WORKSPACE_MODE === 'live' && !(await getStudioSessionUser())) {
    redirect(loginHref(returnPath))
  }
}
