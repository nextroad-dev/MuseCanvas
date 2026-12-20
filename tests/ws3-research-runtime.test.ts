import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  clearResearchProgress,
  getState,
  setMessageSources,
  setResearchProgress,
} from '@/state/store'
import type { SourceBindingView, SourceSnapshot } from '@/lib/contract'

function makeSnapshot(): SourceSnapshot {
  return {
    id: 'src-1',
    kind: 'web',
    title: '示例来源',
    safeUrl: 'https://example.com',
    canonicalUrl: null,
    domain: 'example.com',
    retrievedAt: 1,
    publishedAt: null,
    providerId: null,
    providerDisplayName: null,
    providerKind: null,
    batchId: 'batch-1',
    runId: 'run-1',
    queryText: '问题',
    snippet: '摘要',
    snippetBasis: 'searchSnippet',
    supportsFacts: true,
    assetId: null,
    assetSha256: null,
    assetName: null,
    locator: null,
    warnings: [],
    duplicateOfSourceId: null,
    republicationOfSourceId: null,
    createdAt: 1,
  }
}

function makeSource(): SourceBindingView {
  return {
    bindingId: 'binding-1',
    localLabel: 'A1',
    labelGroup: 'autoBatch',
    position: 1,
    anchor: null,
    verificationStatus: 'verified',
    snapshot: makeSnapshot(),
  }
}

describe('F2 research runtime store', () => {
  it('setMessageSources stores sources keyed by message id without touching other messages', () => {
    const sources = [makeSource()]
    setMessageSources('msg-1', sources)
    expect(getState().messageSources['msg-1']).toEqual(sources)
    expect(getState().messageSources['msg-2']).toBeUndefined()
  })

  it('clearResearchProgress removes the per-conversation progress card', () => {
    setResearchProgress('conv-1', {
      runId: 'run-1',
      batchId: null,
      stage: 'searching',
      budgetUsed: 1,
      budgetLimit: 4,
      reconfirmRequired: false,
      message: '研究目标',
    })
    expect(getState().researchProgress['conv-1']).not.toBeUndefined()
    clearResearchProgress('conv-1')
    expect(getState().researchProgress['conv-1']).toBeUndefined()
  })
})

describe('F2 chat-pane research execution wiring', () => {
  const chatPane = readFileSync(
    join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'),
    'utf8',
  )

  it('guards against a duplicate concurrent research execution', () => {
    expect(chatPane).toContain('executingRef.current = true')
    expect(chatPane).toContain('executingRef.current = false')
    expect(chatPane).toContain('if (executingRef.current) return')
  })

  it('maps researchProgress and sourcesUpdated events into the store', () => {
    expect(chatPane).toContain("event.type === 'researchProgress'")
    expect(chatPane).toContain("event.type === 'sourcesUpdated'")
    expect(chatPane).toContain('setMessageSources(event.messageId, event.sources)')
  })

  it('runs the research immediately once the confirmed run reaches searching', () => {
    expect(chatPane).toContain('if (run.stage === \'searching\') void executeResearch(runId)')
    // Both the first confirm and the resume-confirm path trigger the same execute flow.
    expect(chatPane.match(/executeResearch\(runId\)/g)?.length).toBeGreaterThanOrEqual(2)
  })

  it('refreshes messages and the card, then clears a matching draft', () => {
    expect(chatPane).toContain('await loadMessages(activeId)')
    expect(chatPane).toContain('refreshResearchCard(runId)')
    expect(chatPane).toContain('draft.text.trim() === detail.run.goal')
  })
})

describe('F2 research progress widget running state', () => {
  const widget = readFileSync(
    join(process.cwd(), 'src', 'features', 'sources', 'research-progress-widget.tsx'),
    'utf8',
  )

  it('accepts a running flag and disables mutating controls while executing', () => {
    expect(widget).toContain('running?: boolean')
    expect(widget).toContain('running = false')
    expect(widget).toContain('disabled={running}')
  })

  it('keeps the cancel task action available while running', () => {
    const cancelMatch = widget.match(/\{onCancel && \([\s\S]*?\)\}/)
    expect(cancelMatch).not.toBeNull()
    expect(cancelMatch?.[0]).not.toContain('disabled=')
    expect(cancelMatch?.[0]).toContain('onCancel(run.id)')
  })
})

describe('F2 command-level fail_with terminal failure event', () => {
  const command = readFileSync(
    join(process.cwd(), 'src-tauri', 'src', 'commands', 'research.rs'),
    'utf8',
  )

  it('emits a Failed ResearchProgress when the pinned service is missing, drifted, or lacks a credential', () => {
    expect(command).toContain('stage: ResearchStage::Failed')
    expect(command).toContain('budget_used: detail.run.budget_used')
    expect(command).toContain('budget_limit: detail.run.budget_limit')
    expect(command).toContain('reconfirm_required: false')
  })

  it('treats find returning Ok(None) as a terminal fail_with, not a propagated Err', () => {
    expect(command).toContain('repo::search::find(&conn, id)?')
    expect(command).toContain('match rec {')
    expect(command).toContain('None => {')
    expect(command).not.toContain('研究绑定的搜索服务已不存在')
    expect(command).toContain(
      '搜索服务配置已变更或已被删除，请重新发起研究。',
    )
  })
})
