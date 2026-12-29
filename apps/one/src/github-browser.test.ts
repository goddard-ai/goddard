import { expect, test } from 'bun:test'
import type { WakuClient, WorkspaceOperation } from '@waku/client'
import {
  filterGithubRows,
  githubBrowser,
  projectsTarget,
  repositoryHint,
  githubItemUrl,
} from './github-browser'

const repo = { owner: 'team', name: 'repo', webUrl: 'https://github.com/team/repo' }
const issue = { number: 32, title: 'Undo changes', author: 'Jo', labels: ['UI bug'], assignees: ['Dev'] }
const pull = {
  number: 17,
  title: 'Fix editor',
  author: 'Lee',
  headBranch: 'fix/undo',
  baseBranch: 'main',
}

function fixture() {
  const operations: WorkspaceOperation[] = []
  const pending: ReturnType<typeof Promise.withResolvers<unknown>>[] = []
  const client = {
    connected: true,
    request({ operation }: { operation: WorkspaceOperation }) {
      operations.push(operation)
      const request = Promise.withResolvers<unknown>()
      pending.push(request)
      return request.promise
    },
  }
  const browser = githubBrowser(client as unknown as WakuClient, '/project')
  function finish(index: number, result: unknown) {
    pending[index]!.resolve({ type: 'workspace', result })
  }
  return { client, browser, operations, pending, finish }
}

test('GitHub browser filters the same fields as Projects without searching assignees or base refs', () => {
  for (const term of [' #32 ', 'jO', 'undo', 'UI BUG'])
    expect(filterGithubRows([issue], term)).toEqual([issue])
  for (const term of ['17', 'EDITOR', 'lee', 'fix/UNDO'])
    expect(filterGithubRows([pull], term)).toEqual([pull])
  expect(filterGithubRows([issue], 'dev')).toEqual([])
  expect(filterGithubRows([pull], 'main')).toEqual([])
  const rows = [pull, issue]
  expect(filterGithubRows(rows, '  ')).toBe(rows)
})

test('Projects lists share state, keep loaded rows during refresh and reject late results', async () => {
  const { browser, operations, finish, client } = fixture()
  const first = browser.refresh()
  expect(operations).toEqual([
    { type: 'resolveGitHubRepo', cwd: '/project' },
    { type: 'listRepoPullRequests', cwd: '/project', state: 'open', query: null },
    { type: 'listIssues', cwd: '/project', state: 'open', query: null },
  ])
  finish(0, { type: 'gitHubRepo', repo, availability: 'ready' })
  finish(1, { type: 'pullRequests', entries: [pull] })
  finish(2, { type: 'issues', entries: [issue] })
  await first
  await browser.setQuery('open')
  const stale = browser.setQuery('closed')
  const current = browser.setQuery('all')
  expect(browser.state.pulls).toEqual([pull])
  expect(browser.state.refreshing).toBe(true)
  expect(operations.slice(3).map((op) => 'state' in op && op.state)).toEqual([
    'closed',
    'closed',
    'all',
    'all',
  ])
  finish(5, { type: 'pullRequests', entries: [] })
  finish(6, { type: 'issues', entries: [issue] })
  await current
  finish(3, { type: 'pullRequests', entries: [pull] })
  finish(4, { type: 'issues', entries: [] })
  await stale
  expect(browser.state.query).toBe('all')
  expect(browser.state.pulls).toEqual([])
  expect(browser.state.issues).toEqual([issue])
  client.connected = false
  await browser.refresh()
  expect(operations).toHaveLength(7)
  expect(browser.state.issues).toEqual([issue])
})

test('uncertain resolution retries independently of lists and confirmed missing remotes are cached', async () => {
  const { browser, operations, finish, pending } = fixture()
  const first = browser.refresh()
  finish(0, { type: 'gitHubRepo', repo: null, availability: 'unauthenticated' })
  pending[1]!.reject(Error('unavailable'))
  finish(2, { type: 'issues', entries: [] })
  await first
  expect(browser.state.repository?.availability).toBe('unauthenticated')
  expect(browser.state.pulls).toBeNull()
  expect(browser.state.issues).toEqual([])
  const next = browser.refresh()
  expect(browser.state.pulls).toBeUndefined()
  expect(operations[3]?.type).toBe('resolveGitHubRepo')
  finish(3, { type: 'gitHubRepo', repo: null, availability: 'ready' })
  finish(4, { type: 'pullRequests', entries: null })
  finish(5, { type: 'issues', entries: null })
  await next
  const canceled = browser.refresh()
  expect(operations).toHaveLength(8)
  browser.cancel()
  finish(6, { type: 'pullRequests', entries: [pull] })
  finish(7, { type: 'issues', entries: [issue] })
  await canceled
  expect(browser.state.refreshing).toBe(false)
  expect(browser.state.issues).toBeUndefined()
})

test('Projects skips vanished targets and prefers the last visit, recent tasks, selection, then first project', () => {
  const projects = [{ key: 'first' }, { key: 'selected' }, { key: 'recent' }, { key: 'last' }]
  expect(projectsTarget(projects, 'last', ['recent'], 'selected')).toBe('last')
  expect(projectsTarget(projects, 'gone', ['removed', 'recent'], 'selected')).toBe('recent')
  expect(projectsTarget(projects, undefined, [], 'selected')).toBe('selected')
  expect(projectsTarget(projects, undefined, [], 'gone')).toBe('first')
  expect(projectsTarget([], undefined, [])).toBeUndefined()
})

test('Projects distinguishes CLI, sign-in, missing remote, retry and first load', () => {
  expect(repositoryHint(undefined)).toBe('github.loading')
  expect(repositoryHint({ repo: null, availability: 'missingCli' })).toBe('github.install_gh')
  expect(repositoryHint({ repo: null, availability: 'unauthenticated' })).toBe('github.auth_gh')
  expect(repositoryHint({ repo: null, availability: 'ready' })).toBe('github.not_a_repo')
  expect(repositoryHint({ repo: null, availability: 'unavailable' })).toBe('github.unavailable')
  expect(repositoryHint({ repo, availability: 'ready' })).toBeNull()
})

test('Projects detail targets are scoped to a resolved HTTPS repository and positive item number', () => {
  expect(githubItemUrl(repo.webUrl, 'issue', 32)).toBe(repo.webUrl + '/issues/32')
  expect(githubItemUrl('https://enterprise.test/team/repo/', 'pullRequest', 17)).toBe(
    'https://enterprise.test/team/repo/pull/17',
  )
  for (const url of ['file:///tmp/project', 'https://user@host.test/repo', 'invalid'])
    expect(githubItemUrl(url, 'issue', 32)).toBeUndefined()
  expect(githubItemUrl(repo.webUrl, 'issue', -1)).toBeUndefined()
})
