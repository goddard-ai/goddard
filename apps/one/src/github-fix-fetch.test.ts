import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import type { InboxDetail } from './github-inbox-detail-data'
import { fetchGithubFixBranch } from './github-fix-fetch'

const item = {
  kind: 'pullRequest',
  cwd: '/repo',
  projectId: 'p',
  detail: { summary: { number: 9 } },
} as InboxDetail
const repo = { type: 'workspace', result: { type: 'gitHubRepo', repo: { owner: 'A', name: 'B' } } }

test('checks the owner and fetches into a unique branch', async () => {
  const calls: any[] = []
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation)
      return operation.type === 'resolveGitHubRepo'
        ? repo
        : { type: 'workspace', result: { type: 'ack' } }
    },
  } as unknown as WakuClient
  const first = await fetchGithubFixBranch(client, item, 'a/b', () => true)
  const second = await fetchGithubFixBranch(client, item, 'a/b', () => true)
  expect(first.branch).toMatch(/^waku\/pr-9\//)
  expect(first.branch).not.toBe(second.branch)
  expect(calls[1]).toEqual({
    type: 'fetchPullRequestHead',
    cwd: '/repo',
    number: 9,
    branch: first.branch,
  })
})

test('does not fetch for a changed repository or cancelled visit and reports fetch failure', async () => {
  const calls: string[] = []
  let current = true
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation.type)
      if (operation.type === 'resolveGitHubRepo') return repo
      throw new Error('offline')
    },
  } as unknown as WakuClient
  await expect(fetchGithubFixBranch(client, item, 'other/repo', () => true)).rejects.toThrow(
    'no longer matches',
  )
  expect(calls).toEqual(['resolveGitHubRepo'])
  expect(await fetchGithubFixBranch(client, item, 'a/b', () => true)).toEqual({
    branch: null,
    error: 'Could not fetch the pull request branch',
  })
  current = false
  await expect(fetchGithubFixBranch(client, item, 'a/b', () => current)).rejects.toThrow('changed')
  expect(calls).toEqual(['resolveGitHubRepo', 'resolveGitHubRepo', 'fetchPullRequestHead'])
})

test('a cancelled visit cannot continue after a delayed repository check', async () => {
  let resolve!: (value: unknown) => void
  let current = true
  const calls: string[] = []
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation.type)
      return await new Promise((done) => {
        resolve = done
      })
    },
  } as unknown as WakuClient
  const pending = fetchGithubFixBranch(client, item, 'a/b', () => current)
  current = false
  resolve(repo)
  await expect(pending).rejects.toThrow('no longer matches')
  expect(calls).toEqual(['resolveGitHubRepo'])
})
