import type { Metadata } from 'next'
import { StudioWorkspace } from '@/features/workspace/components/studio-workspace'
import { defaultAgentDefinition } from '@/features/agent-console/lib/default-definition'
import { APP_ROUTES, agentConsoleInspectorRoute } from '@/shared/lib/app-routes'
import { requireStudioSession } from '@/shared/services/studio-session'
import { WORKSPACE_MODE } from '@/shared/lib/workspace-mode'

export const metadata: Metadata = {
  title: 'Agent 操作台',
  description: '多轮 Agent 会话、工具审批流与产物工作台。',
}

export default async function GeneratePage({ searchParams }: { searchParams: Promise<{ panel?: string | string[] }> }) {
  const { panel } = await searchParams
  const returnPath = panel === 'artifacts' || panel === 'tools' ? agentConsoleInspectorRoute(panel) : APP_ROUTES.generate
  await requireStudioSession(returnPath)
  return (
    <StudioWorkspace
      mode={WORKSPACE_MODE}
      initialRoute="generate"
      defaultAgentDefinition={defaultAgentDefinition()}
    />
  )
}
