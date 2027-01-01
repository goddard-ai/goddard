import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import {
  confirmTask,
  moveTaskCursor,
  projectVisitOrder,
  recentTasks,
  reconcileTaskCursor,
  saveRecentTasks,
  taskCursor,
} from './task-switch'

function task(id: string, last_reply_at = 1, fields: Partial<AgentSession> = {}) {
  return { id, last_reply_at, created_at: 0, detail_loaded: false, ...fields } as AgentSession
}
const live = () => false
const tasks = [task('a'), task('b', 2), task('c', 3)]

test('current task and distinct visits lead, then conversation activity fills ten slots', () => {
  const rows = tasks.concat(Array.from({ length: 12 }, (_, i) => task('extra' + i, 10 + i)))
  expect(taskCursor(rows, live, ['gone', 'b', 'b', 'a'], 'a', false)).toEqual({
    ids: [
      'a',
      'b',
      'extra11',
      'extra10',
      'extra9',
      'extra8',
      'extra7',
      'extra6',
      'extra5',
      'extra4',
    ],
    index: 1,
    original: 'a',
  })
  expect(rows[0].id).toBe('a')
})

test('dormant, boss, side chat, draft and archived tasks cannot take a slot', () => {
  const hidden = [
    task('sleep'),
    task('boss', 1, { boss_managed: true }),
    task('chat', 1, { side_chat_of: 'parent' }),
    task('draft', 1, { detail_loaded: true, turns: [], messages: [] }),
    task('archived', 1, { archived_at: 3 }),
  ]
  const dormant = (row: AgentSession) => row.id === 'sleep'
  expect(taskCursor(hidden, dormant, [], 'boss', false)).toBeNull()
  expect(
    taskCursor(
      [...hidden, ...tasks],
      dormant,
      hidden.map((row) => row.id),
      'sleep',
      false,
    ),
  ).toEqual({
    ids: ['c', 'b', 'a'],
    index: 0,
    original: 'sleep',
  })
})

test('forward, reverse, first and last wrap over the opening snapshot', () => {
  const start = taskCursor(tasks, live, [], 'a', true)!
  expect(start.index).toBe(2)
  expect(taskCursor([tasks[0]], live, [], 'a', false)?.index).toBe(0)
  expect(taskCursor(tasks, live, [], null, true)?.index).toBe(2)
  const first = moveTaskCursor(start, 'forward')
  expect(first.index).toBe(0)
  for (const action of ['backward', 'last'] as const)
    expect(moveTaskCursor(first, action).index).toBe(2)
  for (const action of ['forward', 'first'] as const)
    expect(moveTaskCursor(start, action).index).toBe(0)
  expect(start.index).toBe(2)
  expect(confirmTask(first, 'a', [task('b', 50), ...tasks], live)).toBe('a')
})

test('release respects navigation and archive changes, while deliberate clicks can switch after navigation', () => {
  const cursor = taskCursor(tasks, live, [], 'a', false)!
  expect(confirmTask(cursor, 'a', tasks, live)).toBe('c')
  expect(confirmTask(cursor, 'b', tasks, live)).toBeUndefined()
  expect(confirmTask(cursor, 'b', tasks, live, true)).toBe('c')
  expect(confirmTask(cursor, 'a', tasks.slice(0, 2), live)).toBeUndefined()
  expect(confirmTask(cursor, 'a', [task('c', 3, { archived_at: 5 })], live, true)).toBeUndefined()
  expect(confirmTask(cursor, 'a', tasks, () => true)).toBeUndefined()
})

test('imports recent_sessions once per local scope, excluding private tasks from saved recency', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
  }
  const legacy = () => ({
    app_state_version: 1,
    recent_sessions: ['c', null, 'c', 'a', 'friend', 'secret', 'boss', 'missing'],
  })
  const recent = recentTasks(storage, 'local', legacy)
  expect(recent).toEqual(['c', 'a', 'friend', 'secret', 'boss', 'missing'])
  saveRecentTasks(storage, 'local', recent, [
    ...tasks,
    task('friend', 1, { friend_peer_id: 'id' }),
    task('secret', 1, { incognito: true }),
    task('boss', 1, { boss_managed: true }),
  ])
  expect(
    recentTasks(storage, 'local', () => {
      throw new Error('already imported')
    }),
  ).toEqual(['c', 'a'])
  expect(recentTasks(storage, 'external')).toEqual([])
  expect(recentTasks(storage, 'other', () => ({ ...legacy(), app_state_version: 2 }))).toEqual([])
})

test('live removals keep the highlighted task or its nearest surviving neighbor in opening order', () => {
  const cursor = { original: 'a', ids: ['a', 'b', 'c', 'd', 'e'], index: 2 }
  const catalog = (ids: string[]) => new Map(ids.map((id) => [id, task(id)]))
  expect(reconcileTaskCursor(cursor, catalog(['e', 'd', 'c', 'b', 'a', 'new']), live)).toBe(cursor)
  const before = reconcileTaskCursor(cursor, catalog(['d', 'b', 'c', 'e']), live)!
  expect(before).toEqual({ original: 'a', ids: ['b', 'c', 'd', 'e'], index: 1 })
  const next = reconcileTaskCursor(before, catalog(['e', 'b', 'd']), (row) => row.id === 'd')!
  expect(next).toEqual({ original: 'a', ids: ['b', 'e'], index: 1 })
  expect(confirmTask(next, 'a', [task('e')], live)).toBe('e')
  expect(confirmTask(next, 'b', [task('e')], live)).toBeUndefined()
  const last = reconcileTaskCursor(next, catalog(['b']), live)!
  expect(last).toEqual({ original: 'a', ids: ['b'], index: 0 })
  expect(reconcileTaskCursor(last, catalog(['new']), live)).toBeNull()
})

test('a new visit in a stale window preserves sibling visits and project order after restart', () => {
  let raw: string | null = null
  const storage = {
    getItem: () => raw,
    setItem: (_: string, value: string) => {
      raw = value
    },
  }
  const rows = ['a', 'b', 'c', 'private'].map((id) =>
    task(id, 1, { project_id: id + '-project', incognito: id === 'private' }),
  )
  saveRecentTasks(storage, 'local', ['a'], rows)
  const stale = recentTasks(storage, 'local')
  saveRecentTasks(storage, 'local', ['b', 'a'], rows)
  saveRecentTasks(storage, 'local', ['c', 'private', ...stale], rows)
  const reopened = recentTasks(storage, 'local')
  expect(reopened).toEqual(['c', 'b', 'a'])
  expect(Array.from(projectVisitOrder(undefined, rows, reopened).keys())).toEqual([
    'c-project',
    'b-project',
    'a-project',
  ])
  expect(taskCursor(rows, live, reopened, 'c', false)?.ids.slice(0, 3)).toEqual(['c', 'b', 'a'])
})
