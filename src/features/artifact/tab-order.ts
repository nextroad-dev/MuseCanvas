/** Pure tab ordering and narrow single-window helpers (B01). */

export function reorderTabIds(ids: readonly string[], sourceId: string, targetId: string): string[] {
  if (sourceId === targetId) return [...ids]
  const from = ids.indexOf(sourceId)
  const to = ids.indexOf(targetId)
  if (from < 0 || to < 0) return [...ids]
  const next = [...ids]
  const [moved] = next.splice(from, 1)
  next.splice(to, 0, moved)
  return next
}

export function shouldShowNarrowPane(
  narrowViewport: boolean,
  splitTabs: boolean,
  hasSecondary: boolean,
  activePane: 'primary' | 'secondary',
  pane: 'primary' | 'secondary',
): boolean {
  if (!narrowViewport || !splitTabs || !hasSecondary) return true
  return activePane === pane
}
