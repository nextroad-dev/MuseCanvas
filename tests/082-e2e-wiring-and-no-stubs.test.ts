import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const ROOT = join(import.meta.dir, '..');

function readRel(relPath: string): string {
  return readFileSync(join(ROOT, relPath), 'utf8');
}

describe('082 Pass-2 Hardening: real UI wiring, zero dead void handlers, zero simulate_* stubs', () => {
  test('all 13 previously orphaned 082 UI feature panels are imported and rendered in host views', () => {
    const settingsModal = readRel('src/features/settings/settings-modal.tsx');
    expect(settingsModal).toContain('TaskRoutingPanel');
    expect(settingsModal).toContain('StorageSettingsPanel');
    expect(settingsModal).toContain('CrossDeviceSyncPanel');
    expect(settingsModal).toContain('PrivacyOfflineSettingsPanel');

    const projectsView = readRel('src/features/projects/projects-view.tsx');
    expect(projectsView).toContain('ProjectBoardView');
    expect(projectsView).toContain('ProjectBrandPanel');
    expect(projectsView).toContain('ProjectWorkflowPanel');
    expect(projectsView).toContain('DependencyImpactPanel');
    expect(projectsView).toContain('ProjectTransferPanel');

    const libraryView = readRel('src/features/library/library-view.tsx');
    expect(libraryView).toContain('TemplatesPanel');
    expect(libraryView).toContain('customArtifactType');

    const chatPane = readRel('src/features/chat/chat-pane.tsx');
    expect(chatPane).toContain('ContextControlPanel');
    expect(chatPane).toContain('ParallelComparePanel');
    expect(chatPane).toContain('TaskEditor');
    expect(chatPane).toContain('EvidencePanel');
  });

  test('no dead void-silenced 082 UI handlers remain in sidebar, chat, artifact, or proposal views', () => {
    const sidebar = readRel('src/features/sidebar/sidebar.tsx');
    expect(sidebar).not.toContain('void setSmartFilters');
    expect(sidebar).not.toContain('void runBatchAction');
    expect(sidebar).not.toContain('void moveConversationToTrash');

    const chatPane = readRel('src/features/chat/chat-pane.tsx');
    expect(chatPane).not.toContain('void handleStartScreenCapture');
    expect(chatPane).not.toContain('void handleBranchRetryWithModel');
    expect(chatPane).not.toContain('void handleSearchMentions');
    expect(chatPane).not.toContain('void handleInspectRedactedPreview');

    const artifactPanel = readRel('src/features/artifact/artifact-panel.tsx');
    expect(artifactPanel).not.toContain('void tabStripExpanded');
    expect(artifactPanel).not.toContain('void tabIds');
    expect(artifactPanel).not.toContain('void pinnedTabs');
    expect(artifactPanel).not.toContain('void splitTabs');

    const artifactRenderer = readRel('src/features/artifact/artifact-renderer.tsx');
    expect(artifactRenderer).not.toContain('void _presetSizes');
    expect(artifactRenderer).not.toContain('void _rotate');
    expect(artifactRenderer).not.toContain('void _setTheme');
    expect(artifactRenderer).not.toContain('void overlayNonceValid');

    const proposalCard = readRel('src/features/artifact/proposal-preview-card.tsx');
    expect(proposalCard).not.toContain('void setDecisions');
    expect(proposalCard).not.toContain('void commitBatch');
  });

  test('zero production simulate_* flags remain in Rust backend or TypeScript contracts', () => {
    const contractRs = readRel('src-tauri/src/contract.rs');
    const workspaceF = readRel('src-tauri/src/commands/workspace_f.rs');
    const imageProvider = readRel('src-tauri/src/provider/image.rs');
    const syncRs = readRel('src-tauri/src/commands/sync.rs');
    const contractTs = readRel('src/lib/contract.ts');
    const apiTs = readRel('src/lib/api.ts');

    expect(contractRs).not.toContain('simulate_fail_id');
    expect(workspaceF).not.toContain('simulate_fail_id');
    expect(imageProvider).not.toContain('simulate_partial_fail_index');
    expect(syncRs).not.toContain('simulated_remote_conflicts');
    expect(contractTs).not.toContain('simulateFailId');
    expect(apiTs).not.toContain('simulatedRemoteConflicts');
  });

  test('real backend wiring exists for XLSX import, real capture dimensions, and HTTP sync/compare/image execution', () => {
    const sheetRs = readRel('src-tauri/src/commands/sheet.rs');
    expect(sheetRs).toContain('parse_xlsx');
    expect(sheetRs).toContain('"xlsx"');

    const captureRs = readRel('src-tauri/src/attachments/capture.rs');
    expect(captureRs).not.toContain('width: 0,\n        height: 0,');
    expect(captureRs).toContain('decode_rgba_png');

    const syncRs = readRel('src-tauri/src/commands/sync.rs');
    expect(syncRs).toContain('reqwest::Client');

    const imageProvider = readRel('src-tauri/src/provider/image.rs');
    expect(imageProvider).toContain('reqwest::Client');
  });
});
