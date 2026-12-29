import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { branchPullRequests, githubBrowserEnabled } from './git-branch-pulls'

function fixture(entries: unknown, connected = true) {
  const requests: unknown[] = []
  const client = {
    connected,
    request: async (command: unknown) => {
      requests.push(command)
      if (entries instanceof Error) throw entries
      return { type: 'workspace', result: { type: 'pullRequests', entries } }
    },
  } as unknown as WakuClient
  return { client, requests }
}

test('Projects browsing honors explicit opt-out ahead of legacy and debug defaults', async () => {
  expect(githubBrowserEnabled({}, false)).toBe(false)
  expect(githubBrowserEnabled({}, true)).toBe(true)
  expect(githubBrowserEnabled({ github_enabled: true }, false)).toBe(true)
  expect(githubBrowserEnabled({ github_browser_enabled: false, github_enabled: true }, true)).toBe(false)
  expect(githubBrowserEnabled({ github_browser_enabled: true, github_enabled: false }, false)).toBe(true)
  const { client, requests } = fixture([])
  expect((await branchPullRequests(client, '/repo', false)).size).toBe(0)
  expect(requests).toEqual([])
  const offline = fixture([], false)
  await branchPullRequests(offline.client, '/repo', true)
  expect(offline.requests).toEqual([])
})

test('one repository query matches exact head names including case and slash, retaining the last matching PR', async () => {
  const first = { number: 4, headBranch: 'topic/One', url: 'https://github.com/org/project/pull/4' }
  const second = { ...first, number: 7, isDraft: true, url: 'https://github.example/org/project/pull/7' }
  const { client, requests } = fixture([first, { ...first, headBranch: null }, second])
  const byHead = await branchPullRequests(client, '/selected', true)
  expect(requests).toEqual([
    {
      type: 'workspace',
      operation: { type: 'listRepoPullRequests', cwd: '/selected', state: 'open', query: null },
    },
  ])
  expect(byHead.size).toBe(1)
  expect(byHead.get('topic/One')).toEqual(second)
  expect(byHead.get('topic/one')).toBeUndefined()
})

test('unavailable GitHub, untrusted schemes and inconsistent PR URLs leave the link cell empty', async () => {
  for (const entries of [
    null,
    new Error('offline'),
    [
      'file:///tmp/pull/2',
      'not a URL',
      'https://example.org/o/r/pull/3',
      'https://user@example.org/o/r/pull/2',
    ].map((url) => ({ headBranch: 'main', url, number: 2 })),
  ]) {
    expect((await branchPullRequests(fixture(entries).client, '/repo', true)).size).toBe(0)
  }
})
