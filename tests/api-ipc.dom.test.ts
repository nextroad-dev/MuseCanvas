import { afterAll, afterEach, beforeEach, describe, expect, it, mock } from 'bun:test'
import { installDesktopGuards, isTauriDesktop } from '@/lib/desktop'
import { webappWrapperCases } from './helpers/webapp-api-cases'

// ---------------------------------------------------------------------------
// Tauri IPC mock for src/lib/api.ts
//
// Capture the real module first, then install a process-wide module mock for
// `@tauri-apps/api/core`. src/lib/api.ts only imports `invoke` and `Channel`
// from that module. After this file finishes we flip `delegateToActualInvoke`
// so later tests that happen to load `src/lib/api.ts` delegate to the real
// `invoke` again (Bun 1.4 cannot un-register a `mock.module` replacement).
// ---------------------------------------------------------------------------

const actualCore = await import('@tauri-apps/api/core')

type InvokeArgs = Record<string, unknown> | undefined
interface RecordedInvoke {
  command: string
  args: InvokeArgs
}

const invokeCalls: RecordedInvoke[] = []
let invokeResult: unknown = undefined
let invokeError: unknown = null
let delegateToActualInvoke = false
let channelCounter = 0

class MockChannel<T = unknown> {
  id: number
  onmessage: ((event: T) => void) | null = null

  constructor(onmessage?: (event: T) => void) {
    this.id = ++channelCounter
    this.onmessage = onmessage ?? null
  }

  send(message: T) {
    this.onmessage?.(message)
  }
}

const invokeMock = mock(async (command: string, args?: Record<string, unknown>) => {
  if (delegateToActualInvoke) {
    return actualCore.invoke(command, args)
  }
  invokeCalls.push({ command, args })
  if (invokeError !== null) {
    throw invokeError
  }
  return invokeResult
})

mock.module('@tauri-apps/api/core', () => ({
  ...actualCore,
  invoke: invokeMock,
  Channel: MockChannel,
}))

const api = await import('@/lib/api')

beforeEach(() => {
  invokeCalls.length = 0
  invokeResult = undefined
  invokeError = null
})

afterAll(() => {
  // Preserve real Tauri IPC behavior for any test files that run after this one.
  delegateToActualInvoke = true
})

async function expectInvoke<T>(
  run: () => Promise<T>,
  command: string,
  args: InvokeArgs,
): Promise<T> {
  const sentinel = { marker: command, nonce: Math.random() }
  invokeResult = sentinel
  const result = await run()
  expect(result).toBe(sentinel as unknown as T)
  expect(invokeCalls).toHaveLength(1)
  expect(invokeCalls[0].command).toBe(command)
  if (args === undefined) {
    expect(invokeCalls[0].args).toBeUndefined()
  } else {
    expect(invokeCalls[0].args).toStrictEqual(args)
  }
  return result
}

interface WrapperCase {
  exportName: string
  label: string
  run: () => Promise<unknown>
  command: string
  args: InvokeArgs
}

const coveredExports = new Set<string>()

function defineWrapperCases(group: string, cases: WrapperCase[]) {
  describe(group, () => {
    for (const c of cases) {
      coveredExports.add(c.exportName)
      it(`${c.exportName} (${c.label})`, async () => {
        await expectInvoke(c.run, c.command, c.args)
      })
    }
  })
}

defineWrapperCases('Tauri API: frozen website imports', webappWrapperCases(api))

// ---------------------------------------------------------------------------
// Conversations, messages, built-in tools
// ---------------------------------------------------------------------------

defineWrapperCases('Tauri API: conversations & messages', [
  {
    exportName: 'conversationList',
    label: 'no args',
    run: () => api.conversationList(),
    command: 'conversation_list',
    args: undefined,
  },
  {
    exportName: 'conversationCreate',
    label: 'defaults to null title/projectId',
    run: () => api.conversationCreate(),
    command: 'conversation_create',
    args: { title: null, projectId: null },
  },
  {
    exportName: 'conversationCreate',
    label: 'explicit title and projectId',
    run: () => api.conversationCreate('New chat', 'project-1'),
    command: 'conversation_create',
    args: { title: 'New chat', projectId: 'project-1' },
  },
  {
    exportName: 'conversationSetArchived',
    label: 'archives conversation',
    run: () => api.conversationSetArchived('conv-1', true),
    command: 'conversation_set_archived',
    args: { conversationId: 'conv-1', archived: true },
  },
  {
    exportName: 'conversationRename',
    label: 'renames by id',
    run: () => api.conversationRename('conv-1', 'Renamed'),
    command: 'conversation_rename',
    args: { id: 'conv-1', title: 'Renamed' },
  },
  {
    exportName: 'conversationDelete',
    label: 'deletes by id',
    run: () => api.conversationDelete('conv-1'),
    command: 'conversation_delete',
    args: { id: 'conv-1' },
  },
  {
    exportName: 'conversationConfigure',
    label: 'prompt mode and override',
    run: () => api.conversationConfigure('conv-1', 'replace', 'custom prompt'),
    command: 'conversation_configure',
    args: {
      conversationId: 'conv-1',
      systemPromptMode: 'replace',
      systemPromptOverride: 'custom prompt',
    },
  },
  {
    exportName: 'conversationConfigure',
    label: 'null prompt override',
    run: () => api.conversationConfigure('conv-1', 'inherit', null),
    command: 'conversation_configure',
    args: {
      conversationId: 'conv-1',
      systemPromptMode: 'inherit',
      systemPromptOverride: null,
    },
  },
  {
    exportName: 'conversationSetToolApprovalPolicy',
    label: 'sets policy',
    run: () => api.conversationSetToolApprovalPolicy('conv-1', 'allow'),
    command: 'conversation_set_tool_approval_policy',
    args: { conversationId: 'conv-1', policy: 'allow' },
  },
  {
    exportName: 'conversationSetWebSearchEnabled',
    label: 'sets enabled flag',
    run: () => api.conversationSetWebSearchEnabled('conv-1', false),
    command: 'conversation_set_web_search_enabled',
    args: { conversationId: 'conv-1', enabled: false },
  },
  {
    exportName: 'conversationSetPreferredModel',
    label: 'clears preferred model with null',
    run: () => api.conversationSetPreferredModel('conv-1', null),
    command: 'conversation_set_preferred_model',
    args: { conversationId: 'conv-1', modelId: null },
  },
  {
    exportName: 'conversationSetPreferredModel',
    label: 'sets preferred model',
    run: () => api.conversationSetPreferredModel('conv-1', 'model-1'),
    command: 'conversation_set_preferred_model',
    args: { conversationId: 'conv-1', modelId: 'model-1' },
  },
  {
    exportName: 'messageList',
    label: 'lists all messages',
    run: () => api.messageList('conv-1'),
    command: 'message_list',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'messageListPage',
    label: 'defaults to null cursors and limit',
    run: () => api.messageListPage('conv-1'),
    command: 'message_list_page',
    args: { conversationId: 'conv-1', before: null, after: null, limit: null },
  },
  {
    exportName: 'messageListPage',
    label: 'explicit cursors and limit',
    run: () =>
      api.messageListPage(
        'conv-1',
        { createdAt: 100, id: 'msg-before' },
        { createdAt: 200, id: 'msg-after' },
        25,
      ),
    command: 'message_list_page',
    args: {
      conversationId: 'conv-1',
      before: { createdAt: 100, id: 'msg-before' },
      after: { createdAt: 200, id: 'msg-after' },
      limit: 25,
    },
  },
  {
    exportName: 'messageListAround',
    label: 'defaults to null limits',
    run: () => api.messageListAround('conv-1', 'msg-5'),
    command: 'message_list_around',
    args: {
      conversationId: 'conv-1',
      targetMessageId: 'msg-5',
      beforeLimit: null,
      afterLimit: null,
    },
  },
  {
    exportName: 'messageListAround',
    label: 'explicit limits',
    run: () => api.messageListAround('conv-1', 'msg-5', 12, 8),
    command: 'message_list_around',
    args: {
      conversationId: 'conv-1',
      targetMessageId: 'msg-5',
      beforeLimit: 12,
      afterLimit: 8,
    },
  },
  {
    exportName: 'agentToolList',
    label: 'no args',
    run: () => api.agentToolList(),
    command: 'agent_tool_list',
    args: undefined,
  },
])

// ---------------------------------------------------------------------------
// Artifacts & previews
// ---------------------------------------------------------------------------

const exportInput = {
  artifactId: 'art-1',
  versionId: 'ver-1',
  format: 'html',
  destinationPath: 'C:/out/art.html',
  safeStaticCopy: true,
}
const editTarget = { kind: 'html', path: 'body > h1', occurrence: 1 }
const proposalInput = {
  conversationId: 'conv-1',
  artifactId: 'art-1',
  baseVersionId: 'ver-1',
  title: 'Fix heading',
  summary: 'Update heading text',
  edits: [{ target: editTarget, replacement: 'Hello' }],
}

defineWrapperCases('Tauri API: artifacts & previews', [
  {
    exportName: 'artifactList',
    label: 'scoped to conversation',
    run: () => api.artifactList('conv-1'),
    command: 'artifact_list',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'artifactRead',
    label: 'defaults versionId to null',
    run: () => api.artifactRead('art-1'),
    command: 'artifact_read',
    args: { artifactId: 'art-1', versionId: null },
  },
  {
    exportName: 'artifactRead',
    label: 'explicit versionId',
    run: () => api.artifactRead('art-1', 'ver-2'),
    command: 'artifact_read',
    args: { artifactId: 'art-1', versionId: 'ver-2' },
  },
  {
    exportName: 'artifactHistory',
    label: 'reads version history',
    run: () => api.artifactHistory('art-1'),
    command: 'artifact_history',
    args: { artifactId: 'art-1' },
  },
  {
    exportName: 'artifactCreate',
    label: 'defaults language to null',
    run: () => api.artifactCreate('conv-1', 'html', 'Page', '<h1>Hi</h1>'),
    command: 'artifact_create',
    args: {
      conversationId: 'conv-1',
      artifactType: 'html',
      title: 'Page',
      content: '<h1>Hi</h1>',
      language: null,
    },
  },
  {
    exportName: 'artifactCreate',
    label: 'explicit language',
    run: () => api.artifactCreate('conv-1', 'code', 'Script', 'print(1)', 'python'),
    command: 'artifact_create',
    args: {
      conversationId: 'conv-1',
      artifactType: 'code',
      title: 'Script',
      content: 'print(1)',
      language: 'python',
    },
  },
  {
    exportName: 'artifactUpdate',
    label: 'defaults title and changeSummary to null',
    run: () => api.artifactUpdate('art-1', 'ver-1', 'updated body'),
    command: 'artifact_update',
    args: {
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      content: 'updated body',
      title: null,
      changeSummary: null,
    },
  },
  {
    exportName: 'artifactUpdate',
    label: 'explicit title and changeSummary',
    run: () =>
      api.artifactUpdate('art-1', 'ver-1', 'updated body', 'New title', 'Tweak copy'),
    command: 'artifact_update',
    args: {
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      content: 'updated body',
      title: 'New title',
      changeSummary: 'Tweak copy',
    },
  },
  {
    exportName: 'artifactRevert',
    label: 'reverts to target version',
    run: () => api.artifactRevert('art-1', 'ver-3', 'ver-1'),
    command: 'artifact_revert',
    args: { artifactId: 'art-1', baseVersionId: 'ver-3', targetVersionId: 'ver-1' },
  },
  {
    exportName: 'artifactDiff',
    label: 'diffs two versions',
    run: () => api.artifactDiff('conv-1', 'art-1', 'ver-1', 'ver-2'),
    command: 'artifact_diff',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      fromVersionId: 'ver-1',
      toVersionId: 'ver-2',
    },
  },
  {
    exportName: 'artifactLocateTarget',
    label: 'forwards target object',
    run: () => api.artifactLocateTarget('conv-1', 'art-1', 'ver-1', editTarget),
    command: 'artifact_locate_target',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: 'ver-1',
      target: editTarget,
    },
  },
  {
    exportName: 'artifactProposalList',
    label: 'defaults artifactId to null',
    run: () => api.artifactProposalList('conv-1'),
    command: 'artifact_proposal_list',
    args: { conversationId: 'conv-1', artifactId: null },
  },
  {
    exportName: 'artifactProposalList',
    label: 'filters by artifactId',
    run: () => api.artifactProposalList('conv-1', 'art-1'),
    command: 'artifact_proposal_list',
    args: { conversationId: 'conv-1', artifactId: 'art-1' },
  },
  {
    exportName: 'artifactProposalCreate',
    label: 'wraps input',
    run: () => api.artifactProposalCreate(proposalInput),
    command: 'artifact_proposal_create',
    args: { input: proposalInput },
  },
  {
    exportName: 'artifactProposalApply',
    label: 'applies proposal',
    run: () => api.artifactProposalApply('conv-1', 'prop-1'),
    command: 'artifact_proposal_apply',
    args: { conversationId: 'conv-1', proposalId: 'prop-1' },
  },
  {
    exportName: 'artifactProposalReject',
    label: 'rejects proposal',
    run: () => api.artifactProposalReject('conv-1', 'prop-1'),
    command: 'artifact_proposal_reject',
    args: { conversationId: 'conv-1', proposalId: 'prop-1' },
  },
  {
    exportName: 'artifactExport',
    label: 'wraps input',
    run: () => api.artifactExport(exportInput),
    command: 'artifact_export',
    args: { input: exportInput },
  },
  {
    exportName: 'artifactExportPng',
    label: 'wraps input',
    run: () => api.artifactExportPng(exportInput),
    command: 'artifact_export_png',
    args: { input: exportInput },
  },
  {
    exportName: 'artifactExportPdf',
    label: 'wraps input',
    run: () => api.artifactExportPdf(exportInput),
    command: 'artifact_export_pdf',
    args: { input: exportInput },
  },
  {
    exportName: 'artifactPickExportPath',
    label: 'defaults to null filename and extension',
    run: () => api.artifactPickExportPath(),
    command: 'artifact_pick_export_path',
    args: { defaultFileName: null, extension: null },
  },
  {
    exportName: 'artifactPickExportPath',
    label: 'explicit filename and extension',
    run: () => api.artifactPickExportPath('report', 'pdf'),
    command: 'artifact_pick_export_path',
    args: { defaultFileName: 'report', extension: 'pdf' },
  },
  {
    exportName: 'artifactPreviewRegister',
    label: 'registers html',
    run: () => api.artifactPreviewRegister('<h1>Preview</h1>'),
    command: 'artifact_preview_register',
    args: { html: '<h1>Preview</h1>' },
  },
  {
    exportName: 'artifactPreviewRelease',
    label: 'releases by id',
    run: () => api.artifactPreviewRelease('preview-1'),
    command: 'artifact_preview_release',
    args: { id: 'preview-1' },
  },
])

// ---------------------------------------------------------------------------
// Attachments
// ---------------------------------------------------------------------------

const sliceSelector = { sliceId: 'slice-1', start: 0, end: 100 }
const visionTarget = { modelId: 'model-1', assetId: 'asset-1' }
const sendPreviewSlices = [{ sliceId: 'slice-1', includeText: true }]
const bytesItems = [
  { originalName: 'notes.txt', base64Data: 'aGVsbG8=', confirmed: true },
]
const locator = { kind: 'page', pageStart: 1, pageEnd: 1 }
const citationWarnings = ['cropped']

defineWrapperCases('Tauri API: attachments', [
  {
    exportName: 'attachmentImport',
    label: 'defaults jobId and confirmed to null',
    run: () => api.attachmentImport(['C:/a.txt', 'C:/b.pdf']),
    command: 'attachment_import',
    args: { paths: ['C:/a.txt', 'C:/b.pdf'], jobId: null, confirmed: null },
  },
  {
    exportName: 'attachmentImport',
    label: 'explicit jobId and confirmed',
    run: () => api.attachmentImport(['C:/a.txt'], 'job-1', true),
    command: 'attachment_import',
    args: { paths: ['C:/a.txt'], jobId: 'job-1', confirmed: true },
  },
  {
    exportName: 'attachmentImportBytes',
    label: 'defaults jobId to null',
    run: () => api.attachmentImportBytes(bytesItems),
    command: 'attachment_import_bytes',
    args: { items: bytesItems, jobId: null },
  },
  {
    exportName: 'attachmentImportBytes',
    label: 'explicit jobId',
    run: () => api.attachmentImportBytes(bytesItems, 'job-2'),
    command: 'attachment_import_bytes',
    args: { items: bytesItems, jobId: 'job-2' },
  },
  {
    exportName: 'attachmentCancelParse',
    label: 'cancels job',
    run: () => api.attachmentCancelParse('job-1'),
    command: 'attachment_cancel_parse',
    args: { jobId: 'job-1' },
  },
  {
    exportName: 'attachmentPreview',
    label: 'reads preview',
    run: () => api.attachmentPreview('asset-1'),
    command: 'attachment_preview',
    args: { assetId: 'asset-1' },
  },
  {
    exportName: 'attachmentExtractSlice',
    label: 'extracts slice',
    run: () => api.attachmentExtractSlice('asset-1', sliceSelector),
    command: 'attachment_extract_slice',
    args: { assetId: 'asset-1', slice: sliceSelector },
  },
  {
    exportName: 'attachmentBuildSendPreview',
    label: 'defaults budgetChars to null',
    run: () => api.attachmentBuildSendPreview(visionTarget, sendPreviewSlices),
    command: 'attachment_build_send_preview',
    args: { target: visionTarget, slices: sendPreviewSlices, budgetChars: null },
  },
  {
    exportName: 'attachmentBuildSendPreview',
    label: 'explicit budgetChars',
    run: () => api.attachmentBuildSendPreview(visionTarget, sendPreviewSlices, 8000),
    command: 'attachment_build_send_preview',
    args: { target: visionTarget, slices: sendPreviewSlices, budgetChars: 8000 },
  },
  {
    exportName: 'attachmentListProject',
    label: 'lists project attachments',
    run: () => api.attachmentListProject('project-1'),
    command: 'attachment_list_project',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'attachmentAttachProject',
    label: 'defaults optional fields to null',
    run: () => api.attachmentAttachProject('project-1', 'asset-1'),
    command: 'attachment_attach_project',
    args: {
      projectId: 'project-1',
      assetId: 'asset-1',
      displayName: null,
      selectedSlice: null,
      selectedForContext: null,
    },
  },
  {
    exportName: 'attachmentAttachProject',
    label: 'explicit optional fields',
    run: () =>
      api.attachmentAttachProject('project-1', 'asset-1', 'Notes', sliceSelector, true),
    command: 'attachment_attach_project',
    args: {
      projectId: 'project-1',
      assetId: 'asset-1',
      displayName: 'Notes',
      selectedSlice: sliceSelector,
      selectedForContext: true,
    },
  },
  {
    exportName: 'attachmentDetachProject',
    label: 'detaches asset',
    run: () => api.attachmentDetachProject('project-1', 'asset-1'),
    command: 'attachment_detach_project',
    args: { projectId: 'project-1', assetId: 'asset-1' },
  },
  {
    exportName: 'attachmentReferenceImpact',
    label: 'queries impact',
    run: () => api.attachmentReferenceImpact('asset-1'),
    command: 'attachment_reference_impact',
    args: { assetId: 'asset-1' },
  },
  {
    exportName: 'attachmentDeleteIfUnreferenced',
    label: 'deletes unreferenced asset',
    run: () => api.attachmentDeleteIfUnreferenced('asset-1'),
    command: 'attachment_delete_if_unreferenced',
    args: { assetId: 'asset-1' },
  },
  {
    exportName: 'attachmentRenderPdfPageImage',
    label: 'renders page',
    run: () => api.attachmentRenderPdfPageImage('asset-1', 3),
    command: 'attachment_render_pdf_page_image',
    args: { assetId: 'asset-1', page: 3 },
  },
  {
    exportName: 'attachmentBuildCitation',
    label: 'defaults warnings to null',
    run: () => api.attachmentBuildCitation('asset-1', locator, 'quoted', 'p.1'),
    command: 'attachment_build_citation',
    args: {
      assetId: 'asset-1',
      locator,
      snippet: 'quoted',
      localLabel: 'p.1',
      warnings: null,
    },
  },
  {
    exportName: 'attachmentBuildCitation',
    label: 'explicit warnings',
    run: () =>
      api.attachmentBuildCitation('asset-1', locator, 'quoted', 'p.1', citationWarnings),
    command: 'attachment_build_citation',
    args: {
      assetId: 'asset-1',
      locator,
      snippet: 'quoted',
      localLabel: 'p.1',
      warnings: citationWarnings,
    },
  },
  {
    exportName: 'attachmentListConversation',
    label: 'lists conversation attachments',
    run: () => api.attachmentListConversation('conv-1'),
    command: 'attachment_list_conversation',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'attachmentRevokeConversation',
    label: 'revokes attachment',
    run: () => api.attachmentRevokeConversation('conv-1', 'asset-1'),
    command: 'attachment_revoke_conversation',
    args: { conversationId: 'conv-1', assetId: 'asset-1' },
  },
  {
    exportName: 'attachmentPickFiles',
    label: 'no args',
    run: () => api.attachmentPickFiles(),
    command: 'attachment_pick_files',
    args: undefined,
  },
])

// ---------------------------------------------------------------------------
// Projects, local search & library
// ---------------------------------------------------------------------------

const styleOverride = { activePackId: 'pack-1' }
const projectAttachment = {
  projectId: 'project-1',
  assetId: 'asset-1',
  displayName: 'Notes',
  selectedSlice: sliceSelector,
  selectedForContext: true,
}
const searchQuery = { text: 'brand guidelines', kinds: ['artifact'] }
const libraryQuery = { query: 'brand', cursor: null, limit: 20 }

defineWrapperCases('Tauri API: projects, search & library', [
  {
    exportName: 'projectList',
    label: 'defaults includeArchived to null',
    run: () => api.projectList(),
    command: 'project_list',
    args: { includeArchived: null },
  },
  {
    exportName: 'projectList',
    label: 'explicit includeArchived',
    run: () => api.projectList(true),
    command: 'project_list',
    args: { includeArchived: true },
  },
  {
    exportName: 'projectGet',
    label: 'gets detail',
    run: () => api.projectGet('project-1'),
    command: 'project_get',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'projectCreate',
    label: 'defaults optional fields to null',
    run: () => api.projectCreate('Campaign'),
    command: 'project_create',
    args: {
      name: 'Campaign',
      description: null,
      initialInstructions: null,
      icon: null,
    },
  },
  {
    exportName: 'projectCreate',
    label: 'explicit fields',
    run: () => api.projectCreate('Campaign', 'Launch plan', 'Be concise', 'rocket'),
    command: 'project_create',
    args: {
      name: 'Campaign',
      description: 'Launch plan',
      initialInstructions: 'Be concise',
      icon: 'rocket',
    },
  },
  {
    exportName: 'projectUpdateIcon',
    label: 'sets icon',
    run: () => api.projectUpdateIcon('project-1', 'star'),
    command: 'project_update_icon',
    args: { projectId: 'project-1', icon: 'star' },
  },
  {
    exportName: 'projectRename',
    label: 'renames',
    run: () => api.projectRename('project-1', 'Renamed project'),
    command: 'project_rename',
    args: { projectId: 'project-1', name: 'Renamed project' },
  },
  {
    exportName: 'projectUpdateDescription',
    label: 'updates description',
    run: () => api.projectUpdateDescription('project-1', 'Updated description'),
    command: 'project_update_description',
    args: { projectId: 'project-1', description: 'Updated description' },
  },
  {
    exportName: 'projectSetArchived',
    label: 'sets archived',
    run: () => api.projectSetArchived('project-1', true),
    command: 'project_set_archived',
    args: { projectId: 'project-1', archived: true },
  },
  {
    exportName: 'projectUpdateStyleOverride',
    label: 'null style override',
    run: () => api.projectUpdateStyleOverride('project-1', null),
    command: 'project_update_style_override',
    args: { projectId: 'project-1', styleOverride: null },
  },
  {
    exportName: 'projectUpdateStyleOverride',
    label: 'explicit style override',
    run: () => api.projectUpdateStyleOverride('project-1', styleOverride),
    command: 'project_update_style_override',
    args: { projectId: 'project-1', styleOverride },
  },
  {
    exportName: 'projectDeleteImpact',
    label: 'queries delete impact',
    run: () => api.projectDeleteImpact('project-1'),
    command: 'project_delete_impact',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'projectDelete',
    label: 'deletes project',
    run: () => api.projectDelete('project-1'),
    command: 'project_delete',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'projectUpdateInstructions',
    label: 'updates instructions',
    run: () => api.projectUpdateInstructions('project-1', 'Always cite sources'),
    command: 'project_update_instructions',
    args: { projectId: 'project-1', content: 'Always cite sources' },
  },
  {
    exportName: 'projectListInstructionRevisions',
    label: 'lists revisions',
    run: () => api.projectListInstructionRevisions('project-1'),
    command: 'project_list_instruction_revisions',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'projectMoveConversation',
    label: 'moves out of project (null)',
    run: () => api.projectMoveConversation('conv-1', null),
    command: 'project_move_conversation',
    args: { conversationId: 'conv-1', projectId: null },
  },
  {
    exportName: 'projectMoveConversation',
    label: 'moves into project',
    run: () => api.projectMoveConversation('conv-1', 'project-1'),
    command: 'project_move_conversation',
    args: { conversationId: 'conv-1', projectId: 'project-1' },
  },
  {
    exportName: 'projectListAssets',
    label: 'lists assets',
    run: () => api.projectListAssets('project-1'),
    command: 'project_list_assets',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'projectAttachAsset',
    label: 'defaults optional fields to null',
    run: () => api.projectAttachAsset('project-1', 'asset-1'),
    command: 'project_attach_asset',
    args: {
      projectId: 'project-1',
      assetId: 'asset-1',
      displayName: null,
      selectedSlice: null,
      selectedForContext: null,
    },
  },
  {
    exportName: 'projectAttachAsset',
    label: 'explicit optional fields',
    run: () =>
      api.projectAttachAsset('project-1', 'asset-1', 'Notes', sliceSelector, true),
    command: 'project_attach_asset',
    args: projectAttachment,
  },
  {
    exportName: 'projectDetachAsset',
    label: 'detaches asset',
    run: () => api.projectDetachAsset('project-1', 'asset-1'),
    command: 'project_detach_asset',
    args: { projectId: 'project-1', assetId: 'asset-1' },
  },
  {
    exportName: 'projectSetAssetSelected',
    label: 'defaults selectedSlice to null',
    run: () => api.projectSetAssetSelected('project-1', 'asset-1', false),
    command: 'project_set_asset_selected',
    args: {
      projectId: 'project-1',
      assetId: 'asset-1',
      selectedForContext: false,
      selectedSlice: null,
    },
  },
  {
    exportName: 'projectSetAssetSelected',
    label: 'explicit selectedSlice',
    run: () =>
      api.projectSetAssetSelected('project-1', 'asset-1', true, sliceSelector),
    command: 'project_set_asset_selected',
    args: {
      projectId: 'project-1',
      assetId: 'asset-1',
      selectedForContext: true,
      selectedSlice: sliceSelector,
    },
  },
  {
    exportName: 'librarySearchCapability',
    label: 'no args',
    run: () => api.librarySearchCapability(),
    command: 'library_search_capability',
    args: undefined,
  },
  {
    exportName: 'librarySearch',
    label: 'wraps query',
    run: () => api.librarySearch(searchQuery),
    command: 'library_search',
    args: { query: searchQuery },
  },
  {
    exportName: 'librarySearchCancel',
    label: 'cancels search',
    run: () => api.librarySearchCancel('search-1'),
    command: 'library_search_cancel',
    args: { searchId: 'search-1' },
  },
  {
    exportName: 'librarySearchRebuild',
    label: 'defaults searchId to null',
    run: () => api.librarySearchRebuild(),
    command: 'library_search_rebuild',
    args: { searchId: null },
  },
  {
    exportName: 'librarySearchRebuild',
    label: 'explicit searchId',
    run: () => api.librarySearchRebuild('search-2'),
    command: 'library_search_rebuild',
    args: { searchId: 'search-2' },
  },
  {
    exportName: 'libraryListArtifacts',
    label: 'wraps query',
    run: () => api.libraryListArtifacts(libraryQuery),
    command: 'library_list_artifacts',
    args: { query: libraryQuery },
  },
  {
    exportName: 'libraryCopyArtifact',
    label: 'null source version',
    run: () => api.libraryCopyArtifact('art-1', null, 'conv-2'),
    command: 'library_copy_artifact',
    args: {
      sourceArtifactId: 'art-1',
      sourceVersionId: null,
      targetConversationId: 'conv-2',
    },
  },
  {
    exportName: 'libraryCopyArtifact',
    label: 'explicit source version',
    run: () => api.libraryCopyArtifact('art-1', 'ver-2', 'conv-2'),
    command: 'library_copy_artifact',
    args: {
      sourceArtifactId: 'art-1',
      sourceVersionId: 'ver-2',
      targetConversationId: 'conv-2',
    },
  },
])

// ---------------------------------------------------------------------------
// Providers, models, chat controls, settings & style packs
// ---------------------------------------------------------------------------

const newProvider = {
  name: 'OpenAI',
  protocol: 'openai-chat',
  baseUrl: 'https://api.openai.com/v1',
}
const providerPatch = { name: 'OpenAI Updated', baseUrl: 'https://example.test/v1' }
const runtimePatch = { temperature: 0.4, maxTokens: 2048 }
const stylePackInput = { name: 'Editorial', description: 'Crisp', config: { languageStyle: 'direct' } }
const componentAskInput = {
  artifactId: 'art-1',
  conversationId: 'conv-1',
  componentId: 'chart-1',
  versionId: 'ver-1',
  modelId: 'model-1',
  prompt: 'Summarize this chart',
  requestId: 'req-1',
  read: ['data'],
  update: ['title'],
  create: false,
  createParentId: 'parent-1',
}

defineWrapperCases('Tauri API: providers, models, chat controls & settings', [
  {
    exportName: 'providerList',
    label: 'no args',
    run: () => api.providerList(),
    command: 'provider_list',
    args: undefined,
  },
  {
    exportName: 'providerCreate',
    label: 'wraps input',
    run: () => api.providerCreate(newProvider),
    command: 'provider_create',
    args: { input: newProvider },
  },
  {
    exportName: 'providerUpdate',
    label: 'sends id and patch',
    run: () => api.providerUpdate('prov-1', providerPatch),
    command: 'provider_update',
    args: { id: 'prov-1', patch: providerPatch },
  },
  {
    exportName: 'providerDelete',
    label: 'deletes by id',
    run: () => api.providerDelete('prov-1'),
    command: 'provider_delete',
    args: { id: 'prov-1' },
  },
  {
    exportName: 'providerSetKey',
    label: 'sets key',
    run: () => api.providerSetKey('prov-1', 'test-key-value'),
    command: 'provider_set_key',
    args: { id: 'prov-1', key: 'test-key-value' },
  },
  {
    exportName: 'providerSetKey',
    label: 'forwards explicit endpoint confirmation',
    run: () => api.providerSetKey('prov-1', 'test-key-value', true),
    command: 'provider_set_key',
    args: { id: 'prov-1', key: 'test-key-value', endpointConfirmed: true },
  },
  {
    exportName: 'providerClearKey',
    label: 'clears key',
    run: () => api.providerClearKey('prov-1'),
    command: 'provider_clear_key',
    args: { id: 'prov-1' },
  },
  {
    exportName: 'providerFetchModels',
    label: 'fetches remote models',
    run: () => api.providerFetchModels('prov-1'),
    command: 'provider_fetch_models',
    args: { id: 'prov-1' },
  },
  {
    exportName: 'providerSyncStatus',
    label: 'reads sync status',
    run: () => api.providerSyncStatus('prov-1'),
    command: 'provider_sync_status',
    args: { id: 'prov-1' },
  },
  {
    exportName: 'modelList',
    label: 'lists by provider',
    run: () => api.modelList('prov-1'),
    command: 'model_list',
    args: { providerId: 'prov-1' },
  },
  {
    exportName: 'modelAdd',
    label: 'defaults name to null',
    run: () => api.modelAdd('prov-1', 'gpt-5'),
    command: 'model_add',
    args: { providerId: 'prov-1', remoteId: 'gpt-5', name: null },
  },
  {
    exportName: 'modelAdd',
    label: 'explicit name',
    run: () => api.modelAdd('prov-1', 'gpt-5', 'GPT-5'),
    command: 'model_add',
    args: { providerId: 'prov-1', remoteId: 'gpt-5', name: 'GPT-5' },
  },
  {
    exportName: 'modelDelete',
    label: 'deletes by id',
    run: () => api.modelDelete('model-1'),
    command: 'model_delete',
    args: { id: 'model-1' },
  },
  {
    exportName: 'modelCapabilities',
    label: 'reads capabilities',
    run: () => api.modelCapabilities('model-1'),
    command: 'model_capabilities',
    args: { modelId: 'model-1' },
  },
  {
    exportName: 'modelProbe',
    label: 'defaults thinking to null',
    run: () => api.modelProbe('model-1'),
    command: 'model_probe',
    args: { modelId: 'model-1', thinking: null },
  },
  {
    exportName: 'modelProbe',
    label: 'explicit thinking setting',
    run: () => api.modelProbe('model-1', { kind: 'effort', value: 'high' }),
    command: 'model_probe',
    args: { modelId: 'model-1', thinking: { kind: 'effort', value: 'high' } },
  },
  {
    exportName: 'chatToolAvailability',
    label: 'defaults optional fields to null',
    run: () => api.chatToolAvailability('model-1'),
    command: 'chat_tool_availability',
    args: {
      modelId: 'model-1',
      searchProviderId: null,
      conversationId: null,
      webSearchEnabled: null,
      toolApprovalPolicy: null,
    },
  },
  {
    exportName: 'chatToolAvailability',
    label: 'explicit fields',
    run: () =>
      api.chatToolAvailability('model-1', 'search-1', 'conv-1', true, 'ask'),
    command: 'chat_tool_availability',
    args: {
      modelId: 'model-1',
      searchProviderId: 'search-1',
      conversationId: 'conv-1',
      webSearchEnabled: true,
      toolApprovalPolicy: 'ask',
    },
  },
  {
    exportName: 'chatRollback',
    label: 'rolls back to user message',
    run: () => api.chatRollback('conv-1', 'msg-1'),
    command: 'chat_rollback',
    args: { conversationId: 'conv-1', userMessageId: 'msg-1' },
  },
  {
    exportName: 'componentHistory',
    label: 'reads component versions',
    run: () => api.componentHistory('art-1', 'component-1', 'ver-1'),
    command: 'component_history',
    args: { artifactId: 'art-1', componentId: 'component-1', versionId: 'ver-1' },
  },
  {
    exportName: 'componentAsk',
    label: 'wraps input',
    run: () => api.componentAsk(componentAskInput),
    command: 'component_ask',
    args: { input: componentAskInput },
  },
  {
    exportName: 'chatCancel',
    label: 'cancels request',
    run: () => api.chatCancel('req-1'),
    command: 'chat_cancel',
    args: { requestId: 'req-1' },
  },
  {
    exportName: 'chatApproveTool',
    label: 'sends approval decision',
    run: () => api.chatApproveTool('req-1', 'call-1', 'appr-1', 'allowOnce'),
    command: 'chat_approve_tool',
    args: {
      requestId: 'req-1',
      callId: 'call-1',
      approvalId: 'appr-1',
      decision: 'allowOnce',
    },
  },
  {
    exportName: 'settingsGet',
    label: 'reads key',
    run: () => api.settingsGet('theme'),
    command: 'settings_get',
    args: { key: 'theme' },
  },
  {
    exportName: 'settingsSet',
    label: 'writes key/value',
    run: () => api.settingsSet('theme', 'dark'),
    command: 'settings_set',
    args: { key: 'theme', value: 'dark' },
  },
  {
    exportName: 'settingsGetAll',
    label: 'no args',
    run: () => api.settingsGetAll(),
    command: 'settings_get_all',
    args: undefined,
  },
  {
    exportName: 'runtimePreferencesGet',
    label: 'no args',
    run: () => api.runtimePreferencesGet(),
    command: 'runtime_preferences_get',
    args: undefined,
  },
  {
    exportName: 'runtimePreferencesUpdate',
    label: 'wraps patch',
    run: () => api.runtimePreferencesUpdate(runtimePatch),
    command: 'runtime_preferences_update',
    args: { patch: runtimePatch },
  },
  {
    exportName: 'stylePackList',
    label: 'no args',
    run: () => api.stylePackList(),
    command: 'style_pack_list',
    args: undefined,
  },
  {
    exportName: 'stylePackCreate',
    label: 'wraps input',
    run: () => api.stylePackCreate(stylePackInput),
    command: 'style_pack_create',
    args: { input: stylePackInput },
  },
  {
    exportName: 'stylePackUpdate',
    label: 'sends id and input',
    run: () => api.stylePackUpdate('pack-1', stylePackInput),
    command: 'style_pack_update',
    args: { id: 'pack-1', input: stylePackInput },
  },
  {
    exportName: 'stylePackDeleteImpact',
    label: 'queries delete impact',
    run: () => api.stylePackDeleteImpact('pack-1'),
    command: 'style_pack_delete_impact',
    args: { id: 'pack-1' },
  },
  {
    exportName: 'stylePackDelete',
    label: 'deletes pack',
    run: () => api.stylePackDelete('pack-1'),
    command: 'style_pack_delete',
    args: { id: 'pack-1' },
  },
])

// ---------------------------------------------------------------------------
// Search providers, fetch pipeline, research, sources
// ---------------------------------------------------------------------------

const searchProviderInput = {
  name: 'Brave',
  kind: 'brave',
  baseUrl: 'https://search.example.test',
}
const searchProviderPatch = { id: 'sp-1', name: 'Brave Updated' }
const fetchConfig = {
  mode: 'auto',
  providerOrder: ['fp-1'],
  maxPages: 5,
}
const fetchProviderInput = {
  name: 'Local Reader',
  kind: 'jina',
  baseUrl: 'https://fetch.example.test',
}
const fetchProviderPatch = { id: 'fp-1', name: 'Reader Updated' }
const fetchTarget = { kind: 'provider', providerId: 'fp-1' }
const searchResultArg = {
  providerId: 'sp-1',
  expectedRevision: 4,
  query: 'tauri ipc',
  language: 'en',
  timeRange: 'week',
  maxResults: 10,
  strictLanguageFilter: true,
  searchId: 'search-1',
}
const researchRunArgs = {
  conversationId: 'conv-1',
  goal: 'Compare options',
  subquestions: ['What changed?', 'Who benefits?'],
  expectedOutput: 'Brief',
  providerId: 'sp-1',
  budgetLimit: 6,
  requestId: 'req-2',
}
const manifestInput = {
  entityKind: 'artifact',
  entityId: 'art-1',
  versionId: 'ver-1',
  content: '<h1>Hello</h1>',
}
const manualSearchArgs = {
  conversationId: 'conv-1',
  runId: 'run-1',
  callId: 'call-1',
  providerId: 'sp-1',
  expectedRevision: 2,
  query: 'citation policy',
  language: 'en',
  timeRange: 'month',
  maxResults: 5,
  strictLanguageFilter: false,
}

defineWrapperCases('Tauri API: web search, fetch, research & sources', [
  {
    exportName: 'searchProviderList',
    label: 'no args',
    run: () => api.searchProviderList(),
    command: 'search_provider_list',
    args: undefined,
  },
  {
    exportName: 'searchProviderCreate',
    label: 'wraps input',
    run: () => api.searchProviderCreate(searchProviderInput),
    command: 'search_provider_create',
    args: { input: searchProviderInput },
  },
  {
    exportName: 'searchProviderUpdate',
    label: 'wraps input',
    run: () => api.searchProviderUpdate(searchProviderPatch),
    command: 'search_provider_update',
    args: { input: searchProviderPatch },
  },
  {
    exportName: 'searchProviderDelete',
    label: 'deletes by id',
    run: () => api.searchProviderDelete('sp-1'),
    command: 'search_provider_delete',
    args: { id: 'sp-1' },
  },
  {
    exportName: 'searchProviderSetKey',
    label: 'sets key',
    run: () => api.searchProviderSetKey('sp-1', 'search-key'),
    command: 'search_provider_set_key',
    args: { id: 'sp-1', key: 'search-key' },
  },
  {
    exportName: 'searchProviderClearKey',
    label: 'clears key',
    run: () => api.searchProviderClearKey('sp-1'),
    command: 'search_provider_clear_key',
    args: { id: 'sp-1' },
  },
  {
    exportName: 'searchProviderTestPreview',
    label: 'reads test preview',
    run: () => api.searchProviderTestPreview('sp-1'),
    command: 'search_provider_test_preview',
    args: { id: 'sp-1' },
  },
  {
    exportName: 'searchProviderTest',
    label: 'tests provider',
    run: () => api.searchProviderTest('sp-1'),
    command: 'search_provider_test',
    args: { id: 'sp-1' },
  },
  {
    exportName: 'webSearchCancel',
    label: 'cancels search',
    run: () => api.webSearchCancel('search-1'),
    command: 'web_search_cancel',
    args: { searchId: 'search-1' },
  },
  {
    exportName: 'fetchOverviewGet',
    label: 'no args',
    run: () => api.fetchOverviewGet(),
    command: 'fetch_overview_get',
    args: undefined,
  },
  {
    exportName: 'fetchPipelineUpdate',
    label: 'wraps config',
    run: () => api.fetchPipelineUpdate(fetchConfig),
    command: 'fetch_pipeline_update',
    args: { config: fetchConfig },
  },
  {
    exportName: 'fetchProviderCreate',
    label: 'wraps input',
    run: () => api.fetchProviderCreate(fetchProviderInput),
    command: 'fetch_provider_create',
    args: { input: fetchProviderInput },
  },
  {
    exportName: 'fetchProviderUpdate',
    label: 'wraps input',
    run: () => api.fetchProviderUpdate(fetchProviderPatch),
    command: 'fetch_provider_update',
    args: { input: fetchProviderPatch },
  },
  {
    exportName: 'fetchProviderSetKey',
    label: 'sets key',
    run: () => api.fetchProviderSetKey('fp-1', 'fetch-key'),
    command: 'fetch_provider_set_key',
    args: { id: 'fp-1', key: 'fetch-key' },
  },
  {
    exportName: 'fetchProviderClearKey',
    label: 'clears key',
    run: () => api.fetchProviderClearKey('fp-1'),
    command: 'fetch_provider_clear_key',
    args: { id: 'fp-1' },
  },
  {
    exportName: 'fetchProviderDelete',
    label: 'deletes provider',
    run: () => api.fetchProviderDelete('fp-1'),
    command: 'fetch_provider_delete',
    args: { id: 'fp-1' },
  },
  {
    exportName: 'fetchProviderTestPreview',
    label: 'reads test preview',
    run: () => api.fetchProviderTestPreview('fp-1'),
    command: 'fetch_provider_test_preview',
    args: { id: 'fp-1' },
  },
  {
    exportName: 'fetchProviderTest',
    label: 'tests provider',
    run: () => api.fetchProviderTest('fp-1'),
    command: 'fetch_provider_test',
    args: { id: 'fp-1' },
  },
  {
    exportName: 'fetchReusedTestPreview',
    label: 'wraps target',
    run: () => api.fetchReusedTestPreview(fetchTarget),
    command: 'fetch_reused_test_preview',
    args: { target: fetchTarget },
  },
  {
    exportName: 'fetchReusedTest',
    label: 'wraps target',
    run: () => api.fetchReusedTest(fetchTarget),
    command: 'fetch_reused_test',
    args: { target: fetchTarget },
  },
  {
    exportName: 'webSearchExecute',
    label: 'defaults optional fields to null',
    run: () => api.webSearchExecute('sp-1', 4, 'tauri ipc'),
    command: 'web_search_execute',
    args: {
      providerId: 'sp-1',
      expectedRevision: 4,
      query: 'tauri ipc',
      language: null,
      timeRange: null,
      maxResults: null,
      strictLanguageFilter: null,
      searchId: null,
    },
  },
  {
    exportName: 'webSearchExecute',
    label: 'explicit optional fields',
    run: () =>
      api.webSearchExecute(
        'sp-1',
        4,
        'tauri ipc',
        'en',
        'week',
        10,
        true,
        'search-1',
      ),
    command: 'web_search_execute',
    args: searchResultArg,
  },
  {
    exportName: 'researchRunCreate',
    label: 'defaults optional fields to null',
    run: () => api.researchRunCreate('conv-1', 'Compare options'),
    command: 'research_run_create',
    args: {
      conversationId: 'conv-1',
      goal: 'Compare options',
      subquestions: null,
      expectedOutput: null,
      providerId: null,
      budgetLimit: null,
      requestId: null,
    },
  },
  {
    exportName: 'researchRunCreate',
    label: 'explicit optional fields',
    run: () =>
      api.researchRunCreate(
        'conv-1',
        'Compare options',
        ['What changed?', 'Who benefits?'],
        'Brief',
        'sp-1',
        6,
        'req-2',
      ),
    command: 'research_run_create',
    args: researchRunArgs,
  },
  {
    exportName: 'researchRunGet',
    label: 'gets detail',
    run: () => api.researchRunGet('run-1'),
    command: 'research_run_get',
    args: { runId: 'run-1' },
  },
  {
    exportName: 'researchRunList',
    label: 'lists for conversation',
    run: () => api.researchRunList('conv-1'),
    command: 'research_run_list',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'researchRunConfirm',
    label: 'defaults budgetLimit to null',
    run: () => api.researchRunConfirm('run-1'),
    command: 'research_run_confirm',
    args: { runId: 'run-1', budgetLimit: null },
  },
  {
    exportName: 'researchRunConfirm',
    label: 'explicit budgetLimit',
    run: () => api.researchRunConfirm('run-1', 12),
    command: 'research_run_confirm',
    args: { runId: 'run-1', budgetLimit: 12 },
  },
  {
    exportName: 'researchRunAdvance',
    label: 'advances stage',
    run: () => api.researchRunAdvance('run-1', 'searching'),
    command: 'research_run_advance',
    args: { runId: 'run-1', stage: 'searching' },
  },
  {
    exportName: 'researchRunUpdateBudget',
    label: 'updates budget',
    run: () => api.researchRunUpdateBudget('run-1', 20),
    command: 'research_run_update_budget',
    args: { runId: 'run-1', budgetLimit: 20 },
  },
  {
    exportName: 'researchRunResumeConfirm',
    label: 'defaults goal and budgetLimit to null',
    run: () => api.researchRunResumeConfirm('run-1'),
    command: 'research_run_resume_confirm',
    args: { runId: 'run-1', goal: null, budgetLimit: null },
  },
  {
    exportName: 'researchRunResumeConfirm',
    label: 'explicit goal and budgetLimit',
    run: () => api.researchRunResumeConfirm('run-1', 'Refined goal', 8),
    command: 'research_run_resume_confirm',
    args: { runId: 'run-1', goal: 'Refined goal', budgetLimit: 8 },
  },
  {
    exportName: 'researchRunCancel',
    label: 'cancels run',
    run: () => api.researchRunCancel('run-1'),
    command: 'research_run_cancel',
    args: { runId: 'run-1' },
  },
  {
    exportName: 'researchRunReject',
    label: 'rejects run',
    run: () => api.researchRunReject('run-1'),
    command: 'research_run_reject',
    args: { runId: 'run-1' },
  },
  {
    exportName: 'sourcesForMessage',
    label: 'reads sources',
    run: () => api.sourcesForMessage('msg-1'),
    command: 'sources_for_message',
    args: { messageId: 'msg-1' },
  },
  {
    exportName: 'sourcesForMessages',
    label: 'reads batch sources',
    run: () => api.sourcesForMessages('conv-1', ['msg-1', 'msg-2']),
    command: 'sources_for_messages',
    args: { conversationId: 'conv-1', messageIds: ['msg-1', 'msg-2'] },
  },
  {
    exportName: 'sourcesForArtifactVersion',
    label: 'reads version sources',
    run: () => api.sourcesForArtifactVersion('art-1', 'ver-1'),
    command: 'sources_for_artifact_version',
    args: { artifactId: 'art-1', versionId: 'ver-1' },
  },
  {
    exportName: 'sourcesExportManifest',
    label: 'explicit versionId',
    run: () =>
      api.sourcesExportManifest('artifact', 'art-1', 'ver-1', '<h1>Hello</h1>'),
    command: 'sources_export_manifest',
    args: manifestInput,
  },
  {
    exportName: 'sourcesExportManifest',
    label: 'null versionId',
    run: () =>
      api.sourcesExportManifest('artifact', 'art-1', null, '<h1>Hello</h1>'),
    command: 'sources_export_manifest',
    args: {
      entityKind: 'artifact',
      entityId: 'art-1',
      versionId: null,
      content: '<h1>Hello</h1>',
    },
  },
  {
    exportName: 'manualSearchWithSnapshot',
    label: 'defaults optional fields to null',
    run: () =>
      api.manualSearchWithSnapshot(
        'conv-1',
        'run-1',
        'call-1',
        'sp-1',
        2,
        'citation policy',
      ),
    command: 'manual_search_with_snapshot',
    args: {
      conversationId: 'conv-1',
      runId: 'run-1',
      callId: 'call-1',
      providerId: 'sp-1',
      expectedRevision: 2,
      query: 'citation policy',
      language: null,
      timeRange: null,
      maxResults: null,
      strictLanguageFilter: null,
    },
  },
  {
    exportName: 'manualSearchWithSnapshot',
    label: 'explicit optional fields',
    run: () =>
      api.manualSearchWithSnapshot(
        'conv-1',
        'run-1',
        'call-1',
        'sp-1',
        2,
        'citation policy',
        'en',
        'month',
        5,
        false,
      ),
    command: 'manual_search_with_snapshot',
    args: manualSearchArgs,
  },
])

// ---------------------------------------------------------------------------
// Capability catalog & backup/restore
// ---------------------------------------------------------------------------

defineWrapperCases('Tauri API: capability catalog & backup', [
  {
    exportName: 'capabilityCatalogStatus',
    label: 'no args',
    run: () => api.capabilityCatalogStatus(),
    command: 'capability_catalog_status',
    args: undefined,
  },
  {
    exportName: 'capabilityCatalogSync',
    label: 'no args',
    run: () => api.capabilityCatalogSync(),
    command: 'capability_catalog_sync',
    args: undefined,
  },
  {
    exportName: 'backupPickExportPath',
    label: 'defaults defaultFileName to null',
    run: () => api.backupPickExportPath(),
    command: 'backup_pick_export_path',
    args: { defaultFileName: null },
  },
  {
    exportName: 'backupPickExportPath',
    label: 'explicit defaultFileName',
    run: () => api.backupPickExportPath('musecanvas-backup'),
    command: 'backup_pick_export_path',
    args: { defaultFileName: 'musecanvas-backup' },
  },
  {
    exportName: 'backupPickRestorePath',
    label: 'no args',
    run: () => api.backupPickRestorePath(),
    command: 'backup_pick_restore_path',
    args: undefined,
  },
  {
    exportName: 'backupExport',
    label: 'defaults allowOverwrite to false',
    run: () => api.backupExport('C:/backups/muse.zip'),
    command: 'backup_export',
    args: { destinationPath: 'C:/backups/muse.zip', allowOverwrite: false },
  },
  {
    exportName: 'backupExport',
    label: 'explicit allowOverwrite',
    run: () => api.backupExport('C:/backups/muse.zip', true),
    command: 'backup_export',
    args: { destinationPath: 'C:/backups/muse.zip', allowOverwrite: true },
  },
  {
    exportName: 'backupInspectArchive',
    label: 'inspects archive',
    run: () => api.backupInspectArchive('C:/backups/muse.zip'),
    command: 'backup_inspect_archive',
    args: { archivePath: 'C:/backups/muse.zip' },
  },
  {
    exportName: 'backupRestoreConfirm',
    label: 'confirms restore with expected sha',
    run: () => api.backupRestoreConfirm('C:/backups/muse.zip', 'abc123'),
    command: 'backup_restore_confirm',
    args: { archivePath: 'C:/backups/muse.zip', expectedArchiveSha256: 'abc123' },
  },
])

// ---------------------------------------------------------------------------
// MCP, Codex OAuth, memory, task progress, compute
// ---------------------------------------------------------------------------

const mcpInput = { name: 'filesystem', command: 'npx', args: ['-y', 'mcp-server-fs'] }
const memoryInput = { content: 'Prefer concise answers', category: 'style' }
const memoryPatch = { id: 'mem-1', content: 'Prefer very concise answers', category: 'style' }

defineWrapperCases('Tauri API: MCP, Codex, memory, tasks & compute', [
  {
    exportName: 'mcpServerList',
    label: 'no args',
    run: () => api.mcpServerList(),
    command: 'mcp_server_list',
    args: undefined,
  },
  {
    exportName: 'mcpServerSave',
    label: 'wraps input',
    run: () => api.mcpServerSave(mcpInput),
    command: 'mcp_server_save',
    args: { input: mcpInput },
  },
  {
    exportName: 'mcpServerRemove',
    label: 'removes server',
    run: () => api.mcpServerRemove('srv-1'),
    command: 'mcp_server_remove',
    args: { serverId: 'srv-1' },
  },
  {
    exportName: 'mcpServerConnect',
    label: 'connects server',
    run: () => api.mcpServerConnect('srv-1'),
    command: 'mcp_server_connect',
    args: { serverId: 'srv-1' },
  },
  {
    exportName: 'mcpServerDisconnect',
    label: 'disconnects server',
    run: () => api.mcpServerDisconnect('srv-1'),
    command: 'mcp_server_disconnect',
    args: { serverId: 'srv-1' },
  },
  {
    exportName: 'mcpServerSetCredential',
    label: 'sets credential',
    run: () => api.mcpServerSetCredential('srv-1', 'token', 'secret-value'),
    command: 'mcp_server_set_credential',
    args: { serverId: 'srv-1', name: 'token', secret: 'secret-value' },
  },
  {
    exportName: 'mcpServerClearCredential',
    label: 'clears credential',
    run: () => api.mcpServerClearCredential('srv-1', 'token'),
    command: 'mcp_server_clear_credential',
    args: { serverId: 'srv-1', name: 'token' },
  },
  {
    exportName: 'openExternalUrl',
    label: 'opens url',
    run: () => api.openExternalUrl('https://example.test/docs'),
    command: 'open_external_url',
    args: { url: 'https://example.test/docs' },
  },
  {
    exportName: 'codexLoginStart',
    label: 'defaults providerId to null',
    run: () => api.codexLoginStart(),
    command: 'codex_login_start',
    args: { providerId: null },
  },
  {
    exportName: 'codexLoginStart',
    label: 'explicit providerId',
    run: () => api.codexLoginStart('prov-1'),
    command: 'codex_login_start',
    args: { providerId: 'prov-1' },
  },
  {
    exportName: 'codexLoginStatus',
    label: 'reads login status',
    run: () => api.codexLoginStatus('login-1'),
    command: 'codex_login_status',
    args: { loginId: 'login-1' },
  },
  {
    exportName: 'codexLoginCompleteUrl',
    label: 'completes callback url',
    run: () => api.codexLoginCompleteUrl('login-1', 'http://localhost/callback?code=abc'),
    command: 'codex_login_complete_url',
    args: { loginId: 'login-1', callbackUrl: 'http://localhost/callback?code=abc' },
  },
  {
    exportName: 'codexLoginCancel',
    label: 'cancels login',
    run: () => api.codexLoginCancel('login-1'),
    command: 'codex_login_cancel',
    args: { loginId: 'login-1' },
  },
  {
    exportName: 'codexLogout',
    label: 'logs out provider',
    run: () => api.codexLogout('prov-1'),
    command: 'codex_logout',
    args: { providerId: 'prov-1' },
  },
  {
    exportName: 'smartSettings',
    label: 'defaults session and value to null',
    run: () => api.smartSettings(),
    command: 'smart_settings',
    args: { session: null, value: null },
  },
  {
    exportName: 'smartSettings',
    label: 'explicit session and value',
    run: () => api.smartSettings('session-1', true),
    command: 'smart_settings',
    args: { session: 'session-1', value: true },
  },
  {
    exportName: 'memoryChanges',
    label: 'lists changes for session',
    run: () => api.memoryChanges('session-1'),
    command: 'memory_changes',
    args: { session: 'session-1' },
  },
  {
    exportName: 'memoryUndo',
    label: 'undoes change',
    run: () => api.memoryUndo('msg-1', 'id-1'),
    command: 'memory_undo',
    args: { messageId: 'msg-1', id: 'id-1' },
  },
  {
    exportName: 'memoryList',
    label: 'no args',
    run: () => api.memoryList(),
    command: 'memory_list',
    args: undefined,
  },
  {
    exportName: 'memoryCreate',
    label: 'defaults sourceConversationId to null',
    run: () => api.memoryCreate(memoryInput),
    command: 'memory_create',
    args: { input: memoryInput, sourceConversationId: null },
  },
  {
    exportName: 'memoryCreate',
    label: 'explicit sourceConversationId',
    run: () => api.memoryCreate(memoryInput, 'conv-1'),
    command: 'memory_create',
    args: { input: memoryInput, sourceConversationId: 'conv-1' },
  },
  {
    exportName: 'memoryUpdate',
    label: 'wraps patch',
    run: () => api.memoryUpdate(memoryPatch),
    command: 'memory_update',
    args: { patch: memoryPatch },
  },
  {
    exportName: 'memoryDelete',
    label: 'deletes memory',
    run: () => api.memoryDelete('mem-1'),
    command: 'memory_delete',
    args: { id: 'mem-1' },
  },
  {
    exportName: 'memoryClearAll',
    label: 'no args',
    run: () => api.memoryClearAll(),
    command: 'memory_clear_all',
    args: undefined,
  },
  {
    exportName: 'memoryProposalList',
    label: 'lists proposals',
    run: () => api.memoryProposalList('conv-1'),
    command: 'memory_proposal_list',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'memoryProposalConfirm',
    label: 'defaults edited fields to null',
    run: () => api.memoryProposalConfirm('prop-1'),
    command: 'memory_proposal_confirm',
    args: {
      proposalId: 'prop-1',
      editedContent: null,
      editedCategory: null,
    },
  },
  {
    exportName: 'memoryProposalConfirm',
    label: 'explicit edited fields',
    run: () => api.memoryProposalConfirm('prop-1', 'Edited content', 'constraints'),
    command: 'memory_proposal_confirm',
    args: {
      proposalId: 'prop-1',
      editedContent: 'Edited content',
      editedCategory: 'constraints',
    },
  },
  {
    exportName: 'memoryProposalReject',
    label: 'rejects proposal',
    run: () => api.memoryProposalReject('prop-1'),
    command: 'memory_proposal_reject',
    args: { proposalId: 'prop-1' },
  },
  {
    exportName: 'taskProgressList',
    label: 'lists tasks',
    run: () => api.taskProgressList('conv-1'),
    command: 'task_progress_list',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'taskProgressCancel',
    label: 'cancels task',
    run: () => api.taskProgressCancel('conv-1', 'task-1'),
    command: 'task_progress_cancel',
    args: { conversationId: 'conv-1', taskId: 'task-1' },
  },
  {
    exportName: 'taskProgressPrepareResume',
    label: 'prepares resume context',
    run: () => api.taskProgressPrepareResume('conv-1', 'task-1'),
    command: 'task_progress_prepare_resume',
    args: { conversationId: 'conv-1', taskId: 'task-1' },
  },
  {
    exportName: 'taskProgressDismiss',
    label: 'dismisses task',
    run: () => api.taskProgressDismiss('conv-1', 'task-1'),
    command: 'task_progress_dismiss',
    args: { conversationId: 'conv-1', taskId: 'task-1' },
  },
  {
    exportName: 'computePlatformStatus',
    label: 'no args',
    run: () => api.computePlatformStatus(),
    command: 'compute_platform_status',
    args: undefined,
  },
])

// ---------------------------------------------------------------------------
// Artifact version metadata, branching, previews & export (A02-A07)
// ---------------------------------------------------------------------------

defineWrapperCases('Tauri API: version metadata, branching, previews & export', [
  {
    exportName: 'artifactSetVersionMeta',
    label: 'defaults label, clearLabel and milestone',
    run: () => api.artifactSetVersionMeta('conv-1', 'art-1', 'ver-1'),
    command: 'artifact_set_version_meta',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: 'ver-1',
      label: null,
      clearLabel: false,
      milestone: null,
    },
  },
  {
    exportName: 'artifactSetVersionMeta',
    label: 'explicit label and milestone',
    run: () =>
      api.artifactSetVersionMeta('conv-1', 'art-1', 'ver-1', 'Stable', false, true),
    command: 'artifact_set_version_meta',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: 'ver-1',
      label: 'Stable',
      clearLabel: false,
      milestone: true,
    },
  },
  {
    exportName: 'artifactBranch',
    label: 'defaults branchLabel and title to null',
    run: () => api.artifactBranch('conv-1', 'art-1', 'ver-1', '<h1>Branch</h1>'),
    command: 'artifact_branch',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      fromVersionId: 'ver-1',
      branchLabel: null,
      content: '<h1>Branch</h1>',
      title: null,
    },
  },
  {
    exportName: 'artifactBranch',
    label: 'explicit branchLabel and title',
    run: () =>
      api.artifactBranch(
        'conv-1',
        'art-1',
        'ver-1',
        '<h1>Branch</h1>',
        'Experiment',
        'Alt title',
      ),
    command: 'artifact_branch',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      fromVersionId: 'ver-1',
      branchLabel: 'Experiment',
      content: '<h1>Branch</h1>',
      title: 'Alt title',
    },
  },
  {
    exportName: 'artifactCompareMulti',
    label: 'forwards compare ids',
    run: () => api.artifactCompareMulti('conv-1', 'art-1', 'ver-1', ['ver-2', 'ver-3']),
    command: 'artifact_compare_multi',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      compareIds: ['ver-2', 'ver-3'],
    },
  },
  {
    exportName: 'artifactPreviewMeasure',
    label: 'defaults maxSingleHeight to null',
    run: () => api.artifactPreviewMeasure('<h1>Hi</h1>', 800, 600),
    command: 'artifact_preview_measure',
    args: {
      html: '<h1>Hi</h1>',
      viewportWidth: 800,
      viewportHeight: 600,
      maxSingleHeight: null,
    },
  },
  {
    exportName: 'artifactPreviewMeasure',
    label: 'explicit maxSingleHeight',
    run: () => api.artifactPreviewMeasure('<h1>Hi</h1>', 1024, 768, 2000),
    command: 'artifact_preview_measure',
    args: {
      html: '<h1>Hi</h1>',
      viewportWidth: 1024,
      viewportHeight: 768,
      maxSingleHeight: 2000,
    },
  },
  {
    exportName: 'artifactExportPreview',
    label: 'defaults optional fields to null',
    run: () => api.artifactExportPreview('conv-1', 'art-1', 'pdf'),
    command: 'artifact_export_preview',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: null,
      mode: 'pdf',
      pageBreaks: null,
      knownLocalPaths: null,
      pdfHtml: null,
    },
  },
  {
    exportName: 'artifactExportPreview',
    label: 'explicit optional fields',
    run: () =>
      api.artifactExportPreview(
        'conv-1',
        'art-1',
        'pdf',
        'ver-2',
        [1, 2],
        ['C:/local/logo.png'],
        '<html>pdf</html>',
      ),
    command: 'artifact_export_preview',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: 'ver-2',
      mode: 'pdf',
      pageBreaks: [1, 2],
      knownLocalPaths: ['C:/local/logo.png'],
      pdfHtml: '<html>pdf</html>',
    },
  },
  {
    exportName: 'artifactExportZip',
    label: 'defaults versionId, allowOverwrite and localAssets',
    run: () => api.artifactExportZip('conv-1', 'art-1', 'C:/out/site.zip'),
    command: 'artifact_export_zip',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: null,
      targetPath: 'C:/out/site.zip',
      allowOverwrite: false,
      localAssets: null,
    },
  },
  {
    exportName: 'artifactExportZip',
    label: 'explicit versionId, allowOverwrite and localAssets',
    run: () =>
      api.artifactExportZip(
        'conv-1',
        'art-1',
        'C:/out/site.zip',
        'ver-2',
        true,
        [['img/logo.png', 'C:/assets/logo.png']],
      ),
    command: 'artifact_export_zip',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: 'ver-2',
      targetPath: 'C:/out/site.zip',
      allowOverwrite: true,
      localAssets: [['img/logo.png', 'C:/assets/logo.png']],
    },
  },
])

// ---------------------------------------------------------------------------
// Shortcuts, favorites, smart filters, batches, trash & detached windows (A08-A13)
// ---------------------------------------------------------------------------

const shortcutBindingList = [
  { commandId: 'newConversation', scope: 'global', chord: 'CommandOrControl+N' },
]
const smartFilterAst = { all: [{ field: 'title', contains: 'Plan' }] }
const batchInput = {
  ids: ['conv-1', 'conv-2'],
  action: 'archive',
  target: null,
  requestId: 'batch-1',
}
const purgeInput = { conversationId: 'conv-1', purgeConfirmed: true }
const detachedBounds = { x: 100, y: 80, width: 1200, height: 800 }
const captureRequest = {
  region: { x: 0, y: 0, width: 640, height: 480 },
  includeCursor: true,
}
const captureAnnotation = {
  tempId: 'temp-1',
  strokes: [{ points: [[10, 10], [20, 20]], color: '#ff0000', width: 2 }],
  redactions: [{ x: 5, y: 5, width: 40, height: 20 }],
}

defineWrapperCases('Tauri API: shortcuts, favorites, filters, batches, trash & windows', [
  {
    exportName: 'shortcutBindingsGet',
    label: 'no args',
    run: () => api.shortcutBindingsGet(),
    command: 'shortcut_bindings_get',
    args: undefined,
  },
  {
    exportName: 'shortcutBindingsSet',
    label: 'wraps bindings',
    run: () => api.shortcutBindingsSet(shortcutBindingList),
    command: 'shortcut_bindings_set',
    args: { bindings: shortcutBindingList },
  },
  {
    exportName: 'messageSetFavorite',
    label: 'sets favorite flag',
    run: () => api.messageSetFavorite('msg-1', true),
    command: 'message_set_favorite',
    args: { messageId: 'msg-1', favorite: true },
  },
  {
    exportName: 'messageListFavorites',
    label: 'defaults projectId to null',
    run: () => api.messageListFavorites(),
    command: 'message_list_favorites',
    args: { projectId: null },
  },
  {
    exportName: 'messageListFavorites',
    label: 'explicit projectId',
    run: () => api.messageListFavorites('project-1'),
    command: 'message_list_favorites',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'smartFilterList',
    label: 'defaults projectId to null',
    run: () => api.smartFilterList(),
    command: 'smart_filter_list',
    args: { projectId: null },
  },
  {
    exportName: 'smartFilterList',
    label: 'explicit projectId',
    run: () => api.smartFilterList('project-1'),
    command: 'smart_filter_list',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'smartFilterSave',
    label: 'defaults projectId and id to null',
    run: () => api.smartFilterSave('Planned', smartFilterAst),
    command: 'smart_filter_save',
    args: { id: null, name: 'Planned', projectId: null, filterAst: smartFilterAst },
  },
  {
    exportName: 'smartFilterSave',
    label: 'explicit projectId and id',
    run: () => api.smartFilterSave('Planned', smartFilterAst, 'project-1', 'filter-1'),
    command: 'smart_filter_save',
    args: {
      id: 'filter-1',
      name: 'Planned',
      projectId: 'project-1',
      filterAst: smartFilterAst,
    },
  },
  {
    exportName: 'smartFilterDelete',
    label: 'deletes by id',
    run: () => api.smartFilterDelete('filter-1'),
    command: 'smart_filter_delete',
    args: { id: 'filter-1' },
  },
  {
    exportName: 'conversationBatchAction',
    label: 'wraps input',
    run: () => api.conversationBatchAction(batchInput),
    command: 'conversation_batch_action',
    args: { input: batchInput },
  },
  {
    exportName: 'conversationPickExportDir',
    label: 'no args',
    run: () => api.conversationPickExportDir(),
    command: 'conversation_pick_export_dir',
    args: undefined,
  },
  {
    exportName: 'conversationListTrash',
    label: 'no args',
    run: () => api.conversationListTrash(),
    command: 'conversation_list_trash',
    args: undefined,
  },
  {
    exportName: 'conversationTrash',
    label: 'moves conversation to trash',
    run: () => api.conversationTrash('conv-1'),
    command: 'conversation_trash',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'conversationRestore',
    label: 'defaults fallbackProjectId to null',
    run: () => api.conversationRestore('conv-1'),
    command: 'conversation_restore',
    args: { conversationId: 'conv-1', fallbackProjectId: null },
  },
  {
    exportName: 'conversationRestore',
    label: 'explicit fallbackProjectId',
    run: () => api.conversationRestore('conv-1', 'project-1'),
    command: 'conversation_restore',
    args: { conversationId: 'conv-1', fallbackProjectId: 'project-1' },
  },
  {
    exportName: 'conversationPurge',
    label: 'wraps input',
    run: () => api.conversationPurge(purgeInput),
    command: 'conversation_purge',
    args: { input: purgeInput },
  },
  {
    exportName: 'windowDetachConversation',
    label: 'defaults viewMode and bounds to null',
    run: () => api.windowDetachConversation('conv-1'),
    command: 'window_detach_conversation',
    args: { conversationId: 'conv-1', viewMode: null, bounds: null },
  },
  {
    exportName: 'windowDetachConversation',
    label: 'explicit viewMode and bounds',
    run: () => api.windowDetachConversation('conv-1', 'focus', detachedBounds),
    command: 'window_detach_conversation',
    args: { conversationId: 'conv-1', viewMode: 'focus', bounds: detachedBounds },
  },
  {
    exportName: 'windowReclaimBounds',
    label: 'defaults screen dimensions to null',
    run: () => api.windowReclaimBounds('win-1', detachedBounds),
    command: 'window_reclaim_bounds',
    args: {
      windowId: 'win-1',
      bounds: detachedBounds,
      screenWidth: null,
      screenHeight: null,
    },
  },
  {
    exportName: 'windowReclaimBounds',
    label: 'explicit screen dimensions',
    run: () => api.windowReclaimBounds('win-1', detachedBounds, 1920, 1080),
    command: 'window_reclaim_bounds',
    args: {
      windowId: 'win-1',
      bounds: detachedBounds,
      screenWidth: 1920,
      screenHeight: 1080,
    },
  },
  {
    exportName: 'windowSummonMain',
    label: 'no args',
    run: () => api.windowSummonMain(),
    command: 'window_summon_main',
    args: undefined,
  },
  {
    exportName: 'windowGlobalShortcutGet',
    label: 'no args',
    run: () => api.windowGlobalShortcutGet(),
    command: 'window_global_shortcut_get',
    args: undefined,
  },
  {
    exportName: 'windowGlobalShortcutSet',
    label: 'sets enabled and chord',
    run: () => api.windowGlobalShortcutSet(true, 'CommandOrControl+Shift+Space'),
    command: 'window_global_shortcut_set',
    args: { enabled: true, chord: 'CommandOrControl+Shift+Space' },
  },
  {
    exportName: 'captureScreenRegion',
    label: 'wraps request',
    run: () => api.captureScreenRegion(captureRequest),
    command: 'capture_screen_region',
    args: { request: captureRequest },
  },
  {
    exportName: 'captureCommitAnnotated',
    label: 'defaults flattenedPngBase64 to null',
    run: () => api.captureCommitAnnotated(captureAnnotation),
    command: 'capture_commit_annotated',
    args: { annotation: captureAnnotation, flattenedPngBase64: null },
  },
  {
    exportName: 'captureCommitAnnotated',
    label: 'explicit flattened png',
    run: () => api.captureCommitAnnotated(captureAnnotation, 'iVBORw0KGgo='),
    command: 'capture_commit_annotated',
    args: { annotation: captureAnnotation, flattenedPngBase64: 'iVBORw0KGgo=' },
  },
  {
    exportName: 'captureCancelTemp',
    label: 'cancels temp capture',
    run: () => api.captureCancelTemp('temp-1'),
    command: 'capture_cancel_temp',
    args: { tempId: 'temp-1' },
  },
])

// ---------------------------------------------------------------------------
// Tabs, message branching, mentions, brands, templates, context & ephemeral (B01-B07)
// ---------------------------------------------------------------------------

const tabLayout = {
  conversationId: 'conv-1',
  tabIds: ['art-1', 'art-2'],
  pinned: ['art-1'],
  split: true,
  activeId: 'art-1',
  expanded: true,
}
const mentionRef = {
  kind: 'artifactVersion',
  id: 'art-1',
  versionId: 'ver-1',
  scope: 'conversation',
  excerptHash: 'hash-1',
  label: 'Artifact',
  valid: true,
}
const brandPalette = { primary: '#3366ff', surface: '#ffffff' }
const brandFontRefs = ['font-1']
const brandAssetIds = ['asset-1']
const templateInput = {
  name: 'Brief',
  artifactType: 'html',
  content: '<h1>{{title}}</h1>',
  params: [{ key: 'title', label: 'Title', kind: 'string', required: true }],
  defaults: { title: 'Hello' },
  assetHashes: ['abc123'],
}
const previewAttachments = [{ sliceId: 'slice-1', assetId: 'asset-1' }]
const previewSources = [{ sourceId: 'src-1', title: 'Spec' }]
const previewEditTarget = { artifactId: 'art-1', versionId: 'ver-1', target: editTarget }
const previewArtifactContext = { artifactId: 'art-1', versionId: 'ver-1' }

defineWrapperCases('Tauri API: tabs, branching, mentions, brands, templates, context & ephemeral', [
  {
    exportName: 'artifactTabsGet',
    label: 'reads tabs for conversation',
    run: () => api.artifactTabsGet('conv-1'),
    command: 'artifact_tabs_get',
    args: { conversationId: 'conv-1' },
  },
  {
    exportName: 'artifactTabsSave',
    label: 'wraps layout',
    run: () => api.artifactTabsSave(tabLayout),
    command: 'artifact_tabs_save',
    args: { layout: tabLayout },
  },
  {
    exportName: 'chatBranchRetry',
    label: 'defaults content and requestId to null',
    run: () => api.chatBranchRetry('conv-1', 'msg-1', 'model-1'),
    command: 'chat_branch_retry',
    args: {
      conversationId: 'conv-1',
      parentMessageId: 'msg-1',
      modelId: 'model-1',
      content: null,
      requestId: null,
    },
  },
  {
    exportName: 'chatBranchRetry',
    label: 'explicit content and requestId',
    run: () =>
      api.chatBranchRetry('conv-1', 'msg-1', 'model-1', 'Retry text', 'req-1'),
    command: 'chat_branch_retry',
    args: {
      conversationId: 'conv-1',
      parentMessageId: 'msg-1',
      modelId: 'model-1',
      content: 'Retry text',
      requestId: 'req-1',
    },
  },
  {
    exportName: 'messageSelectVariant',
    label: 'selects variant',
    run: () => api.messageSelectVariant('conv-1', 'msg-1', 'variant-2'),
    command: 'message_select_variant',
    args: { conversationId: 'conv-1', parentMessageId: 'msg-1', variantId: 'variant-2' },
  },
  {
    exportName: 'mentionSearchCandidates',
    label: 'defaults kind to null',
    run: () => api.mentionSearchCandidates('conv-1', 'art'),
    command: 'mention_search_candidates',
    args: { conversationId: 'conv-1', query: 'art', kind: null },
  },
  {
    exportName: 'mentionSearchCandidates',
    label: 'explicit kind',
    run: () => api.mentionSearchCandidates('conv-1', 'art', 'artifactVersion'),
    command: 'mention_search_candidates',
    args: { conversationId: 'conv-1', query: 'art', kind: 'artifactVersion' },
  },
  {
    exportName: 'mentionResolveAndVerify',
    label: 'wraps mentions',
    run: () => api.mentionResolveAndVerify('conv-1', [mentionRef]),
    command: 'mention_resolve_and_verify',
    args: { conversationId: 'conv-1', mentions: [mentionRef] },
  },
  {
    exportName: 'projectBrandGet',
    label: 'reads brand profile',
    run: () => api.projectBrandGet('project-1'),
    command: 'project_brand_get',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'projectBrandSave',
    label: 'wraps brand fields',
    run: () =>
      api.projectBrandSave('project-1', brandPalette, brandFontRefs, brandAssetIds),
    command: 'project_brand_save',
    args: {
      projectId: 'project-1',
      palette: brandPalette,
      fontRefs: brandFontRefs,
      assetIds: brandAssetIds,
    },
  },
  {
    exportName: 'projectBrandPreviewDiff',
    label: 'wraps brand fields',
    run: () =>
      api.projectBrandPreviewDiff(
        'project-1',
        brandPalette,
        brandFontRefs,
        brandAssetIds,
      ),
    command: 'project_brand_preview_diff',
    args: {
      projectId: 'project-1',
      palette: brandPalette,
      fontRefs: brandFontRefs,
      assetIds: brandAssetIds,
    },
  },
  {
    exportName: 'templateList',
    label: 'no args',
    run: () => api.templateList(),
    command: 'template_list',
    args: undefined,
  },
  {
    exportName: 'templateSave',
    label: 'wraps input',
    run: () => api.templateSave(templateInput),
    command: 'template_save',
    args: { input: templateInput },
  },
  {
    exportName: 'templateRender',
    label: 'forwards id and values',
    run: () => api.templateRender('template-1', { title: 'Hello' }),
    command: 'template_render',
    args: { id: 'template-1', values: { title: 'Hello' } },
  },
  {
    exportName: 'templateExport',
    label: 'exports by id',
    run: () => api.templateExport('template-1'),
    command: 'template_export',
    args: { id: 'template-1' },
  },
  {
    exportName: 'templateImport',
    label: 'forwards raw json',
    run: () => api.templateImport('{"name":"Brief"}'),
    command: 'template_import',
    args: { rawJson: '{"name":"Brief"}' },
  },
  {
    exportName: 'contextPlanInspect',
    label: 'defaults modelId to null',
    run: () => api.contextPlanInspect('conv-1'),
    command: 'context_plan_inspect',
    args: { conversationId: 'conv-1', modelId: null },
  },
  {
    exportName: 'contextPlanInspect',
    label: 'explicit modelId',
    run: () => api.contextPlanInspect('conv-1', 'model-1'),
    command: 'context_plan_inspect',
    args: { conversationId: 'conv-1', modelId: 'model-1' },
  },
  {
    exportName: 'contextItemSetPolicy',
    label: 'defaults tokenEstimate and modelId to null',
    run: () => api.contextItemSetPolicy('conv-1', 'item-1', 'message', true, false),
    command: 'context_item_set_policy',
    args: {
      conversationId: 'conv-1',
      itemId: 'item-1',
      itemKind: 'message',
      pinned: true,
      excluded: false,
      tokenEstimate: null,
      modelId: null,
    },
  },
  {
    exportName: 'contextItemSetPolicy',
    label: 'explicit tokenEstimate and modelId',
    run: () =>
      api.contextItemSetPolicy(
        'conv-1',
        'item-1',
        'message',
        false,
        true,
        1200,
        'model-1',
      ),
    command: 'context_item_set_policy',
    args: {
      conversationId: 'conv-1',
      itemId: 'item-1',
      itemKind: 'message',
      pinned: false,
      excluded: true,
      tokenEstimate: 1200,
      modelId: 'model-1',
    },
  },
  {
    exportName: 'contextSummaryUpdate',
    label: 'defaults undo and modelId',
    run: () => api.contextSummaryUpdate('conv-1', 'Summary'),
    command: 'context_summary_update',
    args: {
      conversationId: 'conv-1',
      summaryText: 'Summary',
      undo: false,
      modelId: null,
    },
  },
  {
    exportName: 'contextSummaryUpdate',
    label: 'explicit undo and modelId',
    run: () => api.contextSummaryUpdate('conv-1', 'Updated summary', true, 'model-1'),
    command: 'context_summary_update',
    args: {
      conversationId: 'conv-1',
      summaryText: 'Updated summary',
      undo: true,
      modelId: 'model-1',
    },
  },
  {
    exportName: 'ephemeralSessionCreate',
    label: 'defaults title to null',
    run: () => api.ephemeralSessionCreate(),
    command: 'ephemeral_session_create',
    args: { title: null },
  },
  {
    exportName: 'ephemeralSessionCreate',
    label: 'explicit title',
    run: () => api.ephemeralSessionCreate('Scratch'),
    command: 'ephemeral_session_create',
    args: { title: 'Scratch' },
  },
  {
    exportName: 'ephemeralSessionClose',
    label: 'closes session',
    run: () => api.ephemeralSessionClose('conv-ephemeral'),
    command: 'ephemeral_session_close',
    args: { conversationId: 'conv-ephemeral' },
  },
  {
    exportName: 'chatPreviewRedactedRequest',
    label: 'defaults optional fields',
    run: () => api.chatPreviewRedactedRequest('conv-1', 'model-1', 'Draft'),
    command: 'chat_preview_redacted_request',
    args: {
      conversationId: 'conv-1',
      modelId: 'model-1',
      draftContent: 'Draft',
      ephemeral: false,
      attachments: [],
      sources: [],
      editTarget: null,
      activeArtifact: null,
      searchProviderId: null,
      webSearchEnabled: null,
      toolApprovalPolicy: null,
    },
  },
  {
    exportName: 'chatPreviewRedactedRequest',
    label: 'explicit optional fields',
    run: () =>
      api.chatPreviewRedactedRequest(
        'conv-1',
        'model-1',
        'Draft',
        true,
        previewAttachments,
        previewSources,
        previewEditTarget,
        previewArtifactContext,
        'search-1',
        true,
        'ask',
      ),
    command: 'chat_preview_redacted_request',
    args: {
      conversationId: 'conv-1',
      modelId: 'model-1',
      draftContent: 'Draft',
      ephemeral: true,
      attachments: previewAttachments,
      sources: previewSources,
      editTarget: previewEditTarget,
      activeArtifact: previewArtifactContext,
      searchProviderId: 'search-1',
      webSearchEnabled: true,
      toolApprovalPolicy: 'ask',
    },
  },
])

// ---------------------------------------------------------------------------
// Visual editing: composition, node ops, annotations & isolated HTML (C01-C04)
// ---------------------------------------------------------------------------

const visualPatch = {
  nodeIds: ['node-1'],
  stylePatch: { color: '#ff0000' },
  text: 'Updated',
}
const visualOps = [
  {
    op: 'move',
    nodeId: 'node-1',
    parentId: 'root',
    index: 1,
    rect: { x: 1, y: 2, width: 3, height: 4 },
  },
]
const regionDrafts = [
  { region: { x: 0, y: 0, width: 100, height: 50 }, note: 'Check margin', proposedFragment: '<div/>' },
]
const proposalBatchInput = {
  conversationId: 'conv-1',
  artifactId: 'art-1',
  baseVersionId: 'ver-1',
  proposalIds: ['prop-1'],
  decisions: [{ proposalId: 'prop-1', decision: 'accept' }],
}
const isolatedEditInput = {
  conversationId: 'conv-1',
  artifactId: 'art-1',
  baseVersionId: 'ver-1',
  sourceRange: { start: 10, end: 20 },
  nodeFingerprint: 'fp-1',
  nonce: 'nonce-1',
  operations: [{ op: 'setText', text: 'Updated' }],
}

defineWrapperCases('Tauri API: visual editing', [
  {
    exportName: 'artifactApplyVisualPatch',
    label: 'wraps visual patch',
    run: () => api.artifactApplyVisualPatch('conv-1', 'art-1', 'ver-1', visualPatch),
    command: 'artifact_apply_visual_patch',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      patch: visualPatch,
    },
  },
  {
    exportName: 'artifactApplyNodeOps',
    label: 'wraps node operations',
    run: () => api.artifactApplyNodeOps('conv-1', 'art-1', 'ver-1', visualOps),
    command: 'artifact_apply_node_ops',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      operations: visualOps,
    },
  },
  {
    exportName: 'artifactRegionAnnotationsBatch',
    label: 'wraps annotation drafts',
    run: () =>
      api.artifactRegionAnnotationsBatch('conv-1', 'art-1', 'ver-1', regionDrafts),
    command: 'artifact_region_annotations_batch',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      items: regionDrafts,
    },
  },
  {
    exportName: 'artifactProposalResolveBatch',
    label: 'wraps input',
    run: () => api.artifactProposalResolveBatch(proposalBatchInput),
    command: 'artifact_proposal_resolve_batch',
    args: { input: proposalBatchInput },
  },
  {
    exportName: 'artifactIsolatedInspectTree',
    label: 'defaults versionId to null',
    run: () => api.artifactIsolatedInspectTree('conv-1', 'art-1'),
    command: 'artifact_isolated_inspect_tree',
    args: { conversationId: 'conv-1', artifactId: 'art-1', versionId: null },
  },
  {
    exportName: 'artifactIsolatedInspectTree',
    label: 'explicit versionId',
    run: () => api.artifactIsolatedInspectTree('conv-1', 'art-1', 'ver-2'),
    command: 'artifact_isolated_inspect_tree',
    args: { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'ver-2' },
  },
  {
    exportName: 'artifactIsolatedIssueNonce',
    label: 'no args',
    run: () => api.artifactIsolatedIssueNonce(),
    command: 'artifact_isolated_issue_nonce',
    args: undefined,
  },
  {
    exportName: 'artifactIsolatedApplyEdits',
    label: 'wraps input',
    run: () => api.artifactIsolatedApplyEdits(isolatedEditInput),
    command: 'artifact_isolated_apply_edits',
    args: { input: isolatedEditInput },
  },
])

// ---------------------------------------------------------------------------
// Agent routing, parallel compare, task control & evidence (D01-D05)
// ---------------------------------------------------------------------------

const routingRuleList = [
  {
    taskKind: 'coding',
    primaryId: 'model-1',
    allowedFallbacks: ['model-2'],
    consent: true,
  },
]
const compareBranches = [
  {
    runId: 'run-1',
    modelId: 'model-1',
    status: 'done',
    content: 'Answer',
    usageTokens: 120,
  },
]
const claimList = [
  {
    claimId: 'claim-1',
    claimText: 'X is true',
    snapshotIds: ['snap-1'],
    maxAgeDays: 7,
  },
]
const locateScope = {
  conversationId: 'conv-1',
  projectId: 'project-1',
  bindingId: 'bind-1',
  messageId: 'msg-1',
  artifactId: 'art-1',
  versionId: 'ver-1',
}

defineWrapperCases('Tauri API: routing, compare, task control & evidence', [
  {
    exportName: 'routingRulesGet',
    label: 'no args',
    run: () => api.routingRulesGet(),
    command: 'routing_rules_get',
    args: undefined,
  },
  {
    exportName: 'routingRulesSave',
    label: 'wraps rules',
    run: () => api.routingRulesSave(routingRuleList),
    command: 'routing_rules_save',
    args: { rules: routingRuleList },
  },
  {
    exportName: 'routingResolveFallback',
    label: 'forwards routing inputs',
    run: () =>
      api.routingResolveFallback('coding', 'rateLimit', ['model-1', 'model-2']),
    command: 'routing_resolve_fallback',
    args: {
      taskKind: 'coding',
      errorKind: 'rateLimit',
      availableModelIds: ['model-1', 'model-2'],
    },
  },
  {
    exportName: 'compareRunStart',
    label: 'defaults optional fields',
    run: () => api.compareRunStart('conv-1', ['model-1', 'model-2'], 10000),
    command: 'compare_run_start',
    args: {
      conversationId: 'conv-1',
      modelIds: ['model-1', 'model-2'],
      budgetTokens: 10000,
      perRunEstimate: null,
      synthesisReserve: null,
      projectId: null,
    },
  },
  {
    exportName: 'compareRunStart',
    label: 'explicit optional fields',
    run: () =>
      api.compareRunStart(
        'conv-1',
        ['model-1', 'model-2'],
        10000,
        1500,
        2000,
        'project-1',
      ),
    command: 'compare_run_start',
    args: {
      conversationId: 'conv-1',
      modelIds: ['model-1', 'model-2'],
      budgetTokens: 10000,
      perRunEstimate: 1500,
      synthesisReserve: 2000,
      projectId: 'project-1',
    },
  },
  {
    exportName: 'compareRunGet',
    label: 'defaults conversationId and projectId',
    run: () => api.compareRunGet('compare-1'),
    command: 'compare_run_get',
    args: { compareId: 'compare-1', conversationId: null, projectId: null },
  },
  {
    exportName: 'compareRunGet',
    label: 'explicit conversationId and projectId',
    run: () => api.compareRunGet('compare-1', 'conv-1', 'project-1'),
    command: 'compare_run_get',
    args: { compareId: 'compare-1', conversationId: 'conv-1', projectId: 'project-1' },
  },
  {
    exportName: 'compareRunList',
    label: 'defaults projectId to null',
    run: () => api.compareRunList('conv-1'),
    command: 'compare_run_list',
    args: { conversationId: 'conv-1', projectId: null },
  },
  {
    exportName: 'compareRunList',
    label: 'explicit projectId',
    run: () => api.compareRunList('conv-1', 'project-1'),
    command: 'compare_run_list',
    args: { conversationId: 'conv-1', projectId: 'project-1' },
  },
  {
    exportName: 'compareRunSynthesize',
    label: 'defaults optional fields',
    run: () => api.compareRunSynthesize('compare-1', compareBranches),
    command: 'compare_run_synthesize',
    args: {
      compareId: 'compare-1',
      branchResults: compareBranches,
      synthesisTokens: null,
      conversationId: null,
      projectId: null,
    },
  },
  {
    exportName: 'compareRunSynthesize',
    label: 'explicit optional fields',
    run: () =>
      api.compareRunSynthesize('compare-1', compareBranches, 2500, 'conv-1', 'project-1'),
    command: 'compare_run_synthesize',
    args: {
      compareId: 'compare-1',
      branchResults: compareBranches,
      synthesisTokens: 2500,
      conversationId: 'conv-1',
      projectId: 'project-1',
    },
  },
  {
    exportName: 'compareRunCancel',
    label: 'defaults conversationId and projectId',
    run: () => api.compareRunCancel('compare-1'),
    command: 'compare_run_cancel',
    args: { compareId: 'compare-1', conversationId: null, projectId: null },
  },
  {
    exportName: 'compareRunCancel',
    label: 'explicit conversationId and projectId',
    run: () => api.compareRunCancel('compare-1', 'conv-1', 'project-1'),
    command: 'compare_run_cancel',
    args: { compareId: 'compare-1', conversationId: 'conv-1', projectId: 'project-1' },
  },
  {
    exportName: 'taskProgressPause',
    label: 'defaults checkpoint and outputVersionId',
    run: () => api.taskProgressPause('conv-1', 'task-1'),
    command: 'task_progress_pause',
    args: {
      conversationId: 'conv-1',
      taskId: 'task-1',
      checkpoint: null,
      outputVersionId: null,
    },
  },
  {
    exportName: 'taskProgressPause',
    label: 'explicit checkpoint and outputVersionId',
    run: () => api.taskProgressPause('conv-1', 'task-1', 'checkpoint-1', 'ver-1'),
    command: 'task_progress_pause',
    args: {
      conversationId: 'conv-1',
      taskId: 'task-1',
      checkpoint: 'checkpoint-1',
      outputVersionId: 'ver-1',
    },
  },
  {
    exportName: 'taskProgressResume',
    label: 'resumes task',
    run: () => api.taskProgressResume('conv-1', 'task-1'),
    command: 'task_progress_resume',
    args: { conversationId: 'conv-1', taskId: 'task-1' },
  },
  {
    exportName: 'taskProgressSkipStep',
    label: 'skips step',
    run: () => api.taskProgressSkipStep('conv-1', 'task-1', 'step-1'),
    command: 'task_progress_skip_step',
    args: { conversationId: 'conv-1', taskId: 'task-1', stepId: 'step-1' },
  },
  {
    exportName: 'taskProgressRetryStep',
    label: 'retries step',
    run: () => api.taskProgressRetryStep('conv-1', 'task-1', 'step-1'),
    command: 'task_progress_retry_step',
    args: { conversationId: 'conv-1', taskId: 'task-1', stepId: 'step-1' },
  },
  {
    exportName: 'taskProgressEditSteps',
    label: 'wraps step edits',
    run: () =>
      api.taskProgressEditSteps('conv-1', 'task-1', [['step-1', 'Updated step']]),
    command: 'task_progress_edit_steps',
    args: {
      conversationId: 'conv-1',
      taskId: 'task-1',
      edits: [['step-1', 'Updated step']],
    },
  },
  {
    exportName: 'taskProgressSupplement',
    label: 'adds note',
    run: () => api.taskProgressSupplement('conv-1', 'task-1', 'Extra context'),
    command: 'task_progress_supplement',
    args: { conversationId: 'conv-1', taskId: 'task-1', note: 'Extra context' },
  },
  {
    exportName: 'evidenceVerifyClaims',
    label: 'wraps claims',
    run: () => api.evidenceVerifyClaims('conv-1', claimList),
    command: 'evidence_verify_claims',
    args: { conversationId: 'conv-1', claims: claimList },
  },
  {
    exportName: 'evidenceLocateQuote',
    label: 'defaults all scope fields to null',
    run: () => api.evidenceLocateQuote('snap-1', 'quoted text'),
    command: 'evidence_locate_quote',
    args: {
      snapshotId: 'snap-1',
      quote: 'quoted text',
      conversationId: null,
      projectId: null,
      bindingId: null,
      messageId: null,
      artifactId: null,
      versionId: null,
    },
  },
  {
    exportName: 'evidenceLocateQuote',
    label: 'forwards explicit scope',
    run: () => api.evidenceLocateQuote('snap-1', 'quoted text', locateScope),
    command: 'evidence_locate_quote',
    args: {
      snapshotId: 'snap-1',
      quote: 'quoted text',
      conversationId: 'conv-1',
      projectId: 'project-1',
      bindingId: 'bind-1',
      messageId: 'msg-1',
      artifactId: 'art-1',
      versionId: 'ver-1',
    },
  },
  {
    exportName: 'sourceSnapshotRefresh',
    label: 'defaults fetchedContent and conversationId',
    run: () => api.sourceSnapshotRefresh('bind-1', 'snap-old'),
    command: 'source_snapshot_refresh',
    args: {
      bindingId: 'bind-1',
      oldSnapshotId: 'snap-old',
      fetchedContent: null,
      conversationId: null,
    },
  },
  {
    exportName: 'sourceSnapshotRefresh',
    label: 'explicit fetchedContent and conversationId',
    run: () => api.sourceSnapshotRefresh('bind-1', 'snap-old', 'new content', 'conv-1'),
    command: 'source_snapshot_refresh',
    args: {
      bindingId: 'bind-1',
      oldSnapshotId: 'snap-old',
      fetchedContent: 'new content',
      conversationId: 'conv-1',
    },
  },
  {
    exportName: 'sourceBindingConfirmUpdate',
    label: 'forwards confirm flag',
    run: () => api.sourceBindingConfirmUpdate('refresh-1', true),
    command: 'source_binding_confirm_update',
    args: { refreshId: 'refresh-1', confirm: true },
  },
])

// ---------------------------------------------------------------------------
// New artifact types: Image, Sheet, Chart Data Binding, Slides & PPTX (E01-E06)
// ---------------------------------------------------------------------------

const imageGenerateInput = {
  conversationId: 'conv-1',
  prompt: 'A red fox in snow',
  referenceIds: ['asset-1'],
  count: 2,
  seed: 42,
  modelId: 'model-1',
  consentGranted: true,
}
const imageEditInput = {
  conversationId: 'conv-1',
  artifactId: 'art-1',
  versionId: 'ver-1',
  maskId: 'mask-1',
  crop: { x: 0, y: 0, width: 100, height: 100 },
  padding: { top: 1, right: 1, bottom: 1, left: 1 },
  scale: 1.5,
  alpha: true,
  params: { prompt: 'Upscale' },
}
const sheetWorkbook = {
  sheets: [{ name: 'Sheet1', columnTypes: ['string', 'number'], cells: [['Item', '1']] }],
  columnTypes: ['string', 'number'],
  cells: [['Item', '1']],
  warnings: [],
}
const sheetQuery = {
  sheetName: 'Sheet1',
  filters: [{ column: 0, op: 'contains', value: 'Item' }],
  pivot: { groupBy: 0, valueColumn: 1, agg: 'sum' },
}
const slidePage = {
  id: 'slide-1',
  title: 'Intro',
  shapes: [],
  notes: 'Speaker notes',
  script: '',
  slideRevision: 1,
}
const slideExportOptions = {
  pageSize: '16:9',
  shapes: [],
  notesMode: 'speaker',
  fontMap: { Inter: 'Google Sans' },
}

defineWrapperCases('Tauri API: Image, Sheet, Chart, Slides & PPTX', [
  {
    exportName: 'imageGenerateCandidates',
    label: 'wraps input',
    run: () => api.imageGenerateCandidates(imageGenerateInput),
    command: 'image_generate_candidates',
    args: { input: imageGenerateInput },
  },
  {
    exportName: 'imageCommitCandidate',
    label: 'defaults title to null',
    run: () => api.imageCommitCandidate('conv-1', 'candidate-1'),
    command: 'image_commit_candidate',
    args: { conversationId: 'conv-1', candidateId: 'candidate-1', title: null },
  },
  {
    exportName: 'imageCommitCandidate',
    label: 'explicit title',
    run: () => api.imageCommitCandidate('conv-1', 'candidate-1', 'Hero image'),
    command: 'image_commit_candidate',
    args: { conversationId: 'conv-1', candidateId: 'candidate-1', title: 'Hero image' },
  },
  {
    exportName: 'imageEditApply',
    label: 'wraps input',
    run: () => api.imageEditApply(imageEditInput),
    command: 'image_edit_apply',
    args: { input: imageEditInput },
  },
  {
    exportName: 'imageCapabilitiesGet',
    label: 'defaults modelId to null',
    run: () => api.imageCapabilitiesGet(),
    command: 'image_capabilities_get',
    args: { modelId: null },
  },
  {
    exportName: 'imageCapabilitiesGet',
    label: 'explicit modelId',
    run: () => api.imageCapabilitiesGet('model-1'),
    command: 'image_capabilities_get',
    args: { modelId: 'model-1' },
  },
  {
    exportName: 'sheetImportFile',
    label: 'forwards sheet source',
    run: () => api.sheetImportFile('conv-1', 'Budget', 'xlsx', 'raw-bytes'),
    command: 'sheet_import_file',
    args: {
      conversationId: 'conv-1',
      title: 'Budget',
      format: 'xlsx',
      rawContent: 'raw-bytes',
    },
  },
  {
    exportName: 'sheetUpdateCells',
    label: 'wraps workbook',
    run: () =>
      api.sheetUpdateCells('conv-1', 'art-1', 'ver-1', sheetWorkbook),
    command: 'sheet_update_cells',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      workbook: sheetWorkbook,
    },
  },
  {
    exportName: 'sheetQueryPivot',
    label: 'defaults versionId to null',
    run: () => api.sheetQueryPivot('conv-1', 'art-1', sheetQuery),
    command: 'sheet_query_pivot',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: null,
      query: sheetQuery,
    },
  },
  {
    exportName: 'sheetQueryPivot',
    label: 'explicit versionId',
    run: () => api.sheetQueryPivot('conv-1', 'art-1', sheetQuery, 'ver-1'),
    command: 'sheet_query_pivot',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: 'ver-1',
      query: sheetQuery,
    },
  },
  {
    exportName: 'sheetExportFile',
    label: 'defaults allowOverwrite to false',
    run: () => api.sheetExportFile('conv-1', 'art-1', 'C:/out/report.csv', 'csv'),
    command: 'sheet_export_file',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      targetPath: 'C:/out/report.csv',
      format: 'csv',
      allowOverwrite: false,
    },
  },
  {
    exportName: 'sheetExportFile',
    label: 'explicit allowOverwrite and xlsx',
    run: () =>
      api.sheetExportFile('conv-1', 'art-1', 'C:/out/report.xlsx', 'xlsx', true),
    command: 'sheet_export_file',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      targetPath: 'C:/out/report.xlsx',
      format: 'xlsx',
      allowOverwrite: true,
    },
  },
  {
    exportName: 'sheetRunPythonAnalysis',
    label: 'forwards analysis inputs',
    run: () =>
      api.sheetRunPythonAnalysis(
        'conv-1',
        'dataset-1',
        'A1:B2',
        'print(1)',
        sheetQuery,
      ),
    command: 'sheet_run_python_analysis',
    args: {
      conversationId: 'conv-1',
      datasetArtifactId: 'dataset-1',
      range: 'A1:B2',
      script: 'print(1)',
      query: sheetQuery,
    },
  },
  {
    exportName: 'chartBindDataset',
    label: 'forwards binding fields',
    run: () =>
      api.chartBindDataset(
        'art-1',
        'dataset-1',
        'ver-1',
        'A1:B2',
        'hash-1',
        { sales: 'total' },
      ),
    command: 'chart_bind_dataset',
    args: {
      artifactId: 'art-1',
      datasetArtifactId: 'dataset-1',
      datasetVersion: 'ver-1',
      range: 'A1:B2',
      scriptHash: 'hash-1',
      seriesMap: { sales: 'total' },
    },
  },
  {
    exportName: 'chartDataBindingGet',
    label: 'reads binding',
    run: () => api.chartDataBindingGet('binding-1'),
    command: 'chart_data_binding_get',
    args: { bindingId: 'binding-1' },
  },
  {
    exportName: 'chartRecomputeBinding',
    label: 'defaults optional fields to null',
    run: () => api.chartRecomputeBinding('binding-1'),
    command: 'chart_recompute_binding',
    args: {
      bindingId: 'binding-1',
      newDatasetVersion: null,
      newSeriesMap: null,
    },
  },
  {
    exportName: 'chartRecomputeBinding',
    label: 'explicit optional fields',
    run: () =>
      api.chartRecomputeBinding('binding-1', 'ver-2', { sales: 'revenue' }),
    command: 'chart_recompute_binding',
    args: {
      bindingId: 'binding-1',
      newDatasetVersion: 'ver-2',
      newSeriesMap: { sales: 'revenue' },
    },
  },
  {
    exportName: 'slidesReorder',
    label: 'forwards slide order',
    run: () =>
      api.slidesReorder('conv-1', 'art-1', 'ver-1', ['slide-2', 'slide-1']),
    command: 'slides_reorder',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      slideIds: ['slide-2', 'slide-1'],
    },
  },
  {
    exportName: 'slidesUpdatePage',
    label: 'defaults theme to null',
    run: () => api.slidesUpdatePage('conv-1', 'art-1', 'ver-1', slidePage),
    command: 'slides_update_page',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      page: slidePage,
      theme: null,
    },
  },
  {
    exportName: 'slidesUpdatePage',
    label: 'explicit theme',
    run: () => api.slidesUpdatePage('conv-1', 'art-1', 'ver-1', slidePage, 'editorial'),
    command: 'slides_update_page',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      page: slidePage,
      theme: 'editorial',
    },
  },
  {
    exportName: 'slidesRedoSinglePage',
    label: 'defaults newNotes to null',
    run: () =>
      api.slidesRedoSinglePage('conv-1', 'art-1', 'ver-1', 'slide-1', 'New title'),
    command: 'slides_redo_single_page',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      slideId: 'slide-1',
      newTitle: 'New title',
      newNotes: null,
    },
  },
  {
    exportName: 'slidesRedoSinglePage',
    label: 'explicit newNotes',
    run: () =>
      api.slidesRedoSinglePage(
        'conv-1',
        'art-1',
        'ver-1',
        'slide-1',
        'New title',
        'Speaker notes',
      ),
    command: 'slides_redo_single_page',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      baseVersionId: 'ver-1',
      slideId: 'slide-1',
      newTitle: 'New title',
      newNotes: 'Speaker notes',
    },
  },
  {
    exportName: 'artifactExportPptx',
    label: 'defaults versionId and allowOverwrite',
    run: () =>
      api.artifactExportPptx('conv-1', 'art-1', 'C:/out/deck.pptx', slideExportOptions),
    command: 'artifact_export_pptx',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: null,
      targetPath: 'C:/out/deck.pptx',
      options: slideExportOptions,
      allowOverwrite: false,
    },
  },
  {
    exportName: 'artifactExportPptx',
    label: 'explicit versionId and allowOverwrite',
    run: () =>
      api.artifactExportPptx(
        'conv-1',
        'art-1',
        'C:/out/deck.pptx',
        slideExportOptions,
        'ver-2',
        true,
      ),
    command: 'artifact_export_pptx',
    args: {
      conversationId: 'conv-1',
      artifactId: 'art-1',
      versionId: 'ver-2',
      targetPath: 'C:/out/deck.pptx',
      options: slideExportOptions,
      allowOverwrite: true,
    },
  },
])

// ---------------------------------------------------------------------------
// Project board, dependencies, workflows, storage, transfer, custom types & sync (F01-F08)
// ---------------------------------------------------------------------------

const boardState = {
  projectId: 'project-1',
  nodes: [
    { id: 'node-1', kind: 'note', label: 'Intro', x: 10, y: 20, width: 160, height: 80 },
  ],
  edges: [],
  transform: { x: 0, y: 0, scale: 1 },
  updatedAt: 123,
}
const dependencyUpdateInput = {
  artifactId: 'art-1',
  fromVersion: 'ver-1',
  toVersion: 'ver-2',
  updateSet: ['art-2'],
}
const workflowSteps = [{ id: 'step-1', title: 'Draft outline', toolName: null }]
const workflowParams = [
  { key: 'tone', label: 'Tone', required: true, defaultValue: 'formal' },
]
const workflowRunInput = {
  workflowId: 'workflow-1',
  inputRefs: ['art-1'],
  paramValues: { tone: 'formal' },
  toolAuthorized: true,
  maxStepsBeforeCheckpoint: 5,
}
const retentionPolicy = { retention: 5, keepLatest: true }
const customTypeDefinition = {
  typeKey: '  custom-card  ',
  schemaVersion: 1,
  renderer: { kind: 'html' },
  exportModes: ['html'],
}
const syncScopeInput = {
  projectId: 'project-1',
  selectedVersionIds: ['ver-1', 'ver-2'],
  includeAssets: true,
  includeBoard: true,
}

defineWrapperCases('Tauri API: board, dependencies, workflows, storage, transfer, custom types & sync', [
  {
    exportName: 'projectBoardGet',
    label: 'reads board',
    run: () => api.projectBoardGet('project-1'),
    command: 'project_board_get',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'projectBoardSave',
    label: 'wraps board',
    run: () => api.projectBoardSave(boardState),
    command: 'project_board_save',
    args: { board: boardState },
  },
  {
    exportName: 'projectBoardBuildAiPreview',
    label: 'forwards selection',
    run: () => api.projectBoardBuildAiPreview('project-1', ['node-1', 'node-2']),
    command: 'project_board_build_ai_preview',
    args: { projectId: 'project-1', selection: ['node-1', 'node-2'] },
  },
  {
    exportName: 'artifactDependencyLink',
    label: 'defaults pinnedVersionId to null',
    run: () => api.artifactDependencyLink('art-1', 'art-2'),
    command: 'artifact_dependency_link',
    args: {
      sourceArtifactId: 'art-1',
      targetArtifactId: 'art-2',
      pinnedVersionId: null,
    },
  },
  {
    exportName: 'artifactDependencyLink',
    label: 'explicit pinnedVersionId',
    run: () => api.artifactDependencyLink('art-1', 'art-2', 'ver-1'),
    command: 'artifact_dependency_link',
    args: {
      sourceArtifactId: 'art-1',
      targetArtifactId: 'art-2',
      pinnedVersionId: 'ver-1',
    },
  },
  {
    exportName: 'artifactDependencyImpact',
    label: 'forwards versions',
    run: () => api.artifactDependencyImpact('art-1', 'ver-1', 'ver-2'),
    command: 'artifact_dependency_impact',
    args: { sourceArtifactId: 'art-1', fromVersion: 'ver-1', toVersion: 'ver-2' },
  },
  {
    exportName: 'artifactDependencyUpdateSelected',
    label: 'wraps input',
    run: () => api.artifactDependencyUpdateSelected(dependencyUpdateInput),
    command: 'artifact_dependency_update_selected',
    args: { input: dependencyUpdateInput },
  },
  {
    exportName: 'workflowSaveFromSession',
    label: 'defaults projectId to null',
    run: () =>
      api.workflowSaveFromSession(null, 'Draft flow', workflowSteps, workflowParams),
    command: 'workflow_save_from_session',
    args: {
      projectId: null,
      name: 'Draft flow',
      steps: workflowSteps,
      paramsDef: workflowParams,
    },
  },
  {
    exportName: 'workflowSaveFromSession',
    label: 'explicit projectId',
    run: () =>
      api.workflowSaveFromSession(
        'project-1',
        'Draft flow',
        workflowSteps,
        workflowParams,
      ),
    command: 'workflow_save_from_session',
    args: {
      projectId: 'project-1',
      name: 'Draft flow',
      steps: workflowSteps,
      paramsDef: workflowParams,
    },
  },
  {
    exportName: 'workflowList',
    label: 'defaults projectId to null',
    run: () => api.workflowList(),
    command: 'workflow_list',
    args: { projectId: null },
  },
  {
    exportName: 'workflowList',
    label: 'explicit projectId',
    run: () => api.workflowList('project-1'),
    command: 'workflow_list',
    args: { projectId: 'project-1' },
  },
  {
    exportName: 'workflowRunStart',
    label: 'wraps input',
    run: () => api.workflowRunStart(workflowRunInput),
    command: 'workflow_run_start',
    args: { input: workflowRunInput },
  },
  {
    exportName: 'workflowRunResume',
    label: 'forwards authorization',
    run: () => api.workflowRunResume('run-1', true),
    command: 'workflow_run_resume',
    args: { runId: 'run-1', toolAuthorized: true },
  },
  {
    exportName: 'storageUsageReport',
    label: 'no args',
    run: () => api.storageUsageReport(),
    command: 'storage_usage_report',
    args: undefined,
  },
  {
    exportName: 'storageCleanupPreview',
    label: 'no args',
    run: () => api.storageCleanupPreview(),
    command: 'storage_cleanup_preview',
    args: undefined,
  },
  {
    exportName: 'storageCleanupCommit',
    label: 'commits preview',
    run: () => api.storageCleanupCommit('preview-1'),
    command: 'storage_cleanup_commit',
    args: { previewId: 'preview-1' },
  },
  {
    exportName: 'backupRetentionApply',
    label: 'wraps policy',
    run: () => api.backupRetentionApply(retentionPolicy),
    command: 'backup_retention_apply',
    args: { policy: retentionPolicy },
  },
  {
    exportName: 'projectTransferExport',
    label: 'defaults allowOverwrite to false',
    run: () => api.projectTransferExport('project-1', 'C:/out/project.zip'),
    command: 'project_transfer_export',
    args: {
      projectId: 'project-1',
      targetPath: 'C:/out/project.zip',
      allowOverwrite: false,
    },
  },
  {
    exportName: 'projectTransferExport',
    label: 'explicit allowOverwrite',
    run: () => api.projectTransferExport('project-1', 'C:/out/project.zip', true),
    command: 'project_transfer_export',
    args: {
      projectId: 'project-1',
      targetPath: 'C:/out/project.zip',
      allowOverwrite: true,
    },
  },
  {
    exportName: 'projectTransferInspect',
    label: 'inspects archive',
    run: () => api.projectTransferInspect('C:/out/project.zip'),
    command: 'project_transfer_inspect',
    args: { archivePath: 'C:/out/project.zip' },
  },
  {
    exportName: 'projectTransferImport',
    label: 'imports archive',
    run: () => api.projectTransferImport('C:/out/project.zip'),
    command: 'project_transfer_import',
    args: { archivePath: 'C:/out/project.zip' },
  },
  {
    exportName: 'customArtifactTypeRegister',
    label: 'trims typeKey',
    run: () => api.customArtifactTypeRegister(customTypeDefinition),
    command: 'custom_artifact_type_register',
    args: {
      definition: { ...customTypeDefinition, typeKey: 'custom-card' },
    },
  },
  {
    exportName: 'customArtifactTypeList',
    label: 'no args',
    run: () => api.customArtifactTypeList(),
    command: 'custom_artifact_type_list',
    args: undefined,
  },
  {
    exportName: 'customArtifactTypeUnregister',
    label: 'trims typeKey',
    run: () => api.customArtifactTypeUnregister('  custom-card  '),
    command: 'custom_artifact_type_unregister',
    args: { typeKey: 'custom-card' },
  },
  {
    exportName: 'syncConfigGet',
    label: 'no args',
    run: () => api.syncConfigGet(),
    command: 'sync_config_get',
    args: undefined,
  },
  {
    exportName: 'syncPreviewScope',
    label: 'defaults include flags to false',
    run: () => api.syncPreviewScope('project-1', ['ver-1']),
    command: 'sync_preview_scope',
    args: {
      projectId: 'project-1',
      selectedVersionIds: ['ver-1'],
      includeBoard: false,
      includeAssets: false,
    },
  },
  {
    exportName: 'syncPreviewScope',
    label: 'forwards distinct include flags',
    run: () => api.syncPreviewScope('project-1', ['ver-1'], true, false),
    command: 'sync_preview_scope',
    args: {
      projectId: 'project-1',
      selectedVersionIds: ['ver-1'],
      includeBoard: true,
      includeAssets: false,
    },
  },
  {
    exportName: 'syncEnable',
    label: 'defaults optional fields',
    run: () => api.syncEnable('https://sync.example.test', ['project-1'], 'device-2'),
    command: 'sync_enable',
    args: {
      endpoint: 'https://sync.example.test',
      projectIds: ['project-1'],
      pairedDeviceId: 'device-2',
      selectedVersionIds: null,
      includeAssets: false,
      includeBoard: false,
      pairingSecret: null,
      projectScopes: null,
    },
  },
  {
    exportName: 'syncEnable',
    label: 'explicit optional fields',
    run: () =>
      api.syncEnable(
        'https://sync.example.test',
        ['project-1'],
        'device-2',
        ['ver-1'],
        true,
        false,
        'pair-secret',
        [syncScopeInput],
      ),
    command: 'sync_enable',
    args: {
      endpoint: 'https://sync.example.test',
      projectIds: ['project-1'],
      pairedDeviceId: 'device-2',
      selectedVersionIds: ['ver-1'],
      includeAssets: true,
      includeBoard: false,
      pairingSecret: 'pair-secret',
      projectScopes: [syncScopeInput],
    },
  },
  {
    exportName: 'syncRunOnce',
    label: 'sends empty args object',
    run: () => api.syncRunOnce(),
    command: 'sync_run_once',
    args: {},
  },
  {
    exportName: 'syncDisableAndRevoke',
    label: 'no args',
    run: () => api.syncDisableAndRevoke(),
    command: 'sync_disable_and_revoke',
    args: undefined,
  },
  {
    exportName: 'syncConfirmRemoteDelete',
    label: 'forwards confirmation without remote receipt',
    run: () => api.syncConfirmRemoteDelete('project-1', 'object-1', true),
    command: 'sync_confirm_remote_delete',
    args: {
      projectId: 'project-1',
      objectId: 'object-1',
      confirmed: true,
      remoteReceiptId: null,
    },
  },
])

// ---------------------------------------------------------------------------
// Privacy, strict offline & outbound audit (F06)
// ---------------------------------------------------------------------------

defineWrapperCases('Tauri API: privacy, strict offline & outbound audit', [
  {
    exportName: 'strictOfflineSet',
    label: 'sets offline flag',
    run: () => api.strictOfflineSet(true),
    command: 'strict_offline_set',
    args: { offline: true },
  },
  {
    exportName: 'outboundAuditList',
    label: 'defaults limit to null',
    run: () => api.outboundAuditList(),
    command: 'outbound_audit_list',
    args: { limit: null },
  },
  {
    exportName: 'outboundAuditList',
    label: 'explicit limit',
    run: () => api.outboundAuditList(50),
    command: 'outbound_audit_list',
    args: { limit: 50 },
  },
  {
    exportName: 'outboundAuditClear',
    label: 'no args',
    run: () => api.outboundAuditClear(),
    command: 'outbound_audit_clear',
    args: undefined,
  },
])

// ---------------------------------------------------------------------------
// Streaming Channel wrappers
// ---------------------------------------------------------------------------

interface ChannelCase {
  exportName: string
  label: string
  run: (onEvent: (event: unknown) => void) => Promise<unknown>
  command: string
  args: Record<string, unknown>
  events: unknown[]
}

const artifactContext = { artifactId: 'art-1', versionId: 'ver-1' }
const attachedSources = [{ sourceId: 'src-1', title: 'Spec' }]
const chatAttachments = [{ sliceId: 'slice-1', assetId: 'asset-1' }]
const editTargetRef = { artifactId: 'art-1', versionId: 'ver-1', target: editTarget }

const channelCases: ChannelCase[] = [
  {
    exportName: 'chatSend',
    label: 'defaults + Channel',
    run: (onEvent) =>
      api.chatSend('conv-1', 'model-1', 'Hello', null, onEvent),
    command: 'chat_send',
    args: {
      conversationId: 'conv-1',
      modelId: 'model-1',
      content: 'Hello',
      thinking: null,
      activeArtifact: null,
      sources: [],
      searchProviderId: null,
      attachments: [],
      toolApprovalPolicy: null,
      webSearchEnabled: null,
      editTarget: null,
      taskKind: null,
    },
    events: [{ type: 'delta', text: 'Hi' }],
  },
  {
    exportName: 'chatSend',
    label: 'all explicit options + Channel',
    run: (onEvent) =>
      api.chatSend(
        'conv-1',
        'model-1',
        'Hello',
        { kind: 'effort', value: 'high' },
        onEvent,
        artifactContext,
        attachedSources,
        'search-1',
        chatAttachments,
        'ask',
        true,
        editTargetRef,
        'artifact',
      ),
    command: 'chat_send',
    args: {
      conversationId: 'conv-1',
      modelId: 'model-1',
      content: 'Hello',
      thinking: { kind: 'effort', value: 'high' },
      activeArtifact: artifactContext,
      sources: attachedSources,
      searchProviderId: 'search-1',
      attachments: chatAttachments,
      toolApprovalPolicy: 'ask',
      webSearchEnabled: true,
      editTarget: editTargetRef,
      taskKind: 'artifact',
    },
    events: [{ type: 'done', requestId: 'req-1' }],
  },
  {
    exportName: 'chatRetry',
    label: 'defaults + Channel',
    run: (onEvent) =>
      api.chatRetry('msg-1', 'model-1', null, onEvent),
    command: 'chat_retry',
    args: {
      assistantMessageId: 'msg-1',
      modelId: 'model-1',
      thinking: null,
      activeArtifact: null,
      searchProviderId: null,
      toolApprovalPolicy: null,
      webSearchEnabled: null,
      taskKind: null,
    },
    events: [{ type: 'delta', text: 'Retry' }],
  },
  {
    exportName: 'chatRetry',
    label: 'explicit options + Channel',
    run: (onEvent) =>
      api.chatRetry(
        'msg-1',
        'model-1',
        { kind: 'budget', tokens: 1024 },
        onEvent,
        artifactContext,
        'search-1',
        'allow',
        false,
        'analysis',
      ),
    command: 'chat_retry',
    args: {
      assistantMessageId: 'msg-1',
      modelId: 'model-1',
      thinking: { kind: 'budget', tokens: 1024 },
      activeArtifact: artifactContext,
      searchProviderId: 'search-1',
      toolApprovalPolicy: 'allow',
      webSearchEnabled: false,
      taskKind: 'analysis',
    },
    events: [{ type: 'done', requestId: 'req-2' }],
  },
  {
    exportName: 'chatEditResend',
    label: 'defaults + Channel',
    run: (onEvent) =>
      api.chatEditResend('conv-1', 'msg-1', 'Edited text', 'model-1', null, onEvent),
    command: 'chat_edit_resend',
    args: {
      conversationId: 'conv-1',
      userMessageId: 'msg-1',
      content: 'Edited text',
      modelId: 'model-1',
      thinking: null,
      activeArtifact: null,
      searchProviderId: null,
      toolApprovalPolicy: null,
      webSearchEnabled: null,
      taskKind: null,
    },
    events: [{ type: 'delta', text: 'Edited reply' }],
  },
  {
    exportName: 'chatEditResend',
    label: 'explicit options + Channel',
    run: (onEvent) =>
      api.chatEditResend(
        'conv-1',
        'msg-1',
        'Edited text',
        'model-1',
        { kind: 'level', value: 'medium' },
        onEvent,
        artifactContext,
        'search-1',
        'deny',
        true,
        'coding',
      ),
    command: 'chat_edit_resend',
    args: {
      conversationId: 'conv-1',
      userMessageId: 'msg-1',
      content: 'Edited text',
      modelId: 'model-1',
      thinking: { kind: 'level', value: 'medium' },
      activeArtifact: artifactContext,
      searchProviderId: 'search-1',
      toolApprovalPolicy: 'deny',
      webSearchEnabled: true,
      taskKind: 'coding',
    },
    events: [{ type: 'done', requestId: 'req-3' }],
  },
  {
    exportName: 'researchRunExecute',
    label: 'thinking + Channel',
    run: (onEvent) =>
      api.researchRunExecute('run-1', 'model-1', { kind: 'effort', value: 'low' }, onEvent),
    command: 'research_run_execute',
    args: {
      runId: 'run-1',
      modelId: 'model-1',
      thinking: { kind: 'effort', value: 'low' },
    },
    events: [{ type: 'delta', text: 'Section' }],
  },
]

describe('Tauri API: Channel streaming wrappers', () => {
  for (const c of channelCases) {
    coveredExports.add(c.exportName)
    it(`${c.exportName} (${c.label})`, async () => {
      const sentinel = { stream: c.command }
      invokeResult = sentinel
      const received: unknown[] = []
      const onEvent = (event: unknown) => {
        received.push(event)
      }

      const result = await c.run(onEvent)
      expect(result).toBe(sentinel)
      expect(invokeCalls).toHaveLength(1)
      const call = invokeCalls[0]
      expect(call.command).toBe(c.command)
      expect(call.args).toBeDefined()
      const payload = call.args as Record<string, unknown>
      for (const [key, value] of Object.entries(c.args)) {
        expect(payload[key]).toStrictEqual(value)
      }
      expect(Object.keys(payload).sort()).toEqual([...Object.keys(c.args), 'onEvent'].sort())

      const channelInstance = payload.onEvent
      expect(channelInstance).toBeInstanceOf(MockChannel)
      const channel = channelInstance as MockChannel<unknown>
      expect(typeof channel.id).toBe('number')
      expect(channel.onmessage).toBe(onEvent)

      for (const event of c.events) {
        channel.send(event)
      }
      expect(received).toStrictEqual(c.events)
    })
  }

  it('assigns distinct channel ids and binds each callback separately', async () => {
    const firstEvents: unknown[] = []
    const secondEvents: unknown[] = []
    await api.chatSend('conv-1', 'model-1', 'one', null, (e) => firstEvents.push(e))
    await api.chatSend('conv-1', 'model-1', 'two', null, (e) => secondEvents.push(e))
    expect(invokeCalls).toHaveLength(2)
    const first = (invokeCalls[0].args?.onEvent as MockChannel<unknown>)
    const second = (invokeCalls[1].args?.onEvent as MockChannel<unknown>)
    expect(first.id).not.toBe(second.id)
    first.send('only-first')
    second.send('only-second')
    expect(firstEvents).toEqual(['only-first'])
    expect(secondEvents).toEqual(['only-second'])
  })
})

// ---------------------------------------------------------------------------
// Error propagation & coverage guard
// ---------------------------------------------------------------------------

describe('Tauri API: return values & rejection semantics', () => {
  it('returns the invoke result untouched (primitive and object)', async () => {
    invokeResult = { id: 'conv-1', title: 'ok' }
    await expect(api.conversationRename('conv-1', 'ok')).resolves.toBe(invokeResult)

    invokeResult = 'stored-value'
    await expect(api.settingsGet('theme')).resolves.toBe('stored-value')

    invokeResult = null
    await expect(api.artifactRead('art-1', null)).resolves.toBeNull()

    invokeResult = 42
    await expect(api.memoryClearAll()).resolves.toBe(42)

    expect(invokeCalls.map((c) => c.command)).toEqual([
      'conversation_rename',
      'settings_get',
      'artifact_read',
      'memory_clear_all',
    ])
  })

  it('rejects with the original AppError object', async () => {
    const appError = { kind: 'notFound', message: 'conversation missing' }
    invokeError = appError
    await expect(api.conversationRename('conv-1', 'x')).rejects.toBe(appError)
    expect(invokeCalls).toHaveLength(1)
    expect(invokeCalls[0]).toStrictEqual({
      command: 'conversation_rename',
      args: { id: 'conv-1', title: 'x' },
    })
  })

  it('rejects with the original Error instance for Channel commands too', async () => {
    const error = new Error('ipc transport failed')
    invokeError = error
    const onEvent = mock((_event: unknown) => {})
    await expect(
      api.chatSend('conv-1', 'model-1', 'hello', null, onEvent),
    ).rejects.toBe(error)
    expect(invokeCalls).toHaveLength(1)
    expect(invokeCalls[0].command).toBe('chat_send')
    expect(onEvent).not.toHaveBeenCalled()
  })

  it('propagates rejection from cancel commands without swallowing', async () => {
    const appError = { kind: 'invalid', message: 'request already finished' }
    invokeError = appError
    await expect(api.chatCancel('req-1')).rejects.toBe(appError)
    expect(invokeCalls[0]).toStrictEqual({
      command: 'chat_cancel',
      args: { requestId: 'req-1' },
    })
  })

  it('covers every exported wrapper in src/lib/api.ts', () => {
    const missing = Object.keys(api).filter((name) => !coveredExports.has(name))
    expect(missing).toEqual([])
  })
})

// ---------------------------------------------------------------------------
// Desktop guards (src/lib/desktop.ts)
// ---------------------------------------------------------------------------

type TauriWindow = Window & { __TAURI_INTERNALS__?: unknown }

function deleteTauriInternals() {
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__')
}

function dispatchMouseContextMenu(target: EventTarget) {
  const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
  target.dispatchEvent(event)
  return event
}

function dispatchKey(
  init: KeyboardEventInit,
  target: EventTarget = window,
) {
  const event = new KeyboardEvent('keydown', {
    bubbles: true,
    cancelable: true,
    ...init,
  })
  target.dispatchEvent(event)
  return event
}

function createHandlers() {
  return {
    onNewConversation: mock(() => {}),
    onToggleSidebar: mock(() => {}),
    onToggleSettings: mock(() => {}),
  }
}

describe('desktop guards: isTauriDesktop', () => {
  afterEach(() => {
    deleteTauriInternals()
  })

  it('returns false in a browser-like window without Tauri internals', () => {
    deleteTauriInternals()
    expect(isTauriDesktop()).toBe(false)
  })

  it('returns true when window.__TAURI_INTERNALS__ is present', () => {
    ;(window as TauriWindow).__TAURI_INTERNALS__ = { invoke: () => {} }
    expect(isTauriDesktop()).toBe(true)
  })

  it('detects presence via the in operator even for a falsy value', () => {
    ;(window as TauriWindow).__TAURI_INTERNALS__ = undefined
    expect(isTauriDesktop()).toBe(true)
  })
})

describe('desktop guards: installDesktopGuards', () => {
  let cleanupGuards: (() => void) | null = null

  afterEach(() => {
    cleanupGuards?.()
    cleanupGuards = null
    document.body.innerHTML = ''
    window.getSelection()?.removeAllRanges()
    deleteTauriInternals()
  })

  it('prevents contextmenu in normal regions', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)
    const target = document.createElement('div')
    target.textContent = 'plain area'
    document.body.appendChild(target)

    const event = dispatchMouseContextMenu(target)
    expect(event.defaultPrevented).toBe(true)
  })

  it('does not prevent contextmenu inside input, textarea or contenteditable', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const input = document.createElement('input')
    const textarea = document.createElement('textarea')
    const editable = document.createElement('div')
    editable.setAttribute('contenteditable', 'true')
    const nestedEditableChild = document.createElement('span')
    editable.appendChild(nestedEditableChild)
    document.body.append(input, textarea, editable)

    for (const target of [input, textarea, editable, nestedEditableChild]) {
      const event = dispatchMouseContextMenu(target)
      expect(event.defaultPrevented).toBe(false)
    }
  })

  it('does not prevent contextmenu while text is selected', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const paragraph = document.createElement('p')
    paragraph.textContent = 'selectable text'
    document.body.appendChild(paragraph)
    const range = document.createRange()
    range.selectNodeContents(paragraph.firstChild as ChildNode)
    const selection = window.getSelection()
    expect(selection).not.toBeNull()
    selection!.removeAllRanges()
    selection!.addRange(range)
    expect(selection!.toString().trim().length).toBeGreaterThan(0)

    const event = dispatchMouseContextMenu(paragraph)
    expect(event.defaultPrevented).toBe(false)
  })

  it('still prevents contextmenu for a whitespace-only selection', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const paragraph = document.createElement('p')
    paragraph.textContent = '   '
    document.body.appendChild(paragraph)
    const range = document.createRange()
    range.selectNodeContents(paragraph.firstChild as ChildNode)
    const selection = window.getSelection()
    selection!.removeAllRanges()
    selection!.addRange(range)
    expect(selection!.toString().trim()).toBe('')

    const event = dispatchMouseContextMenu(paragraph)
    expect(event.defaultPrevented).toBe(true)
  })

  it('prevents dragover and drop navigation', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const target = document.createElement('div')
    document.body.appendChild(target)

    const dragOver = new DragEvent('dragover', { bubbles: true, cancelable: true })
    target.dispatchEvent(dragOver)
    expect(dragOver.defaultPrevented).toBe(true)

    const drop = new DragEvent('drop', { bubbles: true, cancelable: true })
    target.dispatchEvent(drop)
    expect(drop.defaultPrevented).toBe(true)
  })

  it('binds Ctrl+N to onNewConversation and prevents default', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const event = dispatchKey({ key: 'n', ctrlKey: true })
    expect(event.defaultPrevented).toBe(true)
    expect(handlers.onNewConversation).toHaveBeenCalledTimes(1)
    expect(handlers.onToggleSidebar).not.toHaveBeenCalled()
    expect(handlers.onToggleSettings).not.toHaveBeenCalled()
  })

  it('binds Cmd/Meta+N, Meta+B and Cmd+, shortcuts', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const newEvent = dispatchKey({ key: 'n', metaKey: true })
    expect(newEvent.defaultPrevented).toBe(true)
    expect(handlers.onNewConversation).toHaveBeenCalledTimes(1)

    const sidebarEvent = dispatchKey({ key: 'b', metaKey: true })
    expect(sidebarEvent.defaultPrevented).toBe(true)
    expect(handlers.onToggleSidebar).toHaveBeenCalledTimes(1)

    const settingsEvent = dispatchKey({ key: ',', metaKey: true })
    expect(settingsEvent.defaultPrevented).toBe(true)
    expect(handlers.onToggleSettings).toHaveBeenCalledTimes(1)
  })

  it('binds Ctrl+B and Ctrl+, to their handlers', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const sidebarEvent = dispatchKey({ key: 'b', ctrlKey: true })
    expect(sidebarEvent.defaultPrevented).toBe(true)
    expect(handlers.onToggleSidebar).toHaveBeenCalledTimes(1)

    const settingsEvent = dispatchKey({ key: ',', ctrlKey: true })
    expect(settingsEvent.defaultPrevented).toBe(true)
    expect(handlers.onToggleSettings).toHaveBeenCalledTimes(1)

    expect(handlers.onNewConversation).not.toHaveBeenCalled()
  })

  it('handles uppercase key values for N/B shortcuts', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const event = dispatchKey({ key: 'N', ctrlKey: true })
    expect(event.defaultPrevented).toBe(true)
    expect(handlers.onNewConversation).toHaveBeenCalledTimes(1)
  })

  it('ignores shortcuts with Alt, Shift, no modifier or active composition', () => {
    const handlers = createHandlers()
    cleanupGuards = installDesktopGuards(handlers)

    const combos: KeyboardEventInit[] = [
      { key: 'n', ctrlKey: true, altKey: true },
      { key: 'b', metaKey: true, altKey: true },
      { key: ',', ctrlKey: true, altKey: true },
      { key: 'n', ctrlKey: true, shiftKey: true },
      { key: 'b', metaKey: true, shiftKey: true },
      { key: ',', metaKey: true, shiftKey: true },
      { key: 'n' },
      { key: 'b' },
      { key: ',' },
      { key: 'n', ctrlKey: true, isComposing: true },
      { key: 'b', metaKey: true, isComposing: true },
      { key: ',', ctrlKey: true, isComposing: true },
      { key: 'x', ctrlKey: true },
    ]

    for (const init of combos) {
      const event = dispatchKey(init)
      expect(event.defaultPrevented).toBe(false)
    }
    expect(handlers.onNewConversation).not.toHaveBeenCalled()
    expect(handlers.onToggleSidebar).not.toHaveBeenCalled()
    expect(handlers.onToggleSettings).not.toHaveBeenCalled()
  })

  it('removes all listeners after cleanup', () => {
    const handlers = createHandlers()
    const cleanup = installDesktopGuards(handlers)
    cleanup()
    cleanupGuards = null
    // Cleanup is idempotent.
    expect(() => cleanup()).not.toThrow()

    const target = document.createElement('div')
    document.body.appendChild(target)

    const contextEvent = dispatchMouseContextMenu(target)
    expect(contextEvent.defaultPrevented).toBe(false)

    const dragOver = new DragEvent('dragover', { bubbles: true, cancelable: true })
    target.dispatchEvent(dragOver)
    expect(dragOver.defaultPrevented).toBe(false)

    const drop = new DragEvent('drop', { bubbles: true, cancelable: true })
    target.dispatchEvent(drop)
    expect(drop.defaultPrevented).toBe(false)

    for (const init of [
      { key: 'n', ctrlKey: true },
      { key: 'b', metaKey: true },
      { key: ',', ctrlKey: true },
    ]) {
      const event = dispatchKey(init)
      expect(event.defaultPrevented).toBe(false)
    }
    expect(handlers.onNewConversation).not.toHaveBeenCalled()
    expect(handlers.onToggleSidebar).not.toHaveBeenCalled()
    expect(handlers.onToggleSettings).not.toHaveBeenCalled()
  })
})
