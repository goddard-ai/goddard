import type {
  AgentSession,
  NotificationThread,
  Project,
  PullRequestSummary,
  WakuClient,
} from '@waku/client'
import { pullRequestNotificationKey } from './github-notification-key'
import { readSidebarPullRequest } from './sidebar-pull-request'

function checkout(task: AgentSession, paths: Map<string, string>) {
  if (task.archived_at != null || task.boss_managed || !paths.has(task.project_id)) return null
  if (task.detail_loaded !== false && task.turns.length === 0) return null
  const workspace = task.workspace
  return workspace?.kind === 'worktree'
    ? workspace.adoptedBy
      ? null
      : workspace.path
    : workspace?.kind === 'newWorktree'
      ? null
      : (paths.get(task.project_id) ?? null)
}

/** Discover only requested PR keys, sharing the sidebar's serialized host cache. */
export async function discoverInboxOwnedPullRequests(
  client: WakuClient,
  tasks: readonly AgentSession[],
  projects: readonly Project[],
  wanted: ReadonlySet<string>,
  current: () => boolean,
  found: (key: string) => void,
) {
  const paths = new Map(projects.map((project) => [project.id, project.path]))
  const remaining = new Set(wanted)
  for (const task of tasks) {
    if (!current() || !remaining.size) return
    const cwd = checkout(task, paths)
    if (!cwd) continue
    try {
      const badge = await readSidebarPullRequest(client, task, cwd, current)
      if (!current()) return
      for (const url of badge?.urls ?? []) {
        const key = pullRequestNotificationKey(url)
        if (key && remaining.delete(key)) found(key)
      }
    } catch {
      // One unavailable checkout must not hide ownership from other tasks.
    }
  }
}

/** Find the first unarchived task whose attributed PR matches the notification. */
export async function findInboxPullRequestOwner(
  client: WakuClient,
  tasks: readonly AgentSession[],
  projects: readonly Project[],
  thread: NotificationThread,
  current: () => boolean,
): Promise<{ task: AgentSession; summary: PullRequestSummary; projectPath: string } | null> {
  if (thread.subjectType !== 'pullRequest' || thread.number == null) return null
  const expected = `${thread.repo.toLowerCase()}#${thread.number}`
  const paths = new Map(projects.map((project) => [project.id, project.path]))
  let failed = false
  for (const task of tasks) {
    if (!current()) return null
    const cwd = checkout(task, paths)
    if (!cwd) continue
    let badge: Awaited<ReturnType<typeof readSidebarPullRequest>>
    try {
      badge = await readSidebarPullRequest(client, task, cwd, current)
    } catch {
      if (!current()) return null
      failed = true
      continue
    }
    if (!current()) return null
    if (!badge?.urls.some((url) => pullRequestNotificationKey(url) === expected)) continue
    // The shared sidebar cache can be minutes old. Recheck the actual branch
    // and its PR before routing a prompt into an existing task.
    const branch = await client.request(
      {
        type: 'workspace',
        operation: {
          type: 'inspectBranchMetadata',
          cwd,
          identity_only: true,
        },
      },
      undefined,
      undefined,
      { timeoutMs: 8000 },
    )
    if (!current()) return null
    if (branch.type !== 'workspace' || branch.result.type !== 'branchMetadata')
      throw new Error('Could not check the task checkout.')
    const name = branch.result.snapshot?.current
    if (!name) continue
    const response = await client.request(
      {
        type: 'workspace',
        operation: {
          type: 'listPullRequests',
          cwd,
          head_branch: name,
        },
      },
      undefined,
      undefined,
      { timeoutMs: 15000 },
    )
    if (!current()) return null
    if (
      response.type !== 'workspace' ||
      response.result.type !== 'pullRequests' ||
      !response.result.entries
    )
      throw new Error('Could not check the task pull request.')
    const summary = response.result.entries.find(
      (entry) => pullRequestNotificationKey(entry.url) === expected,
    )
    if (summary) return { task, summary, projectPath: paths.get(task.project_id)! }
  }
  if (failed) throw new Error('Could not check every task for this pull request.')
  return null
}
