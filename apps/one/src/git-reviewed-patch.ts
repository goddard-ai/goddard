import type { ReviewDiffData, WakuClient } from '@waku/client'
import {
  readSelectedFileReview,
  readWorkspaceReview,
  type ReviewTarget,
} from './workspace-review-data'

export type ReviewedPatch = { data: ReviewDiffData; file?: ReviewTarget }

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
