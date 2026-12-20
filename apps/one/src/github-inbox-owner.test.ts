import { expect, test } from 'bun:test'
import type { AgentSession, NotificationThread, Project, WakuClient } from '@waku/client'
import { findInboxPullRequestOwner } from './github-inbox-owner'

const project = { id: 'p', path: '/repo' } as Project
const thread = { repo: 'Owner/Repo', subjectType: 'pullRequest', number: 7 } as NotificationThread
const task = {
  id: 'task',
  project_id: 'p',
  created_at: 1,
  detail_loaded: true,
  turns: [{ started_at: 10, completed_at: 20 }],
  workspace: { kind: 'worktree', path: '/work', name: 'work', branch: 'feature' },
} as unknown as AgentSession
const summary = {
  number: 7,
  title: 'PR',
  state: 'open',
  isDraft: false,
  createdAt: 15,
  url: 'https://github.com/owner/repo/pull/7',
  baseBranch: 'main',
}

test('finds an attributed task and rechecks its current branch before routing', async () => {
  const calls: string[] = []
  const client = {
    connected: true,
    request: async ({ operation }: any) => {
      calls.push(operation.type)
      if (operation.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { current: 'feature' } },
        }
      return { type: 'workspace', result: { type: 'pullRequests', entries: [summary] } }
    },
  } as unknown as WakuClient
  const found = await findInboxPullRequestOwner(client, [task], [project], thread, () => true)
  expect(found?.task.id).toBe('task')
  expect(found?.summary.number).toBe(7)
  expect(calls).toEqual(['listPullRequests', 'inspectBranchMetadata', 'listPullRequests'])
})

test('ignores archived and out-of-window tasks and refuses stale branch ownership', async () => {
  let list = 0
  const client = {
    connected: true,
    request: async ({ operation }: any) => {
      if (operation.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { current: 'changed' } },
        }
      list++
      return {
        type: 'workspace',
        result: { type: 'pullRequests', entries: list === 1 ? [summary] : [] },
      }
    },
  } as unknown as WakuClient
  expect(
    await findInboxPullRequestOwner(
      client,
      [{ ...task, archived_at: 30 }],
      [project],
      thread,
      () => true,
    ),
  ).toBeNull()
  expect(
    await findInboxPullRequestOwner(
      client,
      [{ ...task, turns: [{ started_at: 100, completed_at: 200 }] } as AgentSession],
      [project],
      thread,
      () => true,
    ),
  ).toBeNull()
  expect(await findInboxPullRequestOwner(client, [task], [project], thread, () => true)).toBeNull()
})
