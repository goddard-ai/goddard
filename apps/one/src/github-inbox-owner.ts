import type {
  AgentSession,
  NotificationThread,
  Project,
  PullRequestSummary,
  WakuClient,
} from '@waku/client'
import { pullRequestNotificationKey } from './github-notification-key'
import { readSidebarPullRequest } from './sidebar-pull-request'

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
  for (const task of tasks) {
    if (!current()) return null
    if (task.archived_at != null || !paths.has(task.project_id)) continue
    const workspace = task.workspace
    const cwd =
      workspace?.kind === 'worktree'
        ? workspace.adoptedBy
          ? null
          : workspace.path
        : workspace?.kind === 'newWorktree'
          ? null
          : paths.get(task.project_id)
    if (!cwd) continue
    const badge = await readSidebarPullRequest(client, task, cwd, current)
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
  return null
}
