import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { expandComposerWorkItems, searchComposerWorkItems } from './composer-work-items'

const issue = {
  number: 42,
  title: 'Repair search',
  url: 'https://github.com/a/b/issues/42',
  state: 'open',
  labels: [],
  assignees: [],
}
const pull = {
  number: 7,
  title: 'Fix search',
  url: 'https://github.com/a/b/pull/7',
  state: 'open',
  isDraft: true,
  baseBranch: 'main',
  updatedAt: 100,
}

test('numeric searches use the owning daemon and direct lookup when list search misses', async () => {
  const operations: any[] = []
  const client = {
    request: async ({ operation }: any) => {
      operations.push(operation)
      const result =
        operation.type === 'resolveGitHubRepo'
          ? {
              type: 'gitHubRepo',
              repo: { owner: 'a', name: 'b' },
              availability: 'ready',
            }
          : operation.type === 'listIssues'
            ? { type: 'issues', entries: [] }
            : operation.type === 'listRepoPullRequests'
              ? { type: 'pullRequests', entries: [pull] }
              : operation.type === 'getIssue'
                ? { type: 'issue', detail: { summary: issue } }
                : { type: 'pullRequest', detail: null }
      return { type: 'workspace', result }
    },
  } as unknown as WakuClient
  const result = await searchComposerWorkItems(client, '/remote/repo', '42', () => true)
  expect(result?.items.map((item) => item.number)).toEqual([42])
  expect(operations.every((operation) => operation.cwd === '/remote/repo')).toBe(true)
  expect(operations.map((operation) => operation.type)).toContain('getIssue')
  expect(await searchComposerWorkItems(client, '/remote/repo', '42', () => false)).toBeNull()
})

test('only known standalone numbers expand, without changing the displayed prompt', () => {
  const prompt = 'Fix #42, compare #7 and #99; c#42 #42abc #42_'
  const known = new Map([
    [
      42,
      {
        kind: 'issue' as const,
        number: 42,
        title: issue.title,
        url: issue.url,
        state: 'open' as const,
      },
    ],
  ])
  expect(expandComposerWorkItems(prompt, known)).toBe(
    'Fix GitHub issue #42 "Repair search" (https://github.com/a/b/issues/42), compare #7 and #99; c#42 #42abc GitHub issue #42 "Repair search" (https://github.com/a/b/issues/42)_',
  )
  expect(prompt).toBe('Fix #42, compare #7 and #99; c#42 #42abc #42_')
})
