import type {
  IssueDetail,
  NotificationThread,
  Project,
  PullRequestDetail,
  WakuClient,
} from '@waku/client'

export type InboxDetail = (
  { kind: 'issue'; detail: IssueDetail } | { kind: 'pullRequest'; detail: PullRequestDetail }
) & { projectId: string; cwd: string }

export async function readInboxDetail(
  client: WakuClient,
  project: Pick<Project, 'id' | 'path'>,
  kind: InboxDetail['kind'],
  number: number,
  current: () => boolean,
): Promise<InboxDetail | null> {
  const operation =
    kind === 'issue'
      ? { type: 'getIssue' as const, cwd: project.path, number }
      : { type: 'getPullRequest' as const, cwd: project.path, number }
  const response = await client.request({ type: 'workspace', operation }, undefined, undefined, {
    timeoutMs: 15000,
  })
  if (!current()) return null
  if (response.type !== 'workspace') throw new Error('Could not load GitHub detail.')
  if (response.result.type === 'issue' && response.result.detail && kind === 'issue')
    return { kind, detail: response.result.detail, projectId: project.id, cwd: project.path }
  if (response.result.type === 'pullRequest' && response.result.detail && kind === 'pullRequest')
    return { kind, detail: response.result.detail, projectId: project.id, cwd: project.path }
  throw new Error('Could not load GitHub detail.')
}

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
  return readInboxDetail(client, candidates[index]!, thread.subjectType, thread.number, current)
}
