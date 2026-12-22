import type { ArtifactMultiCompareResult } from '@/lib/contract'

export interface MultiCompareCandidate {
  id: string
}

export interface MultiCompareScope {
  artifactId: string
  baseVersionId: string
  targets: string[]
}

/**
 * Snapshot of the inputs a multi-compare run depends on. Changing the base
 * artifact or base version (or the candidate list) changes the scope key, so
 * cached results from the old base can be discarded.
 */
export function buildMultiCompareScope(input: {
  artifactId: string | null | undefined
  baseVersionId: string
  versions: readonly MultiCompareCandidate[]
  limit?: number
}): MultiCompareScope | null {
  const artifactId = input.artifactId?.trim()
  if (!artifactId || !input.baseVersionId) return null
  const limit = Math.max(1, input.limit ?? 3)
  const targets: string[] = []
  for (const version of input.versions) {
    if (!version.id || version.id === input.baseVersionId || targets.includes(version.id)) continue
    targets.push(version.id)
    if (targets.length >= limit) break
  }
  if (targets.length === 0) return null
  return { artifactId, baseVersionId: input.baseVersionId, targets }
}

export function multiCompareScopeKey(scope: MultiCompareScope | null): string {
  if (!scope) return ''
  return `${scope.artifactId}\u0000${scope.baseVersionId}\u0000${scope.targets.join('\u0001')}`
}

/** True only when a multi-compare result was computed for the current scope. */
export function isMultiCompareCurrent(
  result: ArtifactMultiCompareResult | null | undefined,
  scope: MultiCompareScope | null,
): boolean {
  if (!result || !scope) return false
  if (result.artifactId !== scope.artifactId) return false
  if (result.baseVersionId !== scope.baseVersionId) return false
  if (result.compareIds.length !== scope.targets.length) return false
  const returned = new Set(result.compareIds)
  if (returned.size !== scope.targets.length) return false
  return scope.targets.every((id) => returned.has(id))
}
