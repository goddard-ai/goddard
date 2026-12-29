import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  selectedGitRows,
  retainGitSelection,
  readGitSettings,
  visibleGitRows,
  selectGitRow,
} from './git-settings'
import { gitExperiments } from './daemon-settings'
import { desktopText } from './desktop-language'

function fixture(result: unknown) {
  const requests: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      requests.push(request)
      return { type: 'workspace', result }
    },
  } as unknown as WakuClient
  return { client, requests }
}

test('Git settings request full status only from the chosen project and match folder, path and branch', async () => {
  const entries = [
    { path: '/repo', isMain: true, head: 'a', branch: 'dev' },
    { path: '/other/nested/check', head: 'b', isMain: false, branch: 'topic' },
    { path: '/detached', head: 'c', isMain: false },
  ]
  const { client, requests } = fixture({ type: 'repoWorktrees', entries })
  const rows = await readGitSettings(client, '/repo', 'worktrees')
  expect(requests).toEqual([
    { type: 'workspace', operation: { type: 'listWorktrees', cwd: '/repo', skip_status: false } },
  ])
  expect(rows?.map((r) => r.key)).toEqual(entries.map((r) => r.path))
  for (const term of [' CHECK ', 'nested', 'Topic'])
    expect(visibleGitRows(rows!, term, new Set())).toEqual([rows![1]!])
})

test('branch groups put origin first, preserve first-seen order and flatten filtered remote matches', async () => {
  const entries = [
    { name: 'dev', remote: 'zeta' },
    { name: 'dev' },
    { name: 'dev', remote: 'alpha' },
    { name: 'main', remote: 'origin' },
    { name: 'dev', remote: 'origin' },
  ]
  const { client, requests } = fixture({ type: 'repoBranches', entries })
  const rows = (await readGitSettings(client, '/other', 'branches'))!
  expect(requests).toEqual([
    { type: 'workspace', operation: { type: 'listRepoBranches', cwd: '/other' } },
  ])
  const keys = (term: string, expanded: string[]) =>
    visibleGitRows(rows, term, new Set(expanded)).map((row) => row.key)
  expect(keys('', ['origin'])).toEqual([
    'heads/dev',
    'group/origin',
    'remotes/origin/main',
    'remotes/origin/dev',
    'group/zeta',
    'group/alpha',
  ])
  expect(keys(' DEV ', [])).toEqual([
    'remotes/zeta/dev',
    'heads/dev',
    'remotes/alpha/dev',
    'remotes/origin/dev',
  ])
  expect(keys('Alpha', [])).toEqual(['remotes/alpha/dev'])
})

test('non-repositories, empty repositories and wrong daemon replies stay distinct', async () => {
  for (const entries of [null, []])
    expect(
      await readGitSettings(fixture({ type: 'repoBranches', entries }).client, '/repo', 'branches'),
    ).toEqual(entries)
  await expect(
    readGitSettings(fixture({ type: 'repoBranches', entries: [] }).client, '/repo', 'worktrees'),
  ).rejects.toThrow()
})

test('Finder selection toggles the sole item, extends from the last command click, and ignores hidden anchors', () => {
  const plain = { shiftKey: false, metaKey: false, ctrlKey: false }
  const range = { ...plain, shiftKey: true }
  const keys = ['a', 'b', 'c', 'd']
  const single = selectGitRow({ keys: new Set() }, keys, 'a', plain)
  expect(selectGitRow(single, keys, 'a', plain).keys.size).toBe(0)
  const pair = selectGitRow(single, keys, 'd', { ...plain, metaKey: true })
  expect([...pair.keys]).toEqual(['a', 'd'])
  expect([...selectGitRow(pair, keys, 'b', range).keys]).toEqual(['b', 'c', 'd'])
  expect([...selectGitRow(pair, ['a', 'c'], 'c', range).keys]).toEqual(['c'])
})

test('worktree management is separately gated and searchable by localized title', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const title = desktopText(locale, 'experiments.git_worktree_management_title')
    expect(gitExperiments(title, true, locale)).toEqual(['worktreeManagement'])
    expect(gitExperiments(title, false, locale)).toEqual([])
  }
})

test('Git selection survives filtering and collapsed remotes until refresh removes an entry', async () => {
  const { client } = fixture({
    type: 'repoBranches',
    entries: [{ name: 'dev' }, { name: 'topic', remote: 'origin' }, { name: 'other' }],
  })
  const rows = (await readGitSettings(client, '/repo', 'branches'))!
  const selection = { keys: new Set(['heads/dev', 'remotes/origin/topic']), anchor: 'heads/dev' }
  expect(visibleGitRows(rows, 'other', new Set())).toEqual([rows[2]!])
  expect(selectedGitRows(rows, selection)).toEqual(rows.slice(0, 2))
  expect(retainGitSelection(selection, rows)).toEqual(selection)
  const refreshed = retainGitSelection(selection, rows.slice(1))
  expect(refreshed.keys).toEqual(new Set(['remotes/origin/topic']))
  expect(refreshed.anchor).toBeUndefined()
  expect(selectedGitRows(rows, refreshed)).toEqual([rows[1]!])
})
