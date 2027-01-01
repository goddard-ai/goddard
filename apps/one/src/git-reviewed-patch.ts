import type { AgentSession, ReviewDiffData, WakuClient } from '@waku/client'
import {
  readSelectedFileReview,
  readWorkspaceReview,
  reviewPath,
  type ReviewTarget,
  type WorkspaceReviewSource,
} from './workspace-review-data'

export type ReviewedPatch = { data: ReviewDiffData; file?: ReviewTarget }

type ReviewOwner = {
  client: WakuClient
  checkout: string
  task: Pick<AgentSession, 'id' | 'incognito'> | null
}
type PanelReviews = { current: readonly ReviewedPatch[] }

// Review and Git unmount each other. Keep the inspected patches with their
// open tabs, but never persist them or reuse them across checkout changes.
export type TaskReviews = {
  scope: string
  revision: string
  client: WakuClient
  key: string
  reviews: PanelReviews
}

export function taskCommitReviews(
  previous: TaskReviews | undefined,
  scope: string,
  revision: string,
  owner: ReviewOwner,
): TaskReviews {
  const key = reviewKey(owner)
  if (previous?.scope === scope && previous.revision === revision &&
      previous.client === owner.client && previous.key === key) return previous
  return { scope, revision, client: owner.client, key, reviews: { current: [] } }
}

export function matchingCommitReviews(saved: TaskReviews | null | undefined, owner: ReviewOwner) {
  return saved?.client === owner.client && saved.key === reviewKey(owner) ? saved.reviews : undefined
}

export function pruneTaskReviews(
  saved: Map<string, TaskReviews>,
  tabs: readonly { scope: string; kind: string }[],
) {
  if (!saved.size) return
  const live = new Set<string>()
  for (const tab of tabs)
    if (tab.kind === 'git' || tab.kind === 'review') live.add(tab.scope)
  for (const scope of saved.keys()) if (!live.has(scope)) saved.delete(scope)
}

// Register only the selected task for the sibling commit dialog, including
// when the optional Git panel is disabled.
const panels = new WeakMap<WakuClient, Map<string, PanelReviews>>()

function reviewKey({ checkout, task }: ReviewOwner) {
  return JSON.stringify([checkout, task?.id, !!task?.incognito])
}

export function registerCommitReviews(owner: ReviewOwner, reviews: PanelReviews) {
  const key = reviewKey(owner)
  const mounted = panels.get(owner.client) ?? new Map<string, PanelReviews>()
  mounted.set(key, reviews)
  panels.set(owner.client, mounted)
  return () => {
    if (mounted.get(key) === reviews) mounted.delete(key)
  }
}

export function mountedCommitReviews(owner: ReviewOwner) {
  return panels.get(owner.client)?.get(reviewKey(owner))
}

// A staged-only commit leaves the working tree relative to the index intact.
export function finishCommitReviews(
  owner: PanelReviews,
  checked: readonly ReviewedPatch[],
  includeUnstaged: boolean,
) {
  if (owner.current === checked)
    owner.current = includeUnstaged
      ? []
      : checked.filter((patch) => patch.data.source === 'unstaged')
}

// A full review replaces the whole range. A fallback updates only its path,
// even when reopening Review after the previous view was unmounted.
export function rememberCommitReview(history: readonly ReviewedPatch[], review: ReviewedPatch) {
  const source = review.data.source
  if (source !== 'staged' && source !== 'unstaged' && source !== 'uncommitted') return history
  const { file } = review
  return [
    review,
    ...history.filter(
      (item) => item.data.source !== source || (file && item.file?.path !== file.path),
    ),
  ]
}

// The Git panel only offers Commit All on an empty index. The dialog can
// include both ranges, so a full staged review cannot replace a working one.
export function commitReviewChecks(
  history: readonly ReviewedPatch[],
  includeUnstaged: boolean,
  hasUnstaged: boolean,
  hasStaged = !includeUnstaged,
) {
  const checks: ReviewedPatch[] = []
  let staged = hasStaged
  let working = includeUnstaged && hasUnstaged
  for (const review of history) {
    if (!staged && !working) break
    const { source } = review.data
    if (source === 'uncommitted') {
      if (!includeUnstaged && hasUnstaged) continue
    } else if (source === 'staged') {
      if (!staged) continue
    } else if (source !== 'unstaged' || !working) continue
    checks.push(review)
    if (review.file) continue
    if (source === 'staged') staged = false
    if (source !== 'staged') working = false
  }
  return checks
}

// A file link can still open if the daemon cannot produce the entire diff.
// Once the workspace review is visible it also guards the next commit.
// A refresh failure must leave that review intact, including the other files.
export async function loadReviewPatch(
  client: WakuClient,
  cwd: string,
  source: WorkspaceReviewSource,
  target: ReviewTarget | null | undefined,
  previous: ReviewedPatch | undefined,
  active: () => boolean,
): Promise<{ reviewed: ReviewedPatch; notice?: string }> {
  let data: ReviewDiffData
  try {
    data = await readWorkspaceReview(client, cwd, source)
  } catch (cause) {
    if (!active() || !target || source !== target.source || (previous && !previous.file))
      throw cause
    const notice = cause instanceof Error ? cause.message : 'Could not load review changes.'
    try {
      const data = await readSelectedFileReview(client, cwd, target)
      return { reviewed: { data, file: target }, notice }
    } catch (fallback) {
      const detail =
        fallback instanceof Error ? fallback.message : 'Could not load the selected file diff.'
      throw new Error(notice + ' ' + detail)
    }
  }
  // Git status spans the checkout, but unstaged review follows the project.
  // A successful project diff may omit the file the user actually opened.
  if (source === 'unstaged' && target?.source === source && (!previous || previous.file) && active()) {
    for (const [header] of data.patch.matchAll(/^diff --git .*$/gm)) {
      if (reviewPath(header) === target.path) return { reviewed: { data } }
    }
    const selected = await readSelectedFileReview(client, cwd, target)
    return { reviewed: { data: selected, file: target } }
  }
  return { reviewed: { data } }
}

// Compare the same daemon projection the user saw, including single-file fallback reviews.
// A last-turn or history diff describes a different range from a new commit.
export async function verifyReviewedPatch(
  client: WakuClient,
  cwd: string,
  reviewed: ReviewedPatch,
  includeUnstaged: boolean,
  hasUnstaged: boolean,
) {
  const { data, file } = reviewed
  const source = data.source
  if (source === 'uncommitted') {
    if (!includeUnstaged && hasUnstaged) return
  } else if (source === 'unstaged') {
    if (!includeUnstaged) return
  } else if (source !== 'staged') return

  const fresh = file
    ? await readSelectedFileReview(client, cwd, file)
    : await readWorkspaceReview(client, cwd, source)
  if (
    fresh.patch !== data.patch ||
    fresh.numstat !== data.numstat ||
    fresh.completeContext !== data.completeContext
  )
    throw new Error('Files changed since review. Open Review again before committing.')
}
