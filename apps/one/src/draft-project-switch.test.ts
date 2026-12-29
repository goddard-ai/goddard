import { expect, test } from 'bun:test'
import type { ProjectOption } from './project-switch'
import {
  advanceCursor,
  destinationChoices,
  currentDestination,
  draftProjectChoices,
  filterCursor,
  projectCursor,
  pageProjectChoices,
  releasesPageSwitch,
  recentProjectKeys,
  reusableChat,
  searchDraftProjects,
} from './draft-project-switch'

function option(key: string, created_at: number, name = key): ProjectOption {
  return {
    key,
    label: name,
    project: {
      id: name,
      name,
      path: '/Users/me/work/' + name,
      created_at,
      starred: false,
      temporary: false,
    },
    recent: 0,
    source: {} as ProjectOption['source'],
  }
}
const options = Array.from({ length: 65 }, (_, i) => option('test-' + i, i))
const choices = draftProjectChoices(options, ['stale', 'test-1', 'test-3', 'test-1'], 'test-3')

test('pins the current project then unique visits and newest additions, capped at ten', () => {
  expect(choices.initial.map((row) => row.key)).toEqual([
    'chat',
    'temporary',
    'test-3',
    'test-1',
    'test-64',
    'test-63',
    'test-62',
    'test-61',
    'test-60',
    'test-59',
    'test-58',
    'test-57',
  ])
  expect(projectCursor(choices).index).toBe(2)
  expect(recentProjectKeys(['one', 'two'], 'two')).toEqual(['two', 'one'])
})
test('visits use host identity, independent of matching project names and IDs', () => {
  const pool = draftProjectChoices(
    [option('local', 3, 'one'), option('remote', 2, 'one')],
    ['local'],
    'remote',
  )
  expect(pool.initial.slice(2).map((r) => r.key)).toEqual(['remote', 'local'])
})
test('search covers all directories, abbreviates home, requires contiguous terms and limits results', () => {
  expect(searchDraftProjects(choices, 'TEST-0 ~/wo').map((row) => row.key)).toEqual(['test-0'])
  expect(searchDraftProjects(choices, 'tst')).toEqual([])
  expect(searchDraftProjects(choices, 'test')).toHaveLength(50)
  expect(searchDraftProjects(choices, 'chat').map((row) => row.key)).toEqual(['chat', 'temporary'])
})
test('only a repeated chord starts modifier-release selection, including a fast reverse cycle', () => {
  const start = projectCursor(choices)
  expect(start.cycling).toBe(false)
  const arrow = advanceCursor(choices, start, false, false)
  expect(arrow.cycling).toBe(false)
  const filtered = filterCursor(choices, arrow, 'test-0')
  expect(filtered.rows[filtered.index]?.key).toBe('test-0')
  const reverse = advanceCursor(choices, filtered, true, true)
  expect(reverse.cycling).toBe(true)
  expect(reverse.rows[reverse.index]?.key).toBe('temporary')
  const forward = advanceCursor(choices, reverse, false, true)
  expect(forward.rows[forward.index]?.key).toBe('test-3')
  expect(advanceCursor(choices, forward, false, true).index).toBe(3)
})
test('empty catalogs still offer both chat actions, wrapping in either direction', () => {
  const pool = draftProjectChoices([], [], '')
  const first = projectCursor(pool)
  expect(first.rows[first.index]?.key).toBe('chat')
  expect(advanceCursor(pool, first, true, true).index).toBe(1)
  const empty = filterCursor(pool, first, 'absent')
  expect(advanceCursor(pool, empty, true, false).rows).toEqual([])
  expect(filterCursor(pool, empty, '').index).toBe(0)
})
test('new chat reuses only an ordinary idle projectless draft with its own workspace', () => {
  const projects = ['private', 'busy', 'started', 'managed', 'free'].map((id) => ({ id }))
  const drafts = projects.map(({ id }) => ({
    id,
    project_id: id,
    incognito: id === 'private',
    boss_managed: id === 'managed',
  }))
  expect(
    reusableChat(drafts, projects, [{ project_id: 'started' }], (id) => id === 'busy'),
  ).toEqual({ id: 'free' })
  expect(
    reusableChat(drafts.slice(0, -1), projects, [{ project_id: 'started' }], (id) => id === 'busy'),
  ).toBeUndefined()
})

test('a projectless draft sharing a workspace with another draft cannot be reused', () => {
  const drafts = [
    { id: 'one', project_id: 'shared' },
    { id: 'two', project_id: 'shared', incognito: true },
  ]
  expect(reusableChat(drafts, [{ id: 'shared' }], [], () => false)).toBeUndefined()
})

const local = {
  owner: { kind: 'local' as const },
  name: 'Lake',
  path: '/Users/me/work/lake',
  id: 'lake',
  recent: 700,
  createdAt: 1,
}
const remote = {
  ...local,
  owner: { kind: 'remote' as const, hostId: 'build' },
  hostIdentity: {},
  recent: 0,
  createdAt: 3,
}
const second = { ...local, id: 'two', name: 'Orchard', path: '/home/bob/dev/pear', createdAt: 2 }

test('file finder visits distinguish identically named remote projects and fall back to project creation order', () => {
  const pool = destinationChoices(
    [local, second, remote],
    [JSON.stringify([null, 'lake'])],
    'files',
  )
  expect(pool.initial.map((row) => row.destination)).toEqual([local, remote, second])
  expect(pool.initial[0]?.path).toBe('~/work/lake')
  expect(projectCursor(pool).index).toBe(0)
  expect(searchDraftProjects(pool, 'Orch ~/dev').map((row) => row.destination)).toEqual([second])
  expect(searchDraftProjects(pool, 'Orcd')).toHaveLength(0)
  expect(searchDraftProjects(pool, 'Temporary chat')).toHaveLength(0)
  const next = advanceCursor(pool, projectCursor(pool), true, true)
  expect(next.rows[next.index]?.destination).toBe(second)
})

test('terminal switcher retains the selected host and excludes unbound rows and draft actions', () => {
  const pool = destinationChoices(
    [local, second, remote, { ...local, taskTarget: 'directory' }],
    [JSON.stringify(['build', 'lake'])],
    'terminal',
  )
  expect(pool.initial.map((row) => row.destination)).toEqual([remote, second, local])
  expect(searchDraftProjects(pool, 'lake').map((row) => row.destination)).toEqual([local, remote])
  expect(
    destinationChoices([{ ...remote, hostIdentity: undefined }], [], 'terminal').initial,
  ).toEqual([])
})

test('selection rejects changed paths, replaced host identities and local aliases after opening', () => {
  expect(currentDestination(remote, [{ ...remote, name: 'renamed' }])).toBe(true)
  expect(currentDestination(remote, [{ ...remote, hostIdentity: {} }])).toBe(false)
  expect(currentDestination(remote, [{ ...remote, path: '/other' }])).toBe(false)
  expect(currentDestination(remote, [local])).toBe(false)
  expect(currentDestination(local, [{ ...local, taskTarget: 'directory' }])).toBe(false)
})

test('project picker searches translated actions and retains the same keyboard targets', () => {
  for (const [locale, chat, temporary] of [
    ['en', 'New chat', 'Temporary chat'],
    ['ja', '新しいチャット', '一時チャット'],
    ['zh-CN', '新建聊天', '临时聊天'],
  ] as const) {
    const choices = draftProjectChoices([option('repo', 1)], [], 'repo', locale)
    const cursor = projectCursor(choices)
    expect(cursor.rows[cursor.index]?.key).toBe('repo')
    for (const [label, key] of [[chat, 'chat'], [temporary, 'temporary']] as const) {
      const result = filterCursor(choices, cursor, label)
      expect(result.rows[result.index]).toMatchObject({ key, label })
    }
  }
})

test('Projects cycles from the open checkout through recent then newest projects with no draft actions', () => {
  const projects = Array.from({ length: 14 }, (_, index) => ({
    key: String(index),
    id: String(index),
    name: 'Project ' + index,
    path: '/Users/me/work/' + index,
    createdAt: index,
  }))
  const choices = pageProjectChoices(projects, '0', ['2', 'unknown', '2', '0', '5'])
  const cursor = projectCursor(choices)
  expect(cursor.rows.map((row) => row.key)).toEqual([
    '0',
    '2',
    '5',
    '13',
    '12',
    '11',
    '10',
    '9',
    '8',
    '7',
  ])
  expect(cursor.rows[cursor.index]?.page).toBe(projects[0])
  expect(cursor.rows[0]?.path).toBe('~/work/0')
  expect(choices.leading).toEqual([])
  const next = advanceCursor(choices, cursor, false, true)
  expect(next.rows[next.index]?.page).toBe(projects[2])
  expect(advanceCursor(choices, cursor, true, true).index).toBe(9)
})

test('Projects distinguishes identical checkout IDs by host and commits when Command lifts', () => {
  const local = { key: 'same', id: 'same', path: '/work', name: 'Local' }
  const remote = { ...local, key: 'remote', remote: { identity: {}, hostId: 'box' } }
  const choices = pageProjectChoices([local, remote], remote.key, [local.key])
  expect(choices.initial.map((row) => row.page)).toEqual([remote, local])
  expect(releasesPageSwitch({ key: 'Shift', metaKey: true })).toBe(false)
  expect(releasesPageSwitch({ key: 'p', metaKey: false })).toBe(false)
  expect(releasesPageSwitch({ key: 'Meta', metaKey: false })).toBe(true)
})
