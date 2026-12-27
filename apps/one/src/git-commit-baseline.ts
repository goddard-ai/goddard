import type { GitPanelSnapshot, WakuClient } from '@waku/client'
import { readCommitHead } from './git-commit-journal'
import { verifyReviewedPatch, type ReviewedPatch } from './git-reviewed-patch'
import { readWorkspaceReview } from './workspace-review-data'

export type CommitBaseline = {
  reviewed: GitPanelSnapshot
  stagedPatch: ReviewedPatch | null
  historyHead: string | null | undefined
}

// Older daemons omit the index revision, HEAD or both. Keep the fallback
// patch out of the wire snapshot and the persisted recovery journal.
export async function captureCommitBaseline(
  client: WakuClient,
  cwd: string,
  reviewed: GitPanelSnapshot,
  requireHistory = false,
): Promise<CommitBaseline> {
  const [stagedPatch, historyHead] = await Promise.all([
    reviewed.staged.length && !reviewed.staged_revision
      ? readWorkspaceReview(client, cwd, 'staged').then(
          (data) => ({ data }),
          () => null,
        )
      : null,
    !reviewed.head && (requireHistory || reviewed.can_push || reviewed.staged.length || reviewed.unstaged.length)
      ? readCommitHead(client, cwd)
      : undefined,
  ])
  return { reviewed, stagedPatch, historyHead }
}

export async function verifyCommitBaseline(
  client: WakuClient,
  cwd: string,
  baseline: CommitBaseline,
  head: string | null | undefined,
) {
  const { reviewed, stagedPatch, historyHead } = baseline
  // A confirmed empty history (null) permits the first commit. A failed
  // history read (undefined) needs a snapshot HEAD to verify against instead.
  const expected = reviewed.head ?? historyHead
  if (expected === undefined || (head === undefined && !reviewed.head))
    throw new Error('Could not verify checkout history. Refresh the checkout before committing.')
  if (head !== undefined && expected !== head)
    throw new Error(
      'The checkout changed after review. Review the latest commit before committing.',
    )
  if (!reviewed.staged.length || reviewed.staged_revision) return expected
  if (!stagedPatch || stagedPatch.data.source !== 'staged' || stagedPatch.file)
    throw new Error('Could not verify staged changes. Refresh the checkout before committing.')
  await verifyReviewedPatch(client, cwd, stagedPatch, false, false)
  return expected
}
