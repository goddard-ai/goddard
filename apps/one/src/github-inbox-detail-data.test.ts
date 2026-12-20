import { expect, test } from 'bun:test'
import type { NotificationThread, Project, WakuClient } from '@waku/client'
import { loadInboxDetail, resolveInboxProjects } from './github-inbox-detail-data'

const project = (id: string, path: string) => ({ id, path }) as Project
const thread = {
  id: 'thread',
  repo: 'Owner/Repo',
  repoUrl: 'https://github.com/Owner/Repo',
  title: 'Issue',
  subjectType: 'issue',
  number: 7,
  unread: true,
} as NotificationThread

test('loads an inbox issue through the matching local checkout', async () => {
  const calls: any[] = []
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation)
      if (operation.type === 'resolveGitHubRepo')
        return {
          type: 'workspace',
          result: {
            type: 'gitHubRepo',
            repo: operation.cwd === '/match' ? { owner: 'owner', name: 'repo' } : null,
          },
        }
      return {
        type: 'workspace',
        result: { type: 'issue', detail: { summary: { number: 7 }, comments: [] } },
      }
    },
  } as unknown as WakuClient
  const result = await loadInboxDetail(
    client,
    [project('a', '/other'), project('b', '/match')],
    thread,
    () => true,
  )
  expect(result?.kind).toBe('issue')
  expect(calls.at(-1)).toEqual({ type: 'getIssue', cwd: '/match', number: 7 })
})

test('returns external fallback for unknown subjects and avoids stale detail requests', async () => {
  let current = true
  const calls: string[] = []
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation.type)
      current = false
      return {
        type: 'workspace',
        result: { type: 'gitHubRepo', repo: { owner: 'owner', name: 'repo' } },
      }
    },
  } as unknown as WakuClient
  expect(
    await loadInboxDetail(
      client,
      [project('a', '/repo')],
      { ...thread, subjectType: 'discussion' },
      () => true,
    ),
  ).toBeNull()
  expect(calls).toEqual([])
  expect(await loadInboxDetail(client, [project('a', '/repo')], thread, () => current)).toBeNull()
  expect(calls).toEqual(['resolveGitHubRepo'])
})

test('loads pull requests from the last matching project and reports detail failures', async () => {
  let fail = false
  const calls: any[] = []
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation)
      if (operation.type === 'resolveGitHubRepo')
        return {
          type: 'workspace',
          result: { type: 'gitHubRepo', repo: { owner: 'owner', name: 'repo' } },
        }
      if (fail) throw new Error('offline')
      return {
        type: 'workspace',
        result: {
          type: 'pullRequest',
          detail: {
            summary: { number: 7 },
            comments: [],
            checks: [],
            commits: [],
            files: [],
            reviewComments: [],
          },
        },
      }
    },
  } as unknown as WakuClient
  const projects = [project('a', '/first'), project('b', '/last')]
  const pull = { ...thread, subjectType: 'pullRequest' } as NotificationThread
  expect((await loadInboxDetail(client, projects, pull, () => true))?.kind).toBe('pullRequest')
  expect(calls.at(-1)).toEqual({ type: 'getPullRequest', cwd: '/last', number: 7 })
  fail = true
  await expect(loadInboxDetail(client, projects, pull, () => true)).rejects.toThrow('offline')
})

test('repository lookup keeps matching projects in their original order', async () => {
  const client = {
    connected: true,
    request: async ({ operation }: any) => ({
      type: 'workspace',
      result: {
        type: 'gitHubRepo',
        repo: { owner: operation.cwd === '/other' ? 'other' : 'OWNER', name: 'repo' },
      },
    }),
  } as unknown as WakuClient
  const repos = await resolveInboxProjects(
    client,
    [project('first', '/one'), project('other', '/other'), project('last', '/two')],
    () => true,
  )
  expect(repos.get('owner/repo')?.map((entry) => entry.id)).toEqual(['first', 'last'])
  expect(repos.get('other/repo')?.map((entry) => entry.id)).toEqual(['other'])
})
