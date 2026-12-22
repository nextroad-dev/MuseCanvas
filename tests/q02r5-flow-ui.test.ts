/**
 * Q02R5 flow UI/API/mock contract tests:
 * D02 compare run get/list/polling & terminal states, D04/D05 scoped evidence & guarded refresh,
 * E02 image capability parity, E04 chart binding mock parity, F03 workflow serialization/validation,
 * F08 persisted project scopes + server-verified delete, F02 real version pair, F07 trimmed keys,
 * B04/B07/A10 frontend wiring/helpers.
 */
import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { createMockApi } from '@/lib/mock-api'
import {
  canCancelCompareRun,
  canSynthesizeCompareRun,
  compareRunStatusText,
  shouldPollCompareRun,
} from '@/features/chat/compare'
import { resolveImpactVersionPair } from '@/features/projects/impact'
import {
  WORKFLOW_TOOL_OPTIONS,
  serializeWorkflowParams,
  serializeWorkflowSteps,
  validateWorkflowDraft,
} from '@/features/projects/workflow'
import type { ParallelCompareRun } from '@/lib/contract'

const ROOT = join(import.meta.dir, '..')
const readRel = (rel: string) => readFileSync(join(ROOT, rel), 'utf8')

function makeRun(overrides: Partial<ParallelCompareRun> = {}): ParallelCompareRun {
  return {
    id: 'cmp-1',
    conversationId: 'conv-1',
    runIds: ['r1', 'r2'],
    budget: 10000,
    reserved: 5500,
    usage: 0,
    status: 'running',
    branches: [
      { runId: 'r1', modelId: 'm-a', status: 'running', content: null, usageTokens: 0, error: null },
      { runId: 'r2', modelId: 'm-b', status: 'running', content: null, usageTokens: 0, error: null },
    ],
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  }
}

describe('Q02R5 D02 compare run API + mock', () => {
  test('api.ts exposes compareRunGet/List and passes conversation/project scope to commands', () => {
    const api = readRel('src/lib/api.ts')
    expect(api).toContain("invoke<ParallelCompareRun>('compare_run_get'")
    expect(api).toContain("invoke<ParallelCompareRun[]>('compare_run_list'")
    expect(api).toContain('conversationId,')
    expect(api).toContain('projectId,')
    expect(api).toContain("'compare_run_synthesize'")
    expect(api).toContain("'compare_run_cancel'")
    const contract = readRel('src/lib/contract.ts')
    expect(contract).toContain("'awaiting_synthesis'")
  })

  test('compare UI helpers handle running/awaiting/failed/completed/cancelled/empty states', () => {
    const running = makeRun()
    expect(shouldPollCompareRun(running)).toBe(true)
    expect(compareRunStatusText(running)).toContain('生成中')
    expect(canSynthesizeCompareRun(running)).toBe(false)
    expect(canCancelCompareRun(running)).toBe(true)

    const awaiting = makeRun({
      status: 'awaiting_synthesis',
      branches: [
        { runId: 'r1', modelId: 'm-a', status: 'done', content: '方案 A', usageTokens: 240, error: null },
        { runId: 'r2', modelId: 'm-b', status: 'failed', content: null, usageTokens: 0, error: '429' },
      ],
    })
    expect(shouldPollCompareRun(awaiting)).toBe(false)
    expect(compareRunStatusText(awaiting)).toContain('可综合')
    expect(canSynthesizeCompareRun(awaiting)).toBe(true)
    expect(canCancelCompareRun(awaiting)).toBe(true)

    const failed = makeRun({ status: 'failed', reserved: 0 })
    expect(compareRunStatusText(failed)).toContain('失败')
    expect(canSynthesizeCompareRun(failed)).toBe(false)
    expect(canCancelCompareRun(failed)).toBe(false)

    const completed = makeRun({
      status: 'completed',
      synthesisId: 'synth-1',
      reserved: 0,
      branches: [{ runId: 'r1', modelId: 'm-a', status: 'done', content: 'x', usageTokens: 10, error: null }],
    })
    expect(compareRunStatusText(completed)).toContain('已完成')
    expect(canSynthesizeCompareRun(completed)).toBe(false)
    expect(canCancelCompareRun(completed)).toBe(false)

    const cancelled = makeRun({ status: 'cancelled', reserved: 0 })
    expect(compareRunStatusText(cancelled)).toContain('取消')
    expect(canCancelCompareRun(cancelled)).toBe(false)

    const emptyAwaiting = makeRun({ status: 'awaiting_synthesis', branches: [] })
    expect(compareRunStatusText(emptyAwaiting)).toContain('未返回候选分支')
    expect(canSynthesizeCompareRun(emptyAwaiting)).toBe(false)
  })

  test('mock supports async branch completion, scoped get/list, authoritative synthesis and terminal cancel', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('并行比较')
    const other = await api.conversationCreate('其它会话')

    await expect(api.compareRunStart(conv.id, ['m-a'], 10000, 2000, 1500)).rejects.toThrow()
    await expect(api.compareRunStart(conv.id, ['m-a', 'm-b'], 3000, 2000, 1500)).rejects.toThrow(/预算/)

    const started = await api.compareRunStart(conv.id, ['m-a', 'm-b'], 10000, 2000, 1500)
    expect(started.status).toBe('running')
    expect(started.reserved).toBe(5500)
    await expect(api.compareRunGet(started.id, other.id)).rejects.toThrow()

    let settled = started
    for (let i = 0; i < 40; i++) {
      settled = await api.compareRunGet(started.id, conv.id)
      if (settled.status !== 'running') break
      await new Promise((resolve) => setTimeout(resolve, 10))
    }
    expect(settled.status).toBe('awaiting_synthesis')
    const listed = await api.compareRunList(conv.id)
    expect(listed.map((run) => run.id)).toContain(started.id)
    const branchUsage = settled.branches.reduce((sum, branch) => sum + branch.usageTokens, 0)

    const synth = await api.compareRunSynthesize(
      started.id,
      [{ runId: settled.runIds[0], modelId: 'm-a', status: 'failed', content: null, usageTokens: 0, error: 'forged' }],
      0,
      conv.id,
    )
    expect(synth.status).toBe('completed')
    expect(synth.reserved).toBe(0)
    expect(synth.usage).toBeGreaterThan(branchUsage)
    const replay = await api.compareRunSynthesize(started.id, [], 5000, conv.id)
    expect(replay.synthesisId).toBe(synth.synthesisId)
    expect(replay.usage).toBe(synth.usage)
    expect((await api.compareRunCancel(started.id, conv.id)).status).toBe('completed')
    await expect(api.compareRunCancel(started.id, other.id)).rejects.toThrow()

    const running = await api.compareRunStart(conv.id, ['m-a', 'm-b'], 10000, 2000, 1500)
    const cancelled = await api.compareRunCancel(running.id, conv.id)
    expect(cancelled.status).toBe('cancelled')
    expect(cancelled.reserved).toBe(0)
    await new Promise((resolve) => setTimeout(resolve, 40))
    expect((await api.compareRunGet(running.id, conv.id)).status).toBe('cancelled')
  })
})

describe('Q02R5 D04/D05 evidence scope and guarded refresh', () => {
  test('api and evidence panel pass conversation/binding scope for locate and refresh', () => {
    const api = readRel('src/lib/api.ts')
    expect(api).toContain("'evidence_locate_quote'")
    expect(api).toContain('conversationId: scope.conversationId ?? null')
    expect(api).toContain('bindingId: scope.bindingId ?? null')
    expect(api).toContain('messageId: scope.messageId ?? null')
    expect(api).toContain('artifactId: scope.artifactId ?? null')
    expect(api).toContain("'source_snapshot_refresh'")
    expect(api).toContain('conversationId,')
    const evidence = readRel('src/features/sources/evidence.tsx')
    expect(evidence).toContain('scope?: EvidenceLocateScope | null')
    expect(evidence).toContain('conversationId: scope?.conversationId ?? null')
    expect(evidence).toContain('bindingId: bindingId ?? scope?.bindingId ?? null')
    expect(evidence).toContain('scope?.conversationId ?? null')
    const chat = readRel('src/features/chat/chat-pane.tsx')
    expect(chat).toContain('scope={{')
    expect(chat).toContain('conversationId: activeId')
  })

  test('mock locate requires scoped context and rejects empty quotes', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('证据定位')
    await expect(api.evidenceLocateQuote('snap-1', '引文')).rejects.toThrow(/作用域/)
    await expect(
      api.evidenceLocateQuote('snap-1', '引文', { conversationId: conv.id }),
    ).resolves.toMatchObject({ quote: '引文' })
    await expect(
      api.evidenceLocateQuote('snap-1', '   ', { bindingId: 'bind-1' }),
    ).rejects.toThrow(/不能为空/)
  })

  test('mock refresh/confirm guards offline fallback, replay and old-snapshot rebind', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('来源刷新')
    const offline = await api.sourceSnapshotRefresh('bind-1', 'snap-old', null, conv.id)
    expect(offline.offlineFallback).toBe(true)
    expect(offline.changed).toBe(false)
    await expect(api.sourceBindingConfirmUpdate(offline.id, true)).rejects.toThrow()

    const changed = await api.sourceSnapshotRefresh('bind-2', 'snap-old-2', '新正文', conv.id)
    expect(changed.changed).toBe(true)
    expect(changed.confirmed).toBe(false)
    const confirmed = await api.sourceBindingConfirmUpdate(changed.id, true)
    expect(confirmed.confirmed).toBe(true)
    // Replaying the same confirmation is rejected.
    await expect(api.sourceBindingConfirmUpdate(changed.id, true)).rejects.toThrow()
    // Refreshing against the now-stale old snapshot for the same binding is rejected.
    await expect(
      api.sourceSnapshotRefresh('bind-2', 'snap-old-2', '再次刷新', conv.id),
    ).rejects.toThrow()
    // Wrong conversation scope is rejected.
    await expect(
      api.sourceSnapshotRefresh('bind-3', 'snap-old-3', 'x', 'missing-conversation'),
    ).rejects.toThrow()
  })
})

describe('Q02R5 E02/E04 mock contract parity', () => {
  test('image capability mock mirrors Rust unknown/basic/full families', async () => {
    const api = createMockApi()
    expect(await api.imageCapabilitiesGet(null)).toEqual({
      inpaint: false,
      outpaint: false,
      crop: true,
      upscale: true,
      matting: false,
    })
    expect(await api.imageCapabilitiesGet('unknown-model')).toMatchObject({
      inpaint: false,
      outpaint: false,
      matting: false,
      crop: true,
      upscale: true,
    })
    expect(await api.imageCapabilitiesGet('gpt-image-1')).toMatchObject({
      inpaint: true,
      outpaint: true,
      matting: true,
    })
    expect(await api.imageCapabilitiesGet('basic-image-model')).toMatchObject({
      inpaint: false,
      matting: false,
    })
  })

  test('chart binding writes datasetBindingId, marks stale on supersede/recompute and enforces content link', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('图表绑定')
    const sheet = await api.sheetImportFile(conv.id, '表格', 'csv', '区域,值\n华东,10\n华南,20\n')
    const chart = await api.artifactCreate(
      conv.id,
      'chart',
      '图表',
      JSON.stringify({
        schemaVersion: 1,
        kind: 'bar',
        title: '图表',
        categories: ['华东', '华南'],
        series: [{ name: '值', values: [10, 20] }],
      }),
    )
    await expect(api.chartBindDataset('missing-chart', sheet.id, sheet.versionId, 'A1:B3', 'h', {})).rejects.toThrow()
    await expect(api.chartBindDataset(chart.id, chart.id, sheet.versionId, 'A1:B3', 'h', {})).rejects.toThrow()

    const first = await api.chartBindDataset(chart.id, sheet.id, sheet.versionId, 'A1:B3', 'hash-1', { x: '区域' })
    const boundDoc = await api.artifactRead(chart.id)
    expect(JSON.parse(boundDoc.content).datasetBindingId).toBe(first.id)

    const second = await api.chartBindDataset(chart.id, sheet.id, sheet.versionId, 'A1:B3', 'hash-2', { x: '区域' })
    const reboundDoc = await api.artifactRead(chart.id)
    expect(JSON.parse(reboundDoc.content).datasetBindingId).toBe(second.id)
    expect((await api.chartDataBindingGet(first.id)).stale).toBe(true)

    const updatedSheet = await api.sheetUpdateCells(conv.id, sheet.id, sheet.versionId, {
      sheets: [{ name: 'Sheet1', columnTypes: ['text', 'number'], cells: [['区域', '值'], ['华北', '99']] }],
      columnTypes: ['text', 'number'],
      cells: [['区域', '值'], ['华北', '99']],
      warnings: [],
    })
    expect((await api.chartDataBindingGet(second.id)).stale).toBe(true)
    const recomputed = await api.chartRecomputeBinding(second.id, 'forged-version', { forged: true })
    expect(recomputed.datasetVersion).toBe(updatedSheet.versionId)
    expect(recomputed.stale).toBe(false)
    expect((recomputed.seriesMap as { categories?: string[] }).categories).toEqual(['华北'])

    // If chart content no longer points at the binding, recompute refuses instead of guessing.
    const afterRecompute = await api.artifactRead(chart.id)
    await api.artifactUpdate(
      chart.id,
      afterRecompute.versionId,
      JSON.stringify({
        schemaVersion: 1,
        kind: 'bar',
        title: '图表',
        categories: ['华东'],
        series: [{ name: '值', values: [1] }],
      }),
      '图表',
      '移除绑定字段',
    )
    await expect(api.chartRecomputeBinding(second.id)).rejects.toThrow(/不再引用/)
  })
})

describe('Q02R5 F03 workflow helpers and mock validation', () => {
  test('workflow draft validation mirrors backend uniqueness/non-empty/tool rules', () => {
    expect(WORKFLOW_TOOL_OPTIONS).not.toContain('artifact.update')
    expect(validateWorkflowDraft('流程', [], [])).toContain('至少需要一个流程步骤')
    expect(
      validateWorkflowDraft(
        '流程',
        [
          { id: 's1', title: '步骤', toolName: 'artifact.update' },
        ],
        [],
      ),
    ).toContain('未受支持')
    expect(
      validateWorkflowDraft(
        '流程',
        [
          { id: 's1', title: '一', toolName: '' },
          { id: ' s1 ', title: '二', toolName: '' },
        ],
        [],
      ),
    ).toContain('重复')
    expect(
      validateWorkflowDraft(
        '流程',
        [{ id: ' ', title: 'x', toolName: '' }],
        [],
      ),
    ).toContain('不能为空')
    expect(
      validateWorkflowDraft(
        '流程',
        [{ id: 's1', title: '步骤', toolName: 'artifact.create' }],
        [{ key: 'a b', label: 'x', required: false, defaultValue: '' }],
      ),
    ).toContain('不能包含')
    expect(
      validateWorkflowDraft(
        '流程',
        [{ id: 's1', title: '步骤', toolName: 'artifact.create' }],
        [
          { key: 'topic', label: '', required: true, defaultValue: '' },
          { key: ' topic ', label: 'dup', required: false, defaultValue: '' },
        ],
      ),
    ).toContain('重复')

    const steps = serializeWorkflowSteps([{ id: ' s1 ', title: ' 步骤 ', toolName: ' artifact.create ' }])
    expect(steps).toEqual([{ id: 's1', title: '步骤', toolName: 'artifact.create' }])
    const params = serializeWorkflowParams([
      { key: ' topic ', label: '主题', required: true, defaultValue: ' AI ' },
    ])
    expect(params).toEqual([{ key: 'topic', label: '主题', required: true, defaultValue: ' AI ' }])
  })

  test('mock workflow validates real steps/params, pauses at checkpoint and resumes only with fresh consent', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('流程项目')
    const conv = await api.conversationCreate('流程会话', proj.id)

    await expect(
      api.workflowSaveFromSession(proj.id, '坏流程', [], []),
    ).rejects.toThrow()
    await expect(
      api.workflowSaveFromSession(
        proj.id,
        '重复步骤',
        [
          { id: 's1', title: '一', toolName: 'artifact.create' },
          { id: 's1', title: '二', toolName: null },
        ],
        [],
      ),
    ).rejects.toThrow(/重复/)
    await expect(
      api.workflowSaveFromSession(
        proj.id,
        '非法工具',
        [{ id: 's1', title: '一', toolName: 'artifact.update' }],
        [],
      ),
    ).rejects.toThrow()

    const wf = await api.workflowSaveFromSession(
      proj.id,
      ' 两步流程 ',
      [
        { id: ' s1 ', title: '写 {{topic}}', toolName: 'artifact.create' },
        { id: 's2', title: '整理 {{topic}}', toolName: null },
      ],
      [{ key: 'topic', label: '主题', required: true, defaultValue: null }],
    )
    expect(wf.name).toBe('两步流程')
    expect(wf.steps.map((step) => step.id)).toEqual(['s1', 's2'])

    await expect(
      api.workflowRunStart({
        workflowId: wf.id,
        inputRefs: [],
        paramValues: {},
        toolAuthorized: true,
        maxStepsBeforeCheckpoint: 1,
      }),
    ).rejects.toThrow(/必填参数/)
    await expect(
      api.workflowRunStart({
        workflowId: wf.id,
        inputRefs: [`conversation:${conv.id}`],
        paramValues: { topic: 'AI' },
        toolAuthorized: false,
        maxStepsBeforeCheckpoint: 1,
      }),
    ).rejects.toThrow(/授权/)

    const paused = await api.workflowRunStart({
      workflowId: wf.id,
      inputRefs: [`conversation:${conv.id}`],
      paramValues: { topic: 'AI', conversationId: conv.id },
      toolAuthorized: true,
      maxStepsBeforeCheckpoint: 1,
    })
    expect(paused.status).toBe('paused')
    expect(paused.completedStepIds).toEqual(['s1'])
    await expect(api.workflowRunResume(paused.runId, false)).rejects.toThrow(/授权/)
    const resumed = await api.workflowRunResume(paused.runId, true)
    expect(resumed.status).toBe('completed')
    expect(resumed.completedStepIds).toEqual(['s1', 's2'])
  })
})

describe('Q02R5 F08 sync scopes and verified delete', () => {
  test('sync config returns persisted projectScopes and sync UI hydrates them', () => {
    const sync = readRel('src/features/settings/sync.tsx')
    expect(sync).toContain('cfg.projectScopes')
    expect(sync).toContain('setSelectedVersions(nextSelected)')
    expect(sync).toContain('setIncludeAssetsByProject(nextAssets)')
    expect(sync).toContain('setIncludeBoardByProject(nextBoard)')
    expect(sync).not.toContain('deleteReceiptId')
    expect(sync).toContain('res.remoteConfirmed && res.receiptId')
    expect(sync).toContain('尚未获得服务端删除确认')
    const contract = readRel('src/lib/contract.ts')
    expect(contract).toContain('projectScopes?: SyncProjectScopeInput[]')
    const api = readRel('src/lib/api.ts')
    expect(api).toContain('remoteReceiptId: null')
    expect(api).not.toContain('remoteReceiptId,\n  })')
  })

  test('mock stores scopes, validates before mutating, and never trusts a client receipt', async () => {
    const api = createMockApi()
    const p1 = await api.projectCreate('项目一')
    const p2 = await api.projectCreate('项目二')
    expect((await api.syncConfigGet()).projectScopes).toEqual([])

    await expect(api.syncEnable('http://insecure.example/v1', [p1.id], 'dev-1')).rejects.toThrow()
    expect((await api.syncConfigGet()).enabled).toBe(false)

    await expect(
      api.syncEnable(
        'https://sync.example.com/v1',
        [p1.id, p2.id],
        'dev-1',
        null,
        false,
        false,
        null,
        [
          { projectId: p1.id, selectedVersionIds: ['v2', 'v1', 'v1'], includeAssets: true, includeBoard: false },
          { projectId: p2.id, selectedVersionIds: [], includeAssets: false, includeBoard: true },
          { projectId: 'not-allowed', selectedVersionIds: ['x'], includeAssets: true, includeBoard: true },
        ],
      ),
    ).rejects.toThrow()
    const afterInvalid = await api.syncConfigGet()
    expect(afterInvalid.enabled).toBe(false)

    const enabled = await api.syncEnable(
      'https://sync.example.com/v1',
      [p1.id, p2.id],
      'dev-1',
      null,
      false,
      false,
      null,
      [
        { projectId: p1.id, selectedVersionIds: ['v2', 'v1', 'v1'], includeAssets: true, includeBoard: false },
        { projectId: p2.id, selectedVersionIds: [], includeAssets: false, includeBoard: true },
      ],
    )
    expect(enabled.enabled).toBe(true)
    expect(enabled.projectIds).toEqual([p1.id, p2.id].sort((a, b) => a.localeCompare(b)))
    expect(enabled.projectScopes).toContainEqual({
      projectId: p1.id,
      selectedVersionIds: ['v2', 'v1'],
      includeAssets: true,
      includeBoard: false,
    })
    expect(enabled.projectScopes).toContainEqual({
      projectId: p2.id,
      selectedVersionIds: [],
      includeAssets: false,
      includeBoard: true,
    })
    expect(enabled.projectScopes?.some((scope) => scope.projectId === 'not-allowed')).toBe(false)

    // A failed update leaves the previously enabled transactional config untouched.
    await expect(
      api.syncEnable('https://sync.example.com/v1', [p1.id], '   '),
    ).rejects.toThrow()
    const afterFailure = await api.syncConfigGet()
    expect(afterFailure.enabled).toBe(true)
    expect(afterFailure.projectIds).toEqual([p1.id, p2.id])
    expect(afterFailure.projectScopes).toEqual(enabled.projectScopes)

    await api.strictOfflineSet(true)
    await expect(
      api.syncConfirmRemoteDelete(p1.id, 'obj-1', true, 'forged-receipt'),
    ).rejects.toThrow()
    await api.strictOfflineSet(false)
    const tombstone = await api.syncConfirmRemoteDelete(p1.id, 'obj-1', true, 'forged-receipt')
    expect(tombstone.remoteConfirmed).toBe(true)
    expect(tombstone.receiptId).not.toBe('forged-receipt')
    expect(tombstone.receiptId).toContain('server-delete')

    await api.syncDisableAndRevoke()
    await expect(api.syncConfirmRemoteDelete(p1.id, 'obj-2', true, null)).rejects.toThrow()
  })
})

describe('Q02R5 F02/B04/A10/F07 frontend helpers and wiring', () => {
  test('impact version pair uses real distinct versions (newest as to, previous as from)', () => {
    const versions = [
      { id: 'v1', versionNumber: 1 },
      { id: 'v2', versionNumber: 2 },
      { id: 'v3', versionNumber: 3 },
      { id: 'v2', versionNumber: 2 },
    ]
    expect(resolveImpactVersionPair(versions, 'v3')).toEqual({
      versions: [
        { id: 'v3', versionNumber: 3 },
        { id: 'v2', versionNumber: 2 },
        { id: 'v1', versionNumber: 1 },
      ],
      fromVersion: 'v2',
      toVersion: 'v3',
    })
    const single = resolveImpactVersionPair([{ id: 'v1', versionNumber: 1 }], 'v1')
    expect(single.fromVersion).toBe('v1')
    expect(single.toVersion).toBe('v1')

    const projectsView = readRel('src/features/projects/projects-view.tsx')
    expect(projectsView).not.toContain('chosen.currentVersionId,\n                                    chosen.currentVersionId')
    expect(projectsView).toContain('loadImpactVersions')
    expect(projectsView).toContain('resolveImpactVersionPair')
    const impact = readRel('src/features/projects/impact.tsx')
    expect(impact).toContain('useEffect(() => {')
    expect(impact).toContain('setSelected([...preview.affectedIds])')
  })

  test('brand panel decouples load from artifact selection, resets fonts and clears preview binding after apply', () => {
    const brand = readRel('src/features/projects/brand.tsx')
    expect(brand).not.toContain('useCallback(async () => {\n    setError(null)')
    expect(brand).toContain('setFontInput(data.fontRefs.join(\', \'))')
    expect(brand).toContain('previewSeqRef.current')
    expect(brand).toContain('setVisualDiffBinding(null)')
    expect(brand).toContain('setVisualDiff(null)')
    const workflow = readRel('src/features/projects/workflow.tsx')
    expect(workflow).toContain('projectIdRef')
    expect(workflow).toContain('loadSeqRef')
    expect(workflow).toContain('runSeqRef')
  })

  test('sidebar batch action clears requestId in finally and surfaces errors', () => {
    const sidebar = readRel('src/features/sidebar/sidebar.tsx')
    expect(sidebar).toContain('批量操作失败：')
    expect(sidebar).toMatch(/finally\s*{\s*\/\/[^]*?batchRequestIdRef\.current = ''/s)
    expect(sidebar).toContain('batchRequestIdRef.current = \'\'')
  })

  test('F07 trims custom artifact type keys before storage in API and mock', async () => {
    const api = readRel('src/lib/api.ts')
    expect(api).toContain('typeKey: definition.typeKey.trim()')
    expect(api).toContain('{ typeKey: typeKey.trim() }')
    const mock = createMockApi()
    const saved = await mock.customArtifactTypeRegister({
      typeKey: '  brief_card  ',
      displayName: '简报卡片',
      schemaVersion: 1,
      renderer: { layout: 'card', fields: ['goal'] },
      exportModes: ['markdown'],
      active: true,
    })
    expect(saved.typeKey).toBe('brief_card')
    expect((await mock.customArtifactTypeList()).map((t) => t.typeKey)).toContain('brief_card')
    expect(await mock.customArtifactTypeUnregister(' brief_card ')).toBe(true)
  })

  test('B07 chat pane ephemeral guards block disk/DB writes, sentinel home and cleanup', () => {
    const chat = readRel('src/features/chat/chat-pane.tsx')
    expect(chat).toContain('EPHEMERAL_NO_CONVERSATION')
    expect(chat).toContain("ephemeralHomeRef.current = activeId ?? EPHEMERAL_NO_CONVERSATION")
    expect(chat).toContain('临时会话不支持导入附件')
    expect(chat).toContain('if (ephemeralMode) {')
    expect(chat).toContain('updateDraftWebSearchEnabled(draftKey, next)')
    expect(chat).toContain('teardownEphemeralSession')
    expect(chat).toContain("updateDraftText(key, '')")
    expect(chat).toContain('setThinkingOptionId(null)')
    // Ephemeral preview request passes null active artifact / search settings; no disk imports.
    const attachmentImportCalls = chat.split('api.attachmentImportBytes').length - 1
    expect(attachmentImportCalls).toBe(1)
    const importIdx = chat.indexOf('api.attachmentImportBytes')
    const guardIdx = chat.lastIndexOf('临时会话不支持导入附件', importIdx)
    expect(guardIdx).toBeGreaterThan(-1)
    expect(guardIdx).toBeLessThan(importIdx)
  })

  test('B07 mock redacted preview mirrors real send notes/trim/blocked parity', async () => {
    const mock = createMockApi()
    const conv = await mock.conversationCreate('预览会话')
    const preview = await mock.chatPreviewRedactedRequest(
      conv.id,
      'm1',
      '请总结',
      false,
      [{ assetId: 'asset-1', slice: { includeAsImage: false } }],
      [],
      null,
      { artifactId: 'art-1', displayedVersionId: 'v1' },
    )
    const payload = preview.redactedPreview as {
      messages: Array<{ role: string; content: string }>
      contextNotes: string[]
      system: string | null
    }
    expect(payload.contextNotes).toEqual([])
    expect(payload.messages[payload.messages.length - 1]?.content).toContain('[attachment: asset-1]')
    expect(payload.system).toContain('art-1')

    const eph = await mock.ephemeralSessionCreate(null)
    await expect(
      mock.chatPreviewRedactedRequest(eph.id, 'm1', 'hello', true, [], [], null, {
        artifactId: 'art-1',
        displayedVersionId: null,
      }),
    ).rejects.toThrow()

    await mock.contextItemSetPolicy(conv.id, 'pinned-1', 'message', true, false, 999999)
    await expect(mock.chatPreviewRedactedRequest(conv.id, 'm1', '继续')).rejects.toThrow(/预算/)
  })
})
