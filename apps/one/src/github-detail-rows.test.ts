import { expect, test } from 'bun:test'
import type { IssueSummary, PullRequestSummary } from '@waku/client'
import { detailMeta, githubCommentKey, githubCommitRows, githubItemState } from './github-detail-rows'

const commit = { sha: 'abcde01234'.repeat(4), message: 'Example', author: 'Jo', authoredAt: 100 }
const repoUrl = 'https://code.example/team/repo'
const rows = (url: string, sha = commit.sha) =>
  githubCommitRows({ commits: [{ ...commit, sha }] }, url, 'Team/Repo', 17, 220000, 'en').rows[0]!

test('commit links target the repository from Inbox, Projects and verified task pull URLs', () => {
  for (const url of [repoUrl, repoUrl + '/?ref=main', repoUrl + '/pull/17#files']) {
    expect(rows(url)).toEqual({
      short: 'abcde012',
      headline: 'Example',
      meta: 'Jo · 2m',
      url: repoUrl + '/commit/' + commit.sha,
    })
  }
  expect(rows('https://code.example/git/team/repo/').url).toBe(
    'https://code.example/git/team/repo/commit/' + commit.sha,
  )
})

test('malformed, unrelated and non-web targets leave commit rows readable without an action', () => {
  for (const url of [
    '',
    'file:///team/repo',
    'https://user@code.example/team/repo',
    repoUrl + '/pull/99',
    'https://code.example/other/repo',
  ]) {
    expect(rows(url).url).toBeUndefined()
    expect(rows(url).headline).toBe('Example')
  }
  expect(rows(repoUrl, '../issue/1').url).toBeUndefined()
})

test('empty, missing metadata and large commit sets preserve the full count with at most fifty rows', () => {
  expect(githubCommitRows({ commits: [] }, repoUrl, 'team/repo', 17, 0, 'ja')).toEqual({
    rows: [],
    more: 0,
  })
  const commits = [{ sha: 'abcde0123', message: '' }, ...Array(499).fill(commit)]
  const list = githubCommitRows({ commits }, repoUrl, 'team/repo', 17, 220000, 'zh-CN')
  expect(list.rows).toHaveLength(50)
  expect(list.more).toBe(450)
  expect(list.rows[0]).toMatchObject({ short: 'abcde012', headline: 'abcde012', meta: '' })
})

test('issue and pull metadata use the creation date, labels, branches and desktop status labels', () => {
  const issue: IssueSummary = {
    number: 7,
    title: 'Example',
    url: '',
    author: 'Jo',
    state: 'closed',
    stateReason: 'notPlanned',
    labels: ['UI', 'bug'],
    assignees: [],
    createdAt: 100,
    updatedAt: 3650,
  }
  expect(detailMeta(issue, 3700000, 'en')).toBe('Jo · UI · bug · 1h')
  expect(githubItemState(issue, 'en').label).toBe('Not planned')
  expect(githubItemState({ ...issue, state: 'open' }, 'en').label).toBe('Open')
  const pull: PullRequestSummary = {
    number: 17,
    title: '',
    url: '',
    headBranch: 'fix',
    baseBranch: 'dev',
    state: 'open',
    isDraft: true,
  }
  expect(detailMeta(pull, 0, 'en')).toBe('fix → dev')
  expect(githubItemState(pull, 'en').label).toBe('Draft')
  expect(githubItemState({ ...pull, state: 'merged' }, 'en').label).toBe('Merged')
})

test('comment Enter submits once, Shift-Enter inserts a line, Escape clears before dismissal and IME stays local', () => {
  const event = { key: 'Enter', isComposing: false, shiftKey: false, repeat: false }
  expect(githubCommentKey(event, 'draft')).toBe('submit')
  expect(githubCommentKey({ ...event, repeat: true }, 'draft')).toBe('ignore')
  expect(githubCommentKey({ ...event, isComposing: true }, 'draft')).toBeUndefined()
  expect(githubCommentKey({ ...event, shiftKey: true }, 'draft')).toBeUndefined()
  expect(githubCommentKey({ ...event, key: 'Escape' }, 'draft')).toBe('clear')
  expect(githubCommentKey({ ...event, key: 'Escape' }, '')).toBeUndefined()
})
