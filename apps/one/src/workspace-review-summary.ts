import {
  sameReviewSource,
  type LastTurnReviewSource,
  type WorkspaceReviewSource,
} from './workspace-review-data'

const labels = {
  uncommitted: 'Uncommitted',
  unstaged: 'Unstaged',
  staged: 'Staged',
  committed: 'Committed',
  branch: 'Branch',
}
export function reviewSourceLabel(
  source: WorkspaceReviewSource,
  latest: LastTurnReviewSource | null,
) {
  if (typeof source === 'string') return labels[source]
  return latest && sameReviewSource(source, latest)
    ? 'Last Turn'
    : 'Turn ' + source.lastTurn.turn_count
}

export function reviewTotals(numstat: string) {
  let additions = 0,
    deletions = 0
  for (const line of numstat.split('\n')) {
    const [added, removed, path] = line.split('\t', 3)
    if (path === undefined) continue
    if (added && /^\d+$/.test(added)) additions += Number(added)
    if (removed && /^\d+$/.test(removed)) deletions += Number(removed)
  }
  return { additions, deletions }
}
