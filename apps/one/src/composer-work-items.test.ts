import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { githubReferencesEnabled } from './github-reference-preference'
import {
  expandComposerWorkItems,
  expandKnownComposerWorkItems,
  setGithubReferences,
  copyComposerWorkItems,
  knownComposerWorkItems,
  insertWorkItemMention,
  rememberComposerWorkItems,
  searchComposerWorkItems,
  workItemMentionTrigger,
} from './composer-work-items'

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

test('transcript references are deduplicated and isolated by daemon and workspace', () => {
  const client = {} as WakuClient
  const anotherClient = {} as WakuClient
  const reference = {
    kind: 'issue' as const,
    number: 42,
    title: issue.title,
    url: issue.url,
    state: 'open' as const,
  }
  rememberComposerWorkItems(client, '/repo', [reference])
  expect(knownComposerWorkItems(client, '/repo', 'Fix #42 and #42, skip #99 and x#42')).toEqual([
    reference,
  ])
  expect(knownComposerWorkItems(client, '/other', 'Fix #42')).toEqual([])
  expect(knownComposerWorkItems(anotherClient, '/repo', 'Fix #42')).toEqual([])
  copyComposerWorkItems(client, '/repo', '/worktree')
  expect(knownComposerWorkItems(client, '/worktree', 'Fix #42')).toEqual([reference])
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
  expect(expandComposerWorkItems('##42', known)).toBe(
    '#GitHub issue #42 "Repair search" (https://github.com/a/b/issues/42)',
  )
})

test('completion follows token and command boundaries and preserves text after the caret', () => {
  expect(workItemMentionTrigger('code#42', 7)).toBeNull()
  expect(workItemMentionTrigger('/command #42', 12)).toBeNull()
  const text = '🌱 fix #42/next'
  const trigger = workItemMentionTrigger(text, '🌱 fix #42'.length)!
  expect(trigger.query).toBe('42')
  expect(insertWorkItemMention(text, trigger, 42)).toEqual({
    text: '🌱 fix #42 /next',
    cursor: '🌱 fix #42 '.length,
  })
})

test('the reference experiment honors explicit and legacy settings before build defaults', () => {
  expect(
    githubReferencesEnabled({ github_references_enabled: false, github_enabled: true }, true),
  ).toBe(false)
  expect(githubReferencesEnabled({ github_enabled: true }, false)).toBe(true)
  expect(githubReferencesEnabled({}, false)).toBe(false)
  expect(githubReferencesEnabled({}, true)).toBe(true)
})

test('turning off GitHub references clears transcript chips and prompt expansion across worktrees', () => {
  const client = {} as WakuClient
  setGithubReferences(true)
  rememberComposerWorkItems(client, '/repo', [{
    kind: 'issue', number: 42, title: issue.title, url: issue.url, state: 'open',
  }])
  copyComposerWorkItems(client, '/repo', '/worktree')
  expect(expandKnownComposerWorkItems(client, '/repo', '#42')).toContain(issue.url)
  setGithubReferences(false)
  expect(knownComposerWorkItems(client, '/repo', '#42')).toEqual([])
  expect(expandKnownComposerWorkItems(client, '/worktree', 'Fix #42')).toBe('Fix #42')
})
