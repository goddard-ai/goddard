import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { taskDirectoryText, taskShortcutTarget } from './task-shortcut-target'
const first = { id: 'first' } as AgentSession
const second = { id: 'second' } as AgentSession
const batch = [first, second]

test('task edits never fall through from a partial or stale batch to the open task', () => {
  for (const action of ['pin', 'unread', 'archive', 'copy-directory'] as const) {
    expect(taskShortcutTarget(action, 2, batch, null, true, false)).toEqual(batch)
    expect(taskShortcutTarget(action, 2, [first], second, false, false)).toBeNull()
    expect(taskShortcutTarget(action, 1, [], first, true, false)).toBeNull()
    expect(taskShortcutTarget(action, 0, [], first, false, false)).toEqual([first])
    expect(taskShortcutTarget(action, 0, [], first, true, false)).toBe('remote')
    expect(taskShortcutTarget(action, 0, [], null, false, false)).toBeNull()
  }
})

test('pinning yields to focused terminals while unread and navigation retain their targets', () => {
  for (const remote of [true, false]) {
    expect(taskShortcutTarget('pin', 0, [], first, remote, true)).toBeNull()
    expect(taskShortcutTarget('unread', 0, [], first, remote, true)).toEqual(
      remote ? 'remote' : [first],
    )
    expect(taskShortcutTarget('park', 0, [], first, remote, false)).toBe('park')
    expect(taskShortcutTarget('park', 2, batch, first, remote, false)).toBeNull()
    expect(taskShortcutTarget('latest-unseen', 2, batch, first, remote, false)).toBe('next')
  }
})

test('copy directories uses each actual checkout in sidebar order, retaining repeated projects', () => {
  const projects = new Map([
    ['a', { path: '/work/a' }],
    ['b', { path: '/work/project b' }],
  ])
  expect(
    taskDirectoryText(
      [
        { project_id: 'b', workspace: { kind: 'newWorktree' } },
        { project_id: 'a', workspace: { kind: 'worktree', name: 'fix', path: '/tmp/fix' } },
        { project_id: 'missing' },
        { project_id: 'a', workspace: { kind: 'local' } },
        { project_id: 'b' },
      ],
      projects,
    ),
  ).toBe('/work/project b\n/tmp/fix\n/work/a\n/work/project b')
  expect(taskDirectoryText([{ project_id: 'missing' }], projects)).toBe('')
  expect(taskShortcutTarget('copy-directory', 0, [], first, true, true)).toBe('remote')
})
