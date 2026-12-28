import type { ReviewDiffData, WakuClient } from '@waku/client'
import {
  readSelectedFileReview,
  readWorkspaceReview,
  type ReviewTarget,
  type WorkspaceReviewSource,
} from './workspace-review-data'

export type ReviewedPatch = { data: ReviewDiffData; file?: ReviewTarget }

// Keep the newest review per range, most recent first. Switching tabs
// does not supersede a review of a different set of changes.
export function rememberCommitReview(history: readonly ReviewedPatch[], review: ReviewedPatch) {
  const source = review.data.source
  if (source !== 'staged' && source !== 'unstaged' && source !== 'uncommitted') return history
  return [review, ...history.filter(item => item.data.source !== source)]
}

// The panel offers Commit All only when the index is empty. A combined
// review covers a staged commit only when there are no other edits.
export function latestCommitReview(
  history: readonly ReviewedPatch[],
  includeUnstaged: boolean,
  hasUnstaged: boolean,
) {
  return history.find(({ data: { source } }) =>
    source === 'uncommitted'
      ? includeUnstaged || !hasUnstaged
      : source === (includeUnstaged ? 'unstaged' : 'staged'),
  )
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
  try {
    return { reviewed: { data: await readWorkspaceReview(client, cwd, source) } }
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
