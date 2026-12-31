import type { DesktopTerminal } from './terminal-layout'
import { expect, test } from 'bun:test'
import {
  movedTerminal,
  movePaneGroups,
  moveTaskTerminalSelection,
  moveTerminalTabs,
  reconcileTerminalOwnership,
} from './terminal-ownership'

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

const shell: DesktopTerminal = {
  id: 'old',
  owner: 'task',
  cwd: '/old',
  launchDirectory: '/old',
  title: 'old project',
  customTitle: 'Shell',
  pinned: true,
  shell: { workingDirectory: '/old', running: false, lastExit: null },
  error: null,
  exited: false,
}
const paths = new Map([['task', '/new']])
test('a pristine task terminal follows the workspace with a fresh PTY and its tab preferences', () => {
  const next = movedTerminal(shell, paths, () => true)!
  expect(next.id).not.toBe(shell.id)
  expect(next).toMatchObject({
    cwd: '/new',
    launchDirectory: '/new',
    owner: 'task',
    title: 'Terminal',
    customTitle: 'Shell',
    pinned: true,
    shell: { workingDirectory: '/new', running: false, lastExit: null },
  })
  expect(reconcileTerminalOwnership([next], paths)[0]).toBe(next)
  expect(movedTerminal(next, paths, () => true)).toBeUndefined()
})

test('unknown or used processes, explicitly located shells and command terminals remain intact', () => {
  for (const changes of [
    { owner: undefined },
    { detached: 'workspace-changed' as const },
    { resume: true },
    { deferred: true },
    { exited: true },
    { commandTerminal: true },
    { backgroundCommand: true },
    { commandStartedAt: 0 },
    { error: 'offline' },
    { launchDirectory: '/old/sub' },
    { shell: { ...shell.shell, running: true } },
    { shell: { ...shell.shell, lastExit: 0 } },
    { remote: { hostId: 'host', transport: 'identity' } },
  ]) {
    expect(movedTerminal({ ...shell, ...changes }, paths, () => true)).toBeUndefined()
  }
  expect(movedTerminal(shell, paths, () => false)).toBeUndefined()
  expect(movedTerminal(shell, new Map([['task', null]]), () => true)).toBeUndefined()
  expect(movedTerminal(shell, new Map(), () => true)).toBeUndefined()
})

test('a mixed split separates used shells and keeps tab order, selection and split geometry for untouched siblings', () => {
  const groups = [
    {
      first: { first: 'busy', second: 'later', down: false },
      second: { first: 'ran', second: 'earlier', down: false },
      down: true,
    },
  ]
  const moved = new Map([
    ['earlier', { ...shell, id: 'a', cwd: '/new' }],
    ['later', { ...shell, id: 'b', cwd: '/new' }],
  ])
  expect(movePaneGroups(groups, moved)).toEqual([
    { first: 'busy', second: 'ran', down: true },
    { first: 'b', second: 'a', down: true },
  ])
  expect(moveTaskTerminalSelection({ task: 'busy', other: 'different' }, groups, moved)).toEqual({
    task: 'a',
    other: 'different',
  })
  const scope = 'task:task'
  const browser = { id: 'site', kind: 'browser' as const, url: '', scope }
  const tab = {
    id: 'busy',
    kind: 'terminal' as const,
    scope,
    members: ['busy', 'ran', 'earlier', 'later'],
  }
  const unrelated = { ...tab, scope: 'other' }
  expect(
    moveTerminalTabs(
      { tabs: [browser, tab, unrelated], selected: { [scope]: 'busy', other: 'busy' } },
      moved,
    ),
  ).toEqual({
    tabs: [browser, { ...tab, id: 'a', members: ['a', 'b'] }, unrelated],
    selected: { [scope]: 'a', other: 'busy' },
  })
})
