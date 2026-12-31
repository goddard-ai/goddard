import { desktopText, type DesktopLocale } from './desktop-language'
import {
  decodeGitPath,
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

export function reviewTotals(numstat: string, paths?: ReadonlySet<string>) {
  let files = 0,
    additions = 0,
    deletions = 0
  for (const line of numstat.split('\n')) {
    const [added, removed, path] = line.split('\t', 3)
    if (path === undefined) continue
    if (paths && !paths.has(decodeGitPath(path) ?? '')) continue
    files++
    if (added && /^\d+$/.test(added)) additions += Number(added)
    if (removed && /^\d+$/.test(removed)) deletions += Number(removed)
  }
  return { files, additions, deletions }
}
