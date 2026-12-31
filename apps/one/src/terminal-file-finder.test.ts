import { expect, test } from 'bun:test'
import { terminalFileRoot, terminalTaskProject } from './terminal-file-finder'

const groups = [{ first: 'one', second: 'two', down: false }]
const terminals: Parameters<typeof terminalFileRoot>[2] = [
  { id: 'one', cwd: '/start', launchDirectory: '/split', shell: { workingDirectory: '' } },
  { id: 'two', owner: 'private', cwd: '/repo', shell: { workingDirectory: '/repo/nested' } },
  { id: 'other', cwd: '/elsewhere', shell: { workingDirectory: '' } },
]
test('full-width file search follows the last focused pane and gives zoom priority', () => {
  expect(terminalFileRoot('one', groups, terminals, null, 'two')).toMatchObject({
    pane: 'two',
    owner: 'private',
    path: '/repo/nested',
  })
  expect(terminalFileRoot('one', groups, terminals, 'one', 'two')).toMatchObject({
    pane: 'one',
    path: '/split',
  })
  expect(terminalFileRoot('one', groups, terminals, 'other', 'other')?.pane).toBe('one')
  expect(terminalFileRoot(null, groups, terminals, null, 'one')).toBeNull()
})
test('directory, owner and pane changes invalidate pending terminal search results', () => {
  const scope = (items: typeof terminals) =>
    terminalFileRoot('one', groups, items, null, 'two')?.scope
  for (const change of [{ owner: 'next' }, { shell: { workingDirectory: '/new' } }]) {
    expect(
      scope(terminals.map((row) => (row.id === 'two' ? { ...row, ...change } : row))),
    ).not.toBe(scope(terminals))
  }
  expect(terminalFileRoot('one', groups, terminals, null, 'one')?.scope).not.toBe(scope(terminals))
  expect(terminalFileRoot('one', groups, terminals.slice(0, 1), null, 'two')).toBeNull()
})
test('do not resolve an invalid shell location against a hidden task checkout', () => {
  for (const path of ['relative', '/invalid\0path']) {
    expect(
      terminalFileRoot(
        'one',
        [],
        [{ ...terminals[0]!, shell: { workingDirectory: path } }],
        null,
        null,
      ),
    ).toBeNull()
  }
})

test('terminal command-P reaches the finder without claiming shell control keys or composition', async () => {
  const { terminalWindowShortcut } = await import('../terminal/control-keys')
  const { terminalShortcutMatcher, terminalShortcuts } = await import('./terminal-shortcuts')
  const matcher = terminalShortcutMatcher(terminalShortcuts())
  const key = {
    code: 'KeyP',
    repeat: false,
    defaultPrevented: false,
    key: 'p',
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
  }
  expect(matcher.match(key, true)).toBe('finder')
  for (const change of [
    { ctrlKey: true },
    { metaKey: false },
    { altKey: true },
    { shiftKey: true },
    { isComposing: true },
  ])
    expect(matcher.match({ ...key, ...change }, true)).toBeNull()
  expect(matcher.match({ ...key, key: 'k' }, true)).toBe('palette')
  expect(terminalWindowShortcut({ ...key, key: 'w' })).toBe('close')
})

test('New Task from a terminal stays with the pane host and most specific project', () => {
  const local = { path: '/code' }
  const root = { path: '/code', remote: { hostId: 'east' } }
  const nested = { path: '/code/api', remote: { hostId: 'east' } }
  const projects = [local, nested, root]
  expect(terminalTaskProject(projects, '/code/api/test', 'east')).toBe(nested)
  expect(terminalTaskProject(projects, '/code/api2', 'east')).toBe(root)
  expect(terminalTaskProject(projects, '/code/api/test', undefined)).toBe(local)
  expect(terminalTaskProject(projects, '/code/api\\test', 'east')).toBe(root)
  expect(terminalTaskProject(projects, '/code/api/test', 'west')).toBeUndefined()
  expect(terminalTaskProject(projects, '/code/../other', 'east')).toBeUndefined()
  expect(terminalTaskProject([...projects, { ...nested }], '/code/api', 'east')).toBeUndefined()
  const win = { path: 'C:\\work\\repo', remote: { hostId: 'west' } }
  expect(terminalTaskProject([win], 'C:\\work\\repo\\src', 'west')).toBe(win)
})
