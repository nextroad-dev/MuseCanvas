/** Shared behavioral cases so both IPC completeness gates exercise the same contract. */
export function webappWrapperCases(api: typeof import('@/lib/api')) {
  return [
    {
      exportName: 'artifactWebappPickImport',
      label: 'native picker receives conversation scope, never a host directory',
      run: () => api.artifactWebappPickImport('conv-1'),
      command: 'artifact_webapp_pick_import',
      args: { conversationId: 'conv-1' },
    },
    {
      exportName: 'artifactWebappCommitImport',
      label: 'new artifact uses confirmed import capability',
      run: () => api.artifactWebappCommitImport('conv-1', 'import-1', 'Website'),
      command: 'artifact_webapp_commit_import',
      args: { conversationId: 'conv-1', importId: 'import-1', title: 'Website', artifactId: null, baseVersionId: null },
    },
    {
      exportName: 'artifactWebappCommitImport',
      label: 'reimport binds the current artifact and base version',
      run: () => api.artifactWebappCommitImport('conv-1', 'import-2', 'Website', 'art-1', 'ver-1'),
      command: 'artifact_webapp_commit_import',
      args: { conversationId: 'conv-1', importId: 'import-2', title: 'Website', artifactId: 'art-1', baseVersionId: 'ver-1' },
    },
    {
      exportName: 'artifactWebappCancelImport',
      label: 'releases the uncommitted import capability',
      run: () => api.artifactWebappCancelImport('import-1'),
      command: 'artifact_webapp_cancel_import',
      args: { importId: 'import-1' },
    },
    {
      exportName: 'artifactWebappReadFile',
      label: 'reads one frozen file in a specific version',
      run: () => api.artifactWebappReadFile('conv-1', 'art-1', 'ver-1', 'assets/main.js'),
      command: 'artifact_webapp_read_file',
      args: { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'ver-1', path: 'assets/main.js' },
    },
    {
      exportName: 'artifactWebappPreviewRegister',
      label: 'registers a version-scoped preview',
      run: () => api.artifactWebappPreviewRegister('conv-1', 'art-1', 'ver-1'),
      command: 'artifact_webapp_preview_register',
      args: { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'ver-1' },
    },
    {
      exportName: 'artifactWebappPreviewRelease',
      label: 'uses the webapp release namespace',
      run: () => api.artifactWebappPreviewRelease('preview-1'),
      command: 'artifact_webapp_preview_release',
      args: { id: 'preview-1' },
    },
    {
      exportName: 'artifactWebappExport',
      label: 'exports only to the selected target without overwrite',
      run: () => api.artifactWebappExport('conv-1', 'art-1', 'ver-1', '/selected/site.zip', false),
      command: 'artifact_webapp_export',
      args: { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'ver-1', path: '/selected/site.zip', allowOverwrite: false },
    },
    {
      exportName: 'artifactWebappExport',
      label: 'preserves explicit overwrite authorization',
      run: () => api.artifactWebappExport('conv-1', 'art-1', 'ver-1', '/selected/site.zip', true),
      command: 'artifact_webapp_export',
      args: { conversationId: 'conv-1', artifactId: 'art-1', versionId: 'ver-1', path: '/selected/site.zip', allowOverwrite: true },
    },
  ]
}
