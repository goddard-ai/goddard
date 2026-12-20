import type {
  IssueDetail,
  NotificationThread,
  Project,
  PullRequestDetail,
  WakuClient,
} from '@waku/client'

export type InboxDetail =
  { kind: 'issue'; detail: IssueDetail } | { kind: 'pullRequest'; detail: PullRequestDetail }

/** Resolve the local checkout that owns an inbox subject, then load its detail. */
export async function loadInboxDetail(
  client: WakuClient,
  projects: readonly Project[],
  thread: NotificationThread,
  current: () => boolean,
): Promise<InboxDetail | null> {
  if (
    (thread.subjectType !== 'issue' && thread.subjectType !== 'pullRequest') ||
    thread.number == null
  )
    return null
  const candidates = projects.filter((project) => project.kind !== 'friends' && project.path)
  const resolved: boolean[] = []
  let next = 0
  async function worker() {
    while (current()) {
      const index = next++
      if (index >= candidates.length) return
      try {
        const response = await client.request(
          {
            type: 'workspace',
            operation: { type: 'resolveGitHubRepo', cwd: candidates[index]!.path },
          },
          undefined,
          undefined,
          { timeoutMs: 15000 },
        )
        if (!current()) return
        const result = response.type === 'workspace' ? response.result : null
        resolved[index] =
          result?.type === 'gitHubRepo' &&
          !!result.repo &&
          `${result.repo.owner}/${result.repo.name}`.toLowerCase() === thread.repo.toLowerCase()
      } catch {
        // A checkout that cannot resolve GitHub does not prevent another match.
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(4, candidates.length) }, worker))
  if (!current()) return null
  const index = resolved.lastIndexOf(true)
  if (index < 0) return null
  const operation =
    thread.subjectType === 'issue'
      ? { type: 'getIssue' as const, cwd: candidates[index]!.path, number: thread.number }
      : { type: 'getPullRequest' as const, cwd: candidates[index]!.path, number: thread.number }
  const response = await client.request({ type: 'workspace', operation }, undefined, undefined, {
    timeoutMs: 15000,
  })
  if (!current()) return null
  if (response.type !== 'workspace') throw new Error('Could not load GitHub detail.')
  if (response.result.type === 'issue' && response.result.detail && operation.type === 'getIssue')
    return { kind: 'issue', detail: response.result.detail }
  if (
    response.result.type === 'pullRequest' &&
    response.result.detail &&
    operation.type === 'getPullRequest'
  )
    return { kind: 'pullRequest', detail: response.result.detail }
  throw new Error('Could not load GitHub detail.')
}
