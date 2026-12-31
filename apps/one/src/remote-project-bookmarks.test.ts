import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  createDesktopNavigationHistory,
  projectsLocation,
  readDesktopTaskHistory,
  restoreProjectsTarget,
  writeDesktopTaskHistory,
} from './desktop-navigation-history'
import { createProjectBookmarks } from './remote-project-bookmarks'

function fixture(scope = 'stable', path = '/remote/checkout') {
  const remote = { hostId: 'host', identity: {} }
  const project = { key: '["host","repo"]', id: 'repo', name: 'test', path, remote }
  let identity = remote.identity
  const client = { connected: true }
  const remotes = {
    identityFor: () => identity,
    clientFor: () => client as WakuClient,
    terminalScopeFor: async () => scope,
  }
  return {
    project,
    remotes,
    client,
    replace: () => {
      identity = {}
    },
  }
}

async function savedPage() {
  const { project, remotes } = fixture()
  const bookmarks = createProjectBookmarks()
  const history = createDesktopNavigationHistory()
  const checkout = projectsLocation(project)
  history.visit(checkout)
  expect(history.pendingProjects(bookmarks.lookup)).toEqual(new Set([project.key]))
  await bookmarks.prepare(project, remotes)
  const saved = history.snapshot(() => true, checkout, bookmarks.lookup)
  let raw = ''
  const storage = {
    getItem: () => raw || null,
    setItem: (_: string, value: string) => {
      raw = value
    },
  }
  writeDesktopTaskHistory(storage, 'window', saved)
  expect(raw).not.toContain(project.path)
  expect(raw).not.toContain('stable')
  expect(raw).not.toContain('identity')
  const { active } = readDesktopTaskHistory(storage, 'window')
  if (active?.kind !== 'projects' || !('bookmark' in active)) throw new Error('Missing bookmark')
  return active
}

test('rebind a saved Projects page to a fresh host identity and preserve Forward', async () => {
  const page = await savedPage()
  const { project, remotes } = fixture()
  const bookmarks = createProjectBookmarks()
  const history = createDesktopNavigationHistory()
  const next = { kind: 'drafts' } as const
  history.restore({ back: ['before'], forward: [next], active: page }, page)
  expect(restoreProjectsTarget(page, true, [project])).toBeUndefined()
  await bookmarks.prepare(project, remotes)
  const resolve = (saved: typeof page) => bookmarks.match(saved, [project], remotes)
  expect(resolve(page)).toBe(project)
  history.bindProjects(resolve, resolve(page))
  history.visit(projectsLocation(project))
  expect(history.begin(1, () => true)).toEqual(next)
  history.visit(next)
  expect(history.begin(-1, () => true)).toEqual(projectsLocation(project))
})

test('late project hydration keeps a newer visit active and restores only the matching stack entries', async () => {
  const page = await savedPage()
  const { project, remotes } = fixture()
  const bookmarks = createProjectBookmarks()
  const history = createDesktopNavigationHistory()
  history.restore({ back: ['start'], forward: [] }, page)
  const pending = bookmarks.prepare(project, remotes)
  history.visit({ kind: 'inbox' })
  await pending
  history.bindProjects((saved) => bookmarks.match(saved, [project], remotes))
  expect(history.snapshot(() => true).active).toEqual({ kind: 'inbox' })
  expect(history.begin(-1, () => true)).toEqual(projectsLocation(project))
})

test('repointed hosts, changed paths, disconnected clients and retired sessions cannot claim bookmarks', async () => {
  const saved = await savedPage()
  for (const { project, remotes } of [fixture('other'), fixture('stable', '/moved')]) {
    const bookmarks = createProjectBookmarks()
    await bookmarks.prepare(project, remotes)
    expect(bookmarks.match(saved, [project], remotes)).toBeNull()
  }
  const { project, remotes, client, replace } = fixture()
  const bookmarks = createProjectBookmarks()
  await bookmarks.prepare(project, remotes)
  client.connected = false
  expect(bookmarks.match(saved, [project], remotes)).toBeUndefined()
  client.connected = true
  replace()
  expect(bookmarks.match(saved, [project], remotes)).toBeUndefined()
})

test('a host edit during scope lookup cannot publish a bookmark', async () => {
  const { project, remotes, replace } = fixture()
  const bookmarks = createProjectBookmarks()
  const pending = bookmarks.prepare(project, remotes)
  replace()
  await pending
  expect(bookmarks.lookup(projectsLocation(project))).toBeUndefined()
})

test('a verified mismatch clears the pending startup page without losing Forward', async () => {
  const saved = await savedPage()
  const history = createDesktopNavigationHistory()
  history.restore({ back: [], forward: ['next'] }, saved)
  history.bindProjects(() => null, null)
  history.visit({ kind: 'task', id: 'underlying' })
  expect(history.snapshot(() => true)).toEqual({ back: [], forward: ['next'] })
})
