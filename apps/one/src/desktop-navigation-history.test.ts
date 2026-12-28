import { expect, test } from 'bun:test'
import { createDesktopNavigationHistory, readDesktopTaskHistory, writeDesktopTaskHistory, type DesktopLocation } from './desktop-navigation-history'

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
