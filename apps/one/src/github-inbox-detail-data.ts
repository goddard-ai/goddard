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

/** Resolve project repositories off the render path, preserving project order. */
export async function resolveInboxProjects(
  client: WakuClient,
  projects: readonly Project[],
  current: () => boolean,
): Promise<Map<string, Project[]>> {
  const candidates = projects.filter((project) => project.kind !== 'friends' && project.path)
  const resolved: Array<string | undefined> = []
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
        if (result?.type === 'gitHubRepo' && result.repo)
          resolved[index] = `${result.repo.owner}/${result.repo.name}`.toLowerCase()
      } catch {
        // A checkout that cannot resolve GitHub does not prevent another match.
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(4, candidates.length) }, worker))
  const repos = new Map<string, Project[]>()
  if (!current()) return repos
  for (const [index, key] of resolved.entries()) {
    if (!key) continue
    const group = repos.get(key) ?? []
    group.push(candidates[index]!)
    repos.set(key, group)
  }
  return repos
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
  const repos = await resolveInboxProjects(client, projects, current)
  if (!current()) return null
  const project = repos.get(thread.repo.toLowerCase())?.at(-1)
  return project
    ? readInboxDetail(client, project, thread.subjectType, thread.number, current)
    : null
}
