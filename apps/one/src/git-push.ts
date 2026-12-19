import type { GitPanelSnapshot, WakuClient } from '@waku/client'

/** A standalone push publishes existing commits, independent of index and working tree edits. */
export async function pushReviewedBranch(
  client: WakuClient,
  cwd: string,
  base: string | null,
  reviewed: GitPanelSnapshot,
  current: () => boolean,
) {
  const result = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  const next =
    result.type === 'workspace' && result.result.type === 'gitPanel' ? result.result.snapshot : null
  if (
    !current() ||
    !next?.can_push ||
    next.branch !== reviewed.branch ||
    next.origin_url !== reviewed.origin_url ||
    next.upstream?.name !== reviewed.upstream?.name
  )
    throw new Error('Could not confirm the same push target. Review the branch and remote.')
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
