import { expect, test } from 'bun:test'
import type { SubmittedCommit, WakuClient } from '@waku/client'
import {
  filterSubmissions,
  readSubmissionDiff,
  readSubmissions,
  submissionAge,
  submissionOwners,
  submissionProjects,
} from './boss-commits'
import { ensureBossTabs, openSubmittedDiff, closePanelTab } from './panel-tabs'
import { encodePanelLayout } from './panel-layout'
import type { WorkspaceCatalogs } from './remote-host-settings'

const entry: SubmittedCommit = {
  projectId: 'shared',
  projectName: 'Project',
  sha: 'deadbeef',
  subject: 'Fix Filters',
  body: 'Body',
  submittedAt: 40,
  workspace: '/checkout',
  taskId: 'task',
  webUrl: null,
  additions: 1,
  deletions: 2,
}

function daemon(reply: unknown) {
  const commands: unknown[] = []
  const client = {
    connected: true,
    async request(command: { type: string }) {
      commands.push(command)
      if (command.type === 'workspace')
        return {
          type: 'workspace',
          result: { type: 'reviewDiff', data: { source: 'commit', patch: 'patch' } },
        }
      return reply
    },
  } as unknown as WakuClient
  return { client, commands }
}

function fixture() {
  const local = daemon({ type: 'submittedCommits', commits: [entry] })
  const remote = daemon({
    type: 'submittedCommits',
    commits: [{ ...entry, submittedAt: 55, workspace: '/remote', projectName: 'Another' }],
  })
  let identity = {}
  const catalogs = {
    hosts: { builder: {} },
    identityFor: () => identity,
    clientFor: () => remote.client,
  } as unknown as WorkspaceCatalogs
  const sources = submissionOwners(local.client, () => local.client, catalogs)
  return {
    local,
    remote,
    sources,
    replace: () => {
      identity = {}
    },
  }
}

test('Boss feed combines daemons newest first without conflating identical project IDs and hashes', async () => {
  const { sources, local, remote } = fixture()
  const { rows, unavailable } = await readSubmissions(sources)
  expect(unavailable).toBe(false)
  expect(rows.map((row) => row.owner.host)).toEqual(['builder', null])
  expect(rows[0]!.key).not.toBe(rows[1]!.key)
  expect(local.commands).toEqual([{ type: 'listSubmittedCommits' }])
  expect(remote.commands).toEqual(local.commands)
  expect(filterSubmissions(rows, '  FiLtErS ')).toEqual(rows)
  for (const term of ['Body', 'Another', 'deadbeef']) expect(filterSubmissions(rows, term)).toEqual([])
  const projects = submissionProjects(rows)
  expect(projects.map((p) => p.label)).toEqual(['Another', 'Project'])
  expect(filterSubmissions(rows, 'fix', projects[0]!.key)).toEqual([rows[0]!])
  expect(submissionProjects(rows.slice(1), projects[0])).toEqual(projects)
  expect(submissionProjects(rows, { ...projects[0]!, label: 'stale' })).toEqual(projects)
})

test('offline, unsupported and failed daemons leave successful submissions usable', async () => {
  for (const failure of ['offline', 'unsupported', 'failed']) {
    const { sources, remote } = fixture()
    if (failure === 'offline') {
      sources.owners.pop()
      sources.offline = true
    } else
      remote.client.request = async () => {
        if (failure === 'failed') throw new Error('disconnected')
        return { type: 'ack' } as const
      }
    const result = await readSubmissions(sources)
    expect(result.unavailable).toBe(true)
    expect(result.rows.map((row) => row.owner.host)).toEqual([null])
  }
})

test('a host replaced during refresh or commit review cannot publish stale results', async () => {
  const { sources, replace, remote, local } = fixture()
  const first = await readSubmissions(sources)
  const row = first.rows[0]!
  expect((await readSubmissionDiff(row))?.patch).toBe('patch')
  expect(remote.commands[1]).toEqual({
    type: 'workspace',
    operation: {
      type: 'commitDiff',
      cwd: '/remote',
      sha: entry.sha,
    },
  })
  const refresh = readSubmissions(sources)
  const diff = readSubmissionDiff(row)
  replace()
  expect(await diff).toBeNull()
  expect(await readSubmissionDiff(row)).toBeNull()
  expect(remote.commands).toHaveLength(4)
  expect(local.commands).toHaveLength(2)
  const result = await refresh
  expect(result.unavailable).toBe(true)
  expect(result.rows.map((item) => item.owner.host)).toEqual([null])
})

test('submission ages use elapsed seconds and saturate for clock skew', () => {
  expect([-10, 59, 60, 3599, 3600, 86399, 86400].map((seconds) => submissionAge(seconds, 0))).toEqual([
    '0s',
    '59s',
    '1m',
    '59m',
    '1h',
    '23h',
    '1d',
  ])
})

test('Boss commits stay pinned in their own chat and opening another commit replaces only the review', async () => {
  const { sources, replace } = fixture()
  const { rows } = await readSubmissions(sources)
  const scope = 'task:boss'
  const feed = ensureBossTabs({ tabs: [], selected: {} }, scope, 'Tasks', 'Resources', 'Commits')
  expect(feed.selected).toEqual({})
  expect(ensureBossTabs(feed, scope, 'Tasks', 'Resources', 'Commits')).toBe(feed)
  expect(closePanelTab(feed, feed.tabs[0]!)).toBe(feed)
  expect(openSubmittedDiff(feed, 'other', rows[0]!)).toBe(feed)
  const first = openSubmittedDiff(feed, scope, rows[0]!)
  const second = openSubmittedDiff(first, scope, rows[1]!)
  expect(second.tabs).toHaveLength(4)
  expect(second.tabs[3]).toMatchObject({ kind: 'submittedDiff', row: rows[1] })
  expect(second.selected[scope]).toBe(second.tabs[3]!.id)
  const layout = encodePanelLayout(
    { scope, storageScope: 'local', treeScope: 'local', task: 'boss', cwd: '/work', local: true },
    second.tabs,
    second.selected[scope],
    undefined,
  )
  expect(JSON.parse(layout).surfaces).toEqual([])
  expect(layout).not.toContain(entry.sha)
  replace()
  expect(openSubmittedDiff(second, scope, rows[0]!)).toBe(second)
  expect(closePanelTab(second, second.tabs[3]!).selected[scope]).toBe(feed.tabs[2]!.id)
})

test('replacing the catalog invalidates the old host even when its transport remains connected', async () => {
  const { local, remote } = fixture()
  const identity = {}
  const catalogs = {
    hosts: { builder: {} },
    identityFor: () => identity,
    clientFor: () => remote.client,
  } as unknown as WorkspaceCatalogs
  let current: WorkspaceCatalogs | null = catalogs
  const sources = submissionOwners(
    local.client,
    () => local.client,
    catalogs,
    () => current,
  )
  const feed = await readSubmissions(sources)
  current = null
  expect(await readSubmissionDiff(feed.rows[0]!)).toBeNull()
  expect(remote.commands).toHaveLength(1)
  expect((await readSubmissions(sources)).rows).toHaveLength(1)
})
