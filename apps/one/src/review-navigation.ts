import type { WorkspaceReviewSource } from './workspace-review-data'
import type { ReviewScrollAnchor } from './review-scroll'

export type ReviewSelection = { label: string | null; index: number }
export type ReviewTreeMemory = {
  directories: ReadonlySet<string>
  expanded: ReadonlySet<string>
}

type StableSource = Exclude<WorkspaceReviewSource, object>

function sourceKey(source: WorkspaceReviewSource): string {
  if (typeof source === 'string') return source
  const turn = source.lastTurn
  return JSON.stringify(['lastTurn', turn.session_id, turn.turn_id, turn.turn_count])
}

// The keyboard cursor can be on a folder or on a file the user has not
// opened. Keep it separate from the file and line selected in the diff.
export type ReviewTreePosition = { cursor: string; offset: number; filter: string }
export function createReviewTreeVisit() {
  let saved: { source: string; position: ReviewTreePosition } | null = null
  return {
    read(source: WorkspaceReviewSource) {
      return saved?.source === sourceKey(source) ? saved.position : null
    },
    remember(source: WorkspaceReviewSource, position: ReviewTreePosition | null) {
      saved = position && { source: sourceKey(source), position }
    },
  }
}
export type ReviewTreeVisit = ReturnType<typeof createReviewTreeVisit>

/** Keep review navigation in memory; task paths are never written to local storage. */
export function createReviewNavigation() {
  let source: StableSource = 'uncommitted'
  const selections = new Map<string, ReviewSelection>()
  const anchors = new Map<string, ReviewScrollAnchor>()
  let filter = ''
  let tree: { key: string; state: ReviewTreeMemory } | null = null
  return {
    source: () => source,
    filter: () => filter,
    rememberFilter(value: string) {
      filter = value
    },
    tree(next: WorkspaceReviewSource) {
      return tree?.key === sourceKey(next) ? tree.state : null
    },
    rememberTree(next: WorkspaceReviewSource, state: ReviewTreeMemory) {
      tree = {
        key: sourceKey(next),
        state: { directories: new Set(state.directories), expanded: new Set(state.expanded) },
      }
    },
    clearTree() {
      tree = null
    },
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
    anchor(next: WorkspaceReviewSource) {
      return anchors.get(sourceKey(next)) ?? null
    },
    rememberAnchor(next: WorkspaceReviewSource, anchor: ReviewScrollAnchor | null) {
      const key = sourceKey(next)
      anchors.delete(key)
      if (anchor) anchors.set(key, anchor)
      if (anchors.size > 16) anchors.delete(anchors.keys().next().value!)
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
