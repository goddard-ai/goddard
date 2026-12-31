import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { localInspectionFor, matchesInspection, createDesktopNavigationHistory, startupPage, readDesktopTaskHistory, writeDesktopTaskHistory, type DesktopLocation } from './desktop-navigation-history'

const task = (id: string): DesktopLocation => ({ kind: 'task', id })
const available = () => true

test('moves back and forward and branches when the user visits another task', () => {
  const history = createDesktopNavigationHistory()
  const first = task('first')
  const second = task('second')
  const terminal: DesktopLocation = { kind: 'terminal', id: 'terminal' }
  history.visit(first)
  history.visit(second)
  history.visit(terminal)
  expect(history.begin(-1, available)).toEqual(second)
  history.visit(second)
  expect(history.begin(1, available)).toEqual(terminal)
  history.visit(terminal)
  expect(history.begin(-1, available)).toEqual(second)
  history.visit(second)
  history.visit(task('branched'))
  expect(history.canMove(1, available)).toBe(false)
  expect(history.begin(-1, available)).toEqual(second)
})

test('skips dead or repointed hosts and allows retrying an unsuccessful remote hop', () => {
  const history = createDesktopNavigationHistory()
  const old = { kind: 'remote', id: 'same', hostId: 'host', identity: {} } as const
  const next = { ...old, identity: {} }
  history.visit(task('local'))
  history.visit(old)
  history.visit(next)
  history.visit(task('current'))
  expect(history.begin(-1, (entry) => entry !== old)).toBe(next)
  history.cancel(next)
  expect(history.begin(-1, (entry) => entry !== old && entry !== next)).toEqual(task('local'))
  history.visit(task('local'))
  expect(history.begin(1, (entry) => entry !== old && entry !== next)).toEqual(task('current'))
})

test('imports Rust task history and preserves forward order without storing private or process-local visits', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
  const legacy = () => ({
    app_state_version: 1,
    navigation_back: [{ task: 'first' }, { task: 'private' }, { projects_page: 'project' }],
    navigation_forward: [{ task: 'later' }, { task: 'next' }],
  })
  const history = createDesktopNavigationHistory()
  history.restore(readDesktopTaskHistory(storage, 'preview', legacy), task('current'))
  expect(history.begin(1, available)).toEqual(task('next'))
  history.visit(task('current'))
  expect(history.canMove(-1, available)).toBe(false)
  history.visit(task('next'))
  const eligible = (id: string) => id !== 'private'
  writeDesktopTaskHistory(storage, 'preview', history.snapshot(eligible))
  expect(readDesktopTaskHistory(storage, 'preview')).toEqual({
    back: ['first', 'current'], forward: ['later'],
  })
  expect(readDesktopTaskHistory(storage, 'other')).toEqual({ back: [], forward: [] })
  history.visit({ kind: 'terminal', id: 'temporary' })
  history.visit({ kind: 'remote', id: 'remote', hostId: 'host', identity: {} })
  history.visit(task('end'))
  expect(history.snapshot(eligible)).toEqual({
    back: ['first', 'current', 'next'], forward: [],
  })
})

test('rotating the current Boss preserves both directions and skips repeated incarnations', () => {
  const history = createDesktopNavigationHistory()
  history.visit(task('before'))
  history.visit(task('old'))
  history.visit(task('after'))
  history.begin(-1, available)
  history.visit(task('old'))
  history.rotateBoss(task('old'), 'next')
  history.rotateBoss(task('next'), 'live')
  history.visit(task('live'))
  expect(history.snapshot(available)).toEqual({ back: ['before'], forward: ['after'] })
  const forward = history.begin(1, available)!
  expect(forward).toEqual(task('after'))
  history.visit(forward)
  expect(history.begin(-1, available)).toEqual(task('live'))
})

test('rotation keeps pending remote hops cancellable and leaves other owners and terminals alone', () => {
  const history = createDesktopNavigationHistory()
  const remote = { kind: 'remote', hostId: 'a', identity: {}, id: 'same' } as const
  const other = { ...remote, identity: {} }
  const terminal = { kind: 'terminal', id: 'same' } as const
  for (const entry of [task('same'), terminal, other, remote, task('here')]) history.visit(entry)
  const pending = history.begin(-1, available)!
  history.rotateBoss(remote, 'next')
  history.cancel(pending)
  expect(history.begin(-1, available)).toEqual({ ...remote, id: 'next' })
  history.rotateBoss({ ...remote, id: 'next' }, 'live')
  history.visit({ ...remote, id: 'live' })
  for (const expected of [other, terminal, task('same')]) {
    const entry = history.begin(-1, available)!
    expect(entry).toEqual(expected)
    history.visit(entry)
  }
})

test('Inbox participates in back and forward without persisting a synthetic task', () => {
  const history = createDesktopNavigationHistory()
  const inbox = { kind: 'inbox' } as const
  const shell = { kind: 'terminal', id: 'pty' } as const
  history.visit(task('inbox'))
  history.visit(shell)
  history.visit(inbox)
  history.visit({ kind: 'inbox' })
  expect(history.begin(-1, available)).toEqual(shell)
  history.visit(shell)
  expect(history.snapshot(available)).toEqual({ back: ['inbox'], forward: [inbox] })
  expect(history.begin(1, available)).toEqual(inbox)
  history.visit(inbox)
  history.visit(task('inbox'))
  expect(history.begin(-1, available)).toEqual(inbox)
  history.visit(inbox)
  expect(history.begin(-1, available)).toEqual(shell)
})

test('disabled Inbox is skipped when restoring a remote task from Projects', () => {
  const history = createDesktopNavigationHistory()
  const remote = { kind: 'remote', hostId: 'host', identity: {}, id: 'session' } as const
  history.visit(remote)
  history.visit({ kind: 'inbox' })
  history.visit({ kind: 'projects', id: 'repo', path: '/repo' })
  expect(history.begin(-1, entry => entry.kind !== 'inbox')).toEqual(remote)
  history.visit(remote)
  expect(history.begin(1, available)?.kind).toBe('projects')
})

test('archive prunes only the matching owner and keeps an in-flight hop at its new index', () => {
  const history = createDesktopNavigationHistory()
  const east = { kind: 'remote', hostId: 'east', identity: {}, id: 'same' } as const
  const west = { ...east, hostId: 'west', identity: {} }
  const local = task('same')
  const terminal = { kind: 'terminal', id: 'same' } as const
  for (const entry of [local, east, west, terminal]) history.visit(entry)
  expect(history.begin(-1, available)).toBe(west)
  history.removeTasks(['same'], east)
  history.visit(west)
  expect(history.begin(-1, available)).toBe(local)
  history.visit(local)
  history.removeTasks(['same'], west)
  expect(history.begin(1, available)).toBe(terminal)
  history.visit(terminal)
  expect(history.begin(-1, available)).toBe(local)
  history.removeTasks(['same'])
  expect(history.canMove(-1, available)).toBe(false)
  history.visit(task('next'))
  expect(history.begin(-1, available)).toBe(terminal)
})

test('archiving the current task cannot put it back on the stack during handoff', () => {
  const history = createDesktopNavigationHistory()
  history.visit(task('older'))
  history.visit(task('archived'))
  history.removeTasks(['archived'])
  history.visit(task('destination'))
  expect(history.begin(-1, available)).toEqual(task('older'))
})

test('an archived inspection stays distinct from a normal visit or later archive of the same remote task', () => {
  const history = createDesktopNavigationHistory()
  const active = { kind: 'remote', hostId: 'east', identity: {}, id: 'same' } as const
  const inspection = { projectId: 'repo', at: 100, revision: 4 }
  const archived = { ...active, inspection }
  const newer = { ...active, inspection: { ...inspection, revision: 6 } }
  history.visit(active)
  history.visit(archived)
  history.visit(newer)
  expect(history.begin(-1, available)).toEqual(archived)
  history.visit({ ...archived, inspection: { ...inspection } })
  expect(history.begin(-1, available)).toEqual(active)
  history.visit(active)
  expect(history.begin(1, available)).toEqual(archived)
  expect(history.snapshot(available)).toEqual({ back: [], forward: [] })
})

test('local inspections match only the exact archived task and project', () => {
  const row = { id: 'same', project_id: 'repo', archived_at: 10, metadata_revision: 7 } as AgentSession
  const receipt = localInspectionFor(row)!
  expect(matchesInspection(row, receipt)).toBe(true)
  for (const changed of [
    { id: 'other' }, { project_id: 'other' }, { archived_at: null }, { archived_at: 11 },
    { metadata_revision: 9 }, { friend_peer_id: 'friend' }, { side_chat_of: 'parent' },
  ]) expect(matchesInspection({ ...row, ...changed }, receipt)).toBe(false)
  expect(localInspectionFor({ ...row, archived_at: null })).toBeUndefined()
  expect(localInspectionFor({ ...row, side_chat_of: 'parent' })).toBeUndefined()
  expect(localInspectionFor({ ...row, friend_peer_id: 'friend' })).toBeUndefined()
})

test('local source inspections support Back and Forward without becoming persisted task visits', () => {
  const history = createDesktopNavigationHistory()
  const source = {
    kind: 'task', id: 'source', inspection: { id: 'source', projectId: 'repo', at: 12, revision: 4 },
  } as const
  history.visit(task('first'))
  history.visit(source)
  history.visit(task('latest'))
  expect(history.snapshot(available)).toEqual({ back: ['first'], forward: [] })
  expect(history.begin(-1, available)).toEqual(source)
  history.visit(source)
  expect(history.begin(1, available)).toEqual(task('latest'))
  history.visit(task('latest'))
  expect(history.begin(-1, entry => entry !== source)).toEqual(task('first'))
})

test('Automations visits return from a run task and skip disabled pages without persisting a fake task', () => {
  const history = createDesktopNavigationHistory()
  const page = { kind: 'automations' } as const
  history.visit(task('start'))
  history.visit(page)
  history.visit(page)
  history.visit(task('run'))
  expect(history.snapshot(available)).toEqual({ back: ['start', page], forward: [] })
  expect(history.begin(-1, available)).toEqual(page)
  history.visit(page)
  expect(history.begin(1, available)).toEqual(task('run'))
  history.visit(task('run'))
  expect(history.begin(-1, row => row.kind !== 'automations')).toEqual(task('start'))
})

test('Drafts is a distinct visit between projects, excluded from persisted task IDs', () => {
  const history = createDesktopNavigationHistory()
  const page = { kind: 'drafts' } as const
  history.visit(task('start'))
  history.visit(page)
  history.visit(page)
  history.visit(task('destination'))
  expect(history.snapshot(available)).toEqual({ back: ['start', page], forward: [] })
  expect(history.begin(-1, available)).toEqual(page)
  history.visit(page)
  expect(history.begin(1, available)).toEqual(task('destination'))
})

function historyStorage() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
}
const pages = { automationsEnabled: true, githubInbox: true, projectsPage: true }
const repo = { id: 'repo', key: 'repo', path: '/repo', name: 'Repo' }

test('restart restores the visible page and both stacks without confusing page names and task IDs', () => {
  const storage = historyStorage()
  const first = createDesktopNavigationHistory()
  const drafts = { kind: 'drafts' } as const
  const auto = { kind: 'automations' } as const
  first.visit(task('drafts'))
  first.visit(drafts)
  first.visit(auto)
  expect(first.begin(-1, available)).toEqual(drafts)
  first.visit(drafts)
  writeDesktopTaskHistory(storage, 'profile', first.snapshot(available))
  const saved = readDesktopTaskHistory(storage, 'profile')
  const active = startupPage(saved, pages, [])
  expect(active).toEqual(drafts)
  const restarted = createDesktopNavigationHistory()
  restarted.restore(saved, active ?? null)
  expect(restarted.begin(-1, available)).toEqual(task('drafts'))
  restarted.visit(task('drafts'))
  expect(restarted.begin(1, available)).toEqual(drafts)
  restarted.visit(drafts)
  expect(restarted.begin(1, available)).toEqual(auto)
  expect(first.snapshot(available, null).active).toBeUndefined()
  expect(first.snapshot(available, task('explicit-link')).active).toBeUndefined()
  expect(readDesktopTaskHistory(storage, 'different').active).toBeUndefined()
})

test('Rust page history imports only local project owners and honors page availability at startup', () => {
  const storage = historyStorage()
  const remote = { ...repo, id: 'remote', key: 'east:remote', remote: { hostId: 'east', identity: {} } }
  const legacy = {
    app_state_version: 1, projects_page: 'repo', drafts_page: true, automations_page: true, inbox_open: true,
    navigation_back: ['drafts_page', { task: 'one' }, 'automations_page', { projects_page: 'remote' }],
    navigation_forward: [{ projects_page: 'repo' }, 'inbox', 'unknown'],
  }
  const saved = readDesktopTaskHistory(storage, 'one', () => legacy, [repo, remote])
  const project = { kind: 'projects', id: 'repo', path: '/repo' } as const
  expect(saved.back).toEqual([{ kind: 'drafts' }, 'one', { kind: 'automations' }])
  expect(saved.forward).toEqual([project, { kind: 'inbox' }])
  expect(startupPage(saved, pages, [repo])).toEqual(project)
  writeDesktopTaskHistory(storage, 'one', saved)
  const reopened = readDesktopTaskHistory(storage, 'one')
  expect(startupPage(reopened, pages, [repo])).toEqual(project)
  expect(startupPage(reopened, pages, [])).toBeUndefined()
  expect(startupPage(reopened, pages, [{ ...repo, remote: remote.remote }])).toBeUndefined()
  expect(startupPage(saved, pages, [{ ...repo, path: '/moved' }])).toBeUndefined()
  expect(startupPage(saved, { ...pages, projectsPage: false }, [repo])).toBeUndefined()
  for (const [key, kind] of [['drafts_page', 'drafts'], ['automations_page', 'automations'], ['inbox_open', 'inbox']]) {
    const imported = readDesktopTaskHistory(storage, 'legacy', () => ({ app_state_version: 1, [key]: true }))
    expect(startupPage(imported, pages, [])?.kind).toBe(kind)
    const disabled = { ...pages, automationsEnabled: false, githubInbox: false }
    expect(startupPage(imported, disabled, [])?.kind).toBe(kind === 'drafts' ? kind : undefined)
  }
})

test('workspace navigation never persists a remote project identity, path or transient surface', () => {
  const history = createDesktopNavigationHistory()
  history.visit({ kind: 'drafts' })
  history.visit({ kind: 'projects', id: 'remote', path: '/remote', identity: {} })
  expect(history.snapshot(available)).toEqual({ back: [{ kind: 'drafts' }], forward: [] })
  history.visit({ kind: 'terminal', id: 'terminal' })
  history.visit({ kind: 'inbox' })
  const saved = history.snapshot(available)
  expect(saved).toEqual({ back: [{ kind: 'drafts' }], forward: [], active: { kind: 'inbox' } })
  const storage = historyStorage()
  writeDesktopTaskHistory(storage, 'one', saved)
  expect(readDesktopTaskHistory(storage, 'one', () => { throw new Error('legacy state') })).toEqual(saved)
})

test('task-only One records win over Rust page state and malformed page objects are ignored', () => {
  const storage = historyStorage()
  writeDesktopTaskHistory(storage, 'one', { back: ['inbox'], forward: ['drafts'] })
  expect(readDesktopTaskHistory(storage, 'one', () => ({ app_state_version: 1, drafts_page: true })))
    .toEqual({ back: ['inbox'], forward: ['drafts'] })
  const invalid = JSON.stringify({
    back: [{ kind: 'projects', id: 'repo', path: '/repo', identity: {} }, 'ok'],
    forward: [null, { kind: 'remote' }, { kind: 'task', id: 'private' }],
    active: { kind: 'projects', id: 'repo' },
  })
  expect(readDesktopTaskHistory({ ...storage, getItem: () => invalid }, 'one'))
    .toEqual({ back: ['ok'], forward: [] })
})

test('malformed remote task visits cannot become local tasks or erase valid neighbors', () => {
  const key = JSON.stringify(['remote-terminal-v1:' + 'a'.repeat(64), 'session'])
  const valid = { kind: 'remoteTask', key }
  const storage = {
    ...historyStorage(),
    getItem: () => JSON.stringify({
      back: ['first', { kind: 'remoteTask', key: 'bad' }, { ...valid, identity: {} }, 'last'],
      forward: [{ kind: 'remoteTask', key: JSON.stringify(['host', 'session']) }],
    }),
  }
  expect(readDesktopTaskHistory(storage, 'window')).toEqual({
    back: ['first', valid, 'last'], forward: [],
  })
})

test('pruning a private remote task during Back preserves the pending hop and excludes inspections', () => {
  const key = JSON.stringify(['remote-terminal-v1:' + 'b'.repeat(64), 'session'])
  const history = createDesktopNavigationHistory()
  history.restore({ back: ['first', { kind: 'remoteTask', key }, 'next'], forward: [] }, task('last'))
  expect(history.begin(-1, available)).toEqual(task('next'))
  history.bindRemoteTasks({ resolve: () => null, keyFor: () => key })
  history.visit(task('next'))
  expect(history.snapshot(available)).toEqual({ back: ['first'], forward: ['last'] })
  history.visit({
    kind: 'remote', id: 'session', hostId: 'host', identity: {},
    inspection: { projectId: 'project', at: 1, revision: 2 },
  })
  history.visit(task('end'))
  expect(history.snapshot(available)).toEqual({ back: ['first', 'next'], forward: [] })
})
