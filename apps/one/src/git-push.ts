import type { GitPanelSnapshot, WakuClient } from '@waku/client'
import type { CommitBaseline } from './git-commit-baseline'
import { readCommitHead } from './git-commit-journal'

type PushTarget = Pick<GitPanelSnapshot, 'branch' | 'origin_url' | 'upstream' | 'can_push'>

export function samePushTarget(reviewed: PushTarget, next: PushTarget) {
  return (
    next.branch === reviewed.branch &&
    next.can_push === reviewed.can_push &&
    next.origin_url === reviewed.origin_url &&
    next.upstream?.name === reviewed.upstream?.name
  )
}

/** A standalone push publishes existing commits, independent of index and working tree edits. */
export async function verifyReviewedPush(
  client: WakuClient,
  cwd: string,
  base: string | null,
  { reviewed, historyHead }: Pick<CommitBaseline, 'reviewed' | 'historyHead'>,
  current: () => boolean,
  mode: 'standalone' | 'sync' | 'shortcut' = 'standalone',
) {
  const result = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  const next =
    result.type === 'workspace' && result.result.type === 'gitPanel' ? result.result.snapshot : null
  if (!current() || !next?.can_push || !samePushTarget(reviewed, next))
    throw new Error('Could not confirm the same push target. Review the branch and remote.')
  if (mode !== 'standalone' && (!next.upstream || next.upstream.behind !== 0 || next.upstream.ahead < 1))
    throw new Error(
      mode === 'sync'
        ? 'Upstream changed after the pull. Review the branch before pushing.'
        : 'Upstream changed. Review the branch before pushing.',
    )
  // Legacy snapshots omit HEAD even on a clean branch with outgoing commits.
  const expected = reviewed.head || historyHead
  if (!expected)
    throw new Error('Could not confirm the reviewed commit. Refresh before pushing.')
  const head = reviewed.head ? next.head : await readCommitHead(client, cwd)
  if (!current() || !head)
    throw new Error('Could not confirm the current commit. Refresh before pushing.')
  if (next.head !== reviewed.head || head !== expected)
    throw new Error('The branch commit changed after review. Review the latest commit before pushing.')
}

export async function pushReviewedBranch(
  client: WakuClient,
  cwd: string,
  base: string | null,
  review: Pick<CommitBaseline, 'reviewed' | 'historyHead'>,
  current: () => boolean,
  mode: 'standalone' | 'sync' | 'shortcut' = 'standalone',
  verifyRoot?: () => Promise<boolean>,
) {
  await verifyReviewedPush(client, cwd, base, review, current, mode)
  if (verifyRoot && (!current() || !(await verifyRoot())))
    throw new Error('The terminal checkout changed. Review the branch before pushing.')
  if (!current()) throw new Error('The checkout changed before pushing.')
  try {
    const response = await client.request({ type: 'workspace', operation: { type: 'push', cwd } })
    if (response.type !== 'workspace' || response.result.type !== 'ack')
      throw new Error('The daemon did not confirm the push.')
  } catch (cause) {
    throw new Error(
      `${cause instanceof Error ? cause.message : 'Could not confirm the push.'} Check the remote before retrying.`,
    )
  }
}
