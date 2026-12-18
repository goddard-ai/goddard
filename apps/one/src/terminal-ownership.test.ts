import { expect, test } from 'bun:test'
import { reconcileTerminalOwnership } from './terminal-ownership'

test('workspace moves detach the old shell without changing its daemon owner or cwd', () => {
  const shell = { id: 'one', owner: 'task', cwd: '/old' }
  const other = { id: 'two', owner: 'other', cwd: '/other' }
  const next = reconcileTerminalOwnership(
    [shell, other],
    new Map([
      ['task', '/new'],
      ['other', '/other'],
    ]),
  )
  expect(next).toEqual([{ ...shell, detached: 'workspace-changed' }, other])
  expect(next[1]).toBe(other)
})

test('missing tasks detach but unresolved workspaces do not', () => {
  const terminals = [
    { id: 'one', owner: 'missing', cwd: '/old' },
    { id: 'two', owner: 'pending', cwd: '/pending' },
  ]
  const next = reconcileTerminalOwnership(terminals, new Map([['pending', null]]))
  expect(next).toEqual([{ ...terminals[0], detached: 'task-removed' }, terminals[1]])
  expect(
    reconcileTerminalOwnership(
      next,
      new Map([
        ['missing', '/old'],
        ['pending', null],
      ]),
    ),
  ).toBe(next)
})
