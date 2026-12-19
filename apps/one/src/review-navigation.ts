import type { WorkspaceReviewSource } from './workspace-review-data'

export type ReviewSelection = { label: string | null; index: number }

type StableSource = Exclude<WorkspaceReviewSource, object>

function sourceKey(source: WorkspaceReviewSource): string {
  if (typeof source === 'string') return source
  const turn = source.lastTurn
  return JSON.stringify(['lastTurn', turn.session_id, turn.turn_id, turn.turn_count])
}

/** Keep review navigation in memory; task paths are never written to local storage. */
export function createReviewNavigation() {
  let source: StableSource = 'uncommitted'
  const selections = new Map<string, ReviewSelection>()
  return {
    source: () => source,
    rememberSource(next: WorkspaceReviewSource) {
      // A last-turn reference can become stale while the panel is closed.
      source = typeof next === 'string' ? next : 'uncommitted'
    },
    selection(next: WorkspaceReviewSource) {
      return selections.get(sourceKey(next)) ?? null
    },
    rememberSelection(next: WorkspaceReviewSource, selection: ReviewSelection) {
      const key = sourceKey(next)
      selections.delete(key)
      selections.set(key, { ...selection })
      if (selections.size > 16) selections.delete(selections.keys().next().value!)
    },
  }
}

export type ReviewNavigation = ReturnType<typeof createReviewNavigation>
const reviews = new Map<string, ReviewNavigation>()

/** Owner, task, checkout and privacy isolate local and remote review state. */
export function reviewNavigation(owner: string, taskId: string, cwd: string, privateTask: boolean) {
  const key = JSON.stringify([owner, taskId, cwd, privateTask])
  let navigation = reviews.get(key)
  if (!navigation) navigation = createReviewNavigation()
  reviews.delete(key)
  reviews.set(key, navigation)
  if (reviews.size > 256) reviews.delete(reviews.keys().next().value!)
  return navigation
}
