import { expect, test } from 'bun:test'
import { branchOptions, releaseBranch, stepBranch } from './branch-keyboard'
import { workspaceKeys } from './workspace-keyboard'

const branches = ['main', 'other', 'topic'].map((name) => ({
  name,
  checked_out_elsewhere: name === 'other',
  last_commit_at: null,
}))

test('a tap parks in search and only a second chord step commits on modifier release', () => {
  const cursor = branchOptions(branches, 'main', 'checkout', '', true)
  expect(cursor.rows[cursor.index]?.name).toBe('main')
  expect(releaseBranch(cursor, true)).toBe('ignore')
  expect(releaseBranch(cursor, false)).toBe('search')
  expect(releaseBranch(stepBranch(cursor, 1), false)).toBe('search')
  const cycled = stepBranch(cursor, 1, true)
  expect(cycled.rows[cycled.index]?.name).toBe('topic')
  expect(releaseBranch(cycled, true)).toBe('ignore')
  expect(releaseBranch(cycled, false)).toBe('commit')
  const create = stepBranch(cycled, 1, true)
  expect(create.rows[create.index]?.name).toBeNull()
  expect(stepBranch(create, 1).index).toBe(0)
  expect(stepBranch(cursor, -1).index).toBe(create.index)
  expect(releaseBranch({ ...cycled, armed: false }, false)).toBe('ignore')
})
test('base selection allows branches checked out elsewhere and omits branch creation', () => {
  for (const mode of ['plan', 'reset'] as const) {
    const matches = branchOptions(branches, 'main', mode, 'other', false)
    expect(matches.rows).toEqual([{ name: 'other', enabled: true, selected: false }])
    expect(matches.index).toBe(0)
    const empty = branchOptions(branches, 'main', mode, 'missing', true)
    expect(empty.index).toBe(-1)
    expect(stepBranch(empty, 1, true)).toBe(empty)
  }
  const locked = branchOptions(branches, 'main', 'checkout', 'other', false)
  expect(locked.rows[0]?.enabled).toBe(false)
  expect(locked.rows[locked.index]?.name).toBeNull()
})
test('the branch shortcut uses the physical Option letter, remapping and unbinding independently of workspace selection', () => {
  const key = {
    key: 'Dead',
    code: 'KeyN',
    metaKey: true,
    altKey: true,
    shiftKey: true,
    ctrlKey: false,
    repeat: false,
    isComposing: false,
  } as KeyboardEvent
  const defaults = workspaceKeys(undefined, 'branch')
  expect(defaults.match(key)).toBe('toggle')
  expect(workspaceKeys().match(key)).toBeNull()
  expect(defaults.match({ ...key, repeat: true } as KeyboardEvent)).toBe('prefix')
  expect(defaults.match({ ...key, isComposing: true } as KeyboardEvent)).toBeNull()
  function profile(operation: string) {
    const bytes = new TextEncoder().encode(
      JSON.stringify({
        schema_version: 1,
        overrides: [
          {
            command_id: 'workspace.toggle_branch_picker',
            operation,
            context: '',
            sequence: [
              ['cmd', 'j'],
              ['cmd', 'y'],
            ],
          },
        ],
      }),
    ).buffer as ArrayBuffer
    return workspaceKeys(bytes, 'branch')
  }
  expect(profile('unbind').hint).toBeUndefined()
  const custom = profile('replace')
  expect(custom.hint).toBe('⌘J ⌘Y')
  expect(custom.match(key)).toBeNull()
  const press = (letter: string) =>
    custom.match({ ...key, key: letter, shiftKey: false, altKey: false } as KeyboardEvent)
  expect(press('j')).toBe('prefix')
  expect(press('y')).toBe('toggle')
})
