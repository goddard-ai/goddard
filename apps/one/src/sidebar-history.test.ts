import { expect, test } from 'bun:test'
import {
  defaultHistory,
  changeSidebarHistory,
  moveSidebarGroup,
  sidebarDisclosureKey,
  readSidebarHistory,
  writeSidebarHistory,
} from './sidebar-history'
import { savedProjectOrder } from './sidebar-project-order'

const groups = [
  { id: 'a', starred: true },
  { id: 'b', starred: true },
  { id: 'c', starred: false },
  'remote',
  'chats',
] as const
const recent = changeSidebarHistory(defaultHistory, { grouping: 'project' }, groups)
const manual = changeSidebarHistory(recent, { projectOrdering: 'manual' }, groups)

test('manual sidebar order captures the current headings once and survives date and recent views', () => {
  expect(manual.projectOrder).toEqual(['a', 'b', 'c', 'chats'])
  const moved = moveSidebarGroup(manual, groups, 'chats', -1)
  expect(moved.projectOrder).toEqual(['a', 'b', 'chats', 'c'])
  const date = changeSidebarHistory(moved, { grouping: 'date' }, groups)
  expect(moveSidebarGroup(date, groups, 'a', 1)).toBe(date)
  const switched = changeSidebarHistory(
    date,
    { grouping: 'project', projectOrdering: 'recent' },
    [],
  )
  expect(changeSidebarHistory(switched, { projectOrdering: 'manual' }, groups)).toEqual(moved)
  expect(moveSidebarGroup(recent, groups, 'a', 1)).toBe(recent)
})

test('keyboard moves stay inside the starred tier and preserve hidden positions', () => {
  expect(moveSidebarGroup(manual, groups, 'b', 1)).toBe(manual)
  expect(moveSidebarGroup(manual, groups, 'c', -1)).toBe(manual)
  expect(moveSidebarGroup(manual, groups, 'remote', 1)).toBe(manual)
  const withHidden = { ...manual, projectOrder: ['a', 'hidden', 'b', 'c', 'chats'] }
  expect(moveSidebarGroup(withHidden, groups, 'a', 1).projectOrder).toEqual([
    'hidden',
    'b',
    'a',
    'c',
    'chats',
  ])
  expect(moveSidebarGroup(manual, [groups[0]], 'a', 1)).toBe(manual)
})

test('One saves grouping and ordering by profile without overwriting GPUI manual positions', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  }
  const imported = {
    ...recent,
    ...savedProjectOrder({
      sidebar_project_ordering: 'recent',
      sidebar_project_order: ['chats', 'c'],
    }),
  }
  const restored = changeSidebarHistory(
    imported,
    { projectOrdering: 'manual', ordering: 'last_created' },
    groups,
  )
  expect(restored.projectOrder).toEqual(['chats', 'c'])
  writeSidebarHistory('local', restored, storage)
  expect(readSidebarHistory('local', imported, storage)).toEqual(restored)
  expect(readSidebarHistory('other', imported, storage)).toBe(imported)
  for (const raw of ['{', JSON.stringify({ ...restored, projectOrder: [42] })])
    expect(readSidebarHistory('local', imported, { getItem: () => raw })).toBe(imported)
})

test('dropping a project inserts it before the target without changing hidden or remote entries', () => {
  const list = [...groups, { id: 'last', starred: false }]
  const saved = { ...manual, projectOrder: ['a', 'b', 'c', 'hidden', 'chats', 'last'] }
  expect(moveSidebarGroup(saved, list, 'last', 'c').projectOrder).toEqual([
    'a',
    'b',
    'last',
    'c',
    'hidden',
    'chats',
  ])
  expect(moveSidebarGroup(saved, list, 'c', 'last').projectOrder).toEqual([
    'a',
    'b',
    'hidden',
    'chats',
    'c',
    'last',
  ])
  expect(moveSidebarGroup(saved, list, 'chats', 'c').projectOrder).toEqual([
    'a',
    'b',
    'chats',
    'c',
    'hidden',
    'last',
  ])
  expect(moveSidebarGroup(manual, list, 'c', 'last').projectOrder).toEqual([
    'a',
    'b',
    'chats',
    'c',
    'last',
  ])
  expect(saved.projectOrder).toEqual(['a', 'b', 'c', 'hidden', 'chats', 'last'])
})

test('invalid, stale and redundant drops do not write sidebar state', () => {
  for (const target of ['c', 'chats', 'remote', 'gone', 'a'])
    expect(moveSidebarGroup(manual, groups, 'c', target)).toBe(manual)
  expect(moveSidebarGroup(manual, groups, 'gone', 'chats')).toBe(manual)
  expect(moveSidebarGroup(recent, groups, 'chats', 'c')).toBe(recent)
  expect(
    moveSidebarGroup(
      manual,
      [...groups.slice(0, 2), { id: 'c', starred: true }, 'chats'],
      'chats',
      'c',
    ),
  ).toBe(manual)
})

test('sidebar disclosure keys only toggle when the requested state differs', () => {
  for (const expanded of [true, false]) {
    expect(sidebarDisclosureKey('ArrowLeft', expanded)).toBe(expanded)
    expect(sidebarDisclosureKey('ArrowRight', expanded)).toBe(!expanded)
    for (const key of ['ArrowUp', 'ArrowDown', 'Enter', ' ', 'Escape'])
      expect(sidebarDisclosureKey(key, expanded)).toBe(false)
  }
})
