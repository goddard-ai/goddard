import type { PullRequestSummary, WakuClient } from '@waku/client'
import { createGithubCommentStore } from './github-comment-store'
import { readInboxDetail } from './github-inbox-detail-data'
import { pullRequestNotificationKey } from './github-notification-key'

export function taskPullRequestTab(
  scope: string,
  projectId: string,
  cwd: string,
  entry: PullRequestSummary,
) {
  const { number, url } = entry
  return {
    kind: 'pullRequest' as const,
    scope,
    projectId,
    cwd,
    number,
    url,
    id: JSON.stringify(['pullRequest', scope, projectId, cwd, number, url]),
    label: '#' + number,
    comment: createGithubCommentStore(),
  }
}
export type TaskPullRequestTab = ReturnType<typeof taskPullRequestTab>

export async function readTaskPullRequest(
  client: WakuClient,
  tab: TaskPullRequestTab,
  current: () => boolean,
) {
  if (!current()) return null
  const detail = await readInboxDetail(
    client,
    { id: tab.projectId, path: tab.cwd },
    'pullRequest',
    tab.number,
    current,
  )
  if (!detail || !current()) return null
  const summary = detail.detail.summary
  const key = pullRequestNotificationKey(summary.url)
  if (
    detail.kind !== 'pullRequest' ||
    summary.number !== tab.number ||
    summary.url !== tab.url ||
    !key?.endsWith('#' + tab.number)
  )
    throw new Error('The project no longer matches this pull request.')
  return { detail, repo: key.slice(0, key.lastIndexOf('#')) }
}
