import type { WakuClient } from '@waku/client'
import type { InboxDetail } from './github-inbox-detail-data'

export async function fetchGithubFixBranch(
  client: WakuClient,
  item: InboxDetail,
  repo: string,
  current: () => boolean,
) {
  if (item.kind !== 'pullRequest' || !current()) throw new Error('The GitHub item changed.')
  const check = await client.request(
    { type: 'workspace', operation: { type: 'resolveGitHubRepo', cwd: item.cwd } },
    undefined,
    undefined,
    { timeoutMs: 15000 },
  )
  const result = check.type === 'workspace' ? check.result : null
  if (
    !current() ||
    result?.type !== 'gitHubRepo' ||
    !result.repo ||
    `${result.repo.owner}/${result.repo.name}`.toLowerCase() !== repo.toLowerCase()
  )
    throw new Error('The project no longer matches this GitHub item.')
  // The daemon force-updates the destination ref; a unique name avoids
  // rewriting a branch that may contain somebody's work.
  const branch = `waku/pr-${item.detail.summary.number}/${crypto.randomUUID()}`
  try {
    const response = await client.request(
      {
        type: 'workspace',
        operation: {
          type: 'fetchPullRequestHead',
          cwd: item.cwd,
          number: item.detail.summary.number,
          branch,
        },
      },
      undefined,
      undefined,
      { timeoutMs: 30000 },
    )
    if (!current()) throw new Error('The GitHub item changed.')
    if (response.type !== 'workspace' || response.result.type !== 'ack')
      throw new Error('fetch failed')
    return { branch, error: null }
  } catch {
    if (!current()) throw new Error('The GitHub item changed.')
    return { branch: null, error: 'Could not fetch the pull request branch' }
  }
}
