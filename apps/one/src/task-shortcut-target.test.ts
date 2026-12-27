import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { taskShortcutTarget } from './task-shortcut-target'
const first = { id: 'first' } as AgentSession
const second = { id: 'second' } as AgentSession
const batch = [first, second]

test('task edits never fall through from a partial or stale batch to the open task', () => {
  for (const action of ['pin', 'unread', 'archive'] as const) {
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
