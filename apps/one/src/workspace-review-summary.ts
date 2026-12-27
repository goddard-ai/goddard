import { desktopText, type DesktopLocale } from './desktop-language'
import {
  sameReviewSource,
  type LastTurnReviewSource,
  type WorkspaceReviewSource,
} from './workspace-review-data'

const labels = {
  uncommitted: 'diff.source_uncommitted',
  unstaged: 'diff.source_unstaged',
  staged: 'diff.source_staged',
  committed: 'diff.source_committed',
  branch: 'diff.source_branch',
} as const
export function reviewSourceLabel(
  source: WorkspaceReviewSource,
  latest: LastTurnReviewSource | null,
  locale: DesktopLocale = 'en',
) {
  if (typeof source === 'string') return desktopText(locale, labels[source])
  return latest && sameReviewSource(source, latest)
    ? desktopText(locale, 'diff.source_last_turn')
    : desktopText(locale, 'diff.source_turn', { turn: source.lastTurn.turn_count })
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
