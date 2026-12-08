import type { ReactNode } from 'react'

import { WorkspaceShell } from '@/features/workspace/components/workspace-shell'
import { WORKSPACE_MODE } from '@/shared/lib/workspace-mode'
import { getStudioSessionUser } from '@/shared/services/studio-session'

export const dynamic = 'force-dynamic'

/** Shared chrome; the leaf page performs the redirect with its own return route. */
export default async function StudioLayout({ children }: { children: ReactNode }) {
  const user = await getStudioSessionUser()
  return <WorkspaceShell mode={WORKSPACE_MODE} user={user}>{children}</WorkspaceShell>
}
